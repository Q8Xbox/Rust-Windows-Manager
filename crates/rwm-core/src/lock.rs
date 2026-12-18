//! Folder and file lock: a deny entry for Everyone in the item's permissions, lifted with a PIN.
//! Nothing in the item is changed or encrypted, so a forgotten PIN never loses a file: an
//! administrator can always take the entry away.

use serde::{Deserialize, Serialize};

/// What the deny entry takes away: reading and listing, writing and adding, extended
/// attributes, running and passing through, deleting children, changing attributes, and
/// deleting. Reading the permissions, changing them and taking ownership stay, so the entry
/// can always be removed again, and reading attributes stays, so File Explorer still lists it.
pub const DENY_MASK: u32 = 0x0001_017F;
/// Everyone (S-1-1-0).
pub const EVERYONE: &str = "S-1-1-0";
/// BUILTIN\Administrators, the owner of an item under a strong lock.
pub const ADMINS: &str = "S-1-5-32-544";

pub const PIN_MIN: usize = 4;
pub const PIN_MAX: usize = 8;
/// Wrong PINs in a row before a wait.
pub const TRIES: u32 = 5;
const FIRST_WAIT: u64 = 30;
const LONGEST_WAIT: u64 = 3600;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    Folder,
    File,
}

/// One item the user locked. It stays in the list while it is open again, so it can be
/// locked with one click; the user removes it from the list.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Item {
    pub path: String,
    pub kind: Kind,
    /// The owner became Administrators: opening it needs administrator permission too.
    pub strong: bool,
    /// Hidden and system attributes were added, so File Explorer doesn't show it.
    pub hidden: bool,
    pub locked: bool,
    /// The attributes before hiding, put back when it opens.
    #[serde(default)]
    pub attributes: u32,
    /// The owner before a strong lock (a SID string), put back when it opens.
    #[serde(default)]
    pub owner: Option<String>,
    /// Where it is on the disk, to find it again after it was moved or renamed.
    #[serde(default)]
    pub volume: u32,
    #[serde(default)]
    pub file_id: u64,
    /// When it was last locked or opened (Unix seconds).
    #[serde(default)]
    pub at: u64,
}

impl Item {
    pub fn name(&self) -> &str {
        let p = self.path.trim_end_matches('\\');
        p.rsplit('\\').next().unwrap_or(p)
    }
}

/// A drive locked with the PIN: File Explorer hides it and won't open it, through this
/// account's `NoDrives` and `NoViewOnDrive` policies. Other apps can still read it; BitLocker
/// is what keeps a drive closed to everything.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct DriveLock {
    pub letter: char,
    /// Its name when it was locked, shown while it isn't connected.
    #[serde(default)]
    pub label: String,
    /// It was already hidden, or already blocked, before the lock: it stays so when it opens.
    #[serde(default)]
    pub was_hidden: bool,
    #[serde(default)]
    pub was_blocked: bool,
    /// When it was locked (Unix seconds).
    #[serde(default)]
    pub at: u64,
}

/// The bit of a drive letter in `NoDrives` and `NoViewOnDrive` (A = 1).
pub fn drive_bit(letter: char) -> u32 {
    let l = letter.to_ascii_uppercase();
    if l.is_ascii_uppercase() { 1 << (l as u8 - b'A') } else { 0 }
}

/// `NoDrives` and `NoViewOnDrive` with a drive locked (hidden and blocked).
pub fn lock_masks((hide, deny): (u32, u32), letter: char) -> (u32, u32) {
    let b = drive_bit(letter);
    (hide | b, deny | b)
}

/// `NoDrives` and `NoViewOnDrive` with a locked drive opened: back to how it was before.
pub fn open_masks((hide, deny): (u32, u32), d: &DriveLock) -> (u32, u32) {
    let b = drive_bit(d.letter);
    (if d.was_hidden { hide | b } else { hide & !b }, if d.was_blocked { deny | b } else { deny & !b })
}

/// A PIN as PBKDF2-HMAC-SHA256: never the PIN itself.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Pin {
    pub salt: String,
    pub hash: String,
    pub rounds: u32,
}

/// What `locks.json` holds.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub pin: Option<Pin>,
    /// Wrong PINs since the last right one.
    #[serde(default)]
    pub failed: u32,
    /// No PIN is checked before this time (Unix seconds).
    #[serde(default)]
    pub wait_until: u64,
    #[serde(default)]
    pub items: Vec<Item>,
    /// Drives locked now (one opened with the PIN leaves the list).
    #[serde(default)]
    pub drives: Vec<DriveLock>,
}

