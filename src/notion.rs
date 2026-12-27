//! Échanges avec l'API Notion, sur un fil à part.

use crate::sync::{self, Fields, Kind, Op, Prop, Remote, Row, State};
use crate::win;
use chrono::{Local, NaiveDateTime, TimeZone};
use serde_json::{Value, json};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::PathBuf;
use std::sync::mpsc::{Receiver, RecvTimeoutError, channel};
use std::time::{Duration, Instant};

const VERSION: &str = "2026-03-11";
const EVERY: Duration = Duration::from_secs(15);
/// Durée pendant laquelle Notion peut encore renvoyer l'ancienne version d'une page écrite.
const HOLD: Duration = Duration::from_secs(12);
/// Notion accepte 2000 caractères par morceau et 100 morceaux.
const CHUNK: usize = 1000;
const MAX_CHUNKS: usize = 90;

pub enum Cmd {
    /// Le tableau a changé : à envoyer dès que la saisie se calme.
    Changed,
    Now,
    Connect(String),
    Disconnect,
}

enum Fail {
    /// Jeton refusé : inutile de réessayer.
    Auth,
    Missing,
    Wait(u64),
    Other(String),
}

impl Fail {
    fn text(&self) -> String {
        match self {
            Fail::Auth => "Jeton refusé par Notion. Déconnecte puis recolle le jeton.".into(),
            Fail::Missing => {
                "Tables « Tâches » et « Étapes » introuvables. Vérifie que la connexion a accès à la page Tableau.".into()
            }
            Fail::Wait(s) => format!("Notion demande de patienter {s} s."),
            Fail::Other(e) => format!("Synchro en attente : {e}"),
        }
    }
}

type Res<T> = Result<T, Fail>;

struct Api {
    agent: ureq::Agent,
    url: String,
    token: String,
}

impl Api {
    fn new(url: &str, token: &str) -> Api {
        let tls = ureq::tls::TlsConfig::builder()
            .provider(ureq::tls::TlsProvider::NativeTls)
            .root_certs(ureq::tls::RootCerts::PlatformVerifier)
            .build();
        let config = ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(30)))
            .tls_config(tls)
            .build();
        Api { agent: config.into(), url: url.into(), token: token.into() }
    }

    fn call(&self, method: &str, path: &str, body: Option<Value>) -> Res<Value> {
        let request = ureq::http::Request::builder()
            .method(method)
            .uri(format!("{}/v1/{path}", self.url))
            .header("Authorization", format!("Bearer {}", self.token))
            .header("Notion-Version", VERSION)
            .header("Content-Type", "application/json")
            .body(body.map(|b| b.to_string()).unwrap_or_default())
            .map_err(|_| Fail::Auth)?; // Seul un jeton mal formé rend l'en-tête invalide.
        let mut response = self.agent.run(request).map_err(|_| Fail::Other("Notion injoignable.".into()))?;
        let status = response.status().as_u16();
        let wait = response.headers().get("Retry-After").and_then(|v| v.to_str().ok()?.parse().ok());
        let value: Value = response.body_mut().read_json().unwrap_or_default();
        // Reste sous la limite de 3 requêtes par seconde.
        std::thread::sleep(Duration::from_millis(340));
        match status {
            200..=299 => Ok(value),
            401 => Err(Fail::Auth),
            404 => Err(Fail::Missing),
            429 | 529 => Err(Fail::Wait(wait.unwrap_or(30))),
            _ => Err(Fail::Other(format!("erreur {status}, {}", value["message"].as_str().unwrap_or("sans détail")))),
        }
    }

    /// Toutes les pages de résultats d'une liste.
    fn list(&self, path: &str, mut body: Value) -> Res<Vec<Value>> {
        let mut out = Vec::new();
        body["page_size"] = 100.into();
        loop {
            let mut v = self.call("POST", path, Some(body.clone()))?;
            match v["results"].take() {
                Value::Array(list) => out.extend(list),
                _ => return Err(Fail::Other("réponse inattendue de Notion.".into())),
            }
            match v["next_cursor"].as_str() {
                Some(c) if v["has_more"] == true => body["start_cursor"] = c.into(),
                _ => return Ok(out),
            }
        }
    }

    /// Identifiants des tables « Tâches » et « Étapes » accessibles avec ce jeton.
    fn sources(&self, suffix: &str) -> Res<(String, String)> {
        let list = self.list("search", json!({ "filter": { "property": "object", "value": "data_source" } }))?;
        let find = |name: &str| {
            let name = format!("{name}{suffix}");
            let d = list.iter().find(|d| d["in_trash"] != true && plain(&d["title"]) == name)?;
            d["id"].as_str().map(String::from)
        };
        find("Tâches").zip(find("Étapes")).ok_or(Fail::Missing)
    }

    /// Lignes d'une table et pages liées passées à la corbeille.
    fn rows(&self, kind: Kind, source: &str, links: &[sync::Link], remote: &mut Remote) -> Res<Vec<Row>> {
        let mut out = Vec::new();
        for page in self.list(&format!("data_sources/{source}/query"), json!({}))? {
            let Some(id) = page["id"].as_str() else { continue };
            if page["in_trash"] == true {
                remote.trashed.insert(id.into());
            } else {
                out.push(Row { page: id.into(), fields: read(kind, &page["properties"]) });
            }
        }
        // Absente ne veut pas dire supprimée : on le demande à Notion avant d'effacer quoi que ce soit.
        let listed: HashSet<&str> = out.iter().map(|r| r.page.as_str()).collect();
        for l in links.iter().filter(|l| !listed.contains(l.page.as_str())) {
            if remote.held.contains(&l.page) || remote.trashed.contains(&l.page) {
                continue;
            }
            match self.call("GET", &format!("pages/{}", l.page), None) {
                Ok(p) if p["in_trash"] == true => {
                    remote.trashed.insert(l.page.clone());
                }
                Ok(_) | Err(Fail::Missing) => {}
                Err(e) => return Err(e),
            }
        }
        Ok(out)
    }

    /// Écrit dans Notion et renvoie la page concernée.
    fn write(&self, op: &Op, state: &State) -> Res<String> {
        match op {
            Op::Trash { page, .. } => {
                match self.call("PATCH", &format!("pages/{page}"), Some(json!({ "in_trash": true }))) {
                    Ok(_) | Err(Fail::Missing) => Ok(page.clone()),
                    Err(e) => Err(e),
                }
            }
            Op::Put { kind, page, fields, .. } => {
                let props = write(*kind, fields, state);
                let v = match page {
                    Some(p) => self.call("PATCH", &format!("pages/{p}"), Some(json!({ "properties": props })))?,
                    None => {
                        let source = if *kind == Kind::Task { &state.tasks_source } else { &state.steps_source };
                        let parent = json!({ "type": "data_source_id", "data_source_id": source });
                        self.call("POST", "pages", Some(json!({ "parent": parent, "properties": props })))?
                    }
                };
                v["id"].as_str().map(String::from).ok_or_else(|| Fail::Other("réponse inattendue de Notion.".into()))
            }
        }
    }
}

