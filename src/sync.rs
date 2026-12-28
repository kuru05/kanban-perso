//! Fusion entre le tableau local et les tables Notion, sans réseau.
//!
//! Chaque ligne liée garde sa dernière version commune (`base`). Un champ différent de la base
//! d'un seul côté est recopié de l'autre ; différent des deux côtés, la version Notion gagne.

use crate::model::{Board, Linked, Priority, Recurrence, Reminder, Status, Step, StepKind, Task};
use chrono::{DateTime, Local, NaiveDate, NaiveDateTime};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};

/// Valeurs d'une ligne sous forme de texte, par nom de colonne Notion.
pub type Fields = BTreeMap<String, String>;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Task,
    Step,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Prop {
    Title,
    Text,
    Status,
    Select,
    Date,
    Check,
    Number,
    Relation,
}

const STATUSES: [&str; 4] = ["À faire", "En cours", "Bloqué", "Terminé"];
pub const PRIORITIES: [&str; 4] = ["Critique", "Haute", "Normale", "Basse"];
const REMINDERS: [&str; 5] = ["Aucun", "Le moment venu", "1 heure avant", "1 jour avant", "3 jours avant"];
const RECURRENCES: [&str; 6] =
    ["", "Chaque jour", "Jours ouvrés", "Chaque semaine", "Toutes les 2 semaines", "Chaque mois"];
const KINDS: [&str; 3] = ["Action", "Contact", "Rendez-vous"];

const PARENT: &str = "Tâche";
const ORDER: &str = "Ordre";

impl Kind {
    pub fn props(self) -> &'static [(&'static str, Prop)] {
        match self {
            Kind::Task => &[
                ("Tâche", Prop::Title),
                ("Statut", Prop::Status),
                ("Priorité", Prop::Select),
                ("Projet", Prop::Text),
                ("Échéance", Prop::Date),
                ("Récurrence", Prop::Select),
                ("Rappel", Prop::Select),
                ("Notes", Prop::Text),
                ("Archivée", Prop::Check),
            ],
            Kind::Step => &[
                ("Étape", Prop::Title),
                ("Faite", Prop::Check),
                (PARENT, Prop::Relation),
                ("Type", Prop::Select),
                ("Échéance", Prop::Date),
                ("Contacté le", Prop::Date),
                (ORDER, Prop::Number),
            ],
        }
    }

    fn title(self) -> &'static str {
        self.props()[0].0
    }
}

/// Met une valeur venue de Notion sous sa forme de référence. `None` si Tableau ne la connaît pas :
/// la colonne est alors laissée telle quelle des deux côtés.
pub fn canon(kind: Kind, name: &str, raw: &str) -> Option<String> {
    let one_of = |list: &[&str], default: &str| {
        let v = if raw.is_empty() { default } else { raw };
        list.contains(&v).then(|| v.to_string())
    };
    match (kind, name) {
        (_, "Statut") => one_of(&STATUSES, STATUSES[0]),
        (_, "Priorité") => one_of(&PRIORITIES, PRIORITIES[2]),
        (_, "Récurrence") => one_of(&RECURRENCES, ""),
        (_, "Rappel") => one_of(&REMINDERS, REMINDERS[1]),
        (_, "Type") => one_of(&KINDS, KINDS[0]),
        (_, "Notes") => Some(clean_notes(raw)),
        (Kind::Task, "Échéance") => date_time(raw),
        (Kind::Step, "Échéance" | "Contacté le") => date_time(raw).map(|d| d.chars().take(10).collect()),
        (Kind::Task, "Tâche" | "Projet") | (Kind::Step, "Étape") => Some(clean_line(raw)),
        _ => Some(raw.to_string()),
    }
}

fn clean_line(s: &str) -> String {
    s.split(['\r', '\n']).collect::<Vec<_>>().join(" ").trim().to_string()
}

fn clean_notes(s: &str) -> String {
    s.replace("\r\n", "\n").trim_end().to_string()
}

/// « 2026-12-28 » ou « 2026-12-28T14:00 », à l'heure de ce PC.
fn date_time(raw: &str) -> Option<String> {
    if raw.is_empty() || NaiveDate::parse_from_str(raw, "%Y-%m-%d").is_ok() {
        return Some(raw.to_string());
    }
    let naive = match DateTime::parse_from_rfc3339(raw) {
        Ok(d) => d.with_timezone(&Local).naive_local(),
        Err(_) => raw.parse::<NaiveDateTime>().ok()?,
    };
    Some(naive.format("%Y-%m-%dT%H:%M").to_string())
}

