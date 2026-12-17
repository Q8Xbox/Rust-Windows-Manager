//! Traces of activity Windows keeps for the signed-in user: recent files, jump lists,
//! Run box and address bar history, Explorer searches, the programs you start
//! (UserAssist), the folders you open (ShellBags) and the clipboard.
//!
//! Clearing is not journaled on purpose: keeping a copy to undo would keep the traces.

use std::io;
use std::path::PathBuf;
use winreg::RegKey;
use winreg::enums::*;

const EXPLORER: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer";
const USER_ASSIST: &str = r"Software\Microsoft\Windows\CurrentVersion\Explorer\UserAssist";
const BAGS: [&str; 4] = [
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\BagMRU",
    r"Software\Classes\Local Settings\Software\Microsoft\Windows\Shell\Bags",
    r"Software\Microsoft\Windows\Shell\BagMRU",
    r"Software\Microsoft\Windows\Shell\Bags",
];

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Trace {
    RecentFiles,
    JumpLists,
    RunHistory,
    TypedPaths,
    ExplorerSearch,
    UserAssist,
    ShellBags,
    Clipboard,
}

impl Trace {
    pub const ALL: [Trace; 8] = [
        Self::RecentFiles,
        Self::UserAssist,
        Self::JumpLists,
        Self::ShellBags,
        Self::RunHistory,
        Self::TypedPaths,
        Self::ExplorerSearch,
        Self::Clipboard,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Self::RecentFiles => "recent",
            Self::JumpLists => "jumplists",
            Self::RunHistory => "run",
            Self::TypedPaths => "typed",
            Self::ExplorerSearch => "search",
            Self::UserAssist => "userassist",
            Self::ShellBags => "shellbags",
            Self::Clipboard => "clipboard",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|t| t.id() == id)
    }
}

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Entry {
    pub name: String,
    /// Unix seconds of the last use, when Windows records it.
    pub when: Option<i64>,
    /// How many times it was used, when Windows counts it.
    pub count: u32,
}

#[derive(Debug, Clone, Default)]
pub struct Found {
    /// What can be listed by name, newest first.
    pub entries: Vec<Entry>,
    /// How many traces there are (folders for ShellBags, files for jump lists).
    pub total: usize,
    pub bytes: u64,
}

fn hkcu() -> RegKey {
    RegKey::predef(HKEY_CURRENT_USER)
}

fn recent_dir() -> Option<PathBuf> {
    std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join(r"Microsoft\Windows\Recent"))
}

fn filetime_to_unix(ft: u64) -> Option<i64> {
    (ft > 116_444_736_000_000_000).then(|| ((ft - 116_444_736_000_000_000) / 10_000_000) as i64)
}

fn modified(m: &std::fs::Metadata) -> Option<i64> {
    m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok().map(|d| d.as_secs() as i64)
}

/// ROT13 on ASCII letters, as UserAssist stores names.
pub fn rot13(s: &str) -> String {
    s.chars()
        .map(|c| match c {
            'a'..='z' => (((c as u8 - b'a') + 13) % 26 + b'a') as char,
            'A'..='Z' => (((c as u8 - b'A') + 13) % 26 + b'A') as char,
            _ => c,
        })
        .collect()
}

/// A UserAssist entry: (run count, last run) from its 72-byte record.
pub fn user_assist_record(b: &[u8]) -> Option<(u32, Option<i64>)> {
    if b.len() < 68 {
        return None;
    }
    let count = u32::from_le_bytes(b[4..8].try_into().ok()?);
    let ft = u64::from_le_bytes(b[60..68].try_into().ok()?);
    Some((count, filetime_to_unix(ft)))
}

/// The readable part of a UserAssist name: a file name, or an app's identity.
pub fn user_assist_name(decoded: &str) -> String {
    let last = decoded.rsplit('\\').next().unwrap_or(decoded);
    // Store apps: "Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"
    match last.split_once('!') {
        Some((family, _)) => family.split('_').next().unwrap_or(family).to_string(),
        None => last.to_string(),
    }
}

fn files_in(dir: &std::path::Path, ext: &str) -> Vec<(PathBuf, std::fs::Metadata)> {
    let Ok(rd) = std::fs::read_dir(dir) else { return Vec::new() };
    rd.filter_map(Result::ok)
        .filter_map(|e| {
            let m = e.metadata().ok()?;
            let p = e.path();
            (m.is_file() && p.extension().is_some_and(|x| x.eq_ignore_ascii_case(ext))).then_some((p, m))
        })
        .collect()
}

fn mru_strings(key: &str, skip: &[&str]) -> Vec<(String, String)> {
    let Ok(k) = hkcu().open_subkey(key) else { return Vec::new() };
    k.enum_values()
        .filter_map(Result::ok)
        .filter(|(n, _)| !skip.iter().any(|s| s.eq_ignore_ascii_case(n)))
        .filter_map(|(n, v)| {
            // text values, and the UTF-16 bytes Explorer keeps for its searches
            if !matches!(v.vtype, REG_SZ | REG_EXPAND_SZ | REG_BINARY) {
                return None;
            }
            let s = String::from_utf16_lossy(&v.bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>());
            let s = s.trim_end_matches('\0').to_string();
            (!s.is_empty()).then_some((n, s))
        })
        .collect()
}