fn plain(rich: &Value) -> String {
    rich.as_array().into_iter().flatten().filter_map(|t| t["plain_text"].as_str()).collect()
}

fn read(kind: Kind, props: &Value) -> Fields {
    let mut out = Fields::new();
    for (name, prop) in kind.props() {
        let v = &props[*name];
        if v.is_null() {
            continue;
        }
        let raw = match prop {
            Prop::Title => plain(&v["title"]),
            Prop::Text => plain(&v["rich_text"]),
            Prop::Status => v["status"]["name"].as_str().unwrap_or_default().into(),
            Prop::Select => v["select"]["name"].as_str().unwrap_or_default().into(),
            Prop::Date => v["date"]["start"].as_str().unwrap_or_default().into(),
            Prop::Check => if v["checkbox"] == true { "1" } else { "0" }.into(),
            Prop::Number => v["number"].as_f64().map(|n| n.to_string()).unwrap_or_default(),
            Prop::Relation => v["relation"][0]["id"].as_str().unwrap_or_default().into(),
        };
        if let Some(c) = sync::canon(kind, name, &raw) {
            out.insert(name.to_string(), c);
        }
    }
    out
}

fn write(kind: Kind, fields: &Fields, state: &State) -> Value {
    let named = |v: &str| if v.is_empty() { Value::Null } else { json!({ "name": v }) };
    let mut out = serde_json::Map::new();
    for (name, prop) in kind.props() {
        let Some(v) = fields.get(*name) else { continue };
        let value = match prop {
            Prop::Title => json!({ "title": rich(v) }),
            Prop::Text => json!({ "rich_text": rich(v) }),
            Prop::Status => json!({ "status": named(v) }),
            Prop::Select => json!({ "select": named(v) }),
            Prop::Date => json!({ "date": if v.is_empty() { Value::Null } else { json!({ "start": with_offset(v) }) } }),
            Prop::Check => json!({ "checkbox": v == "1" }),
            Prop::Number => json!({ "number": v.parse::<f64>().ok() }),
            Prop::Relation => {
                let page = state.tasks.iter().find(|l| l.id.to_string() == *v).map(|l| &l.page);
                json!({ "relation": page.map(|p| json!({ "id": p })).into_iter().collect::<Vec<_>>() })
            }
        };
        out.insert(name.to_string(), value);
    }
    out.into()
}