fn flag(b: bool) -> String {
    if b { "1" } else { "0" }.to_string()
}

fn day(d: Option<NaiveDate>) -> String {
    d.map(|d| d.to_string()).unwrap_or_default()
}

fn index(list: &[&str], v: &str) -> i32 {
    list.iter().position(|x| *x == v).unwrap_or(0) as i32
}

fn fields<const N: usize>(list: [(&str, String); N]) -> Fields {
    list.into_iter().map(|(k, v)| (k.to_string(), v)).collect()
}

/// Dans un tableau lié, seuls les champs que la base possède sont synchronisés.
fn task_fields(t: &Task, linked: Option<&Linked>) -> Fields {
    let mut f = all_task_fields(t);
    if let Some(l) = linked {
        f.insert("Statut".into(), t.column.clone());
        f.retain(|k, _| l.has(k));
    }
    f
}

fn all_task_fields(t: &Task) -> Fields {
    let due = match (t.due, t.due_time) {
        (Some(d), Some(h)) => d.and_time(h).format("%Y-%m-%dT%H:%M").to_string(),
        (d, _) => day(d),
    };
    fields([
        ("Tâche", clean_line(&t.title)),
        ("Statut", STATUSES[t.status as usize].into()),
        ("Priorité", PRIORITIES[t.priority as usize].into()),
        ("Projet", clean_line(&t.project)),
        ("Échéance", due),
        ("Récurrence", RECURRENCES[t.recurrence as usize].into()),
        ("Rappel", REMINDERS[t.reminder as usize].into()),
        ("Notes", clean_notes(&t.notes)),
        ("Archivée", flag(t.archived)),
    ])
}

fn set_task(t: &mut Task, name: &str, v: &str, linked: Option<&Linked>) {
    if let (Some(l), "Statut") = (linked, name) {
        if let Some(c) = l.columns.iter().find(|c| c.name == v) {
            (t.column, t.status) = (c.name.clone(), c.status);
        }
        return;
    }
    match name {
        "Tâche" => t.title = v.into(),
        "Statut" => t.status = Status::from_index(index(&STATUSES, v)),
        "Priorité" => t.priority = Priority::from_index(index(&PRIORITIES, v)),
        "Projet" => t.project = v.into(),
        "Échéance" => {
            t.due = v.get(..10).and_then(|d| d.parse().ok());
            t.due_time = v.get(11..).and_then(|h| chrono::NaiveTime::parse_from_str(h, "%H:%M").ok());
        }
        "Récurrence" => t.recurrence = Recurrence::from_index(index(&RECURRENCES, v)),
        "Rappel" => t.reminder = Reminder::from_index(index(&REMINDERS, v)),
        "Notes" => t.notes = v.into(),
        "Archivée" => t.archived = v == "1",
        _ => {}
    }
}

fn step_fields(s: &Step, task: u64, rank: usize) -> Fields {
    fields([
        ("Étape", clean_line(&s.text)),
        ("Faite", flag(s.done)),
        (PARENT, task.to_string()),
        ("Type", KINDS[s.kind as usize].into()),
        ("Échéance", day(s.due)),
        ("Contacté le", day(s.contacted)),
        (ORDER, rank.to_string()),
    ])
}

fn to_step(id: u64, f: &Fields) -> Step {
    let get = |k: &str| f.get(k).map_or("", String::as_str);
    Step {
        id,
        text: get("Étape").into(),
        kind: StepKind::from_index(index(&KINDS, get("Type"))),
        due: get("Échéance").parse().ok(),
        done: get("Faite") == "1",
        contacted: get("Contacté le").parse().ok(),
    }
}

/// Ligne Notion liée à une tâche ou à une étape locale.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Link {
    pub id: u64,
    pub page: String,
    pub base: Fields,
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct State {
    pub tasks_source: String,
    pub steps_source: String,
    pub tasks: Vec<Link>,
    pub steps: Vec<Link>,
}

impl State {
    fn links(&mut self, kind: Kind) -> &mut Vec<Link> {
        match kind {
            Kind::Task => &mut self.tasks,
            Kind::Step => &mut self.steps,
        }
    }

