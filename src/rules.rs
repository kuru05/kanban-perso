//! Règles métier : criticité des échéances, récurrence, rappels.

use crate::dates;
use crate::model::*;
use chrono::{Datelike, Duration, Months, NaiveDate, NaiveDateTime, NaiveTime, Weekday};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    Low = 1,
    Medium = 2,
    High = 3,
    Critical = 4,
}

/// Une échéance affichée sur la carte, qualifiée.
#[derive(Clone, Debug, PartialEq)]
pub struct Deadline {
    pub text: String,
    pub level: Level,
    pub date: Option<NaiveDate>,
    /// Rang de l'étape dans la tâche ; rien pour l'échéance globale.
    pub step: Option<usize>,
    /// Nom de l'étape, sans la date.
    pub name: String,
    pub contact: Contact,
}

/// Où en est une étape « Contact ».
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub enum Contact {
    #[default]
    No,
    ToReach,
    Waiting,
    ToChase,
}

/// Jour où relancer une personne restée sans répondre.
pub fn follow_up(step: &Step, reply_days: i64) -> Option<NaiveDate> {
    step.contacted.filter(|_| step.kind == StepKind::Contact).map(|d| d + Duration::days(reply_days))
}

/// Retard = critique, aujourd'hui = haute, sous 3 jours = moyenne, au-delà = basse.
pub fn date_level(due: NaiveDate, today: NaiveDate) -> Level {
    match (due - today).num_days() {
        n if n < 0 => Level::Critical,
        0 => Level::High,
        1..=3 => Level::Medium,
        _ => Level::Low,
    }
}

/// Dernier jour pour contacter quelqu'un en gardant le délai de réponse avant l'échéance globale.
pub fn contact_by(task_due: NaiveDate, reply_days: i64) -> NaiveDate {
    task_due - Duration::days(reply_days)
}

/// Un contact est de criticité moyenne, sauf si l'échéance globale ne laisse plus
/// (critique) ou presque plus (haute) le temps d'obtenir une réponse.
pub fn contact_level(
    step_due: Option<NaiveDate>,
    task_due: Option<NaiveDate>,
    today: NaiveDate,
    reply_days: i64,
) -> Level {
    let from_task = match task_due.map(|d| (contact_by(d, reply_days) - today).num_days()) {
        Some(margin) if margin < 0 => Level::Critical,
        Some(0..=1) => Level::High,
        _ => Level::Medium,
    };
    let from_step = if step_due.is_some_and(|d| d < today) { Level::High } else { Level::Medium };
    from_task.max(from_step)
}

fn capitalized_or<'a>(text: &'a str, default: &'a str) -> &'a str {
    if text.trim().is_empty() { default } else { text.trim() }
}