fn rich(text: &str) -> Value {
    let chars: Vec<char> = text.chars().collect();
    chars.chunks(CHUNK).map(|c| json!({ "text": { "content": c.iter().collect::<String>() } })).collect()
}

/// Ajoute le décalage horaire de ce PC à une date avec heure.
fn with_offset(v: &str) -> String {
    NaiveDateTime::parse_from_str(v, "%Y-%m-%dT%H:%M")
        .ok()
        .and_then(|n| Local.from_local_datetime(&n).earliest())
        .map_or_else(|| v.to_string(), |d| d.to_rfc3339())
}

/// Des notes trop longues seraient coupées par Notion, puis reviendraient coupées : on ne les envoie pas.
fn too_long(op: &mut Op) -> bool {
    let Op::Put { fields, .. } = op else { return false };
    let long = fields.get("Notes").is_some_and(|n| n.chars().count() > CHUNK * MAX_CHUNKS);
    if long {
        fields.remove("Notes");
    }
    long
}

struct Worker {
    dir: PathBuf,
    url: String,
    suffix: &'static str,
    credential: &'static str,
    state: State,
    written: HashMap<String, Instant>,
}

/// Lance le fil de synchro. Sans jeton enregistré, il attend simplement une connexion.
pub fn start(dir: PathBuf, real: bool, rx: Receiver<Cmd>) {
    let url = std::env::var("TABLEAU_NOTION_URL").ok().filter(|_| !real);
    // Un faux serveur ne doit jamais recevoir le vrai jeton.
    let credential = if url.is_some() { "Tableau.Notion.essai" } else { "Tableau.Notion" };
    let worker = Worker {
        state: std::fs::read(dir.join("notion.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default(),
        dir,
        url: url.unwrap_or_else(|| "https://api.notion.com".into()),
        suffix: if real { "" } else { " (test)" },
        credential,
        written: HashMap::new(),
    };
    std::thread::spawn(move || worker.run(rx));
}

impl Worker {
    fn show(&self, connected: bool, text: impl Into<String>) {
        let text = text.into();
        crate::on_ui(move |a| a.show_notion(connected, &text));
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        const HELP: &str = "Colle le jeton de ta connexion Notion. Il reste dans le gestionnaire d'identifiants de Windows.";
        let fake = std::env::var("TABLEAU_NOTION_TOKEN").ok().filter(|_| self.credential.ends_with("essai"));
        let mut api = fake.or_else(|| win::read_secret(self.credential)).map(|t| Api::new(&self.url, &t));
        // Attente avant la prochaine synchro ; `None` tant qu'il faut une action de l'utilisateur.
        let mut wait = api.is_some().then_some(Duration::ZERO);
        let mut failures = 0;
        self.show(api.is_some(), if api.is_some() { "Connexion…" } else { HELP });
        let mut pending = None;
        loop {
            let cmd = match (pending.take(), wait) {
                (Some(c), _) => Ok(c),
                (_, Some(d)) => rx.recv_timeout(d),
                _ => rx.recv().map_err(|_| RecvTimeoutError::Disconnected),
            };
            match cmd {
                Err(RecvTimeoutError::Disconnected) => return,
                Err(RecvTimeoutError::Timeout) => {}
                Ok(Cmd::Connect(token)) => {
                    let candidate = Api::new(&self.url, token.trim());
                    self.show(false, "Connexion…");
                    match candidate.sources(self.suffix) {
                        Ok((tasks, steps)) => {
                            if (&tasks, &steps) != (&self.state.tasks_source, &self.state.steps_source) {
                                self.state = State { tasks_source: tasks, steps_source: steps, ..Default::default() };
                            }
                            if !win::write_secret(self.credential, token.trim()) {
                                self.show(false, "Windows a refusé d'enregistrer le jeton.");
                                continue;
                            }
                            self.show(true, "Première synchro…");
                            api = Some(candidate);
                        }
                        Err(e) => {
                            self.show(false, if matches!(e, Fail::Auth) { "Jeton refusé par Notion.".into() } else { e.text() });
                            continue;
                        }
                    }
                }
                Ok(Cmd::Disconnect) => {
                    win::delete_secret(self.credential);
                    (api, wait) = (None, None);
                    self.show(false, HELP);
                    continue;
                }
                Ok(Cmd::Changed) if api.is_none() || wait.is_none() => continue,
                Ok(Cmd::Changed) => {
                    // Regroupe les modifications rapprochées.
                    std::thread::sleep(Duration::from_millis(700));
                    pending = rx.try_iter().find(|c| !matches!(c, Cmd::Changed | Cmd::Now));
                    if pending.is_some() {
                        continue;
                    }
                }
                Ok(Cmd::Now) => {}
            }
            let Some(a) = &api else { continue };
            match self.cycle(a) {
                Ok(true) => {
                    failures = 0;
                    wait = Some(EVERY);
                    self.show(true, format!("Dernière synchro à {}.", Local::now().format("%Hh%M")));
                }
                Ok(false) => wait = Some(Duration::from_secs(5)),
                Err(e) => {
                    failures += 1;
                    wait = match e {
                        Fail::Auth => None,
                        Fail::Wait(s) => Some(Duration::from_secs(s.clamp(1, 300))),
                        _ => Some(EVERY * (1 << failures.min(4))),
                    };
                    self.show(true, e.text());
                }
            }
        }
    }

    /// Lit Notion, fusionne sur le fil de l'interface, puis écrit dans Notion.
    /// Renvoie faux si une saisie en cours oblige à attendre.
    fn cycle(&mut self, api: &Api) -> Res<bool> {
        if self.state.tasks_source.is_empty() {
            (self.state.tasks_source, self.state.steps_source) = api.sources(self.suffix)?;
        }
        self.written.retain(|_, at| at.elapsed() < HOLD);
        let mut remote = Remote { held: self.written.keys().cloned().collect(), ..Default::default() };
        remote.tasks = api.rows(Kind::Task, &self.state.tasks_source, &self.state.tasks, &mut remote)?;
        remote.steps = api.rows(Kind::Step, &self.state.steps_source, &self.state.steps, &mut remote)?;

        let (tx, rx) = channel();
        let mut state = self.state.clone();
        crate::on_ui(move |a| {
            let mut log = Vec::new();
            let ops = a.merge_notion(&mut state, &remote, &mut log);
            let _ = tx.send((state, ops, log));
        });
        let Ok((state, ops, log)) = rx.recv() else { return Ok(false) };
        let Some(ops) = ops else { return Ok(false) };
        self.log(&log);
        let changed = state != self.state;
        self.state = state;
        if changed {
            self.save();
        }

        let mut result = Ok(true);
        let total = ops.len();
        for mut op in ops {
            if too_long(&mut op) && matches!(&op, Op::Put { fields, .. } if fields.is_empty()) {
                continue;
            }
            match api.write(&op, &self.state) {
                Ok(page) => {
                    self.state.done(&op, &page);
                    self.written.insert(page, Instant::now());
                }
                Err(e) => {
                    result = Err(e);
                    break;
                }
            }
        }
        if total > 0 {
            self.save();
        }
        result
    }

    fn save(&self) {
        let tmp = self.dir.join("notion.json.tmp");
        let write = || -> std::io::Result<()> {
            std::fs::write(&tmp, serde_json::to_vec_pretty(&self.state)?)?;
            std::fs::rename(&tmp, self.dir.join("notion.json"))
        };
        // Sans ce fichier, les lignes sont retrouvées par leur titre à la synchro suivante.
        let _ = write();
    }

    fn log(&self, lines: &[String]) {
        if lines.is_empty() {
            return;
        }
        let path = self.dir.join("notion-journal.txt");
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(path) {
            for l in lines {
                let _ = writeln!(f, "{} {l}", Local::now().format("%d/%m/%Y %H:%M"));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_survive_a_round_trip() {
        let mut state = State::default();
        state.tasks.push(sync::Link { id: 7, page: "page-7".into(), ..Default::default() });
        let f = |list: &[(&str, &str)]| -> Fields { list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect() };
        let long = "é".repeat(2500);
        let task = f(&[
            ("Tâche", "Devis"), ("Statut", "Bloqué"), ("Priorité", "Haute"), ("Projet", ""), ("Récurrence", ""),
            ("Rappel", "Aucun"), ("Échéance", "2026-12-28T14:05"), ("Notes", &long), ("Archivée", "1"),
        ]);
        let sent = write(Kind::Task, &task, &state);
        assert_eq!(sent["Notes"]["rich_text"].as_array().unwrap().len(), 3);
        assert!(sent["Récurrence"]["select"].is_null());
        for (k, v) in &task {
            let one = json!({ k: sent[k] });
            let back = if v.is_empty() || matches!(k.as_str(), "Tâche" | "Notes") { echo_text(one) } else { one };
            assert_eq!(read(Kind::Task, &back).get(k), Some(v), "{k}");
        }
        let step = write(Kind::Step, &f(&[("Tâche", "7"), ("Ordre", "2")]), &state);
        assert_eq!(step["Tâche"]["relation"][0]["id"], "page-7");
        assert_eq!(read(Kind::Step, &step)["Ordre"], "2");
    }

    /// Notion renvoie `plain_text` là où on écrit `text.content`.
    fn echo_text(mut v: Value) -> Value {
        for p in v.as_object_mut().unwrap().values_mut() {
            for key in ["title", "rich_text"] {
                for t in p[key].as_array_mut().into_iter().flatten() {
                    t["plain_text"] = t["text"]["content"].clone();
                }
            }
        }
        v
    }
}
