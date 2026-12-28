//! Lecture d'une base Notion quelconque : quelle colonne sert de statut, d'échéance, de priorité…

use crate::dates::fold;
use crate::model::{Column, Linked, Priority, Status};
use crate::sync::{PRIORITIES, Prop};
use serde_json::Value;

/// Champ de Tableau et colonne Notion correspondante.
#[derive(Clone, Debug, PartialEq)]
pub struct Field {
    pub local: &'static str,
    pub remote: String,
    pub prop: Prop,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Schema {
    pub name: String,
    pub fields: Vec<Field>,
    pub columns: Vec<Column>,
    /// Options de priorité reconnues dans Notion.
    priorities: Vec<(String, Priority)>,
    /// Colonnes montrées en lecture seule sur les cartes.
    pub labels: Vec<String>,
}

fn options(p: &Value, kind: &str) -> Vec<(String, String)> {
    let text = |v: &Value| v.as_str().unwrap_or_default().to_string();
    p[kind]["options"].as_array().into_iter().flatten().map(|o| (text(&o["id"]), text(&o["name"]))).collect()
}

/// Sens d'une colonne d'après son nom, quand Notion ne le donne pas.
fn guess_status(name: &str, first: bool) -> Status {
    let n = fold(name);
    let has = |list: &[&str]| list.iter().any(|w| n.contains(w));
    if has(&["termin", "fini", "paye", "livre", "done", "complete", "closed", "sans suite", "annul"]) || n == "fait" {
        Status::Done
    } else if has(&["bloqu", "attente", "blocked", "waiting"]) {
        Status::Blocked
    } else if first || has(&["a faire", "a decider", "to do", "todo", "backlog", "nouveau", "idee"]) {
        Status::Todo
    } else {
        Status::Doing
    }
}

/// Colonnes du Kanban dans l'ordre de Notion.
fn status_columns(p: &Value) -> Vec<Column> {
    let all = options(p, "status");
    let mut out = Vec::new();
    // Notion range les groupes dans l'ordre : à faire, en cours, terminé.
    let groups = p["status"]["groups"].as_array().cloned().unwrap_or_default();
    for (i, g) in groups.iter().enumerate() {
        for id in g["option_ids"].as_array().into_iter().flatten().filter_map(Value::as_str) {
            let Some((_, name)) = all.iter().find(|(o, _)| o == id) else { continue };
            let status = match i {
                0 => Status::Todo,
                1 if guess_status(name, false) == Status::Blocked => Status::Blocked,
                1 => Status::Doing,
                _ => Status::Done,
            };
            out.push(Column { name: name.clone(), status });
        }
    }
    out
}

impl Schema {
    /// `source` : réponse de Notion pour cette base. `None` si aucune colonne ne peut servir de Kanban.
    pub fn detect(name: &str, source: &Value) -> Option<Schema> {
        let props = source["properties"].as_object()?;
        let of = |kind: &'static str| props.iter().filter(move |(_, p)| p["type"] == kind);
        let named = |kind: &'static str, names: &[&str]| {
            names.iter().find_map(|n| of(kind).find(|(k, _)| fold(k) == *n)).map(|(k, _)| k.clone())
        };
        let only = |kind: &'static str| {
            let mut all = of(kind);
            all.next().filter(|_| all.next().is_none()).map(|(k, _)| k.clone())
        };

