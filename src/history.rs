//! Annuler et rétablir : copies des tâches prises avant chaque action, en mémoire seulement.

use crate::model::{Board, Task};
use chrono::NaiveDateTime;

const LIMIT: usize = 50;

#[derive(Default)]
pub struct History {
    past: Vec<(String, Vec<Task>)>,
    future: Vec<(String, Vec<Task>)>,
}

impl History {
    /// À appeler après une action, avec les tâches telles qu'elles étaient avant.
    pub fn record(&mut self, label: String, before: Vec<Task>) {
        self.future.clear();
        self.past.push((label, before));
        if self.past.len() > LIMIT {
            self.past.remove(0);
        }
    }

    /// Des changements venus d'ailleurs rendent les anciennes copies trompeuses.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn next_undo(&self) -> Option<&str> {
        self.past.last().map(|(l, _)| l.as_str())
    }

    pub fn undo(&mut self, board: &mut Board, now: NaiveDateTime) -> Option<String> {
        swap(&mut self.past, &mut self.future, board, now)
    }

    pub fn redo(&mut self, board: &mut Board, now: NaiveDateTime) -> Option<String> {
        swap(&mut self.future, &mut self.past, board, now)
    }
}

fn swap(
    from: &mut Vec<(String, Vec<Task>)>,
    to: &mut Vec<(String, Vec<Task>)>,
    board: &mut Board,
    now: NaiveDateTime,
) -> Option<String> {
    let (label, mut tasks) = from.pop()?;
    for t in &mut tasks {
        // Un rappel déjà parti ne doit pas repartir parce qu'on revient en arrière.
        t.snoozes.retain(|s| s.at > now);
        if let Some(current) = board.task(t.id) {
            for key in &current.notified {
                if !t.notified.contains(key) {
                    t.notified.push(key.clone());
                }
            }
        }
    }
    let old = std::mem::replace(&mut board.tasks, tasks);
    for t in &old {
        if board.task(t.id).is_none() {
            board.mark_deleted(t.id);
        }
    }
    to.push((label.clone(), old));
    Some(label)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Status;
    use chrono::NaiveDate;

    #[test]
    fn undo_redo() {
        let now = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap().and_hms_opt(10, 0, 0).unwrap();
        let (mut b, mut h) = (Board::default(), History::default());
        let id = b.save(Task { title: "a".into(), ..Default::default() }, now);
        let before = b.tasks.clone();
        b.set_status(id, Status::Doing, now);
        h.record("déplacement".into(), before);
        let before = b.tasks.clone();
        b.delete(id);
        h.record("suppression".into(), before);

        assert_eq!(h.undo(&mut b, now).as_deref(), Some("suppression"));
        assert_eq!(b.task(id).unwrap().status, Status::Doing);
        b.tasks[0].notified.push("t:x".into());
        assert_eq!(h.undo(&mut b, now).as_deref(), Some("déplacement"));
        assert_eq!(b.task(id).unwrap().status, Status::Todo);
        assert_eq!(b.task(id).unwrap().notified, ["t:x"]);
        assert_eq!(h.undo(&mut b, now), None);
        h.redo(&mut b, now);
        h.redo(&mut b, now);
        assert!(b.tasks.is_empty());
        assert_eq!(h.redo(&mut b, now), None);
        // L'identifiant d'une tâche supprimée n'est jamais réattribué.
        assert_ne!(b.save(Task { title: "b".into(), ..Default::default() }, now), id);
    }
}
