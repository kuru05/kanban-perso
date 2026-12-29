//! Données persistées : tâches, étapes et réglages.

use chrono::{Datelike, NaiveDate, NaiveDateTime, NaiveTime};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    #[default]
    Todo,
    Doing,
    Blocked,
    Done,
}

impl Status {
    pub const ALL: [Status; 4] = [Status::Todo, Status::Doing, Status::Blocked, Status::Done];

    pub fn from_index(i: i32) -> Status {
        Self::ALL[i.clamp(0, 3) as usize]
    }
}

/// Du plus au moins prioritaire : l'ordre des variantes sert au tri.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Priority {
    Critical,
    High,
    #[default]
    Normal,
    Low,
}

impl Priority {
    pub fn from_index(i: i32) -> Priority {
        [Priority::Critical, Priority::High, Priority::Normal, Priority::Low][i.clamp(0, 3) as usize]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StepKind {
    #[default]
    Action,
    /// Contacter quelqu'un : la réponse peut prendre plusieurs jours.
    Contact,
    Meeting,
}

impl StepKind {
    pub fn from_index(i: i32) -> StepKind {
        [StepKind::Action, StepKind::Contact, StepKind::Meeting][i.clamp(0, 2) as usize]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Step {
    /// Identifiant unique dans le tableau, attribué par `Board::assign_step_ids`.
    pub id: u64,
    pub text: String,
    pub kind: StepKind,
    pub due: Option<NaiveDate>,
    pub done: bool,
    /// Dernière prise de contact : la réponse est attendue depuis ce jour.
    pub contacted: Option<NaiveDate>,
}

/// Colonne d'un tableau branché sur une base Notion quelconque.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Column {
    pub name: String,
    /// Ce que cette colonne signifie pour l'application (terminé, en cours…).
    pub status: Status,
}

/// Base Notion dont ce tableau est le reflet. Absente pour le tableau principal.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Linked {
    pub name: String,
    pub source: String,
    pub columns: Vec<Column>,
    /// Champs que la base sait enregistrer, sous leur nom dans Tableau.
    pub fields: Vec<String>,
    /// Tâches supprimées ici : les seules qu'on a le droit de mettre à la corbeille dans Notion.
    pub deleted: Vec<u64>,
}

impl Linked {
    pub fn has(&self, field: &str) -> bool {
        self.fields.iter().any(|f| f == field)
    }

    /// Colonne où ranger une tâche dont on ne connaît que l'état.
    fn default_column(&self, status: Status) -> Option<&Column> {
        let mut same = self.columns.iter().filter(|c| c.status == status);
        // « À décider » puis « À faire » : la plus proche du travail en cours.
        let found = if status == Status::Todo { same.next_back() } else { same.next() };
        found.or(self.columns.first())
    }
}

/// Rappel repoussé depuis une notification.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Snooze {
    pub at: NaiveDateTime,
    /// Texte de l'étape concernée, ou rien pour la tâche entière.
    pub step: Option<String>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Reminder {
    None,
    #[default]
    OnTime,
    Hour,
    Day,
    ThreeDays,
}

impl Reminder {
    pub fn from_index(i: i32) -> Reminder {
        use Reminder::*;
        [None, OnTime, Hour, Day, ThreeDays][i.clamp(0, 4) as usize]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Recurrence {
    #[default]
    None,
    Daily,
    Weekdays,
    Weekly,
    Biweekly,
    Monthly,
}

impl Recurrence {
    pub fn from_index(i: i32) -> Recurrence {
        use Recurrence::*;
        [None, Daily, Weekdays, Weekly, Biweekly, Monthly][i.clamp(0, 5) as usize]
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Task {
    pub id: u64,
    pub title: String,
    pub project: String,
    pub priority: Priority,
    pub status: Status,
    pub notes: String,
    pub due: Option<NaiveDate>,
    pub due_time: Option<NaiveTime>,
    pub reminder: Reminder,
    pub recurrence: Recurrence,
    /// Jour du mois d'origine, pour qu'un 31 redevienne un 31 après février.
    pub month_day: Option<u32>,
    pub steps: Vec<Step>,
    pub created_at: Option<NaiveDateTime>,
    pub completed_at: Option<NaiveDateTime>,
    pub archived: bool,
    /// Occurrence suivante créée quand cette tâche récurrente a été terminée.
    pub next_id: Option<u64>,
    /// Rappels déjà envoyés (voir `rules::reminders`).
    pub notified: Vec<String>,
    pub snoozes: Vec<Snooze>,
    /// Nom de la colonne, seulement dans un tableau lié à une base Notion.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub column: String,
    /// Autres valeurs de la base Notion, en lecture seule.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub labels: Vec<String>,
}

/// Apparence du widget. Opacités en pourcentage, arrondi en pixels logiques.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Look {
    /// 0 verre, 1 transparent, 2 uni.
    pub style: i32,
    pub tint: i32,
    pub glass_opacity: i32,
    pub card_opacity: i32,
    pub radius: i32,
    pub text_size: i32,
    pub header: bool,
    /// Colonnes affichées, dans l'ordre de `Status::ALL`.
    pub columns: [bool; 4],
}

impl Default for Look {
    fn default() -> Self {
        Look {
            style: 0,
            tint: 0,
            glass_opacity: 40,
            card_opacity: 82,
            radius: 13,
            text_size: 1,
            header: true,
            columns: [true; 4],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    pub autostart: bool,
    /// 0 comme Windows, 1 clair, 2 sombre.
    pub theme: i32,
    pub widget_visible: bool,
    pub widget_locked: bool,
    /// x, y, largeur, hauteur en pixels physiques.
    pub widget_rect: Option<[i32; 4]>,
    pub look: Look,
    pub archive_days: i64,
    pub reply_days: i64,
    /// Le deuxième tableau est celui qui est affiché.
    pub show_second: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Settings {
            autostart: true,
            theme: 0,
            widget_visible: true,
            widget_locked: false,
            widget_rect: None,
            look: Look::default(),
            archive_days: 7,
            reply_days: 3,
            show_second: false,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Board {
    pub next_id: u64,
    pub next_step: u64,
    pub settings: Settings,
    pub tasks: Vec<Task>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub linked: Option<Linked>,
}

impl Board {
    pub fn columns(&self) -> Vec<Column> {
        match &self.linked {
            Some(l) => l.columns.clone(),
            None => ["À faire", "En cours", "Bloqué", "Terminé"]
                .iter()
                .zip(Status::ALL)
                .map(|(n, status)| Column { name: n.to_string(), status })
                .collect(),
        }
    }

    pub fn column_of(&self, t: &Task) -> usize {
        match &self.linked {
            Some(l) => l.columns.iter().position(|c| c.name == t.column).unwrap_or(0),
            None => t.status as usize,
        }
    }

    pub fn move_to(&mut self, id: u64, column: usize, now: NaiveDateTime) {
        let Some(c) = self.columns().get(column).cloned() else { return };
        if self.linked.is_some()
            && let Some(t) = self.tasks.iter_mut().find(|t| t.id == id)
        {
            t.column = c.name;
        }
        self.set_status(id, c.status, now);
    }

    /// Dans un tableau lié, la colonne et l'état d'une tâche vont toujours ensemble.
    fn fix_column(&mut self, i: usize) {
        let Some(l) = &self.linked else { return };
        let t = &mut self.tasks[i];
        if l.columns.iter().any(|c| c.name == t.column && c.status == t.status) {
            return;
        }
        if let Some(c) = l.default_column(t.status) {
            t.column = c.name.clone();
            t.status = c.status;
        }
    }

    /// Prend acte de la structure de la base. Une autre base repart d'un tableau vide.
    pub fn link(&mut self, new: Linked) {
        let same = self.linked.as_ref().is_some_and(|l| l.source == new.source);
        if !same {
            self.tasks.clear();
        }
        let deleted = self.linked.take().filter(|_| same).map(|l| l.deleted).unwrap_or_default();
        for t in &mut self.tasks {
            if let Some(c) = new.columns.iter().find(|c| c.name == t.column) {
                t.status = c.status;
            }
        }
        self.linked = Some(Linked { deleted, ..new });
        for i in 0..self.tasks.len() {
            self.fix_column(i);
        }
    }

    pub fn task(&self, id: u64) -> Option<&Task> {
        self.tasks.iter().find(|t| t.id == id)
    }

    fn new_id(&mut self) -> u64 {
        let max = self.tasks.iter().map(|t| t.id).max().unwrap_or(0);
        self.next_id = self.next_id.max(max + 1).max(1);
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    /// Crée la tâche si `id == 0`, sinon remplace l'existante. Renvoie son identifiant.
    pub fn save(&mut self, mut task: Task, now: NaiveDateTime) -> u64 {
        if task.recurrence != Recurrence::None && task.due.is_none() {
            task.due = Some(now.date());
        }
        let status = task.status;
        let id = if task.id == 0 {
            task.id = self.new_id();
            task.created_at = Some(now);
            task.month_day = task.due.map(|d| d.day());
            task.status = Status::Todo;
            let id = task.id;
            self.tasks.push(task);
            id
        } else {
            let id = task.id;
            let Some(old) = self.tasks.iter_mut().find(|t| t.id == id) else { return 0 };
            if old.due != task.due || old.recurrence != task.recurrence {
                task.month_day = task.due.map(|d| d.day());
            }
            task.status = old.status;
            *old = task;
            id
        };
        // Un rappel dont l'heure est déjà passée à l'enregistrement n'apprend rien.
        let reply_days = self.settings.reply_days;
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.notified = crate::rules::reminders(t, reply_days)
                .into_iter()
                .filter(|r| r.at <= now)
                .map(|r| r.key)
                .collect();
        }
        self.set_status(id, status, now);
        id
    }

    pub fn set_status(&mut self, id: u64, status: Status, now: NaiveDateTime) {
        let Some(i) = self.tasks.iter().position(|t| t.id == id) else { return };
        let old = self.tasks[i].status;
        self.tasks[i].status = status;
        self.fix_column(i);
        let status = self.tasks[i].status;
        if old == status {
            return;
        }
        if self.linked.is_some() {
            // Les archives d'une base liée n'existent que sur ce PC : une tâche rouverte en sort.
            self.tasks[i].archived = false;
        }
        if status == Status::Done {
            self.tasks[i].completed_at = Some(now);
            if let Some(mut next) = crate::rules::next_occurrence(&self.tasks[i], now) {
                next.id = self.new_id();
                self.tasks[i].next_id = Some(next.id);
                self.tasks.push(next);
            }
        } else if old == Status::Done {
            self.tasks[i].completed_at = None;
            // Annulation : retire l'occurrence suivante si elle n'a pas été entamée.
            if let Some(next) = self.tasks[i].next_id.take() {
                self.tasks.retain(|t| {
                    !(t.id == next && t.status == Status::Todo && t.steps.iter().all(|s| !s.done))
                });
            }
        }
    }

    pub fn new_step_id(&mut self) -> u64 {
        let max = self.tasks.iter().flat_map(|t| &t.steps).map(|s| s.id).max().unwrap_or(0);
        self.next_step = self.next_step.max(max + 1);
        self.next_step += 1;
        self.next_step - 1
    }

    /// Donne un identifiant aux étapes nouvelles ou recopiées dans une occurrence suivante.
    pub fn assign_step_ids(&mut self) {
        let mut seen = std::collections::HashSet::new();
        for t in 0..self.tasks.len() {
            for s in 0..self.tasks[t].steps.len() {
                let id = self.tasks[t].steps[s].id;
                if id == 0 || !seen.insert(id) {
                    let id = self.new_step_id();
                    self.tasks[t].steps[s].id = id;
                    seen.insert(id);
                }
            }
        }
    }

    fn step_mut(&mut self, id: u64, step: usize) -> Option<&mut Step> {
        self.tasks.iter_mut().find(|t| t.id == id)?.steps.get_mut(step)
    }

    pub fn toggle_step(&mut self, id: u64, step: usize) {
        if let Some(s) = self.step_mut(id, step) {
            s.done = !s.done;
        }
    }

    /// Note une prise de contact ou une relance : le délai de réponse repart de ce jour.
    pub fn contact_step(&mut self, id: u64, step: usize, day: NaiveDate) {
        if let Some(s) = self.step_mut(id, step) {
            s.contacted = Some(day);
        }
    }

    pub fn snooze(&mut self, id: u64, step: Option<String>, at: NaiveDateTime) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.snoozes.retain(|s| s.step != step);
            t.snoozes.push(Snooze { at, step });
        }
    }

    pub fn delete(&mut self, id: u64) {
        self.tasks.retain(|t| t.id != id);
        self.mark_deleted(id);
    }

    pub fn mark_deleted(&mut self, id: u64) {
        if let Some(l) = &mut self.linked {
            l.deleted.push(id);
        }
    }

    pub fn restore(&mut self, id: u64, now: NaiveDateTime) {
        if let Some(t) = self.tasks.iter_mut().find(|t| t.id == id) {
            t.archived = false;
            // La suite d'une tâche récurrente existe déjà et doit rester.
            t.next_id = None;
        }
        self.set_status(id, Status::Todo, now);
    }

    /// Archive les tâches terminées depuis `archive_days` jours. Renvoie vrai si quelque chose change.
    pub fn archive_old(&mut self, today: NaiveDate) -> bool {
        let days = self.settings.archive_days;
        let mut changed = false;
        for t in self.tasks.iter_mut().filter(|t| t.status == Status::Done && !t.archived) {
            if t.completed_at.is_none_or(|c| (today - c.date()).num_days() >= days) {
                t.archived = true;
                changed = true;
            }
        }
        changed
    }

    pub fn projects(&self) -> Vec<String> {
        let mut out: Vec<String> = self
            .tasks
            .iter()
            .filter(|t| !t.archived && !t.project.is_empty())
            .map(|t| t.project.clone())
            .chain(self.tasks.iter().filter(|t| !t.archived).flat_map(|t| t.labels.iter().cloned()))
            .collect();
        out.sort_by_key(|p| p.to_lowercase());
        out.dedup();
        out
    }
}
