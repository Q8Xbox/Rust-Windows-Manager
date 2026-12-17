//! Repairs: fixed Windows maintenance commands (system file check, image repair, disk scan,
//! network reset, Explorer). Each one is a closed set of commands chosen here; nothing the user
//! types reaches a command line. Most need administrator rights and run in the helper.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Repair {
    /// `sfc /scannow`: checks protected system files and replaces damaged ones.
    SystemFiles,
    /// `DISM /ScanHealth`, then `/RestoreHealth` when the component store is damaged.
    WindowsImage,
    /// `chkdsk <system drive> /scan`: an online check of the system drive, nothing locked.
    DiskScan,
    /// Marks the system drive for a full check at the next restart (`fsutil dirty set`).
    DiskAtRestart,
    /// `ipconfig /flushdns`.
    FlushDns,
    /// `netsh winsock reset` and `netsh int ip reset`; takes effect after a restart.
    NetworkReset,
    /// Ends File Explorer for this user and starts it again.
    RestartExplorer,
    /// Deletes this user's icon cache while Explorer is stopped, so Windows rebuilds it.
    IconCache,
}

impl Repair {
    /// In the order the Repair page shows them.
    pub const ALL: [Repair; 8] = [
        Repair::SystemFiles,
        Repair::WindowsImage,
        Repair::DiskScan,
        Repair::DiskAtRestart,
        Repair::NetworkReset,
        Repair::FlushDns,
        Repair::RestartExplorer,
        Repair::IconCache,
    ];

    pub fn needs_admin(self) -> bool {
        matches!(self, Repair::SystemFiles | Repair::WindowsImage | Repair::DiskScan | Repair::DiskAtRestart | Repair::NetworkReset)
    }

    /// Whether the helper may run it: only those that need administrator rights.
    pub fn runs_in_helper(self) -> bool {
        self.needs_admin()
    }

    /// Takes long enough to show progress.
    pub fn is_long(self) -> bool {
        matches!(self, Repair::SystemFiles | Repair::WindowsImage | Repair::DiskScan)
    }

    pub fn key(self) -> &'static str {
        match self {
            Repair::SystemFiles => "sfc",
            Repair::WindowsImage => "dism",
            Repair::DiskScan => "chkdsk",
            Repair::DiskAtRestart => "chkdsk-boot",
            Repair::FlushDns => "dns",
            Repair::NetworkReset => "network",
            Repair::RestartExplorer => "explorer",
            Repair::IconCache => "icons",
        }
    }

    pub fn from_key(key: &str) -> Option<Repair> {
        Repair::ALL.into_iter().find(|r| r.key() == key)
    }
}

/// How a repair ended (it ran; a failure to run is an error instead).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Verdict {
    /// Checked and found nothing wrong.
    Healthy,
    /// Found problems and fixed them.
    Fixed,
    /// Found problems it could not fix.
    Unfixed,
    /// Done; nothing to judge (cache cleared, Explorer restarted).
    Done,
    /// Done, and takes effect after a restart.
    AfterRestart,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct RepairOutcome {
    pub repair: Repair,
    pub verdict: Verdict,
    /// Counts or the tool's own words, in English; shown as a detail line.
    pub detail: String,
}

/// The result of asking Windows for a restore point.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum RestorePoint {
    /// Windows accepted the request. It keeps at most one app-made point a day, so this may be
    /// an existing point from the last 24 hours.
    Made,
    /// System Protection is off for the system drive.
    ProtectionOff,
    /// Another error from System Restore (the Windows error code).
    Failed(u32),
}

/// The last whole percentage in a stretch of tool output ("Verification 45% complete.",
/// "[====   45.0%   ]", "Total: 12%"), if any. CHKDSK prints a figure for each stage beside the
/// overall one ("Stage: 72%; Total: 99%"): when an overall figure is there, it wins.
pub fn last_percent(text: &str) -> Option<u8> {
    // the figure right after the last "Total:" ("Total: 12%")
    if let Some(at) = text.rfind("Total:") {
        let rest = text[at + "Total:".len()..].trim_start();
        let digits: String = rest.chars().take_while(|c| c.is_ascii_digit() || *c == '.').collect();
        if rest[digits.len()..].starts_with('%')
            && let Some(p) = any_percent(&rest[..digits.len() + 1])
        {
            return Some(p);
        }
    }
    any_percent(text)
}

fn any_percent(text: &str) -> Option<u8> {
    let b = text.as_bytes();
    let mut found = None;
    for (i, &c) in b.iter().enumerate() {
        if c != b'%' {
            continue;
        }
        // walk back over "45.0" or "45"
        let mut j = i;
        while j > 0 && (b[j - 1].is_ascii_digit() || b[j - 1] == b'.') {
            j -= 1;
        }
        let num = &text[j..i];
        let whole = num.split('.').next().unwrap_or("");
        if let Ok(v) = whole.parse::<u32>()
            && v <= 100
        {
            found = Some(v as u8);
        }
    }
    found
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_round_trip() {
        for r in Repair::ALL {
            assert_eq!(Repair::from_key(r.key()), Some(r));
        }
        assert_eq!(Repair::from_key("format-c"), None);
    }

    #[test]
    fn reads_progress() {
        assert_eq!(last_percent("Verification 45% complete."), Some(45));
        assert_eq!(last_percent("[=====          10.0%              ]\r[======     12.3%   ]"), Some(12));
        assert_eq!(last_percent("Stage: 23%; Total: 12%"), Some(12));
        // a chunk that ends before this line's overall figure keeps the previous one
        assert_eq!(last_percent("Stage: 23%; Total: 12%; ETA: 0:01:00\r\nProgress: 9 of 20 done; Stage: 72%"), Some(12));
        assert_eq!(last_percent("no number here %"), None);
        assert_eq!(last_percent("1000%"), None);
        assert_eq!(last_percent(""), None);
    }

    #[test]
    fn only_admin_repairs_run_in_the_helper() {
        assert!(Repair::SystemFiles.runs_in_helper());
        assert!(!Repair::RestartExplorer.runs_in_helper());
        assert!(!Repair::FlushDns.runs_in_helper());
    }
}