        let title = of("title").next()?.0.clone();
        const STATUS: [&str; 6] = ["statut", "status", "etat", "etape", "avancement", "state"];
        let (status, prop, columns) =
            match named("status", &STATUS).or_else(|| of("status").next().map(|(k, _)| k.clone())) {
                Some(k) => {
                    let columns = status_columns(&props[&k]);
                    (k, Prop::Status, columns)
                }
                None => {
                    let k = named("select", &STATUS)?;
                    let list = options(&props[&k], "select");
                    let column = |(i, (_, name)): (usize, (String, String))| Column {
                        status: guess_status(&name, i == 0),
                        name,
                    };
                    let columns = list.into_iter().enumerate().map(column).collect();
                    (k, Prop::Select, columns)
                }
            };
        if columns.is_empty() {
            return None;
        }
        let mut fields = vec![
            Field { local: "Tâche", remote: title, prop: Prop::Title },
            Field { local: "Statut", remote: status, prop },
        ];
        let mut add = |local, remote: Option<String>, prop| {
            if let Some(remote) = remote {
                fields.push(Field { local, remote, prop });
            }
        };
        let due = ["echeance", "date limite", "deadline", "due", "due date", "prochaine action", "date"];
        add("Échéance", named("date", &due).or_else(|| only("date")), Prop::Date);
        let notes = ["notes", "note", "details", "detail", "description", "commentaire", "commentaires"];
        add("Notes", named("rich_text", &notes), Prop::Text);
        add("Projet", named("rich_text", &["projet", "project"]), Prop::Text);
        let mut priorities = Vec::new();
        if let Some(k) = named("select", &["priorite", "priority", "urgence", "importance"]) {
            for (_, name) in options(&props[&k], "select") {
                let level = match fold(&name).trim() {
                    n if n.contains("critique") || n.contains("critical") || n.contains("urgent") => Priority::Critical,
                    n if n.contains("haut") || n.contains("high") || n.contains("elevee") => Priority::High,
                    n if n.contains("moyen") || n.contains("normal") || n.contains("medium") => Priority::Normal,
                    n if n.contains("bas") || n.contains("low") || n.contains("faible") => Priority::Low,
                    _ => continue,
                };
                priorities.push((name, level));
            }
            add("Priorité", Some(k).filter(|_| !priorities.is_empty()), Prop::Select);
        }
        let labels = props
            .iter()
            .filter(|(k, p)| {
                let kind = p["type"].as_str().unwrap_or_default();
                matches!(kind, "select" | "multi_select" | "people") && !fields.iter().any(|f| f.remote == **k)
            })
            .map(|(k, _)| k.clone())
            .collect();
        Some(Schema { name: name.into(), fields, columns, priorities, labels })
    }

    pub fn linked(&self, source: &str) -> Linked {
        Linked {
            name: self.name.clone(),
            source: source.into(),
            columns: self.columns.clone(),
            fields: self.fields.iter().map(|f| f.local.to_string()).collect(),
            deleted: vec![],
        }
    }

    /// Champs utiles que la base n'a pas : ils restent sur ce PC.
    pub fn missing(&self) -> Vec<&'static str> {
        [("Échéance", "échéance"), ("Priorité", "priorité"), ("Notes", "notes")]
            .into_iter()
            .filter(|(f, _)| !self.fields.iter().any(|x| x.local == *f))
            .map(|(_, label)| label)
            .collect()
    }

    /// Option Notion vers priorité de Tableau. `None` si elle n'est pas reconnue.
    pub fn priority_in(&self, raw: &str) -> Option<String> {
        if raw.is_empty() {
            return Some(PRIORITIES[Priority::default() as usize].into());
        }
        let (_, p) = self.priorities.iter().find(|(n, _)| n == raw)?;
        Some(PRIORITIES[*p as usize].into())
    }

    /// Option Notion la plus proche d'une priorité de Tableau.
    pub fn priority_out(&self, local: &str) -> String {
        let want = PRIORITIES.iter().position(|p| *p == local).unwrap_or(2) as i32;
        let near = self.priorities.iter().min_by_key(|(_, p)| (*p as i32 - want).abs());
        near.map(|(n, _)| n.clone()).unwrap_or_default()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn select(names: &[&str]) -> Value {
        json!({ "type": "select", "select": { "options": names.iter().map(|n| json!({ "id": n, "name": n })).collect::<Vec<_>>() } })
    }

    #[test]
    fn detects_a_foreign_base() {
        let source = json!({ "properties": {
            "Tâche": { "type": "title" },
            "Statut": { "type": "status", "status": {
                "options": [{ "id": "1", "name": "À décider" }, { "id": "2", "name": "À faire" }, { "id": "3", "name": "En revue" }, { "id": "4", "name": "Terminé" }],
                "groups": [{ "option_ids": ["1", "2"] }, { "option_ids": ["3"] }, { "option_ids": ["4"] }] } },
            "Priorité": select(&["Haute", "Moyenne", "Basse"]),
            "Responsable": select(&["Merlin"]),
            "Détails": { "type": "rich_text" },
            "Fait": { "type": "checkbox" },
            "Échéance": { "type": "date" },
        }});
        let s = Schema::detect("Site", &source).unwrap();
        assert_eq!(s.columns.iter().map(|c| c.status).collect::<Vec<_>>(), [Status::Todo, Status::Todo, Status::Doing, Status::Done]);
        assert_eq!((s.labels.as_slice(), s.missing().len()), (["Responsable".to_string()].as_slice(), 0));
        assert_eq!(s.priority_in("Moyenne").as_deref(), Some("Normale"));
        assert_eq!((s.priority_out("Critique"), s.priority_out("Normale")), ("Haute".into(), "Moyenne".into()));
        assert_eq!(s.priority_in("?"), None);
    }

    #[test]
    fn select_column_or_nothing() {
        let source = json!({ "properties": { "Nom": { "type": "title" }, "Étape": select(&["Nouveau contact", "Devis envoyé", "Attente paiement", "Payé"]) } });
        let s = Schema::detect("Atelier", &source).unwrap();
        assert_eq!(s.columns.iter().map(|c| c.status).collect::<Vec<_>>(), [Status::Todo, Status::Doing, Status::Blocked, Status::Done]);
        assert!(Schema::detect("x", &json!({ "properties": { "Nom": { "type": "title" } } })).is_none());
    }
}