/// Échéances encore ouvertes : la globale d'abord, puis les étapes de la plus critique à la moins.
pub fn deadlines(task: &Task, today: NaiveDate, reply_days: i64) -> Vec<Deadline> {
    if task.status == Status::Done {
        return vec![];
    }
    let mut steps: Vec<Deadline> = task
        .steps
        .iter()
        .enumerate()
        .filter(|(_, s)| !s.done)
        .filter_map(|(i, s)| match s.kind {
            StepKind::Contact if s.contacted.is_some() => {
                let chase = follow_up(s, reply_days)?;
                let name = capitalized_or(&s.text, "Contact");
                let from_task = contact_level(None, task.due, today, reply_days);
                let (text, level, contact) = match (today - chase).num_days() {
                    // En attente : rien à faire, sauf si la tâche elle-même est presque due.
                    n if n < 0 => {
                        let near = task.due.is_some_and(|d| (d - today).num_days() <= 1);
                        let level = if near { from_task } else { Level::Low };
                        (format!("réponse attendue, relance {}", dates::relative(chase, today)), level, Contact::Waiting)
                    }
                    0 => ("à relancer aujourd'hui".to_string(), from_task.max(Level::High), Contact::ToChase),
                    n => (format!("à relancer depuis {n} j"), from_task.max(Level::High), Contact::ToChase),
                };
                Some(Deadline {
                    text: format!("{text} · {name}"),
                    level,
                    date: Some(chase),
                    step: Some(i),
                    name: name.into(),
                    contact,
                })
            }
            StepKind::Contact => {
                let level = contact_level(s.due, task.due, today, reply_days);
                let name = capitalized_or(&s.text, "Contacter");
                let latest = task.due.map(|d| contact_by(d, reply_days));
                // La date la plus proche des deux est celle qui compte.
                let date = match (s.due, latest) {
                    (Some(a), Some(b)) => Some(a.min(b)),
                    (a, b) => a.or(b),
                };
                let text = match (date, latest) {
                    (_, Some(l)) if l < today => format!("délai trop court · {name}"),
                    (Some(d), _) if d < today => format!("{} · {name}", dates::relative(d, today)),
                    (Some(d), _) if (d - today).num_days() <= 1 => {
                        format!("{} · {name}", dates::relative(d, today))
                    }
                    (Some(d), _) => format!("avant {} · {name}", dates::short(d, today)),
                    (None, _) => name.to_string(),
                };
                Some(Deadline { text, level, date, step: Some(i), name: name.into(), contact: Contact::ToReach })
            }
            kind => {
                let due = s.due?;
                let default = if kind == StepKind::Meeting { "Rendez-vous" } else { "Étape" };
                let name = capitalized_or(&s.text, default);
                Some(Deadline {
                    text: format!("{} · {name}", dates::relative(due, today)),
                    level: date_level(due, today),
                    date: Some(due),
                    step: Some(i),
                    name: name.into(),
                    contact: Contact::No,
                })
            }
        })
        .collect();
    steps.sort_by_key(|d| (std::cmp::Reverse(d.level), d.date.unwrap_or(NaiveDate::MAX)));

    let mut out = Vec::new();
    if let Some(due) = task.due {
        let time = task.due_time.map(|t| t.format(" à %Hh%M").to_string()).unwrap_or_default();
        out.push(Deadline {
            text: format!("{}{time}", dates::relative(due, today)),
            level: date_level(due, today),
            date: Some(due),
            step: None,
            name: String::new(),
            contact: Contact::No,
        });
    }
    out.extend(steps);
    out
}

/// Étapes ouvertes que `deadlines` ne montre pas, faute de date.
pub fn undated_steps(task: &Task) -> Vec<usize> {
    let hidden = |s: &Step| !s.done && s.due.is_none() && s.kind != StepKind::Contact;
    (0..task.steps.len()).filter(|&i| task.status != Status::Done && hidden(&task.steps[i])).collect()
}

/// Clé de tri d'une colonne : criticité, puis priorité, puis date la plus proche.
pub fn sort_key(
    task: &Task,
    today: NaiveDate,
    reply_days: i64,
) -> (std::cmp::Reverse<u8>, Priority, NaiveDate, u64) {
    let dl = deadlines(task, today, reply_days);
    // Une échéance lointaine ne doit pas passer devant une tâche prioritaire sans date.
    let level = dl.iter().map(|d| d.level).max().filter(|l| *l >= Level::High).map_or(0, |l| l as u8);
    let date = dl.iter().filter_map(|d| d.date).min().unwrap_or(NaiveDate::MAX);
    (std::cmp::Reverse(level), task.priority, date, task.id)
}

fn advance(date: NaiveDate, rec: Recurrence, month_day: Option<u32>) -> NaiveDate {
    match rec {
        Recurrence::None => date,
        Recurrence::Daily => date + Duration::days(1),
        Recurrence::Weekdays => {
            let mut d = date + Duration::days(1);
            while matches!(d.weekday(), Weekday::Sat | Weekday::Sun) {
                d += Duration::days(1);
            }
            d
        }
        Recurrence::Weekly => date + Duration::days(7),
        Recurrence::Biweekly => date + Duration::days(14),
        Recurrence::Monthly => {
            let next = date + Months::new(1);
            let wanted = month_day.unwrap_or(date.day());
            (0..4).find_map(|k| next.with_day(wanted - k.min(wanted - 1))).unwrap_or(next)
        }
    }
}