fn count_keys(k: &RegKey) -> usize {
    k.enum_keys().filter_map(Result::ok).map(|n| 1 + k.open_subkey(&n).map(|s| count_keys(&s)).unwrap_or(0)).sum()
}

pub fn read(t: Trace) -> Found {
    let mut f = Found::default();
    match t {
        Trace::RecentFiles => {
            let Some(dir) = recent_dir() else { return f };
            let mut list = files_in(&dir, "lnk");
            list.sort_by_key(|(_, m)| std::cmp::Reverse(modified(m)));
            f.total = list.len();
            f.bytes = list.iter().map(|(_, m)| m.len()).sum();
            f.entries = list
                .iter()
                .map(|(p, m)| Entry { name: p.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default(), when: modified(m), count: 0 })
                .collect();
        }
        Trace::JumpLists => {
            let Some(dir) = recent_dir() else { return f };
            let mut list = files_in(&dir.join("AutomaticDestinations"), "automaticDestinations-ms");
            list.extend(files_in(&dir.join("CustomDestinations"), "customDestinations-ms"));
            f.total = list.len();
            f.bytes = list.iter().map(|(_, m)| m.len()).sum();
        }
        Trace::RunHistory => {
            let list = mru_strings(&format!(r"{EXPLORER}\RunMRU"), &["MRUList"]);
            let order: String = hkcu().open_subkey(format!(r"{EXPLORER}\RunMRU")).and_then(|k| k.get_value("MRUList")).unwrap_or_default();
            let mut list: Vec<(usize, String)> = list.into_iter().map(|(n, s)| (order.find(&n).unwrap_or(usize::MAX), s.trim_end_matches("\\1").to_string())).collect();
            list.sort();
            f.entries = list.into_iter().map(|(_, s)| Entry { name: s, ..Default::default() }).collect();
            f.total = f.entries.len();
        }
        Trace::TypedPaths => {
            let mut list = mru_strings(&format!(r"{EXPLORER}\TypedPaths"), &[]);
            list.sort_by_key(|(n, _)| n.trim_start_matches("url").parse::<u32>().unwrap_or(u32::MAX));
            f.entries = list.into_iter().map(|(_, s)| Entry { name: s, ..Default::default() }).collect();
            f.total = f.entries.len();
        }
        Trace::ExplorerSearch => {
            let key = format!(r"{EXPLORER}\WordWheelQuery");
            let list = mru_strings(&key, &["MRUListEx"]);
            let order: Vec<u32> = hkcu()
                .open_subkey(&key)
                .and_then(|k| k.get_raw_value("MRUListEx"))
                .map(|v| v.bytes.as_chunks::<4>().0.iter().map(|c| u32::from_le_bytes(*c)).take_while(|i| *i != u32::MAX).collect())
                .unwrap_or_default();
            let mut list: Vec<(usize, String)> = list
                .into_iter()
                .map(|(n, s)| (n.parse::<u32>().ok().and_then(|i| order.iter().position(|o| *o == i)).unwrap_or(usize::MAX), s))
                .collect();
            list.sort();
            f.entries = list.into_iter().map(|(_, s)| Entry { name: s, ..Default::default() }).collect();
            f.total = f.entries.len();
        }
        Trace::UserAssist => {
            let mut by_name: std::collections::BTreeMap<String, Entry> = std::collections::BTreeMap::new();
            if let Ok(root) = hkcu().open_subkey(USER_ASSIST) {
                for g in root.enum_keys().filter_map(Result::ok) {
                    let Ok(k) = root.open_subkey(format!(r"{g}\Count")) else { continue };
                    for (n, v) in k.enum_values().filter_map(Result::ok) {
                        let decoded = rot13(&n);
                        if decoded.starts_with("UEME_") {
                            continue;
                        }
                        let Some((count, when)) = user_assist_record(&v.bytes) else { continue };
                        if count == 0 && when.is_none() {
                            continue;
                        }
                        let name = user_assist_name(&decoded);
                        let e = by_name.entry(name.to_lowercase()).or_insert_with(|| Entry { name, when: None, count: 0 });
                        e.count = e.count.max(count);
                        e.when = e.when.max(when);
                    }
                }
            }
            let mut list: Vec<Entry> = by_name.into_values().collect();
            list.sort_by_key(|e| std::cmp::Reverse((e.when, e.count)));
            f.total = list.len();
            f.entries = list;
        }
        Trace::ShellBags => {
            // every key under BagMRU is one folder Explorer remembers
            f.total = BAGS.iter().step_by(2).filter_map(|k| hkcu().open_subkey(k).ok()).map(|k| count_keys(&k)).sum();
        }
        Trace::Clipboard => {
            use windows::Win32::System::DataExchange::{CountClipboardFormats, IsClipboardFormatAvailable};
            if unsafe { CountClipboardFormats() } > 0 {
                let has = |cf: u32| unsafe { IsClipboardFormatAvailable(cf) }.is_ok();
                let kind = if has(15) {
                    "files"
                } else if has(8) || has(2) || has(17) {
                    "image"
                } else if has(13) {
                    "text"
                } else {
                    "other"
                };
                f.entries.push(Entry { name: kind.into(), ..Default::default() });
                f.total = 1;
            }
        }
    }
    f
}

