//! Cleanable junk, by category. Categories are a closed list: the elevated helper is only
//! ever told *which* category to clean, never a path, and resolves the folders itself.

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
pub enum Junk {
    // this user
    UserTemp,
    Thumbnails,
    ShaderCache,
    CrashDumps,
    BrowserCache,
    /// Caches of known desktop apps (code editors, chat apps, game launchers).
    AppCaches,
    RecycleBin,
    // every user (administrator)
    WindowsTemp,
    UpdateCache,
    /// Update pieces Windows shares with other PCs.
    DeliveryOptimization,
    /// Old setup, servicing and update logs.
    WindowsLogs,
    SystemErrorReports,
    MemoryDumps,
}

impl Junk {
    pub const ALL: [Junk; 13] = [
        Junk::UserTemp,
        Junk::BrowserCache,
        Junk::AppCaches,
        Junk::Thumbnails,
        Junk::ShaderCache,
        Junk::CrashDumps,
        Junk::RecycleBin,
        Junk::WindowsTemp,
        Junk::UpdateCache,
        Junk::DeliveryOptimization,
        Junk::WindowsLogs,
        Junk::SystemErrorReports,
        Junk::MemoryDumps,
    ];

    /// Machine-wide folders: cleaned by the elevated helper.
    pub fn for_all_users(self) -> bool {
        matches!(
            self,
            Junk::WindowsTemp
                | Junk::UpdateCache
                | Junk::DeliveryOptimization
                | Junk::WindowsLogs
                | Junk::SystemErrorReports
                | Junk::MemoryDumps
        )
    }

    /// Selected on first view. The Recycle Bin holds the user's own files, and memory
    /// dumps are what a technician needs after a crash, so both wait for a deliberate choice.
    pub fn default_on(self) -> bool {
        !matches!(self, Junk::RecycleBin | Junk::MemoryDumps)
    }

    pub fn id(self) -> &'static str {
        match self {
            Junk::UserTemp => "temp",
            Junk::Thumbnails => "thumbnails",
            Junk::ShaderCache => "shaders",
            Junk::CrashDumps => "crash-reports",
            Junk::BrowserCache => "browsers",
            Junk::AppCaches => "app-caches",
            Junk::RecycleBin => "recycle-bin",
            Junk::WindowsTemp => "windows-temp",
            Junk::UpdateCache => "update-cache",
            Junk::DeliveryOptimization => "delivery-optimization",
            Junk::WindowsLogs => "windows-logs",
            Junk::SystemErrorReports => "system-reports",
            Junk::MemoryDumps => "memory-dumps",
        }
    }

    pub fn from_id(s: &str) -> Option<Junk> {
        Junk::ALL.into_iter().find(|j| j.id() == s)
    }
}

/// What a category holds now, counting only what a clean would delete.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct JunkSize {
    pub bytes: u64,
    pub files: u64,
    /// The folder exists but this process may not read it (needs administrator).
    pub denied: bool,
    /// Programs that are running, whose caches are left alone (e.g. "chrome").
    pub busy: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct CleanReport {
    pub bytes: u64,
    pub files: u64,
    /// Files that could not be deleted, almost always because a program has them open.
    pub skipped: u64,
}

impl CleanReport {
    pub fn add(&mut self, o: &CleanReport) {
        self.bytes += o.bytes;
        self.files += o.files;
        self.skipped += o.skipped;
    }
}

/// What DISM reports about the component store (WinSxS).
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct StoreReport {
    /// Size as File Explorer reports it (hard links counted every time).
    pub reported: u64,
    pub actual: u64,
    pub shared_with_windows: u64,
    pub backups_and_disabled: u64,
    pub cache_and_temporary: u64,
    pub last_cleanup: String,
    pub reclaimable_packages: u32,
    pub cleanup_recommended: bool,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ids_round_trip() {
        for j in Junk::ALL {
            assert_eq!(Junk::from_id(j.id()), Some(j));
        }
        assert_eq!(Junk::from_id("C:\\Windows"), None);
        assert!(!Junk::RecycleBin.default_on() && Junk::UserTemp.default_on());
        assert!(Junk::WindowsTemp.for_all_users() && !Junk::BrowserCache.for_all_users());
        assert!(Junk::WindowsLogs.for_all_users() && !Junk::AppCaches.for_all_users());
        let mut ids: Vec<_> = Junk::ALL.iter().map(|j| j.id()).collect();
        ids.sort();
        ids.dedup();
        assert_eq!(ids.len(), Junk::ALL.len());
    }
}