impl State {
    /// Seconds left to wait before the next try.
    pub fn wait(&self, now: u64) -> Option<u64> {
        (self.wait_until > now).then(|| self.wait_until - now)
    }

    /// Counts a wrong PIN. Every fifth one in a row starts a wait: 30 seconds, then twice as
    /// long each time, at most an hour.
    pub fn wrong(&mut self, now: u64) {
        self.failed += 1;
        if self.failed.is_multiple_of(TRIES) {
            let rounds = (self.failed / TRIES - 1).min(10);
            self.wait_until = now + (FIRST_WAIT << rounds).min(LONGEST_WAIT);
        }
    }

    pub fn right(&mut self) {
        self.failed = 0;
        self.wait_until = 0;
    }

    pub fn find(&self, path: &str) -> Option<usize> {
        let p = norm(path);
        self.items.iter().position(|i| norm(&i.path) == p)
    }

    /// A listed item that is this one, inside it or around it: locks don't nest.
    pub fn overlapping(&self, path: &str) -> Option<&Item> {
        let p = norm(path);
        self.items.iter().find(|i| {
            let q = norm(&i.path);
            q != p && (inside(&q, &p) || inside(&p, &q))
        })
    }

    /// Locked folders, files and drives.
    pub fn locked_count(&self) -> usize {
        self.items.iter().filter(|i| i.locked).count() + self.drives.len()
    }

    pub fn drive(&self, letter: char) -> Option<usize> {
        self.drives.iter().position(|d| d.letter.eq_ignore_ascii_case(&letter))
    }
}

pub fn valid_pin(pin: &str) -> bool {
    (PIN_MIN..=PIN_MAX).contains(&pin.len()) && pin.bytes().all(|b| b.is_ascii_digit())
}

/// Lower case, backslashes, no `\\?\` prefix and no trailing backslash.
pub fn norm(path: &str) -> String {
    let s = path.replace('/', "\\").to_lowercase();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s);
    s.trim_end_matches('\\').to_string()
}

/// `path` is `dir` or below it (both normalized).
fn inside(path: &str, dir: &str) -> bool {
    !dir.is_empty() && (path == dir || path.strip_prefix(dir).is_some_and(|rest| rest.starts_with('\\')))
}