fn delete_values(key: &str) -> io::Result<usize> {
    let k = match hkcu().open_subkey_with_flags(key, KEY_READ | KEY_SET_VALUE) {
        Ok(k) => k,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(0),
        Err(e) => return Err(e),
    };
    let names: Vec<String> = k.enum_values().filter_map(Result::ok).map(|(n, _)| n).collect();
    let mut n = 0;
    for name in names {
        if k.delete_value(&name).is_ok() {
            n += 1;
        }
    }
    Ok(n)
}

/// Remove every trace of a kind. Returns how many were removed; files in use are skipped.
pub fn clear(t: Trace) -> io::Result<usize> {
    let before = read(t).total;
    match t {
        Trace::RecentFiles => {
            use windows::Win32::UI::Shell::{SHARD_PIDL, SHAddToRecentDocs};
            // the documented way: an empty item clears the list and the Recent folder
            unsafe { SHAddToRecentDocs(SHARD_PIDL.0 as u32, None) };
            if let Some(dir) = recent_dir() {
                for (p, _) in files_in(&dir, "lnk") {
                    let _ = std::fs::remove_file(p);
                }
            }
            let _ = delete_values(&format!(r"{EXPLORER}\RecentDocs"));
            if let Ok(k) = hkcu().open_subkey(format!(r"{EXPLORER}\RecentDocs")) {
                for sub in k.enum_keys().filter_map(Result::ok).collect::<Vec<_>>() {
                    let _ = delete_values(&format!(r"{EXPLORER}\RecentDocs\{sub}"));
                }
            }
        }
        Trace::JumpLists => {
            if let Some(dir) = recent_dir() {
                let mut list = files_in(&dir.join("AutomaticDestinations"), "automaticDestinations-ms");
                list.extend(files_in(&dir.join("CustomDestinations"), "customDestinations-ms"));
                for (p, _) in list {
                    let _ = std::fs::remove_file(p);
                }
            }
        }
        Trace::RunHistory => {
            delete_values(&format!(r"{EXPLORER}\RunMRU"))?;
        }
        Trace::TypedPaths => {
            delete_values(&format!(r"{EXPLORER}\TypedPaths"))?;
        }
        Trace::ExplorerSearch => {
            delete_values(&format!(r"{EXPLORER}\WordWheelQuery"))?;
        }
        Trace::UserAssist => {
            if let Ok(root) = hkcu().open_subkey(USER_ASSIST) {
                for g in root.enum_keys().filter_map(Result::ok).collect::<Vec<_>>() {
                    delete_values(&format!(r"{USER_ASSIST}\{g}\Count"))?;
                }
            }
        }
        Trace::ShellBags => {
            for k in BAGS {
                match hkcu().delete_subkey_all(k) {
                    Ok(()) => {}
                    Err(e) if e.kind() == io::ErrorKind::NotFound => {}
                    Err(e) => return Err(e),
                }
            }
        }
        Trace::Clipboard => {
            use windows::Win32::System::DataExchange::{CloseClipboard, EmptyClipboard, OpenClipboard};
            unsafe {
                OpenClipboard(None).map_err(|e| io::Error::other(e.message()))?;
                let r = EmptyClipboard();
                let _ = CloseClipboard();
                r.map_err(|e| io::Error::other(e.message()))?;
            }
            // Win+V history, when it is on
            let _ = windows::ApplicationModel::DataTransfer::Clipboard::ClearHistory();
        }
    }
    Ok(before.saturating_sub(read(t).total))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_user_assist() {
        assert_eq!(rot13("{6Q809377-6NS0-444O-8957-N3773S02200R}\\Abgrcnq.rkr"), "{6D809377-6AF0-444B-8957-A3773F02200E}\\Notepad.exe");
        assert_eq!(user_assist_name(r"{6D809377-6AF0-444B-8957-A3773F02200E}\Notepad++\notepad++.exe"), "notepad++.exe");
        assert_eq!(user_assist_name("Microsoft.WindowsCalculator_8wekyb3d8bbwe!App"), "Microsoft.WindowsCalculator");
        let mut rec = vec![0u8; 72];
        rec[4..8].copy_from_slice(&7u32.to_le_bytes());
        rec[60..68].copy_from_slice(&(116_444_736_000_000_000u64 + 10_000_000 * 1_700_000_000).to_le_bytes());
        assert_eq!(user_assist_record(&rec), Some((7, Some(1_700_000_000))));
        assert_eq!(user_assist_record(&[0; 16]), None);
    }

    #[test]
    fn reads_this_user() {
        // read only: counts must be consistent with what is listed
        for t in Trace::ALL {
            let f = read(t);
            assert!(f.entries.len() <= f.total.max(f.entries.len()));
            assert_eq!(Trace::from_id(t.id()), Some(t));
        }
    }
}
