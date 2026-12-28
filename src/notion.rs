//! Échanges avec l'API Notion, sur un fil à part.

use crate::schema::{Field, Schema};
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
    /// Deuxième tableau : lien Notion et jeton, vide pour reprendre celui du tableau principal.
    Open(String, String),
    Disconnect,
}

enum Fail {
    /// Jeton refusé : inutile de réessayer.
    Auth,
    Missing,
    Wait(u64),
    /// Demande refusée, par exemple un identifiant qui désigne autre chose.
    Invalid(String),
    Other(String),
}

impl Fail {
    fn text(&self, slot: usize) -> String {
        match self {
            Fail::Auth if slot == 1 => "Jeton refusé par Notion.".into(),
            Fail::Missing if slot == 1 => {
                "Page introuvable. Dans Notion, ouvre-la puis ••• > Connexions, et ajoute la connexion de Tableau.".into()
            }
            Fail::Auth => "Jeton refusé par Notion. Déconnecte puis recolle le jeton.".into(),
            Fail::Missing => {
                "Tables « Tâches » et « Étapes » introuvables. Vérifie que la connexion a accès à la page Tableau.".into()
            }
            Fail::Wait(s) => format!("Notion demande de patienter {s} s."),
            Fail::Invalid(e) | Fail::Other(e) => format!("Synchro en attente : {e}"),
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
            _ => {
                let text = format!("erreur {status}, {}", value["message"].as_str().unwrap_or("sans détail"));
                Err(if status == 400 { Fail::Invalid(text) } else { Fail::Other(text) })
            }
        }
    }

    /// Comme un GET, mais un identifiant inconnu ou d'un autre type donne `None`.
    fn find(&self, path: &str) -> Res<Option<Value>> {
        match self.call("GET", path, None) {
            Ok(v) => Ok(Some(v)),
            Err(Fail::Missing | Fail::Invalid(_)) => Ok(None),
            Err(e) => Err(e),
        }
    }

    /// Structure d'une base ; `None` si rien n'y ressemble à une colonne de statut.
    fn schema(&self, source: &str) -> Res<Option<Schema>> {
        let v = self.call("GET", &format!("data_sources/{source}"), None)?;
        Ok(Schema::detect(plain(&v["title"]).trim(), &v))
    }

    /// Première base utilisable derrière un lien : une base, ou une page qui en contient.
    fn resolve(&self, id: &str, avoid: &str) -> Res<String> {
        if let Some(db) = self.find(&format!("databases/{id}"))? {
            return self.usable(&db, avoid)?.ok_or_else(|| no_column(false));
        }
        if let Some(v) = self.find(&format!("data_sources/{id}"))? {
            return match v["id"].as_str() {
                Some(id) if id != avoid && Schema::detect("", &v).is_some() => Ok(id.into()),
                other => Err(no_column(other == Some(avoid))),
            };
        }
        // Une base peut être rangée dans des colonnes ou une section repliable.
        let mut todo = vec![(id.to_string(), 0)];
        let (mut found, mut same) = (false, false);
        while let Some((block, depth)) = todo.pop() {
            let mut cursor = String::new();
            loop {
                let path = format!("blocks/{block}/children?page_size=100{cursor}");
                let v = self.call("GET", &path, None)?;
                for b in v["results"].as_array().into_iter().flatten() {
                    let Some(id) = b["id"].as_str() else { continue };
                    if b["type"] == "child_database" {
                        found = true;
                        // Une vue liée à une base d'ailleurs n'est pas lisible : on passe.
                        let Some(db) = self.find(&format!("databases/{id}"))? else { continue };
                        if let Some(source) = self.usable(&db, avoid)? {
                            return Ok(source);
                        }
                        same |= sources_of(&db).any(|s| s == avoid);
                    } else if b["has_children"] == true && b["type"] != "child_page" && depth < 3 {
                        todo.push((id.into(), depth + 1));
                    }
                }
                match v["next_cursor"].as_str() {
                    Some(c) if v["has_more"] == true => cursor = format!("&start_cursor={c}"),
                    _ => break,
                }
            }
        }
        Err(if found { no_column(same) } else { Fail::Invalid("Cette page ne contient aucune base de données.".into()) })
    }

