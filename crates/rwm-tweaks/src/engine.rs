use crate::catalog::{Catalog, Tweak};
use rwm_core::journal::{Change, Journal, JournalError, Session};
use rwm_core::{RegData, RegTarget};

/// Performs registry reads and writes. Production routes HKLM writes through the
/// elevated broker; tests use an in-memory map.
pub trait Executor {
    fn read(&mut self, t: &RegTarget) -> Result<Option<RegData>, String>;
    /// Write (`Some`) or delete (`None`), returning the previous value.
    fn write(&mut self, t: &RegTarget, data: Option<&RegData>) -> Result<Option<RegData>, String>;
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum State {
    /// Every value matches `on`.
    On,
    /// Every value matches the Windows default.
    Off,
    /// Values are set to something else (by policy, another tool, or by hand).
    Custom,
}

/// The concrete changes needed to move one tweak to the wanted state.
#[derive(Debug, Clone)]
pub struct Plan {
    pub tweak: String,
    pub enable: bool,
    pub changes: Vec<Change>,
}

#[derive(Debug, thiserror::Error)]
pub enum EngineError {
    #[error("unknown tweak {0}")]
    Unknown(String),
    #[error("{0}")]
    Exec(String),
    #[error("could not change {target}: {message}. Changes already made were rolled back.")]
    RolledBack { target: String, message: String },
    #[error("could not change {target}: {message}. Rolling back also failed: {rollback}")]
    RollbackFailed { target: String, message: String, rollback: String },
    #[error(transparent)]
    Journal(#[from] JournalError),
    #[error("session {0} was already undone")]
    AlreadyUndone(String),
}

/// What a session still in effect set a tweak to.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Chosen {
    pub tweak: String,
    /// true = turned on, false = set back to the Windows default.
    pub on: bool,
    pub session: String,
    pub when: u64,
}

pub struct Engine {
    pub catalog: Catalog,
    pub journal: Journal,
}

impl Engine {
    pub fn new(catalog: Catalog, journal: Journal) -> Self {
        Self { catalog, journal }
    }

    fn tweak(&self, id: &str) -> Result<&Tweak, EngineError> {
        self.catalog.get(id).ok_or_else(|| EngineError::Unknown(id.into()))
    }

    pub fn state(&self, ex: &mut dyn Executor, id: &str) -> Result<State, EngineError> {
        let t = self.tweak(id)?;
        let (mut on, mut off) = (true, true);
        for s in &t.settings {
            let cur = ex.read(&s.target).map_err(EngineError::Exec)?;
            on &= cur.as_ref() == Some(&s.on);
            off &= cur == s.off || (s.absent_is_off && cur.is_none());
        }
        Ok(if on { State::On } else if off { State::Off } else { State::Custom })
    }

    /// Changes needed to turn a tweak on (`enable`) or back to the Windows default.
    pub fn plan(&self, ex: &mut dyn Executor, id: &str, enable: bool) -> Result<Plan, EngineError> {
        let t = self.tweak(id)?;
        let mut changes = Vec::new();
        for s in &t.settings {
            let cur = ex.read(&s.target).map_err(EngineError::Exec)?;
            let want = if enable { Some(s.on.clone()) } else { s.off.clone() };
            let already_default = !enable && s.absent_is_off && cur.is_none();
            if cur != want && !already_default {
                changes.push(Change { tweak: t.id.clone(), target: s.target.clone(), before: cur, after: want });
            }
        }
        Ok(Plan { tweak: t.id.clone(), enable, changes })
    }

    /// Apply changes in order. On failure, revert what was done (reverse order).
    /// On success, record one journal session and return it.
    pub fn apply(&self, ex: &mut dyn Executor, label: &str, changes: Vec<Change>) -> Result<Session, EngineError> {
        let mut done: Vec<Change> = Vec::new();
        for c in changes {
            match ex.write(&c.target, c.after.as_ref()) {
                Ok(before) => done.push(Change { before, ..c }),
                Err(message) => {
                    let target = c.target.to_string();
                    let mut rollback_err = None;
                    for d in done.iter().rev() {
                        if let Err(e) = ex.write(&d.target, d.before.as_ref()) {
                            rollback_err = Some(format!("{}: {e}", d.target));
                        }
                    }
                    return Err(match rollback_err {
                        None => EngineError::RolledBack { target, message },
                        Some(rollback) => EngineError::RollbackFailed { target, message, rollback },
                    });
                }
            }
        }
        let session = Session::new(label, done);
        self.journal.save(&session)?;
        Ok(session)
    }

