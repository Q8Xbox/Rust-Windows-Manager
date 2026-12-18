//! The welcome screen of the first run: a way back (a restore point) and a ready-made
//! profile to start from. It stages the profile; nothing is applied from here.

use std::path::Path;

/// Written once the welcome screen has been answered or skipped.
const DONE: &str = "welcomed";

/// The profile suggested for this PC, and why.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Reason {
    Battery,
    Graphics,
    Default,
}

impl Reason {
    pub fn profile(self) -> &'static str {
        match self {
            Reason::Battery => "laptop",
            Reason::Graphics => "performance",
            Reason::Default => "quiet",
        }
    }

    pub fn text(self) -> &'static str {
        match self {
            Reason::Battery => crate::l!("مقترح لأن هذا الجهاز يعمل ببطارية.", "Suggested because this PC runs on a battery."),
            Reason::Graphics => crate::l!("مقترح لأن في هذا الجهاز بطاقة رسوميات منفصلة.", "Suggested because this PC has a dedicated graphics card."),
            Reason::Default => crate::l!("مقترح لكل جهاز: لا يمس الأداء ولا الخصوصية.", "Suggested for any PC: it leaves performance and privacy as they are."),
        }
    }
}

/// Reads the hardware once (a battery, a graphics card with memory of its own).
pub fn suggest() -> Reason {
    let graphics = rwm_win::hardware::gpus().iter().any(|g| g.memory >= 1 << 30);
    pick(rwm_win::hardware::has_battery(), graphics)
}

fn pick(battery: bool, graphics: bool) -> Reason {
    if battery {
        Reason::Battery
    } else if graphics {
        Reason::Graphics
    } else {
        Reason::Default
    }
}

/// True on the very first run only: nothing has been saved yet besides an empty change
/// history. Someone updating from an earlier version always has something saved (a language,
/// settings or History), so they don't see it.
pub fn due() -> bool {
    due_in(&crate::journal_dir())
}

fn due_in(journal: &Path) -> bool {
    let Some(data) = journal.parent() else { return false };
    let empty = |d: &Path| std::fs::read_dir(d).map(|mut r| r.next().is_none()).unwrap_or(true);
    if !empty(journal) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(data) else { return true };
    let journal_name = journal.file_name();
    entries.flatten().all(|e| {
        let n = e.file_name();
        // the journal itself, and crash reports, which a first run may already have left
        Some(n.as_os_str()) == journal_name || n == "crashes"
    })
}

pub fn mark_done() {
    let file = crate::journal_dir().with_file_name(DONE);
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, crate::update::CURRENT);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn suggests_by_hardware() {
        assert_eq!(pick(true, true), Reason::Battery);
        assert_eq!(pick(false, true), Reason::Graphics);
        assert_eq!(pick(false, false), Reason::Default);
        let ids: Vec<String> = rwm_tweaks::profile::builtin().into_iter().map(|p| p.id).collect();
        for r in [Reason::Battery, Reason::Graphics, Reason::Default] {
            assert!(ids.iter().any(|i| i == r.profile()), "{} is not a built-in profile", r.profile());
        }
        let _ = suggest();
    }

    #[test]
    fn only_a_data_folder_with_nothing_saved_is_a_first_run() {
        let data = std::env::temp_dir().join(format!("rwm-welcome-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&data);
        let journal = data.join("journal");
        assert!(due_in(&journal), "no data folder yet");
        std::fs::create_dir_all(&journal).unwrap();
        std::fs::create_dir_all(data.join("crashes")).unwrap();
        assert!(due_in(&journal), "an empty journal and crash reports");
        std::fs::write(data.join("language"), "ar").unwrap();
        assert!(!due_in(&journal), "a saved language");
        std::fs::remove_file(data.join("language")).unwrap();
        std::fs::write(journal.join("1.json"), "{}").unwrap();
        assert!(!due_in(&journal), "a change history");
        std::fs::remove_file(journal.join("1.json")).unwrap();
        std::fs::write(data.join(DONE), "0.7.4").unwrap();
        assert!(!due_in(&journal), "answered before");
        let _ = std::fs::remove_dir_all(&data);
    }
}