    fn usable(&self, db: &Value, avoid: &str) -> Res<Option<String>> {
        for source in sources_of(db).filter(|s| *s != avoid) {
            if self.schema(source)?.is_some() {
                return Ok(Some(source.into()));
            }
        }
        Ok(None)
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
    fn rows(
        &self, kind: Kind, schema: Option<&Schema>, source: &str, links: &[sync::Link], remote: &mut Remote,
    ) -> Res<Vec<Row>> {
        let mut out = Vec::new();
        let fields = fields_of(kind, schema);
        for page in self.list(&format!("data_sources/{source}/query"), json!({}))? {
            let Some(id) = page["id"].as_str() else { continue };
            if page["in_trash"] == true {
                remote.trashed.insert(id.into());
            } else {
                let props = &page["properties"];
                let labels = schema.iter().flat_map(|s| &s.labels).flat_map(|l| label(&props[l])).collect();
                out.push(Row { page: id.into(), fields: read(kind, &fields, schema, props), labels });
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
    fn write(&self, op: &Op, schema: Option<&Schema>, state: &State) -> Res<String> {
        match op {
            Op::Trash { page, .. } => {
                match self.call("PATCH", &format!("pages/{page}"), Some(json!({ "in_trash": true }))) {
                    Ok(_) | Err(Fail::Missing) => Ok(page.clone()),
                    Err(e) => Err(e),
                }
            }
            Op::Put { kind, page, fields, .. } => {
                let props = write(&fields_of(*kind, schema), schema, fields, state);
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

fn no_column(same: bool) -> Fail {
    Fail::Invalid(if same {
        "C'est la base de ton tableau principal, déjà affichée.".into()
    } else {
        "Cette base n'a pas de colonne « Statut » pour faire un Kanban.".into()
    })
}

fn sources_of(db: &Value) -> impl Iterator<Item = &str> {
    db["data_sources"].as_array().into_iter().flatten().filter_map(|s| s["id"].as_str())
}

/// Identifiant contenu dans un lien Notion, sous sa forme avec tirets.
fn id_in_link(link: &str) -> Option<String> {
    // Après « ? » vient l'identifiant de la vue, pas celui de la page.
    let path = link.trim().split(['?', '#']).next()?.trim_end_matches('/');
    let last = path.rsplit('/').next()?;
    let hex: String = last.chars().filter(|c| *c != '-').collect();
    let id = hex.get(hex.len().checked_sub(32)?..)?;
    let ok = id.chars().all(|c| c.is_ascii_hexdigit());
    ok.then(|| format!("{}-{}-{}-{}-{}", &id[..8], &id[8..12], &id[12..16], &id[16..20], &id[20..]).to_lowercase())
}

fn label(v: &Value) -> Vec<String> {
    let names = |list: &Value| -> Vec<String> {
        list.as_array().into_iter().flatten().filter_map(|o| o["name"].as_str().map(String::from)).collect()
    };
    match v["type"].as_str() {
        Some("select") => v["select"]["name"].as_str().map(String::from).into_iter().collect(),
        Some(kind @ ("multi_select" | "people")) => names(&v[kind]),
        _ => vec![],
    }
}

fn fields_of(kind: Kind, schema: Option<&Schema>) -> Vec<Field> {
    match schema {
        Some(s) => s.fields.clone(),
        None => kind.props().iter().map(|(n, p)| Field { local: n, remote: n.to_string(), prop: *p }).collect(),
    }
}

fn read(kind: Kind, list: &[Field], schema: Option<&Schema>, props: &Value) -> Fields {
    let mut out = Fields::new();
    for Field { local: name, remote, prop } in list {
        let v = &props[remote];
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
        let value = match (schema, *name) {
            (Some(s), "Statut") => s.columns.iter().any(|c| c.name == raw).then_some(raw),
            (Some(s), "Priorité") => s.priority_in(&raw),
            _ => sync::canon(kind, name, &raw),
        };
        if let Some(c) = value {
            out.insert(name.to_string(), c);
        }
    }
    out
}

fn write(list: &[Field], schema: Option<&Schema>, fields: &Fields, state: &State) -> Value {
    let named = |v: &str| if v.is_empty() { Value::Null } else { json!({ "name": v }) };
    let mut out = serde_json::Map::new();
    for Field { local, remote, prop } in list {
        let Some(v) = fields.get(*local) else { continue };
        let v = &match schema {
            Some(s) if *local == "Priorité" => s.priority_out(v),
            _ => v.clone(),
        };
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
        out.insert(remote.clone(), value);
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
    /// 0 pour le tableau principal, 1 pour le deuxième.
    slot: usize,
    dir: PathBuf,
    url: String,
    fake: bool,
    suffix: &'static str,
    credential: &'static str,
    state: State,
    written: HashMap<String, Instant>,
    /// Champs que la base du deuxième tableau n'a pas.
    missing: Vec<&'static str>,
}

/// Lance le fil de synchro. Sans jeton enregistré, il attend simplement une connexion.
pub fn start(slot: usize, dir: PathBuf, real: bool, rx: Receiver<Cmd>) {
    let url = std::env::var("TABLEAU_NOTION_URL").ok().filter(|_| !real);
    // Un faux serveur ne doit jamais recevoir le vrai jeton.
    let credential = if url.is_some() { FAKE[slot] } else { REAL[slot] };
    let worker = Worker {
        slot,
        state: load(&dir, slot),
        dir,
        fake: url.is_some(),
        url: url.unwrap_or_else(|| "https://api.notion.com".into()),
        suffix: if real { "" } else { " (test)" },
        credential,
        written: HashMap::new(),
        missing: vec![],
    };
    std::thread::spawn(move || worker.run(rx));
}

const REAL: [&str; 2] = ["Tableau.Notion", "Tableau.Notion.2"];
const FAKE: [&str; 2] = ["Tableau.Notion.essai", "Tableau.Notion.essai.2"];
const FILES: [&str; 2] = ["notion.json", "notion-2.json"];

fn load(dir: &std::path::Path, slot: usize) -> State {
    std::fs::read(dir.join(FILES[slot])).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

impl Worker {
    fn show(&self, connected: bool, text: impl Into<String>) {
        let (slot, text) = (self.slot, text.into());
        crate::on_ui(move |a| a.show_notion(slot, connected, &text));
    }

    /// Jeton enregistré. Le deuxième tableau reprend celui du premier s'il n'a pas le sien.
    fn token(&self) -> Option<String> {
        let fake = std::env::var("TABLEAU_NOTION_TOKEN").ok().filter(|_| self.fake);
        let main = if self.fake { FAKE[0] } else { REAL[0] };
        fake.or_else(|| win::read_secret(self.credential)).or_else(|| win::read_secret(main))
    }

    /// Branche le deuxième tableau sur la base désignée par un lien.
    fn open(&mut self, link: &str, token: &str) -> Result<Api, String> {
        let id = id_in_link(link).ok_or("Ce n'est pas un lien Notion. Utilise ••• > Copier le lien.")?;
        let own = Some(token.trim().to_string()).filter(|t| !t.is_empty());
        let saved = own.clone().or_else(|| self.token());
        let api = Api::new(&self.url, &saved.ok_or("Connecte d'abord le tableau principal, ou colle un jeton.")?);
        let source = api.resolve(&id, &load(&self.dir, 0).tasks_source).map_err(|e| match e {
            Fail::Invalid(text) => text,
            e => e.text(1),
        })?;
        if own.is_some_and(|t| !win::write_secret(self.credential, &t)) {
            return Err("Windows a refusé d'enregistrer le jeton.".into());
        }
        if source != self.state.tasks_source {
            self.state = State { tasks_source: source, ..Default::default() };
            self.written.clear();
            self.save();
        }
        Ok(api)
    }

    fn run(mut self, rx: Receiver<Cmd>) {
        let help = [
            "Colle le jeton de ta connexion Notion. Il reste dans le gestionnaire d'identifiants de Windows.",
            "Colle le lien d'une base Notion, ou d'une page qui en contient une.",
        ][self.slot];
        let ready = self.slot == 0 || !self.state.tasks_source.is_empty();
        let mut api = self.token().filter(|_| ready).map(|t| Api::new(&self.url, &t));
        // Attente avant la prochaine synchro ; `None` tant qu'il faut une action de l'utilisateur.
        let mut wait = api.is_some().then_some(Duration::ZERO);
        let mut failures = 0;
        self.show(api.is_some(), if api.is_some() { "Connexion…" } else { help });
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
                            self.show(false, if matches!(e, Fail::Auth) { "Jeton refusé par Notion.".into() } else { e.text(0) });
                            continue;
                        }
                    }
                }
                Ok(Cmd::Open(link, token)) => {
                    self.show(false, "Recherche de la base…");
                    match self.open(&link, &token) {
                        Ok(found) => {
                            self.show(true, "Première synchro…");
                            api = Some(found);
                        }
                        Err(text) => {
                            self.show(false, text);
                            continue;
                        }
                    }
                }
                Ok(Cmd::Disconnect) => {
                    win::delete_secret(self.credential);
                    (api, wait) = (None, None);
                    if self.slot == 1 {
                        self.state = State::default();
                        let _ = std::fs::remove_file(self.dir.join(FILES[1]));
                        // Après une fusion en cours, jamais avant : le tableau ne peut pas réapparaître.
                        crate::on_ui(|a| a.remove_second());
                    }
                    self.show(false, help);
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
                    let mut text = format!("Dernière synchro à {}.", Local::now().format("%Hh%M"));
                    if !self.missing.is_empty() {
                        text += &format!(" Absent de cette base, gardé sur ce PC : {}.", self.missing.join(", "));
                    }
                    self.show(true, text);
                }
                Ok(false) => wait = Some(Duration::from_secs(5)),
                Err(e) => {
                    failures += 1;
                    wait = match e {
                        Fail::Auth => None,
                        Fail::Wait(s) => Some(Duration::from_secs(s.clamp(1, 300))),
                        _ => Some(EVERY * (1 << failures.min(4))),
                    };
                    self.show(true, e.text(self.slot));
                }
            }
        }
    }

    /// Lit Notion, fusionne sur le fil de l'interface, puis écrit dans Notion.
    /// Renvoie faux si une saisie en cours oblige à attendre.
    fn cycle(&mut self, api: &Api) -> Res<bool> {
        let mut schema = None;
        if self.slot == 1 {
            // Relue à chaque fois : colonnes et options peuvent changer dans Notion.
            let found = api.schema(&self.state.tasks_source)?.ok_or_else(|| no_column(false))?;
            self.missing = found.missing();
            schema = Some(found);
        } else if self.state.tasks_source.is_empty() {
            (self.state.tasks_source, self.state.steps_source) = api.sources(self.suffix)?;
        }
        let schema = schema.as_ref();
        self.written.retain(|_, at| at.elapsed() < HOLD);
        let mut remote = Remote { held: self.written.keys().cloned().collect(), ..Default::default() };
        remote.tasks = api.rows(Kind::Task, schema, &self.state.tasks_source, &self.state.tasks, &mut remote)?;
        if schema.is_none() {
            remote.steps = api.rows(Kind::Step, None, &self.state.steps_source, &self.state.steps, &mut remote)?;
        }

        let (tx, rx) = channel();
        let mut state = self.state.clone();
        let linked = schema.map(|s| s.linked(&self.state.tasks_source));
        crate::on_ui(move |a| {
            let mut log = Vec::new();
            let ops = a.merge_notion(linked, &mut state, &remote, &mut log);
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
            match api.write(&op, schema, &self.state) {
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
        let file = self.dir.join(FILES[self.slot]);
        let tmp = file.with_extension("json.tmp");
        let write = || -> std::io::Result<()> {
            std::fs::write(&tmp, serde_json::to_vec_pretty(&self.state)?)?;
            std::fs::rename(&tmp, file)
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
        let (tasks, steps) = (fields_of(Kind::Task, None), fields_of(Kind::Step, None));
        let sent = write(&tasks, None, &task, &state);
        assert_eq!(sent["Notes"]["rich_text"].as_array().unwrap().len(), 3);
        assert!(sent["Récurrence"]["select"].is_null());
        for (k, v) in &task {
            let one = json!({ k: sent[k] });
            let back = if v.is_empty() || matches!(k.as_str(), "Tâche" | "Notes") { echo_text(one) } else { one };
            assert_eq!(read(Kind::Task, &tasks, None, &back).get(k), Some(v), "{k}");
        }
        let step = write(&steps, None, &f(&[("Tâche", "7"), ("Ordre", "2")]), &state);
        assert_eq!(step["Tâche"]["relation"][0]["id"], "page-7");
        assert_eq!(read(Kind::Step, &steps, None, &step)["Ordre"], "2");
    }

    #[test]
    fn finds_the_id_in_a_link() {
        let id = Some("0123abcd-4567-89ab-cdef-0123456789ab".to_string());
        for link in [
            "https://app.notion.com/p/Mon-site-0123abcd456789abcdef0123456789ab?source=copy_link",
            "https://www.notion.so/equipe/0123abcd456789abcdef0123456789ab?v=ffffffffffffffffffffffffffffffff",
            " 0123ABCD-4567-89ab-cdef-0123456789ab ",
        ] {
            assert_eq!(id_in_link(link), id, "{link}");
        }
        assert_eq!(id_in_link("https://exemple.fr/é"), None);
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