/// Copie remise à zéro pour l'échéance suivante, toujours après aujourd'hui.
pub fn next_occurrence(task: &Task, now: NaiveDateTime) -> Option<Task> {
    if task.recurrence == Recurrence::None {
        return None;
    }
    let from = task.due.unwrap_or(now.date());
    let mut due = advance(from, task.recurrence, task.month_day);
    while due <= now.date() {
        due = advance(due, task.recurrence, task.month_day);
    }
    let shift = due - from;
    let mut next = task.clone();
    next.id = 0;
    next.status = Status::Todo;
    next.due = Some(due);
    next.created_at = Some(now);
    next.completed_at = None;
    next.archived = false;
    next.next_id = None;
    next.notified.clear();
    next.snoozes.clear();
    for s in &mut next.steps {
        s.done = false;
        s.contacted = None;
        s.due = s.due.map(|d| d + shift);
    }
    Some(next)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Alert {
    pub key: String,
    pub at: NaiveDateTime,
    /// Texte de l'étape concernée, ou rien pour la tâche entière.
    pub step: Option<String>,
}

/// Rappel à afficher maintenant.
#[derive(Clone, Debug, PartialEq)]
pub struct Notice {
    pub task: u64,
    pub step: Option<String>,
    pub title: String,
    pub body: String,
    pub contact: Contact,
}

/// Étape ouverte portant ce texte.
pub fn find_step(task: &Task, text: &str) -> Option<usize> {
    task.steps.iter().position(|s| !s.done && s.text == text)
}

fn notice(t: &Task, step: Option<String>, today: NaiveDate, reply_days: i64) -> Option<Notice> {
    let mut contact = Contact::No;
    let body = match &step {
        None => {
            let due = t.due.map(|d| dates::relative(d, today)).unwrap_or("sans date".into());
            let time = t.due_time.map(|h| h.format(" à %Hh%M").to_string()).unwrap_or_default();
            format!("Échéance : {due}{time}")
        }
        Some(text) => {
            let s = &t.steps[find_step(t, text)?];
            let name = capitalized_or(text, "Étape");
            match follow_up(s, reply_days) {
                // Contacté entre-temps : la relance aura son propre rappel.
                Some(d) if d > today => return None,
                Some(_) => {
                    contact = Contact::ToChase;
                    format!("Pas de réponse ? À relancer : {name}")
                }
                None => {
                    if s.kind == StepKind::Contact {
                        contact = Contact::ToReach;
                    }
                    format!("À faire : {name}")
                }
            }
        }
    };
    Some(Notice { task: t.id, step, title: t.title.clone(), body, contact })
}

/// Rappels d'une tâche ouverte. Sans heure précise, ils partent à 9 h.
pub fn reminders(task: &Task, reply_days: i64) -> Vec<Alert> {
    if task.status == Status::Done || task.archived || task.reminder == Reminder::None {
        return vec![];
    }
    let nine = NaiveTime::from_hms_opt(9, 0, 0).unwrap();
    let mut out = Vec::new();
    if let Some(due) = task.due {
        let before = match task.reminder {
            Reminder::Hour => Duration::hours(1),
            Reminder::Day => Duration::days(1),
            Reminder::ThreeDays => Duration::days(3),
            _ => Duration::zero(),
        };
        let at = due.and_time(task.due_time.unwrap_or(nine)) - before;
        out.push(Alert { key: format!("t:{at}"), at, step: None });
    }
    for s in task.steps.iter().filter(|s| !s.done) {
        if let Some(chase) = follow_up(s, reply_days) {
            let (key, at) = (format!("r:{}:{chase}", s.text), chase.and_time(nine));
            out.push(Alert { key, at, step: Some(s.text.clone()) });
            continue;
        }
        let latest = match s.kind {
            StepKind::Contact => task.due.map(|d| contact_by(d, reply_days)),
            _ => None,
        };
        for date in [s.due, latest.filter(|l| s.due.is_none_or(|d| *l < d))].into_iter().flatten() {
            out.push(Alert {
                key: format!("s:{}:{date}", s.text),
                at: date.and_time(nine),
                step: Some(s.text.clone()),
            });
        }
    }
    out
}

/// Rappels à envoyer maintenant ; les marque comme envoyés.
pub fn take_due_reminders(board: &mut Board, now: NaiveDateTime) -> Vec<Notice> {
    let reply_days = board.settings.reply_days;
    let mut out = Vec::new();
    for t in &mut board.tasks {
        let alerts = reminders(t, reply_days);
        let valid = |k: &String| alerts.iter().any(|a| &a.key == k);
        if !t.notified.iter().all(valid) {
            t.notified.retain(valid);
        }
        for a in alerts {
            if a.at <= now && !t.notified.contains(&a.key) {
                t.notified.push(a.key);
                out.extend(notice(t, a.step, now.date(), reply_days));
            }
        }
        if t.snoozes.iter().any(|s| s.at <= now) {
            let (ready, later) = std::mem::take(&mut t.snoozes).into_iter().partition(|s| s.at <= now);
            t.snoozes = later;
            let ready: Vec<Snooze> = ready;
            if t.status != Status::Done && !t.archived {
                out.extend(ready.into_iter().filter_map(|s| notice(t, s.step, now.date(), reply_days)));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }
    fn at(date: NaiveDate, h: u32) -> NaiveDateTime {
        date.and_hms_opt(h, 0, 0).unwrap()
    }
    fn contact(due: Option<NaiveDate>) -> Step {
        Step { text: "Appeler Paul".into(), kind: StepKind::Contact, due, ..Default::default() }
    }

    #[test]
    fn contact_is_medium_until_global_deadline_nears() {
        let today = d(2026, 12, 10);
        let level = |days| contact_level(None, Some(today + Duration::days(days)), today, 3);
        assert_eq!(contact_level(None, None, today, 3), Level::Medium);
        assert_eq!(level(10), Level::Medium);
        assert_eq!(level(5), Level::Medium);
        assert_eq!(level(4), Level::High);
        assert_eq!(level(3), Level::High);
        assert_eq!(level(2), Level::Critical);
        assert_eq!(level(-1), Level::Critical);
        // Date propre dépassée, mais échéance globale lointaine.
        let late = Some(today - Duration::days(1));
        assert_eq!(contact_level(late, Some(d(2027, 1, 30)), today, 3), Level::High);
    }

    #[test]
    fn deadlines_list_global_then_steps_by_level() {
        let today = d(2026, 12, 10);
        let task = Task {
            due: Some(d(2026, 12, 20)),
            steps: vec![
                contact(None),
                Step { text: "Devis".into(), due: Some(d(2026, 12, 9)), ..Default::default() },
                Step { text: "Sans date".into(), ..Default::default() },
                Step { text: "Fait".into(), due: Some(today), done: true, ..Default::default() },
            ],
            ..Default::default()
        };
        let dl = deadlines(&task, today, 3);
        let got: Vec<_> = dl.iter().map(|d| (d.text.as_str(), d.level)).collect();
        assert_eq!(
            got,
            [
                ("dim. 20 déc.", Level::Low),
                ("en retard d'un jour · Devis", Level::Critical),
                ("avant jeu. 17 déc. · Appeler Paul", Level::Medium),
            ]
        );
    }

    #[test]
    fn monthly_keeps_day_31() {
        let mut t = Task {
            due: Some(d(2027, 1, 31)),
            month_day: Some(31),
            recurrence: Recurrence::Monthly,
            ..Default::default()
        };
        t = next_occurrence(&t, at(d(2027, 1, 31), 10)).unwrap();
        assert_eq!(t.due, Some(d(2027, 2, 28)));
        t = next_occurrence(&t, at(d(2027, 2, 28), 10)).unwrap();
        assert_eq!(t.due, Some(d(2027, 3, 31)));
    }

    #[test]
    fn recurrence_skips_past_dates_and_shifts_steps() {
        let t = Task {
            due: Some(d(2026, 12, 1)),
            recurrence: Recurrence::Weekly,
            steps: vec![Step { due: Some(d(2026, 11, 30)), done: true, ..Default::default() }],
            ..Default::default()
        };
        let n = next_occurrence(&t, at(d(2026, 12, 15), 10)).unwrap();
        assert_eq!(n.due, Some(d(2026, 12, 22)));
        assert_eq!(n.steps[0].due, Some(d(2026, 12, 21)));
        assert!(!n.steps[0].done);
        let friday = Task { due: Some(d(2026, 12, 11)), recurrence: Recurrence::Weekdays, ..t };
        assert_eq!(next_occurrence(&friday, at(d(2026, 12, 11), 9)).unwrap().due, Some(d(2026, 12, 14)));
    }

    #[test]
    fn finishing_then_undoing_recurring_task_leaves_no_duplicate() {
        let now = at(d(2026, 12, 10), 10);
        let mut b = Board::default();
        let id = b.save(Task { title: "x".into(), recurrence: Recurrence::Daily, ..Default::default() }, now);
        b.set_status(id, Status::Done, now);
        assert_eq!(b.tasks.len(), 2);
        b.set_status(id, Status::Todo, now);
        assert_eq!(b.tasks.len(), 1);
    }

    #[test]
    fn archive_and_restore() {
        let now = at(d(2026, 12, 10), 10);
        let mut b = Board::default();
        let id = b.save(Task { title: "x".into(), status: Status::Done, ..Default::default() }, now);
        assert!(!b.archive_old(d(2026, 12, 16)));
        assert!(b.archive_old(d(2026, 12, 17)));
        b.restore(id, now);
        let t = b.task(id).unwrap();
        assert!(!t.archived && t.status == Status::Todo && t.completed_at.is_none());
    }

    #[test]
    fn reminders_fire_once_and_rearm_when_date_changes() {
        let now = at(d(2026, 12, 10), 10);
        let mut b = Board::default();
        let mut t = Task { title: "x".into(), due: Some(d(2026, 12, 11)), ..Default::default() };
        t.id = b.save(t.clone(), now);
        assert!(take_due_reminders(&mut b, now).is_empty());
        let later = at(d(2026, 12, 11), 9);
        assert_eq!(take_due_reminders(&mut b, later).len(), 1);
        assert!(take_due_reminders(&mut b, later).is_empty());
        t.due = Some(d(2026, 12, 12));
        b.save(t.clone(), later);
        assert_eq!(take_due_reminders(&mut b, at(d(2026, 12, 12), 9)).len(), 1);
        // Créée après l'heure du rappel : pas de notification immédiate.
        t.id = 0;
        b.save(t, at(d(2026, 12, 12), 15));
        assert!(take_due_reminders(&mut b, at(d(2026, 12, 12), 15)).is_empty());
    }

    #[test]
    fn contact_reminder_uses_reply_delay() {
        let now = at(d(2026, 12, 1), 10);
        let mut b = Board::default();
        let t = Task { title: "x".into(), due: Some(d(2026, 12, 20)), steps: vec![contact(None)], ..Default::default() };
        b.save(t, now);
        assert!(take_due_reminders(&mut b, at(d(2026, 12, 17), 8)).is_empty());
        let got = take_due_reminders(&mut b, at(d(2026, 12, 17), 9));
        assert_eq!(got[0].body, "À faire : Appeler Paul");
        assert_eq!(got[0].contact, Contact::ToReach);
    }

    #[test]
    fn contacted_step_waits_then_must_be_chased() {
        let today = d(2026, 12, 10);
        let mut t = Task { title: "x".into(), due: Some(d(2026, 12, 30)), steps: vec![contact(None)], ..Default::default() };
        t.steps[0].contacted = Some(today);
        let first = |t: &Task, day| deadlines(t, day, 3).into_iter().find(|d| d.step == Some(0)).unwrap();
        let w = first(&t, today);
        assert_eq!((w.contact, w.level, w.date), (Contact::Waiting, Level::Low, Some(d(2026, 12, 13))));
        let c = first(&t, d(2026, 12, 13));
        assert_eq!((c.contact, c.level), (Contact::ToChase, Level::High));
        assert_eq!(first(&t, d(2026, 12, 28)).level, Level::Critical);

        let mut b = Board::default();
        t.id = b.save(t.clone(), at(today, 10));
        // Le rappel « à contacter » ne part plus, seule la relance compte.
        assert!(take_due_reminders(&mut b, at(d(2026, 12, 12), 23)).is_empty());
        let got = take_due_reminders(&mut b, at(d(2026, 12, 13), 9));
        assert_eq!((got.len(), got[0].contact), (1, Contact::ToChase));
        b.contact_step(t.id, 0, d(2026, 12, 13));
        assert!(take_due_reminders(&mut b, at(d(2026, 12, 15), 9)).is_empty());
        assert_eq!(take_due_reminders(&mut b, at(d(2026, 12, 16), 9)).len(), 1);
        b.toggle_step(t.id, 0);
        assert!(take_due_reminders(&mut b, at(d(2026, 12, 20), 9)).is_empty());
    }

    #[test]
    fn snoozed_reminder_fires_once_unless_done() {
        let now = at(d(2026, 12, 10), 10);
        let mut b = Board::default();
        let id = b.save(Task { title: "x".into(), due: Some(d(2026, 12, 10)), ..Default::default() }, now);
        b.snooze(id, None, at(d(2026, 12, 10), 11));
        assert!(take_due_reminders(&mut b, now).is_empty());
        assert_eq!(take_due_reminders(&mut b, at(d(2026, 12, 10), 11)).len(), 1);
        assert!(take_due_reminders(&mut b, at(d(2026, 12, 10), 12)).is_empty());
        b.snooze(id, None, at(d(2026, 12, 11), 9));
        b.set_status(id, Status::Done, now);
        assert!(take_due_reminders(&mut b, at(d(2026, 12, 11), 9)).is_empty());
    }
}
