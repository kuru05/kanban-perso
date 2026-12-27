//! Ajout rapide : « Appeler Hugo demain 14h !haute #EFREI » devient une tâche complète.

use crate::dates;
use crate::model::{Priority, Recurrence, Task};
use chrono::{Duration, NaiveDate, NaiveDateTime, NaiveTime};

/// Un mot de la saisie. Entre guillemets, il est gardé tel quel.
struct Word {
    text: String,
    folded: String,
    literal: bool,
    used: bool,
    date: bool,
}

fn words(text: &str) -> Vec<Word> {
    let mut out = Vec::new();
    for (i, part) in text.split('"').enumerate() {
        let literal = i % 2 == 1;
        let pieces: Vec<&str> = if literal { vec![part.trim()] } else { part.split_whitespace().collect() };
        for p in pieces.into_iter().filter(|p| !p.is_empty()) {
            out.push(Word {
                text: p.into(),
                folded: dates::fold(p).trim_end_matches([',', ';']).into(),
                literal,
                used: false,
                date: false,
            });
        }
    }
    out
}

fn is_weekday(s: &str) -> bool {
    ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"].contains(&s)
}

fn is_number(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_digit())
}

/// Plus stricte que `dates::parse` : dans une phrase, « 12 5 » ou « mar » ne sont pas des dates.
fn date_in_sentence(words: &[&str], today: NaiveDate) -> Option<NaiveDate> {
    let day_month = |d: &str, m: &str| {
        is_number(d.trim_end_matches("er")) && m.chars().next().is_some_and(char::is_alphabetic) && !m.starts_with("sem")
    };
    let ok = match words {
        [w] => {
            matches!(*w, "auj" | "aujourd'hui" | "aujourdhui" | "demain" | "apres-demain")
                || is_weekday(w)
                || w.contains('/')
                || w.strip_prefix('+').is_some_and(|r| r.starts_with(|c: char| c.is_ascii_digit()))
        }
        [w, next] if is_weekday(w) && *next == "prochain" => return dates::parse(w, today),
        [d, m] => day_month(d, m) && !matches!(*m, "j" | "jour" | "jours"),
        ["dans", n, unit] if is_number(n) => return dates::parse(&format!("{n} {unit}"), today),
        [d, m, y] => day_month(d, m) && y.len() == 4 && is_number(y),
        _ => false,
    };
    if ok { dates::parse(&words.join(" "), today) } else { None }
}

fn time_in_sentence(w: &str) -> Option<NaiveTime> {
    let (h, m) = w.split_once(['h', ':'])?;
    let minutes = m.len() == 2 && is_number(m) || m.is_empty() && w.ends_with('h');
    if is_number(h) && h.len() <= 2 && minutes { dates::parse_time(w) } else { None }
}

fn priority(w: &str) -> Option<Priority> {
    match w {
        "!!!" => return Some(Priority::Critical),
        "!!" => return Some(Priority::High),
        _ => {}
    }
    let name = w.strip_prefix('!').filter(|n| !n.is_empty())?;
    [
        ("critique", Priority::Critical),
        ("haute", Priority::High),
        ("normale", Priority::Normal),
        ("basse", Priority::Low),
    ]
    .into_iter()
    .find_map(|(full, p)| full.starts_with(name).then_some(p))
}

