//! Saisie et affichage des dates en français.

use chrono::{Datelike, Duration, NaiveDate, NaiveTime};

const DAYS: [&str; 7] = ["lundi", "mardi", "mercredi", "jeudi", "vendredi", "samedi", "dimanche"];
const DAYS_SHORT: [&str; 7] = ["lun.", "mar.", "mer.", "jeu.", "ven.", "sam.", "dim."];
const MONTHS: [&str; 12] = [
    "janvier", "février", "mars", "avril", "mai", "juin", "juillet", "août", "septembre", "octobre",
    "novembre", "décembre",
];
const MONTHS_SHORT: [&str; 12] = [
    "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.", "déc.",
];

/// « jeu. 31 déc. », avec l'année seulement si la date est éloignée.
pub fn short(d: NaiveDate, today: NaiveDate) -> String {
    let base = format!(
        "{} {} {}",
        DAYS_SHORT[d.weekday().num_days_from_monday() as usize],
        d.day(),
        MONTHS_SHORT[d.month0() as usize]
    );
    if (d - today).num_days().abs() < 300 { base } else { format!("{base} {}", d.year()) }
}

/// « en retard de 2 j », « aujourd'hui », « demain », puis la date.
pub fn relative(d: NaiveDate, today: NaiveDate) -> String {
    match (d - today).num_days() {
        -1 => "en retard d'un jour".into(),
        n if n < 0 => format!("en retard de {} j", -n),
        0 => "aujourd'hui".into(),
        1 => "demain".into(),
        _ => short(d, today),
    }
}

/// Forme utilisée dans les champs de saisie, relue telle quelle par `parse`.
pub fn input(d: NaiveDate) -> String {
    d.format("%d/%m/%Y").to_string()
}

pub fn month_title(year: i32, month: u32) -> String {
    let m = MONTHS[(month.clamp(1, 12) - 1) as usize];
    let mut c = m.chars();
    let first = c.next().unwrap().to_uppercase().to_string();
    format!("{first}{} {year}", c.as_str())
}

/// Minuscules sans accents, pour comparer des saisies.
pub fn fold(s: &str) -> String {
    s.trim()
        .to_lowercase()
        .chars()
        .map(|c| match c {
            'à' | 'â' | 'ä' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'î' | 'ï' => 'i',
            'ô' | 'ö' => 'o',
            'ù' | 'û' | 'ü' => 'u',
            'ç' => 'c',
            '’' => '\'',
            c => c,
        })
        .collect()
}

/// Accepte `25/12`, `25/12/2027`, `25 déc`, `demain`, `lundi`, `+3`, `3j`, `2 sem`.
pub fn parse(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    let s = fold(text);
    match s.as_str() {
        "" => return None,
        "auj" | "aujourd'hui" | "aujourdhui" => return Some(today),
        "demain" => return Some(today + Duration::days(1)),
        "apres-demain" | "apres demain" => return Some(today + Duration::days(2)),
        _ => {}
    }
    if s.len() >= 3 {
        let weekday = |d: &&str| d.starts_with(&s) || DAYS_SHORT.contains(&s.as_str()) && d[..3] == s[..3];
        if let Some(i) = DAYS.iter().position(|d| weekday(&d)) {
            let ahead = (i as i64 - today.weekday().num_days_from_monday() as i64).rem_euclid(7);
            return Some(today + Duration::days(if ahead == 0 { 7 } else { ahead }));
        }
    }

    let compact: String = s.trim_start_matches('+').chars().filter(|c| !c.is_whitespace()).collect();
    let split = compact.find(|c: char| !c.is_ascii_digit()).unwrap_or(compact.len());
    let (num, unit) = compact.split_at(split);
    if let Ok(n) = num.parse::<i64>()
        && n <= 3650
    {
        let days = match unit {
            "" if s.starts_with('+') => Some(n),
            "j" | "jour" | "jours" => Some(n),
            "s" | "sem" | "semaine" | "semaines" => Some(n * 7),
            _ => None,
        };
        if let Some(days) = days {
            return Some(today + Duration::days(days));
        }
    }

    let parts: Vec<&str> =
        s.split(|c: char| matches!(c, '/' | '-' | '.' | ' ')).filter(|p| !p.is_empty()).collect();
    if !(2..=3).contains(&parts.len()) {
        return None;
    }
    let day: u32 = parts[0].trim_end_matches("er").parse().ok()?;
    let month: u32 = match parts[1].parse() {
        Ok(m) => m,
        Err(_) if parts[1].len() >= 3 => {
            let hits: Vec<usize> =
                (0..12).filter(|&i| fold(MONTHS[i]).starts_with(parts[1])).collect();
            // « jui » désigne juin ou juillet : refusé plutôt que deviné.
            if hits.len() != 1 {
                return None;
            }
            hits[0] as u32 + 1
        }
        Err(_) => return None,
    };
    if let Some(y) = parts.get(2) {
        let y: i32 = y.parse().ok()?;
        return NaiveDate::from_ymd_opt(if y < 100 { y + 2000 } else { y }, month, day);
    }
    // Sans année : la prochaine fois que cette date se présente (29 février compris).
    (0..=8)
        .filter_map(|k| NaiveDate::from_ymd_opt(today.year() + k, month, day))
        .find(|d| *d >= today)
}