    /// Prend acte d'une écriture réussie dans Notion.
    pub fn done(&mut self, op: &Op, page: &str) {
        match op {
            Op::Put { kind, id, fields, .. } => {
                let links = self.links(*kind);
                match links.iter_mut().find(|l| l.page == page) {
                    Some(l) => l.base.extend(fields.clone()),
                    None => links.push(Link { id: *id, page: page.into(), base: fields.clone() }),
                }
            }
            Op::Trash { kind, page } => self.links(*kind).retain(|l| l.page != *page),
        }
    }
}

#[derive(Clone, Debug, Default)]
pub struct Row {
    pub page: String,
    /// Valeurs passées par `canon`. Pour une étape, « Tâche » contient la page de la tâche.
    pub fields: Fields,
    pub labels: Vec<String>,
}

#[derive(Clone, Debug, Default)]
pub struct Remote {
    pub tasks: Vec<Row>,
    pub steps: Vec<Row>,
    /// Pages dont la mise à la corbeille a été vérifiée.
    pub trashed: HashSet<String>,
    /// Pages écrites à l'instant : Notion peut encore renvoyer leur ancienne version.
    pub held: HashSet<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Op {
    /// Crée la page si `page` est vide. Seuls les champs à écrire sont présents.
    Put { kind: Kind, id: u64, page: Option<String>, fields: Fields },
    Trash { kind: Kind, page: String },
}

/// Reporte les changements de Notion dans le tableau et renvoie ce qu'il reste à écrire dans Notion.
pub fn merge(board: &mut Board, state: &mut State, remote: &Remote, now: NaiveDateTime, log: &mut Vec<String>) -> Vec<Op> {
    let mut ops = Vec::new();
    merge_tasks(board, state, remote, now, log, &mut ops);
    if board.linked.is_some() {
        return ops;
    }
    board.assign_step_ids();
    merge_steps(board, state, remote, now, log, &mut ops);
    ops
}

/// Champs modifiés dans Notion depuis la dernière synchro ; met la base à jour.
fn pull(kind: Kind, link: &mut Link, local: &Fields, row: &Fields, log: &mut Vec<String>) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (k, new) in row {
        let old = link.base.get(k);
        // Une ligne en cours de saisie sur le téléphone n'a pas encore de titre ; une étape détachée non plus de tâche.
        if old == Some(new) || (new.is_empty() && (k == kind.title() || k == PARENT)) {
            continue;
        }
        let mine = local.get(k);
        if mine != Some(new) {
            if mine != old && k != ORDER {
                let title = local.get(kind.title()).map_or("", String::as_str);
                log.push(format!(
                    "Conflit sur « {title} », {k} : « {new} » (Notion) remplace « {} » (PC).",
                    mine.map_or("", String::as_str)
                ));
            }
            out.push((k.clone(), new.clone()));
        }
        link.base.insert(k.clone(), new.clone());
    }
    out
}

fn differs(a: &Fields, b: &Fields, ignored: &[&str]) -> bool {
    a.iter().any(|(k, v)| !ignored.contains(&k.as_str()) && b.get(k) != Some(v))
}

fn push_changes(kind: Kind, id: u64, local: Fields, links: &[Link], ops: &mut Vec<Op>) {
    let link = links.iter().find(|l| l.id == id);
    let fields: Fields = match link {
        Some(l) => local.into_iter().filter(|(k, v)| l.base.get(k) != Some(v)).collect(),
        None => local,
    };
    if !fields.is_empty() {
        ops.push(Op::Put { kind, id, page: link.map(|l| l.page.clone()), fields });
    }
}

/// Colonnes que Notion n'a pas su donner : la valeur locale fait foi, sans être réécrite là-bas.
fn complete(mut row: Fields, local: Fields) -> Fields {
    for (k, v) in local {
        row.entry(k).or_insert(v);
    }
    row
}

