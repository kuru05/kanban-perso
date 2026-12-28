//! Lecture et écriture du fichier de données.

use crate::model::Board;
use chrono::NaiveDate;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

const KEEP_BACKUPS: usize = 14;

pub struct Store {
    pub dir: PathBuf,
    /// « tableau » ou « tableau-2 ».
    pub name: &'static str,
}

impl Store {
    fn file(&self) -> PathBuf {
        self.dir.join(format!("{}.json", self.name))
    }

    fn backup_dir(&self) -> PathBuf {
        self.dir.join(self.name.replace("tableau", "sauvegardes"))
    }

    /// Oublie ce tableau. Ses sauvegardes restent.
    pub fn remove(&self) {
        let _ = fs::remove_file(self.file());
    }

    fn backups(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = fs::read_dir(self.backup_dir())
            .into_iter()
            .flatten()
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|e| e == "json"))
            .collect();
        v.sort();
        v
    }

    /// Charge le tableau. Un fichier illisible est mis de côté et remplacé par la
    /// sauvegarde valide la plus récente ; le message explique alors ce qui s'est passé.
    pub fn load(&self) -> io::Result<(Board, Option<String>)> {
        fs::create_dir_all(&self.dir)?;
        let read = |p: &Path| -> io::Result<Board> { Ok(serde_json::from_slice(&fs::read(p)?)?) };
        match read(&self.file()) {
            Ok(b) => Ok((b, None)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok((Board::default(), None)),
            Err(e) if matches!(e.kind(), io::ErrorKind::InvalidData | io::ErrorKind::UnexpectedEof) => {
                let stamp = chrono::Local::now().format("%Y%m%d-%H%M%S");
                let aside = self.dir.join(format!("{}-illisible-{stamp}.json", self.name));
                fs::rename(self.file(), &aside)?;
                let restored = self.backups().iter().rev().find_map(|p| read(p).ok().map(|b| (b, p.clone())));
                Ok(match restored {
                    Some((b, p)) => {
                        let name = p.file_stem().unwrap_or_default().to_string_lossy().into_owned();
                        (b, Some(format!("Données illisibles : sauvegarde du {name} restaurée.")))
                    }
                    None => (Board::default(), Some("Données illisibles, mises de côté.".into())),
                })
            }
            // Fichier verrouillé, droits, disque : surtout ne pas repartir de zéro.
            Err(e) => Err(e),
        }
    }

    /// Écrit à côté puis renomme : une coupure de courant ne peut pas tronquer le fichier.
    pub fn save(&self, board: &Board, today: NaiveDate) -> io::Result<()> {
        let backup = self.backup_dir().join(format!("{today}.json"));
        if self.file().exists() && !backup.exists() {
            fs::create_dir_all(backup.parent().unwrap())?;
            fs::copy(self.file(), &backup)?;
            let all = self.backups();
            for old in &all[..all.len().saturating_sub(KEEP_BACKUPS)] {
                fs::remove_file(old)?;
            }
        }
        let tmp = self.dir.join(format!("{}.json.tmp", self.name));
        let mut f = fs::File::create(&tmp)?;
        f.write_all(&serde_json::to_vec_pretty(board)?)?;
        f.sync_all()?;
        drop(f);
        fs::rename(tmp, self.file())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Task;

    #[test]
    fn round_trip_and_recovery() {
        let dir = std::env::temp_dir().join(format!("tableau-test-{}", std::process::id()));
        let store = Store { dir: dir.clone(), name: "tableau" };
        let day = NaiveDate::from_ymd_opt(2026, 12, 27).unwrap();
        let (mut b, msg) = store.load().unwrap();
        assert!(msg.is_none() && b.tasks.is_empty());
        b.save(Task { title: "é".into(), ..Default::default() }, day.and_hms_opt(1, 0, 0).unwrap());
        store.save(&b, day).unwrap();
        store.save(&b, day).unwrap(); // crée la sauvegarde du jour
        assert_eq!(store.load().unwrap().0, b);
        fs::write(store.file(), b"{\"tasks\": [").unwrap();
        let (restored, msg) = store.load().unwrap();
        assert_eq!(restored, b);
        assert!(msg.is_some());
        fs::remove_dir_all(dir).unwrap();
    }
}