    /// The last choice made for each tweak by a session that was not undone (oldest first).
    pub fn chosen(&self) -> Result<Vec<Chosen>, EngineError> {
        let mut sessions = self.journal.list()?;
        sessions.sort_by(|a, b| (a.created_unix, &a.id).cmp(&(b.created_unix, &b.id)));
        let mut out: Vec<Chosen> = Vec::new();
        for s in sessions.iter().filter(|s| s.undoes.is_none() && s.undone_by.is_none()) {
            let mut ids: Vec<&str> = s.changes.iter().map(|c| c.tweak.as_str()).collect();
            ids.dedup();
            for id in ids {
                let Some(t) = self.catalog.get(id) else { continue };
                let mine: Vec<&Change> = s.changes.iter().filter(|c| c.tweak == id).collect();
                let wrote_on = mine.iter().all(|c| t.settings.iter().any(|st| st.target == c.target && c.after.as_ref() == Some(&st.on)));
                let wrote_off = mine.iter().all(|c| t.settings.iter().any(|st| st.target == c.target && (c.after == st.off || (st.absent_is_off && c.after.is_none()))));
                if !wrote_on && !wrote_off {
                    continue;
                }
                out.retain(|x| x.tweak != id);
                out.push(Chosen { tweak: id.to_string(), on: wrote_on, session: s.id.clone(), when: s.created_unix });
            }
        }
        Ok(out)
    }

    /// Tweaks turned on by a session still in effect that are no longer on: something else
    /// (often a Windows update, sometimes the Settings app) changed them back.
    pub fn reverted(&self, ex: &mut dyn Executor) -> Result<Vec<Chosen>, EngineError> {
        let mut out = Vec::new();
        for c in self.chosen()?.into_iter().filter(|c| c.on) {
            if self.state(ex, &c.tweak)? != State::On {
                out.push(c);
            }
        }
        Ok(out)
    }