fn merge_tasks(
    board: &mut Board, state: &mut State, remote: &Remote, now: NaiveDateTime, log: &mut Vec<String>, ops: &mut Vec<Op>,
) {
    let title = Kind::Task.title();
    let base = board.linked.clone();
    let base = base.as_ref();
    for row in remote.tasks.iter().filter(|r| !remote.held.contains(&r.page)) {
        let linked = state.tasks.iter().position(|l| l.page == row.page);
        if let Some(i) = linked {
            let link = &mut state.tasks[i];
            if let Some(t) = board.task(link.id) {
                let mut t = t.clone();
                let changes = pull(Kind::Task, link, &task_fields(&t, base), &row.fields, log);
                if !changes.is_empty() || t.labels != row.labels {
                    for (k, v) in &changes {
                        set_task(&mut t, k, v, base);
                    }
                    t.labels = row.labels.clone();
                    board.save(t, now);
                }
                continue;
            }
            if !differs(&row.fields, &link.base, &[]) {
                continue; // Supprimée ici, intacte là-bas : mise à la corbeille plus bas.
            }
            log.push(format!("« {} » supprimée sur le PC mais modifiée dans Notion : conservée.", row.fields[title]));
            state.tasks.remove(i);
        }
        let Some(name) = row.fields.get(title).filter(|t| !t.is_empty()) else { continue };
        let twin = board
            .tasks
            .iter()
            .find(|t| clean_line(&t.title) == *name && !state.tasks.iter().any(|l| l.id == t.id))
            .map(|t| t.id);
        let id = twin.unwrap_or_else(|| {
            let mut t = Task { labels: row.labels.clone(), ..Default::default() };
            for (k, v) in &row.fields {
                set_task(&mut t, k, v, base);
            }
            board.save(t, now)
        });
        let common = complete(row.fields.clone(), task_fields(board.task(id).unwrap(), base));
        state.tasks.push(Link { id, page: row.page.clone(), base: common });
    }

    state.tasks.retain(|l| {
        let local = board.task(l.id).map(|t| task_fields(t, base));
        if !remote.trashed.contains(&l.page) {
            if local.is_none() {
                // Base peut-être partagée : une tâche absente sans avoir été supprimée ici
                // (fichier perdu, sauvegarde restaurée) est relue, jamais mise à la corbeille.
                if base.is_some_and(|b| !b.deleted.contains(&l.id)) {
                    return false;
                }
                ops.push(Op::Trash { kind: Kind::Task, page: l.page.clone() });
            }
            return true;
        }
        if let Some(f) = local {
            if differs(&f, &l.base, &[]) {
                log.push(format!("« {} » supprimée dans Notion mais modifiée sur le PC : conservée.", f[title]));
            } else {
                log.push(format!("« {} » supprimée dans Notion : supprimée aussi sur le PC.", f[title]));
                board.delete(l.id);
            }
        }
        false
    });

    if let Some(l) = &mut board.linked {
        l.deleted.retain(|id| state.tasks.iter().any(|x| x.id == *id));
    }
    for t in &board.tasks {
        push_changes(Kind::Task, t.id, task_fields(t, base), &state.tasks, ops);
    }
}

fn flatten(board: &Board) -> BTreeMap<u64, Fields> {
    board
        .tasks
        .iter()
        .flat_map(|t| t.steps.iter().enumerate().map(|(i, s)| (s.id, step_fields(s, t.id, i))))
        .collect()
}

