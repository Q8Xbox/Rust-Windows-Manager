//! Installing for the current user: shortcuts, the entry under Settings > Apps
//! (HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall), and plain Yes/No questions.
//! Nothing here needs administrator rights.

use std::io;
use std::path::{Path, PathBuf};
use windows::core::{HSTRING, Interface, PCWSTR};
use winreg::RegKey;
use winreg::enums::{HKEY_CURRENT_USER, KEY_READ, KEY_WRITE};

const UNINSTALL: &str = r"Software\Microsoft\Windows\CurrentVersion\Uninstall";

/// A value of the uninstall entry.
pub enum Value {
    Text(String),
    Number(u32),
}

/// Create (or replace) the entry `key` under Settings > Apps for this user.
pub fn set_uninstall_entry(key: &str, values: &[(&str, Value)]) -> io::Result<()> {
    let (k, _) = RegKey::predef(HKEY_CURRENT_USER).create_subkey(format!(r"{UNINSTALL}\{key}"))?;
    for (name, v) in values {
        match v {
            Value::Text(s) => k.set_value(name, s)?,
            Value::Number(n) => k.set_value(name, n)?,
        }
    }
    Ok(())
}

/// A text value of the entry, when it exists.
pub fn uninstall_value(key: &str, name: &str) -> Option<String> {
    RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(format!(r"{UNINSTALL}\{key}"), KEY_READ).ok()?.get_value(name).ok()
}

/// Update some values of an entry that exists; does nothing when it does not.
pub fn update_uninstall_entry(key: &str, values: &[(&str, Value)]) -> io::Result<()> {
    let Ok(k) = RegKey::predef(HKEY_CURRENT_USER).open_subkey_with_flags(format!(r"{UNINSTALL}\{key}"), KEY_READ | KEY_WRITE) else {
        return Ok(());
    };
    for (name, v) in values {
        match v {
            Value::Text(s) => k.set_value(name, s)?,
            Value::Number(n) => k.set_value(name, n)?,
        }
    }
    Ok(())
}

pub fn remove_uninstall_entry(key: &str) -> io::Result<()> {
    match RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(format!(r"{UNINSTALL}\{key}")) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// This user's Start menu "Programs" folder and desktop.
pub fn start_menu_programs() -> Option<PathBuf> {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Programs)
}

pub fn desktop() -> Option<PathBuf> {
    known_folder(&windows::Win32::UI::Shell::FOLDERID_Desktop)
}

fn known_folder(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{KF_FLAG_CREATE, SHGetKnownFolderPath};
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_CREATE, None).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Write a shortcut file that opens `target`.
pub fn create_shortcut(lnk: &Path, target: &Path, description: &str) -> io::Result<()> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    let err = |e: windows::core::Error| io::Error::other(e.message());
    if let Some(dir) = lnk.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let sl: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.map_err(err)?;
    unsafe {
        sl.SetPath(&HSTRING::from(target.as_os_str())).map_err(err)?;
        if let Some(dir) = target.parent() {
            sl.SetWorkingDirectory(&HSTRING::from(dir.as_os_str())).map_err(err)?;
        }
        sl.SetIconLocation(&HSTRING::from(target.as_os_str()), 0).map_err(err)?;
        sl.SetDescription(&HSTRING::from(description)).map_err(err)?;
    }
    let pf: IPersistFile = sl.cast().map_err(err)?;
    unsafe { pf.Save(&HSTRING::from(lnk.as_os_str()), true) }.map_err(err)
}

/// Remove a shortcut only when it opens `target` (a shortcut of the same name made by
/// something else is left alone).
pub fn remove_shortcut_to(lnk: &Path, target: &Path) -> bool {
    let Ok(bytes) = std::fs::read(lnk) else { return false };
    let Some(l) = crate::shortcuts::link(lnk, &bytes) else { return false };
    if same_path(Path::new(&l.target), target) { std::fs::remove_file(lnk).is_ok() } else { false }
}

pub fn same_path(a: &Path, b: &Path) -> bool {
    let norm = |p: &Path| {
        let s = std::fs::canonicalize(p).unwrap_or_else(|_| p.to_path_buf()).to_string_lossy().to_lowercase();
        s.strip_prefix(r"\\?\").unwrap_or(&s).trim_end_matches('\\').to_string()
    };
    norm(a) == norm(b)
}

/// The full path of a running process's executable.
pub fn image_path(pid: u32) -> Option<PathBuf> {
    use windows::Win32::Foundation::CloseHandle;
    use windows::Win32::System::Threading::{OpenProcess, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW};
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let mut buf = vec![0u16; 1024];
        let mut len = buf.len() as u32;
        let r = QueryFullProcessImageNameW(h, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len);
        let _ = CloseHandle(h);
        r.ok()?;
        Some(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

/// Right-to-left reading order for a message box whose text is Arabic; none for English.
pub fn reading_order(text: &str) -> windows::Win32::UI::WindowsAndMessaging::MESSAGEBOX_STYLE {
    use windows::Win32::UI::WindowsAndMessaging::{MB_RIGHT, MB_RTLREADING, MESSAGEBOX_STYLE};
    if text.chars().any(|c| ('\u{0600}'..='\u{06FF}').contains(&c)) { MB_RTLREADING | MB_RIGHT } else { MESSAGEBOX_STYLE(0) }
}

/// A Yes/No question in a message box (right to left for Arabic). "No" is the default button.
pub fn ask(title: &str, text: &str) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let (t, m) = (HSTRING::from(title), HSTRING::from(text));
    let r = unsafe { MessageBoxW(None, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2 | reading_order(text) | MB_SETFOREGROUND) };
    r == IDYES
}

/// A message with an OK button; `warn` shows the warning icon.
pub fn tell(title: &str, text: &str, warn: bool) {
    use windows::Win32::UI::WindowsAndMessaging::*;
    let (t, m) = (HSTRING::from(title), HSTRING::from(text));
    let icon = if warn { MB_ICONWARNING } else { MB_ICONINFORMATION };
    unsafe {
        MessageBoxW(None, PCWSTR(m.as_ptr()), PCWSTR(t.as_ptr()), MB_OK | icon | reading_order(text) | MB_SETFOREGROUND);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_the_special_folders() {
        assert!(start_menu_programs().is_some_and(|p| p.to_string_lossy().to_lowercase().contains("programs")));
        assert!(desktop().is_some());
    }

    #[test]
    fn shortcuts_round_trip_and_are_removed_only_when_ours() {
        let dir = std::env::temp_dir().join(format!("rwm-install-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let target = dir.join("app.exe");
        std::fs::write(&target, b"x").unwrap();
        let lnk = dir.join("App.lnk");
        create_shortcut(&lnk, &target, "test").unwrap();
        assert!(!remove_shortcut_to(&lnk, &dir.join("other.exe")));
        assert!(lnk.exists());
        assert!(remove_shortcut_to(&lnk, &target));
        assert!(!lnk.exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn reads_own_image_path() {
        let me = image_path(std::process::id()).unwrap();
        assert!(same_path(&me, &std::env::current_exe().unwrap()));
    }
}