/// The folders a lock must keep away from. Empty entries are ignored.
#[derive(Debug, Clone, Default)]
pub struct Places {
    /// Windows, Program Files, ProgramData, AppData and this app's own folders: nothing
    /// inside them can be locked.
    pub off_limits: Vec<String>,
    /// The Users folder, the profile and the profile's main folders (Desktop, Documents…):
    /// these themselves can't be locked, but what is inside them can.
    pub exact: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Refusal {
    NotAbsolute,
    Network,
    DriveRoot,
    /// Inside Windows, a program folder, AppData or this app.
    SystemPlace,
    /// The profile or one of its main folders.
    MainFolder,
}

/// Whether a path may be locked at all, before the disk is even looked at.
pub fn check(path: &str, places: &Places) -> Result<(), Refusal> {
    let p = norm(path);
    if p.starts_with(r"\\") {
        return Err(Refusal::Network);
    }
    let b = p.as_bytes();
    if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
        return Err(Refusal::NotAbsolute);
    }
    if p.len() == 2 {
        return Err(Refusal::DriveRoot);
    }
    if b[2] != b'\\' || p.split('\\').any(|c| c == "." || c == "..") {
        return Err(Refusal::NotAbsolute);
    }
    let off: Vec<String> = places.off_limits.iter().filter(|d| !d.is_empty()).map(|d| norm(d)).collect();
    if off.iter().any(|d| inside(&p, d)) {
        return Err(Refusal::SystemPlace);
    }
    // The profile, its main folders, or a folder that holds them (C:\Users).
    if places.exact.iter().filter(|d| !d.is_empty()).map(|d| norm(d)).any(|d| inside(&d, &p)) {
        return Err(Refusal::MainFolder);
    }
    // A folder that holds Windows, a program folder or AppData.
    if off.iter().any(|d| inside(d, &p)) {
        return Err(Refusal::SystemPlace);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn places() -> Places {
        Places {
            off_limits: vec![r"C:\Windows".into(), r"C:\Program Files".into(), r"C:\Users\me\AppData".into(), String::new()],
            exact: vec![r"C:\Users".into(), r"C:\Users\me".into(), r"C:\Users\me\Documents".into()],
        }
    }

    #[test]
    fn what_may_be_locked() {
        let p = places();
        assert_eq!(check(r"C:\Users\me\Documents\Private", &p), Ok(()));
        assert_eq!(check(r"D:\Photos\2024\", &p), Ok(()));
        assert_eq!(check(r"E:\notes.txt", &p), Ok(()));
        assert_eq!(check(r"C:\Windows\System32", &p), Err(Refusal::SystemPlace));
        assert_eq!(check(r"c:\program files", &p), Err(Refusal::SystemPlace));
        assert_eq!(check(r"C:\Users\me\AppData\Local\x", &p), Err(Refusal::SystemPlace));
        // a folder that holds a place that must stay open
        assert_eq!(check(r"C:\Users\me\Documents", &p), Err(Refusal::MainFolder));
        assert_eq!(check(r"C:\Users\me", &p), Err(Refusal::MainFolder));
        assert_eq!(check(r"C:\Users", &p), Err(Refusal::MainFolder));
        assert_eq!(check(r"D:\", &p), Err(Refusal::DriveRoot));
        assert_eq!(check(r"D:", &p), Err(Refusal::DriveRoot));
        assert_eq!(check(r"\\server\share\x", &p), Err(Refusal::Network));
        assert_eq!(check(r"relative\x", &p), Err(Refusal::NotAbsolute));
        assert_eq!(check(r"D:\a\..\Windows", &p), Err(Refusal::NotAbsolute));
        assert_eq!(check(r"C:\Program Files Extra\x", &p), Ok(()));
    }

    #[test]
    fn drive_masks() {
        assert_eq!((drive_bit('A'), drive_bit('d'), drive_bit('1')), (1, 8, 0));
        // E: was hidden from the Protection page before: opening keeps it hidden
        let d = DriveLock { letter: 'E', label: String::new(), was_hidden: true, was_blocked: false, at: 0 };
        let locked = lock_masks((16 | 4, 0), 'E');
        assert_eq!(locked, (16 | 4, 16));
        assert_eq!(open_masks(locked, &d), (16 | 4, 0));
        let d = DriveLock { letter: 'D', was_hidden: false, ..d };
        assert_eq!(open_masks(lock_masks((0, 0), 'D'), &d), (0, 0));
        let s = State { drives: vec![d], ..Default::default() };
        assert_eq!((s.drive('d'), s.drive('E'), s.locked_count()), (Some(0), None, 1));
    }

    #[test]
    fn pins() {
        assert!(valid_pin("0000") && valid_pin("12345678"));
        assert!(!valid_pin("123") && !valid_pin("123456789") && !valid_pin("12a4") && !valid_pin("١٢٣٤"));
    }

    #[test]
    fn waits_grow() {
        let mut s = State::default();
        for _ in 0..4 {
            s.wrong(1000);
        }
        assert_eq!(s.wait(1000), None);
        s.wrong(1000);
        assert_eq!(s.wait(1000), Some(30));
        for _ in 0..5 {
            s.wrong(2000);
        }
        assert_eq!(s.wait(2000), Some(60));
        for _ in 0..100 {
            s.wrong(3000);
        }
        assert_eq!(s.wait(3000), Some(3600));
        s.right();
        assert_eq!((s.failed, s.wait(3000)), (0, None));
    }

    #[test]
    fn no_nesting() {
        let item = |p: &str| Item { path: p.into(), kind: Kind::Folder, strong: false, hidden: false, locked: true, attributes: 0, owner: None, volume: 0, file_id: 0, at: 0 };
        let s = State { items: vec![item(r"D:\Private")], ..Default::default() };
        assert!(s.overlapping(r"D:\Private\Sub").is_some());
        assert!(s.overlapping(r"D:\Priv").is_none());
        assert!(s.overlapping(r"d:\private").is_none(), "the same item is found, not overlapping");
        assert_eq!(s.find(r"d:\PRIVATE\"), Some(0));
        assert!(State { items: vec![item(r"D:\Private\Sub")], ..Default::default() }.overlapping(r"D:\Private").is_some());
        assert_eq!(item(r"D:\Private\Sub\").name(), "Sub");
    }
}
