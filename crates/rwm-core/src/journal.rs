//! The change journal: every write records the exact previous value, so any
//! session can be undone, value by value, in reverse order.

use crate::reg::{RegData, RegTarget};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Change {
    /// Catalog id of the tweak that caused this change.
    pub tweak: String,
    pub target: RegTarget,
    /// `None` = the value did not exist.
    pub before: Option<RegData>,
    pub after: Option<RegData>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Session {
    pub id: String,
    pub created_unix: u64,
    pub label: String,
    pub changes: Vec<Change>,
    /// Set when this session was undone; holds the id of the undo session.
    pub undone_by: Option<String>,
    /// Set when this session is itself an undo of another session.
    pub undoes: Option<String>,
}

impl Session {
    pub fn new(label: impl Into<String>, changes: Vec<Change>) -> Self {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).unwrap_or_default();
        Self {
            id: format!("{:016x}-{:08x}", now.as_nanos() as u64, std::process::id()),
            created_unix: now.as_secs(),
            label: label.into(),
            changes,
            undone_by: None,
            undoes: None,
        }
    }

    /// The changes that revert this session, in reverse order.
    pub fn inverse(&self) -> Vec<Change> {
        self.changes
            .iter()
            .rev()
            .map(|c| Change {
                tweak: c.tweak.clone(),
                target: c.target.clone(),
                before: c.after.clone(),
                after: c.before.clone(),
            })
            .collect()
    }
}

#[derive(Debug, thiserror::Error)]
pub enum JournalError {
    #[error("journal I/O: {0}")]
    Io(#[from] std::io::Error),
    #[error("journal file is corrupt: {0}")]
    Json(#[from] serde_json::Error),
    #[error("no session with id {0}")]
    NotFound(String),
}

/// One JSON file per session in a directory (user-writable, survives crashes).
pub struct Journal {
    dir: PathBuf,
}

impl Journal {
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self, JournalError> {
        let dir = dir.into();
        fs::create_dir_all(&dir)?;
        Ok(Self { dir })
    }

    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn save(&self, s: &Session) -> Result<(), JournalError> {
        let path = self.dir.join(format!("{}.json", s.id));
        let tmp = path.with_extension("json.tmp");
        fs::write(&tmp, serde_json::to_vec_pretty(s)?)?;
        fs::rename(tmp, path)?;
        Ok(())
    }

    pub fn load(&self, id: &str) -> Result<Session, JournalError> {
        let path = self.dir.join(format!("{id}.json"));
        if !path.exists() {
            return Err(JournalError::NotFound(id.into()));
        }
        Ok(serde_json::from_slice(&fs::read(path)?)?)
    }

    /// All sessions, newest first.
    pub fn list(&self) -> Result<Vec<Session>, JournalError> {
        let mut out = Vec::new();
        for e in fs::read_dir(&self.dir)? {
            let p = e?.path();
            if p.extension().is_some_and(|x| x == "json")
                && let Ok(s) = serde_json::from_slice::<Session>(&fs::read(&p)?) {
                    out.push(s);
                }
        }
        out.sort_by(|a, b| b.id.cmp(&a.id));
        Ok(out)
    }

    /// Newest session that changed something and has not been undone (and is not an undo).
    pub fn last_undoable(&self) -> Result<Option<Session>, JournalError> {
        Ok(self.list()?.into_iter().find(|s| s.undone_by.is_none() && s.undoes.is_none() && !s.changes.is_empty()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::reg::Hive;

    #[test]
    fn inverse_reverses_and_swaps() {
        let t = |v: &str| RegTarget { hive: Hive::CurrentUser, key: "K".into(), value: v.into() };
        let s = Session::new(
            "x",
            vec![
                Change { tweak: "a".into(), target: t("1"), before: None, after: Some(RegData::Dword(1)) },
                Change { tweak: "b".into(), target: t("2"), before: Some(RegData::Dword(5)), after: Some(RegData::Dword(0)) },
            ],
        );
        let inv = s.inverse();
        assert_eq!(inv[0].target.value, "2");
        assert_eq!(inv[0].after, Some(RegData::Dword(5)));
        assert_eq!(inv[1].after, None);
    }

    #[test]
    fn save_list_roundtrip() {
        let dir = std::env::temp_dir().join(format!("rwm-journal-test-{}", std::process::id()));
        let j = Journal::open(&dir).unwrap();
        let s = Session::new("t", vec![]);
        j.save(&s).unwrap();
        assert_eq!(j.load(&s.id).unwrap().label, "t");
        assert_eq!(j.list().unwrap().len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