fn merge_steps(
    board: &mut Board, state: &mut State, remote: &Remote, now: NaiveDateTime, log: &mut Vec<String>, ops: &mut Vec<Op>,
) {
    let title = Kind::Step.title();
    let mut flat = flatten(board);
    let before = flat.clone();
    for row in remote.steps.iter().filter(|r| !remote.held.contains(&r.page)) {
        let mut fields = row.fields.clone();
        if let Some(parent) = fields.get_mut(PARENT) {
            let link = state.tasks.iter().find(|l| l.page == *parent && board.task(l.id).is_some());
            *parent = link.map(|l| l.id.to_string()).unwrap_or_default();
        }
        if let Some(i) = state.steps.iter().position(|l| l.page == row.page) {
            let link = &mut state.steps[i];
            if let Some(local) = flat.get_mut(&link.id) {
                let changes = pull(Kind::Step, link, local, &fields, log);
                local.extend(changes);
                continue;
            }
            // Le rang et la tâche changent aussi quand une voisine ou la tâche disparaît.
            if !differs(&fields, &link.base, &[PARENT, ORDER]) || fields.get(PARENT).is_none_or(|p| p.is_empty()) {
                continue;
            }
            state.steps.remove(i);
        }
        let get = |k: &str| fields.get(k).map_or("", String::as_str);
        if get(PARENT).is_empty() || get(title).is_empty() {
            continue;
        }
        let twin = flat
            .iter()
            .find(|(id, f)| f[title] == get(title) && f[PARENT] == get(PARENT) && !state.steps.iter().any(|l| l.id == **id))
            .map(|(id, _)| *id);
        let id = twin.unwrap_or_else(|| {
            let id = board.new_step_id();
            flat.insert(id, complete(fields.clone(), step_fields(&Step::default(), 0, 0)));
            id
        });
        let base = complete(fields, flat[&id].clone());
        state.steps.push(Link { id, page: row.page.clone(), base });
    }

    state.steps.retain(|l| {
        let local = flat.get(&l.id);
        if !remote.trashed.contains(&l.page) {
            if local.is_none() {
                ops.push(Op::Trash { kind: Kind::Step, page: l.page.clone() });
            }
            return true;
        }
        if local.is_some_and(|f| !differs(f, &l.base, &[ORDER])) {
            log.push(format!("Étape « {} » supprimée dans Notion : supprimée aussi sur le PC.", flat[&l.id][title]));
            flat.remove(&l.id);
        }
        false
    });

    if flat != before {
        let rank = |f: &Fields| f.get(ORDER).and_then(|o| o.parse::<f64>().ok()).unwrap_or(f64::MAX);
        let mut sorted: Vec<(&u64, &Fields)> = flat.iter().collect();
        sorted.sort_by(|a, b| rank(a.1).total_cmp(&rank(b.1)));
        for mut t in board.tasks.clone() {
            let id = t.id.to_string();
            let steps: Vec<Step> =
                sorted.iter().filter(|(_, f)| f[PARENT] == id).map(|(id, f)| to_step(**id, f)).collect();
            if steps != t.steps {
                t.steps = steps;
                board.save(t, now);
            }
        }
    }
    for (id, f) in flatten(board) {
        push_changes(Kind::Step, id, f, &state.steps, ops);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        NaiveDate::from_ymd_opt(2026, 12, 27).unwrap().and_hms_opt(10, 0, 0).unwrap()
    }

    /// Faux Notion : garde les pages et applique les opérations.
    #[derive(Default)]
    struct Fake {
        remote: Remote,
        next: u32,
    }

    impl Fake {
        fn rows(&mut self, kind: Kind) -> &mut Vec<Row> {
            if kind == Kind::Task { &mut self.remote.tasks } else { &mut self.remote.steps }
        }

        /// Une synchro complète. Renvoie le nombre d'écritures et le journal.
        fn sync(&mut self, b: &mut Board, s: &mut State) -> (usize, Vec<String>) {
            let mut log = vec![];
            let ops = merge(b, s, &self.remote, now(), &mut log);
            for op in &ops {
                let page = match op {
                    Op::Put { kind, page, fields, .. } => {
                        let mut f = fields.clone();
                        if let (Kind::Step, Some(p)) = (kind, f.get_mut(PARENT)) {
                            *p = s.tasks.iter().find(|l| l.id.to_string() == *p).unwrap().page.clone();
                        }
                        self.next += 1;
                        let page = page.clone().unwrap_or(format!("p{}", self.next));
                        match self.rows(*kind).iter_mut().find(|r| r.page == page) {
                            Some(r) => r.fields.extend(f),
                            None => self.rows(*kind).push(Row { page: page.clone(), fields: f, labels: vec![] }),
                        }
                        page
                    }
                    Op::Trash { kind, page } => {
                        self.trash(*kind, page);
                        page.clone()
                    }
                };
                s.done(op, &page);
            }
            (ops.len(), log)
        }

        fn trash(&mut self, kind: Kind, page: &str) {
            self.rows(kind).retain(|r| r.page != page);
            self.remote.trashed.insert(page.into());
        }

        fn set(&mut self, kind: Kind, i: usize, k: &str, v: &str) {
            self.rows(kind)[i].fields.insert(k.into(), v.into());
        }
    }

    fn setup() -> (Board, State, Fake) {
        let (mut b, mut s, mut f) = (Board::default(), State::default(), Fake::default());
        let step = |t: &str| Step { text: t.into(), ..Default::default() };
        b.save(Task { title: "A".into(), steps: vec![step("un"), step("deux")], ..Default::default() }, now());
        b.save(Task { title: "B".into(), ..Default::default() }, now());
        assert_eq!(f.sync(&mut b, &mut s).0, 4);
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
        (b, s, f)
    }

    #[test]
    fn both_directions() {
        let (mut b, mut s, mut f) = setup();
        // Champs différents modifiés des deux côtés : les deux survivent.
        b.tasks[0].project = "PC".into();
        f.set(Kind::Task, 0, "Priorité", "Haute");
        f.set(Kind::Task, 0, "Échéance", "2026-12-30T14:30");
        f.set(Kind::Step, 1, "Faite", "1");
        let (n, log) = f.sync(&mut b, &mut s);
        assert_eq!((n, log.len()), (1, 0));
        assert_eq!((b.tasks[0].priority, b.tasks[0].project.as_str()), (Priority::High, "PC"));
        assert_eq!(b.tasks[0].due_time.unwrap().to_string(), "14:30:00");
        assert!(b.tasks[0].steps[1].done && !b.tasks[0].steps[0].done);
        assert_eq!(f.remote.tasks[0].fields["Projet"], "PC");
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
        // Même champ : Notion gagne et le conflit est noté.
        b.tasks[0].project = "PC2".into();
        f.set(Kind::Task, 0, "Projet", "Tel");
        let (n, log) = f.sync(&mut b, &mut s);
        assert_eq!((n, log.len(), b.tasks[0].project.as_str()), (0, 1, "Tel"));
    }

    #[test]
    fn created_on_phone() {
        let (mut b, mut s, mut f) = setup();
        let row = |page: &str, list: &[(&str, &str)]| Row {
            page: page.into(),
            fields: list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect(),
            labels: vec![],
        };
        f.remote.tasks.push(row("n", &[("Tâche", "")]));
        f.sync(&mut b, &mut s);
        assert_eq!(b.tasks.len(), 2);
        f.set(Kind::Task, 2, "Tâche", "Mobile");
        f.remote.steps.push(row("e", &[("Étape", "zéro"), (PARENT, "n"), (ORDER, "")]));
        f.sync(&mut b, &mut s);
        assert_eq!((b.tasks[2].title.as_str(), b.tasks[2].steps[0].text.as_str()), ("Mobile", "zéro"));
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
        assert_eq!((f.remote.tasks.len(), f.remote.steps.len(), b.tasks.len()), (3, 3, 3));
    }

    #[test]
    fn deletions() {
        let (mut b, mut s, mut f) = setup();
        // Suppression dans Notion, puis d'une tâche avec ses étapes sur le PC.
        let page = s.tasks[1].page.clone();
        f.trash(Kind::Task, &page);
        f.sync(&mut b, &mut s);
        assert_eq!(b.tasks.len(), 1);
        let id = b.tasks[0].id;
        b.delete(id);
        f.sync(&mut b, &mut s);
        assert!(f.remote.tasks.is_empty() && f.remote.steps.is_empty());
        assert!(s.tasks.is_empty() && s.steps.is_empty());

        // Une modification l'emporte sur une suppression.
        let (mut b, mut s, mut f) = setup();
        let page = s.tasks[1].page.clone();
        f.trash(Kind::Task, &page);
        b.tasks[1].notes = "important".into();
        f.sync(&mut b, &mut s);
        assert_eq!((b.tasks.len(), f.remote.tasks.len()), (2, 2));
        let id = b.tasks[1].id;
        b.delete(id);
        f.set(Kind::Task, 1, "Notes", "vu sur le téléphone");
        f.sync(&mut b, &mut s);
        assert_eq!((b.tasks.len(), b.tasks[1].notes.as_str()), (2, "vu sur le téléphone"));
    }

    fn linked(source: &str) -> Linked {
        let column = |name: &str, status| crate::model::Column { name: name.into(), status };
        Linked {
            source: source.into(),
            columns: vec![
                column("À décider", Status::Todo),
                column("À faire", Status::Todo),
                column("En revue", Status::Doing),
                column("Terminé", Status::Done),
            ],
            fields: ["Tâche", "Statut", "Notes"].map(String::from).to_vec(),
            ..Default::default()
        }
    }

    #[test]
    fn linked_board_follows_its_own_columns() {
        let (mut b, mut s, mut f) = (Board::default(), State::default(), Fake::default());
        b.link(linked("x"));
        let fields = [("Tâche", "A"), ("Statut", "En revue")].map(|(k, v)| (k.to_string(), v.to_string())).into();
        f.remote.tasks.push(Row { page: "a".into(), fields, labels: vec!["Dev".into()] });
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
        assert_eq!((b.tasks[0].column.as_str(), b.tasks[0].status, b.tasks[0].labels.len()), ("En revue", Status::Doing, 1));
        // Champs absents de la base : ils restent ici.
        b.tasks[0].project = "local".into();
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
        // Cocher change la colonne, rouvrir ramène dans la dernière colonne « à faire ».
        let id = b.tasks[0].id;
        b.set_status(id, Status::Done, now());
        b.tasks[0].archived = true;
        assert_eq!(f.sync(&mut b, &mut s).0, 1);
        assert_eq!(f.remote.tasks[0].fields["Statut"], "Terminé");
        f.set(Kind::Task, 0, "Statut", "À décider");
        f.sync(&mut b, &mut s);
        assert_eq!((b.tasks[0].column.as_str(), b.tasks[0].status, b.tasks[0].archived), ("À décider", Status::Todo, false));
        b.save(Task { title: "B".into(), ..Default::default() }, now());
        assert_eq!(f.sync(&mut b, &mut s).0, 1);
        assert_eq!(f.remote.tasks[1].fields["Statut"], "À faire");
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
    }

    #[test]
    fn linked_board_only_trashes_what_was_deleted_here() {
        let (mut b, mut s, mut f) = (Board::default(), State::default(), Fake::default());
        b.link(linked("x"));
        for t in ["A", "B"] {
            b.save(Task { title: t.into(), ..Default::default() }, now());
        }
        f.sync(&mut b, &mut s);
        // Fichier local perdu : tout revient, rien n'est effacé dans Notion.
        b.tasks.clear();
        f.sync(&mut b, &mut s);
        f.sync(&mut b, &mut s);
        assert_eq!((b.tasks.len(), f.remote.tasks.len()), (2, 2));
        let id = b.tasks[0].id;
        b.delete(id);
        assert_eq!(f.sync(&mut b, &mut s).0, 1);
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
        assert_eq!((b.tasks.len(), f.remote.tasks.len(), b.linked.as_ref().unwrap().deleted.len()), (1, 1, 0));
        // Une autre base ne reçoit jamais les tâches de la précédente.
        b.link(linked("y"));
        assert!(b.tasks.is_empty());
    }

    #[test]
    fn missing_or_stale_pages_change_nothing() {
        let (mut b, mut s, mut f) = setup();
        // Absente de la liste sans être à la corbeille : panne ou accès retiré.
        let kept = std::mem::take(&mut f.remote.tasks);
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
        assert_eq!(b.tasks.len(), 2);
        f.remote.tasks = kept;
        // Page écrite à l'instant : l'ancienne version renvoyée est ignorée.
        b.tasks[1].project = "neuf".into();
        f.sync(&mut b, &mut s);
        f.set(Kind::Task, 1, "Projet", "");
        f.remote.held.insert(s.tasks[1].page.clone());
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
        assert_eq!(b.tasks[1].project, "neuf");
    }

    #[test]
    fn relinks_by_title_without_duplicates() {
        let (mut b, _, mut f) = setup();
        let mut s = State::default();
        f.sync(&mut b, &mut s);
        assert_eq!((b.tasks.len(), f.remote.tasks.len(), f.remote.steps.len()), (2, 2, 2));
        assert_eq!(b.tasks[0].steps.len(), 2);
    }

    #[test]
    fn recurring_task_done_on_phone() {
        let (mut b, mut s, mut f) = setup();
        b.tasks[0].recurrence = Recurrence::Weekly;
        b.tasks[0].due = now().date().into();
        f.sync(&mut b, &mut s);
        f.set(Kind::Task, 0, "Statut", "Terminé");
        f.sync(&mut b, &mut s);
        assert_eq!((b.tasks.len(), b.tasks[2].status), (3, Status::Todo));
        assert_eq!((f.remote.tasks.len(), f.remote.steps.len()), (3, 4));
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
    }

    #[test]
    fn step_order_and_unknown_option() {
        let (mut b, mut s, mut f) = setup();
        b.tasks[0].steps.swap(0, 1);
        f.sync(&mut b, &mut s);
        assert_eq!(f.remote.steps[1].fields[ORDER], "0");
        f.set(Kind::Step, 1, ORDER, "5.5");
        f.sync(&mut b, &mut s);
        assert_eq!(b.tasks[0].steps[1].text, "deux");
        assert_eq!(canon(Kind::Task, "Statut", "En pause"), None);
        f.remote.tasks[0].fields.remove("Statut");
        assert_eq!(f.sync(&mut b, &mut s).0, 0);
    }
}