/// Interprète la saisie. Ce qui n'est pas reconnu reste dans le titre.
pub fn parse(text: &str, now: NaiveDateTime, projects: &[String]) -> Task {
    let today = now.date();
    let mut w = words(text);
    let mut task = Task::default();
    let (mut has_priority, mut time) = (false, None);

    for x in w.iter_mut().filter(|x| !x.literal) {
        if let Some(p) = priority(&x.folded).filter(|_| !has_priority) {
            task.priority = p;
            has_priority = true;
            x.used = true;
        } else if let Some(name) = x.text.strip_prefix('#').filter(|n| !n.is_empty() && task.project.is_empty()) {
            let name = name.trim_end_matches([',', ';']).replace('_', " ");
            let known = projects.iter().find(|p| dates::fold(p) == dates::fold(&name));
            task.project = known.cloned().unwrap_or(name);
            x.used = true;
        }
    }

    let free = |w: &[Word], i: usize, n: usize| i + n <= w.len() && w[i..i + n].iter().all(|x| !x.used && !x.literal);

    // « chaque lundi », « tous les jours »
    for i in 0..w.len() {
        let head = match w[i].folded.as_str() {
            "chaque" => 1,
            "tous" | "toutes" if w.get(i + 1).is_some_and(|x| x.folded == "les") => 2,
            _ => continue,
        };
        if !free(&w, i, head + 1) {
            continue;
        }
        let unit = w[i + head].folded.clone();
        let unit = if unit == "mois" { unit.as_str() } else { unit.trim_end_matches('s') };
        task.recurrence = match unit {
            "jour" => Recurrence::Daily,
            "semaine" => Recurrence::Weekly,
            "mois" => Recurrence::Monthly,
            d if is_weekday(d) => {
                task.due = dates::parse(d, today);
                Recurrence::Weekly
            }
            _ => continue,
        };
        for x in &mut w[i..=i + head] {
            x.used = true;
            x.date = true;
        }
        break;
    }

    'date: for i in 0..w.len() {
        if task.due.is_some() {
            break;
        }
        for n in [3, 2, 1] {
            if !free(&w, i, n) {
                continue;
            }
            let found = date_in_sentence(&w[i..i + n].iter().map(|x| x.folded.as_str()).collect::<Vec<_>>(), today);
            let Some(mut due) = found else { continue };
            let mut end = i + n;
            // « lundi 4 janvier » : la date précise l'emporte sur le jour.
            if n == 1 && is_weekday(&w[i].folded) {
                for m in [3, 2, 1] {
                    if free(&w, end, m) {
                        let rest: Vec<&str> = w[end..end + m].iter().map(|x| x.folded.as_str()).collect();
                        if let Some(d) = date_in_sentence(&rest, today) {
                            due = d;
                            end += m;
                            break;
                        }
                    }
                }
            }
            task.due = Some(due);
            for x in &mut w[i..end] {
                x.used = true;
                x.date = true;
            }
            if i > 0 && free(&w, i - 1, 1) && matches!(w[i - 1].folded.as_str(), "le" | "pour" | "avant" | "d'ici" | "ce") {
                w[i - 1].used = true;
            }
            break 'date;
        }
    }

    // « 2h » peut être une durée : l'heure doit suivre « à » ou toucher la date.
    for i in 0..w.len() {
        let Some(t) = time_in_sentence(&w[i].folded).filter(|_| free(&w, i, 1)) else { continue };
        let linked = i > 0 && free(&w, i - 1, 1) && matches!(w[i - 1].folded.as_str(), "a" | "vers");
        let touches = i > 0 && w[i - 1].date || w.get(i + 1).is_some_and(|x| x.date);
        if linked || touches {
            time = Some(t);
            w[i].used = true;
            if linked {
                w[i - 1].used = true;
            }
            break;
        }
    }
    if let Some(t) = time {
        task.due_time = Some(t);
        task.due.get_or_insert(if t > now.time() { today } else { today + Duration::days(1) });
    }

    let title: Vec<&str> = w.iter().filter(|x| !x.used).map(|x| x.text.as_str()).collect();
    if title.is_empty() {
        // Rien que des mots-clés : c'est sans doute le titre lui-même.
        return Task { title: text.trim().into(), ..Default::default() };
    }
    task.title = title.join(" ");
    task
}