    /// Restore every value a session changed, then mark it undone.
    pub fn undo(&self, ex: &mut dyn Executor, session_id: &str) -> Result<Session, EngineError> {
        let mut original = self.journal.load(session_id)?;
        if original.undone_by.is_some() {
            return Err(EngineError::AlreadyUndone(session_id.into()));
        }
        let mut undo = self.apply(ex, &format!("التراجع عن «{}»", original.label), original.inverse())?;
        undo.undoes = Some(original.id.clone());
        self.journal.save(&undo)?;
        original.undone_by = Some(undo.id.clone());
        self.journal.save(&original)?;
        Ok(undo)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    #[test]
    fn notices_tweaks_changed_back() {
        let dir = std::env::temp_dir().join(format!("rwm-chosen-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let e = Engine::new(Catalog::builtin(), Journal::open(&dir).unwrap());
        let mut m = Mem::default();
        let on = |e: &Engine, m: &mut Mem, id: &str, enable: bool| {
            let p = e.plan(m, id, enable).unwrap();
            e.apply(m, id, p.changes).unwrap()
        };
        let a = on(&e, &mut m, "explorer.show_extensions", true);
        on(&e, &mut m, "explorer.show_hidden", true);
        std::thread::sleep(std::time::Duration::from_millis(5));
        on(&e, &mut m, "explorer.show_hidden", false);
        let chosen = e.chosen().unwrap();
        assert_eq!(chosen.iter().map(|c| (c.tweak.as_str(), c.on)).collect::<Vec<_>>(), [("explorer.show_extensions", true), ("explorer.show_hidden", false)]);
        assert!(e.reverted(&mut m).unwrap().is_empty());
        // Windows puts the value back
        let t = e.catalog.get("explorer.show_extensions").unwrap().settings[0].target.clone();
        m.values.insert(t, RegData::Dword(1));
        let r = e.reverted(&mut m).unwrap();
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].session, a.id);
        // an undone session is no longer a choice
        e.undo(&mut m, &a.id).unwrap();
        assert!(e.reverted(&mut m).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[derive(Default)]
    struct Mem {
        values: HashMap<RegTarget, RegData>,
        fail_on: Option<String>,
    }

    impl Executor for Mem {
        fn read(&mut self, t: &RegTarget) -> Result<Option<RegData>, String> {
            Ok(self.values.get(t).cloned())
        }
        fn write(&mut self, t: &RegTarget, d: Option<&RegData>) -> Result<Option<RegData>, String> {
            if self.fail_on.as_deref() == Some(t.value.as_str()) {
                return Err("access denied".into());
            }
            Ok(match d {
                Some(d) => self.values.insert(t.clone(), d.clone()),
                None => self.values.remove(t),
            })
        }
    }

    fn engine() -> (Engine, std::path::PathBuf) {
        let dir = std::env::temp_dir().join(format!(
            "rwm-engine-test-{}-{:?}",
            std::process::id(),
            std::thread::current().id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        (Engine::new(Catalog::builtin(), Journal::open(&dir).unwrap()), dir)
    }

    #[test]
    fn apply_then_undo_restores_exact_previous_values() {
        let (e, dir) = engine();
        let mut m = Mem::default();
        let t = e.catalog.get("explorer.show_hidden").unwrap().settings[0].target.clone();
        m.values.insert(t.clone(), RegData::Dword(2));
        assert_eq!(e.state(&mut m, "explorer.show_hidden").unwrap(), State::Off);
        // Activity history: default is "absent"
        assert_eq!(e.state(&mut m, "privacy.activity_history_off").unwrap(), State::Off);

        let mut changes = e.plan(&mut m, "explorer.show_hidden", true).unwrap().changes;
        changes.extend(e.plan(&mut m, "privacy.activity_history_off", true).unwrap().changes);
        let s = e.apply(&mut m, "test", changes).unwrap();
        assert_eq!(s.changes.len(), 2);
        assert_eq!(e.state(&mut m, "explorer.show_hidden").unwrap(), State::On);
        assert_eq!(e.state(&mut m, "privacy.activity_history_off").unwrap(), State::On);

        e.undo(&mut m, &s.id).unwrap();
        assert_eq!(m.values.get(&t), Some(&RegData::Dword(2)));
        assert_eq!(e.state(&mut m, "privacy.activity_history_off").unwrap(), State::Off);
        assert!(e.undo(&mut m, &s.id).is_err(), "double undo is refused");
        assert!(e.journal.last_undoable().unwrap().is_none());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn failure_rolls_back_earlier_writes() {
        let (e, dir) = engine();
        let mut m = Mem::default();
        let mut changes = e.plan(&mut m, "explorer.show_extensions", true).unwrap().changes;
        changes.extend(e.plan(&mut m, "explorer.show_hidden", true).unwrap().changes);
        m.fail_on = Some("Hidden".into());
        let err = e.apply(&mut m, "test", changes).unwrap_err();
        assert!(matches!(err, EngineError::RolledBack { .. }));
        assert!(m.values.is_empty(), "first write was rolled back");
        assert!(e.journal.list().unwrap().is_empty(), "nothing journaled");
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn custom_state_and_noop_plan() {
        let (e, dir) = engine();
        let mut m = Mem::default();
        let t = e.catalog.get("shutdown.service_timeout_fast").unwrap().settings[0].target.clone();
        m.values.insert(t, RegData::Sz("3000".into()));
        assert_eq!(e.state(&mut m, "shutdown.service_timeout_fast").unwrap(), State::Custom);
        // Going back to default from a custom value writes the default "5000".
        let p = e.plan(&mut m, "shutdown.service_timeout_fast", false).unwrap();
        assert_eq!(p.changes.len(), 1);
        assert_eq!(p.changes[0].after, Some(RegData::Sz("5000".into())));
        // Without `absent_is_off`, an absent value is Custom (the search service always has Start).
        assert_eq!(e.state(&mut m, "services.search_index_off").unwrap(), State::Custom);
        // Activity history default is "absent", so absent is already Off and needs no change.
        assert!(e.plan(&mut m, "privacy.activity_history_off", false).unwrap().changes.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn absent_value_can_count_as_default() {
        let (e, dir) = engine();
        let mut m = Mem::default();
        let t = e.catalog.tweaks.iter().find(|t| t.settings.iter().all(|s| s.absent_is_off)).expect("catalog uses absent_is_off");
        // Nothing written yet: Off, and returning to default needs no change.
        assert_eq!(e.state(&mut m, &t.id).unwrap(), State::Off);
        assert!(e.plan(&mut m, &t.id, false).unwrap().changes.is_empty());
        // On, then back to default writes the explicit default value (not a delete).
        let on = e.plan(&mut m, &t.id, true).unwrap().changes;
        let s = e.apply(&mut m, "on", on).unwrap();
        assert_eq!(e.state(&mut m, &t.id).unwrap(), State::On);
        let back = e.plan(&mut m, &t.id, false).unwrap();
        assert!(back.changes.iter().all(|c| c.after.is_some()));
        e.apply(&mut m, "off", back.changes).unwrap();
        assert_eq!(e.state(&mut m, &t.id).unwrap(), State::Off);
        drop(s);
        std::fs::remove_dir_all(dir).unwrap();
    }
}