/// Comme `parse`, pour un jour déjà passé : « 24/12 » et « lundi » désignent les derniers en date.
pub fn parse_past(text: &str, today: NaiveDate) -> Option<NaiveDate> {
    match fold(text).as_str() {
        "hier" => return Some(today - Duration::days(1)),
        "avant-hier" | "avant hier" => return Some(today - Duration::days(2)),
        _ => {}
    }
    let d = parse(text, today)?;
    if d <= today || parse(text, today + Duration::days(400)) == Some(d) {
        return Some(d); // passé, ou année écrite en toutes lettres
    }
    let digits = text.contains(|c: char| c.is_ascii_digit());
    match (digits, text.trim_start().starts_with('+')) {
        (true, false) => (1..=8).filter_map(|k| d.with_year(d.year() - k)).find(|d| *d <= today),
        (false, _) if fold(text).ends_with("demain") => Some(d),
        (false, _) => Some(d - Duration::days(7)),
        _ => Some(d),
    }
}

/// Accepte `14:30`, `14h30`, `14h`, `9`.
pub fn parse_time(text: &str) -> Option<NaiveTime> {
    let s = fold(text).replace('h', ":");
    let (h, m) = s.split_once(':').unwrap_or((&s, ""));
    let m = if m.trim().is_empty() { 0 } else { m.trim().parse().ok()? };
    NaiveTime::from_hms_opt(h.trim().parse().ok()?, m, 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn d(y: i32, m: u32, day: u32) -> NaiveDate {
        NaiveDate::from_ymd_opt(y, m, day).unwrap()
    }

    #[test]
    fn parses_french_dates() {
        let today = d(2026, 12, 27); // dimanche
        for (text, want) in [
            ("aujourd'hui", d(2026, 12, 27)),
            ("Demain", d(2026, 12, 28)),
            ("après-demain", d(2026, 12, 29)),
            ("lundi", d(2026, 12, 28)),
            ("mer.", d(2026, 12, 30)),
            ("dimanche", d(2027, 1, 3)),
            ("+3", d(2026, 12, 30)),
            ("3j", d(2026, 12, 30)),
            ("2 sem", d(2027, 1, 10)),
            ("31/12", d(2026, 12, 31)),
            ("25/12", d(2027, 12, 25)),
            ("25/12/2026", d(2026, 12, 25)),
            ("3 févr", d(2027, 2, 3)),
            ("1er mars", d(2027, 3, 1)),
            ("29/02", d(2028, 2, 29)),
        ] {
            assert_eq!(parse(text, today), Some(want), "{text}");
        }
        for bad in ["", "31/02", "bla", "12", "3 jui", "1/2/3/4", "éé", "99999999999999j"] {
            assert_eq!(parse(bad, today), None, "{bad}");
        }
        assert_eq!(parse(&input(d(2026, 11, 2)), today), Some(d(2026, 11, 2)));
    }

    #[test]
    fn parses_past_dates() {
        let today = d(2026, 12, 27); // dimanche
        for (text, want) in [
            ("hier", d(2026, 12, 26)),
            ("aujourd'hui", today),
            ("24/12", d(2026, 12, 24)),
            ("28/12", d(2025, 12, 28)),
            ("vendredi", d(2026, 12, 25)),
            ("dimanche", d(2026, 12, 27)),
            ("20/11/2026", d(2026, 11, 20)),
            ("demain", d(2026, 12, 28)),
            ("04/01/2027", d(2027, 1, 4)),
        ] {
            assert_eq!(parse_past(text, today), Some(want), "{text}");
        }
    }

    #[test]
    fn parses_times() {
        let t = |h, m| NaiveTime::from_hms_opt(h, m, 0);
        assert_eq!(parse_time("14h30"), t(14, 30));
        assert_eq!(parse_time("9"), t(9, 0));
        assert_eq!(parse_time("8:05"), t(8, 5));
        assert_eq!(parse_time("25h"), None);
        assert_eq!(parse_time(""), None);
    }
}