/// Résumé de ce qui a été compris, vide si la saisie n'est qu'un titre.
pub fn describe(text: &str, now: NaiveDateTime, projects: &[String]) -> String {
    let t = parse(text, now, projects);
    let mut parts = Vec::new();
    if let Some(d) = t.due {
        let time = t.due_time.map(|h| h.format(" à %Hh%M").to_string()).unwrap_or_default();
        let (rel, date) = (dates::relative(d, now.date()), dates::short(d, now.date()));
        parts.push(if rel == date { format!("{date}{time}") } else { format!("{rel} ({date}){time}") });
    }
    if t.recurrence != Recurrence::None {
        parts.push(["", "chaque jour", "jours ouvrés", "chaque semaine", "toutes les 2 semaines", "chaque mois"]
            [t.recurrence as usize]
            .into());
    }
    if t.priority != Priority::default() {
        parts.push(format!("priorité {}", ["critique", "haute", "normale", "basse"][t.priority as usize]));
    }
    if !t.project.is_empty() {
        parts.push(format!("projet {}", t.project));
    }
    if parts.is_empty() { String::new() } else { format!("{} · {}", t.title, parts.join(" · ")) }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn now() -> NaiveDateTime {
        // Dimanche
        NaiveDate::from_ymd_opt(2026, 12, 27).unwrap().and_hms_opt(13, 0, 0).unwrap()
    }
    fn p(text: &str) -> Task {
        parse(text, now(), &["EFREI".into(), "Le Bricoleur".into()])
    }
    fn day(m: u32, d: u32) -> Option<NaiveDate> {
        NaiveDate::from_ymd_opt(if m == 12 { 2026 } else { 2027 }, m, d)
    }
    fn hm(h: u32, m: u32) -> Option<NaiveTime> {
        NaiveTime::from_hms_opt(h, m, 0)
    }

    #[test]
    fn full_sentence() {
        let t = p("Appeler Hugo demain 14h !haute #efrei");
        assert_eq!((t.title.as_str(), t.project.as_str()), ("Appeler Hugo", "EFREI"));
        assert_eq!((t.due, t.due_time, t.priority), (day(12, 28), hm(14, 0), Priority::High));
    }

    #[test]
    fn dates_in_sentences() {
        for (text, title, due, time) in [
            ("Rendre le devoir le lundi 4 janvier à 9h30", "Rendre le devoir", day(1, 4), hm(9, 30)),
            ("Payer loyer 05/01", "Payer loyer", day(1, 5), None),
            ("Relire dans 3 jours", "Relire", day(12, 30), None),
            ("Relire dans 2 semaines", "Relire", day(1, 10), None),
            ("Mercredi prochain dentiste", "dentiste", day(12, 30), None),
            ("Dentiste à 15h", "Dentiste", day(12, 27), hm(15, 0)),
            ("Dentiste à 9h", "Dentiste", day(12, 28), hm(9, 0)),
            ("Courir 8h demain", "Courir", day(12, 28), hm(8, 0)),
            ("Devis pour vendredi", "Devis", day(1, 1), None),
        ] {
            let t = p(text);
            assert_eq!((t.title.as_str(), t.due, t.due_time), (title, due, time), "{text}");
        }
    }

    #[test]
    fn ordinary_titles_stay_untouched() {
        for text in [
            "Réviser 2h", "Acheter 3 marteaux", "Urgent !", "Prendre 12 5 vis", "Dossier mar", "Sprint 2 sem",
            "demain", "Répondre à Paul", "Plan B !inconnu", "C # avancé",
        ] {
            let t = p(text);
            assert_eq!(t, Task { title: text.into(), ..Default::default() }, "{text}");
        }
        let t = p("Lire \"Demain les chats\" lundi");
        assert_eq!((t.title.as_str(), t.due), ("Lire Demain les chats", day(12, 28)));
    }

    #[test]
    fn recurrence_priority_and_new_project() {
        let t = p("Poubelles chaque mardi à 20h !b #Vie_perso");
        assert_eq!((t.title.as_str(), t.project.as_str()), ("Poubelles", "Vie perso"));
        assert_eq!((t.due, t.due_time, t.recurrence), (day(12, 29), hm(20, 0), Recurrence::Weekly));
        assert_eq!(t.priority, Priority::Low);
        assert_eq!(p("Sport tous les jours").recurrence, Recurrence::Daily);
        assert_eq!(p("Loyer chaque mois !!!").recurrence, Recurrence::Monthly);
    }

    #[test]
    fn description() {
        assert_eq!(describe("Lait", now(), &[]), "");
        assert_eq!(
            describe("Lait demain 9h !!", now(), &[]),
            "Lait · demain (lun. 28 déc.) à 09h00 · priorité haute"
        );
    }
}
