//! Drives Explorer shows, and programs Windows is told not to start.

use rwm_core::Hive;
use rwm_core::policy::{EXPLORER_POLICIES, IFEO};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DriveKind {
    Fixed,
    Removable,
    Network,
    Optical,
    Other,
}

#[derive(Debug, Clone)]
pub struct Drive {
    pub letter: char,
    pub label: String,
    pub kind: DriveKind,
    pub total: u64,
    pub free: u64,
    /// The drive Windows runs from.
    pub system: bool,
}

/// The bit of a drive letter in `NoDrives` and `NoViewOnDrive` (A = 1).
pub fn bit(letter: char) -> u32 {
    let l = letter.to_ascii_uppercase();
    if l.is_ascii_uppercase() { 1 << (l as u8 - b'A') } else { 0 }
}

pub fn system_letter() -> char {
    std::env::var("SystemDrive").ok().and_then(|s| s.chars().next()).map(|c| c.to_ascii_uppercase()).unwrap_or('C')
}

/// Drives present now.
pub fn drives() -> Vec<Drive> {
    let mask = unsafe { GetLogicalDrives() };
    let sys = system_letter();
    let mut out = Vec::new();
    for i in 0..26u8 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let letter = (b'A' + i) as char;
        let root: Vec<u16> = format!("{letter}:\\").encode_utf16().chain(Some(0)).collect();
        let kind = match unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) } {
            2 => DriveKind::Removable,
            3 => DriveKind::Fixed,
            4 => DriveKind::Network,
            5 => DriveKind::Optical,
            _ => DriveKind::Other,
        };
        let (mut label, mut total, mut free) = (String::new(), 0u64, 0u64);
        // network and disc drives can be slow to answer: their letter is enough
        if matches!(kind, DriveKind::Fixed | DriveKind::Removable) {
            let mut buf = [0u16; 261];
            if unsafe { GetVolumeInformationW(PCWSTR(root.as_ptr()), Some(&mut buf), None, None, None, None) }.is_ok() {
                label = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]);
            }
            let mut avail = 0u64;
            let _ = unsafe { GetDiskFreeSpaceExW(PCWSTR(root.as_ptr()), Some(&mut avail), Some(&mut total), Some(&mut free)) };
        }
        out.push(Drive { letter, label, kind, total, free, system: letter == sys });
    }
    out
}

/// `NoDrives` and `NoViewOnDrive` of a hive (0 when absent).
pub fn drive_policy(hive: Hive) -> (u32, u32) {
    let read = |v: &str| match crate::registry::read(&drive_target(hive, v)) {
        Ok(Some(rwm_core::RegData::Dword(d))) => d,
        _ => 0,
    };
    (read("NoDrives"), read("NoViewOnDrive"))
}

pub fn drive_target(hive: Hive, value: &str) -> rwm_core::RegTarget {
    rwm_core::RegTarget { hive, key: EXPLORER_POLICIES.into(), value: value.into() }
}

/// Program names with a `Debugger` in Image File Execution Options, and that debugger.
pub fn blocked() -> Vec<(String, String)> {
    let mut out = Vec::new();
    for name in crate::registry::subkeys(Hive::LocalMachine, IFEO).unwrap_or_default() {
        let t = rwm_core::RegTarget { hive: Hive::LocalMachine, key: format!(r"{IFEO}\{name}"), value: "Debugger".into() };
        if let Ok(Some(rwm_core::RegData::Sz(d) | rwm_core::RegData::ExpandSz(d))) = crate::registry::read(&t)
            && !d.trim().is_empty()
        {
            out.push((name.to_ascii_lowercase(), d));
        }
    }
    out.sort();
    out
}

/// Tell Explorer and other programs that policies changed, so they read them again.
pub fn notify_policy_change() {
    use windows::Win32::Foundation::{LPARAM, WPARAM};
    use windows::Win32::UI::WindowsAndMessaging::{HWND_BROADCAST, SMTO_ABORTIFHUNG, SendMessageTimeoutW, WM_SETTINGCHANGE};
    let area: Vec<u16> = "Policy".encode_utf16().chain(Some(0)).collect();
    unsafe {
        let _ = SendMessageTimeoutW(HWND_BROADCAST, WM_SETTINGCHANGE, WPARAM(0), LPARAM(area.as_ptr() as isize), SMTO_ABORTIFHUNG, 2000, None);
    }
}

/// A stop message in Arabic reading order (right to left).
pub fn stop_message(title: &str, text: &str) {
    use windows::Win32::UI::WindowsAndMessaging::{MB_ICONSTOP, MB_OK, MB_RIGHT, MB_RTLREADING, MB_SETFOREGROUND, MessageBoxW};
    let (t, m): (Vec<u16>, Vec<u16>) = (title.encode_utf16().chain(Some(0)).collect(), text.encode_utf16().chain(Some(0)).collect());
    unsafe {
        MessageBoxW(None, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_OK | MB_ICONSTOP | MB_RTLREADING | MB_RIGHT | MB_SETFOREGROUND);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn drive_bits() {
        assert_eq!(bit('A'), 1);
        assert_eq!(bit('c'), 4);
        assert_eq!(bit('Z'), 1 << 25);
        assert_eq!(bit('1'), 0);
    }

    #[test]
    fn reads_this_machine() {
        let d = drives();
        assert!(d.iter().any(|d| d.system), "{d:?}");
        let _ = blocked();
        let _ = drive_policy(Hive::CurrentUser);
    }
}
