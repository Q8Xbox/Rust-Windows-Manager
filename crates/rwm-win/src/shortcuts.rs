//! Shortcut files in the shell folders the app manages: the Start menu, Send to and the
//! Win+X menu. A file is addressed like a registry value (`Hive::File`: key = folder,
//! value = file name) and written as its exact bytes, so removing one is journaled and
//! undone like any other change.
//!
//! Hidden Win+X and Send to entries are moved to the app's own folder
//! (`%LOCALAPPDATA%\RustWindowsManager\hidden`) rather than deleted, so they stay listed
//! and can be shown again with one switch.

use rwm_core::policy::ShellFolder;
use rwm_core::{Hive, RegData, RegTarget};
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

fn path_of(t: &RegTarget) -> PathBuf {
    Path::new(&t.key).join(&t.value)
}

/// The file's bytes; `None` when there is no such file.
pub fn read(t: &RegTarget) -> io::Result<Option<RegData>> {
    match fs::read(path_of(t)) {
        Ok(b) => Ok(Some(RegData::Binary(b))),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

/// Create (`Some(Binary)`) or delete (`None`) the file and return what was there before.
/// Folders are created as needed; a Start menu or hidden-entries folder that a delete
/// leaves empty is removed too.
pub fn write(t: &RegTarget, data: Option<&RegData>) -> io::Result<Option<RegData>> {
    let Some(folder) = rwm_core::policy::shell_folder_of(t) else {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{t} is not a shortcut the app manages")));
    };
    let path = path_of(t);
    let before = read(t)?;
    match data {
        Some(RegData::Binary(b)) => {
            fs::create_dir_all(&t.key)?;
            let tmp = Path::new(&t.key).join(format!("{}.rwm-tmp", t.value));
            fs::write(&tmp, b)?;
            if let Err(e) = fs::rename(&tmp, &path) {
                let _ = fs::remove_file(&tmp);
                return Err(e);
            }
        }
        Some(_) => return Err(io::Error::new(io::ErrorKind::InvalidInput, "a shortcut is written as its bytes")),
        None if before.is_some() => {
            if let Ok(meta) = fs::metadata(&path)
                && meta.permissions().readonly()
            {
                let mut p = meta.permissions();
                #[allow(clippy::permissions_set_readonly_false)]
                p.set_readonly(false);
                fs::set_permissions(&path, p)?;
            }
            fs::remove_file(&path)?;
            prune(folder, Path::new(&t.key));
        }
        None => {}
    }
    Ok(before)
}

/// Remove folders a delete left empty, up to the shell folder itself (which stays).
fn prune(folder: ShellFolder, dir: &Path) {
    if !matches!(folder, ShellFolder::UserPrograms | ShellFolder::CommonPrograms | ShellFolder::Hidden) {
        return;
    }
    let Some(base) = folder.path() else { return };
    let mut d = dir.to_path_buf();
    while rwm_core::reg::path_within(&d.to_string_lossy(), &base) && !d.to_string_lossy().trim_end_matches('\\').eq_ignore_ascii_case(base.trim_end_matches('\\')) {
        if fs::remove_dir(&d).is_err() {
            break; // not empty
        }
        if !d.pop() {
            break;
        }
    }
}

// ------------------------------------------------------------------ reading a shortcut

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Link {
    /// The program or folder it opens, environment variables expanded; empty for a
    /// shell item (Control Panel and the like).
    pub target: String,
    pub args: String,
    /// "Run as administrator" is ticked.
    pub run_as: bool,
    /// An installer-advertised shortcut: Windows Installer resolves it, not the path.
    pub advertised: bool,
}

/// Target and flags of a `.lnk` file, through the shell's own link reader.
pub fn link(path: &Path, bytes: &[u8]) -> Option<Link> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, IPersistFile, STGM_READ};
    use windows::Win32::UI::Shell::{IShellLinkW, SLGP_RAWPATH, ShellLink};
    use windows::core::{Interface, PCWSTR};

    // header: "L" + size 0x4C, then LinkFlags at offset 20
    if bytes.len() < 0x4C || bytes[0] != 0x4C {
        return None;
    }
    let flags = u32::from_le_bytes([bytes[20], bytes[21], bytes[22], bytes[23]]);
    let mut out = Link { run_as: flags & 0x2000 != 0, advertised: flags & 0x1000 != 0, ..Default::default() };
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let sl: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.ok()?;
    let pf: IPersistFile = sl.cast().ok()?;
    let w = crate::process::wide(path);
    unsafe { pf.Load(PCWSTR(w.as_ptr()), STGM_READ) }.ok()?;
    let text = |buf: &[u16]| String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]);
    let mut buf = vec![0u16; 1024];
    if unsafe { sl.GetPath(&mut buf, std::ptr::null_mut(), SLGP_RAWPATH.0 as u32) }.is_ok() {
        out.target = crate::startup::expand(&text(&buf));
    }
    let mut buf = vec![0u16; 2048];
    if unsafe { sl.GetArguments(&mut buf) }.is_ok() {
        out.args = text(&buf);
    }
    Some(out)
}

/// The bytes of a new shortcut to `target` (with `args`), as the shell writes them.
/// Built in a temporary file, which is removed again.
pub fn new_link(target: &Path, args: &str) -> io::Result<Vec<u8>> {
    use windows::Win32::System::Com::{CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, IPersistFile};
    use windows::Win32::UI::Shell::{IShellLinkW, ShellLink};
    use windows::core::{HSTRING, Interface};
    let err = |e: windows::core::Error| io::Error::other(e.message());
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let sl: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }.map_err(err)?;
    unsafe {
        sl.SetPath(&HSTRING::from(target.as_os_str())).map_err(err)?;
        sl.SetArguments(&HSTRING::from(args)).map_err(err)?;
    }
    let tmp = std::env::temp_dir().join(format!("rwm-{}-{:x}.lnk", std::process::id(), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos()));
    let pf: IPersistFile = sl.cast().map_err(err)?;
    unsafe { pf.Save(&HSTRING::from(tmp.as_os_str()), true) }.map_err(err)?;
    let bytes = fs::read(&tmp);
    let _ = fs::remove_file(&tmp);
    bytes
}

/// `[LocalizedFileNames]` of a folder's desktop.ini: file name (lower case) → shown name.
fn localized_names(dir: &Path) -> HashMap<String, String> {
    let mut out = HashMap::new();
    let Ok(raw) = fs::read(dir.join("desktop.ini")) else { return out };
    let text = if raw.starts_with(&[0xFF, 0xFE]) {
        let w: Vec<u16> = raw[2..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        String::from_utf16_lossy(&w)
    } else {
        String::from_utf8_lossy(&raw).into_owned()
    };
    let mut section = false;
    for line in text.lines() {
        let l = line.trim();
        if l.starts_with('[') {
            section = l.eq_ignore_ascii_case("[LocalizedFileNames]");
            continue;
        }
        if section && let Some((name, value)) = l.split_once('=') {
            let shown = if value.trim().starts_with('@') { crate::tasks::indirect(value.trim()) } else { value.trim().to_string() };
            if !shown.is_empty() {
                out.insert(name.trim().to_lowercase(), shown);
            }
        }
    }
    out
}

/// The name Explorer shows: desktop.ini's localized name, else the file name without its
/// extension (and, in Win+X, without the "01 - " ordering prefix).
fn shown_name(names: &HashMap<String, String>, file: &str, strip_order: bool) -> String {
    if let Some(n) = names.get(&file.to_lowercase()) {
        return n.clone();
    }
    let stem = file.rsplit_once('.').map(|(s, _)| s).unwrap_or(file);
    match stem.split_once(" - ") {
        Some((order, rest)) if strip_order && order.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') => rest.to_string(),
        _ => stem.to_string(),
    }
}

fn is_shortcut_name(name: &str) -> bool {
    name.rsplit_once('.').is_some_and(|(_, e)| rwm_core::policy::SHORTCUT_EXTENSIONS.iter().any(|x| x.eq_ignore_ascii_case(e)))
}

/// Shortcut files directly in `dir`, sorted by name.
fn files_in(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out: Vec<(String, Vec<u8>)> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_file()))
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().into_owned();
            if !is_shortcut_name(&name) {
                return None;
            }
            let bytes = fs::read(e.path()).ok()?;
            (bytes.len() <= rwm_core::policy::MAX_SHORTCUT_BYTES).then_some((name, bytes))
        })
        .collect();
    out.sort_by_key(|(n, _)| n.to_lowercase());
    out
}

fn file_target(dir: &Path, name: &str) -> RegTarget {
    RegTarget { hive: Hive::File, key: dir.to_string_lossy().into_owned(), value: name.to_string() }
}

// ------------------------------------------------------------------ Win+X and Send to

/// An entry of the Win+X or Send to menu, shown or hidden by the app.
#[derive(Debug, Clone)]
pub struct MenuFile {
    pub name: String,
    pub title: String,
    /// Win+X group number (1 is at the bottom of the menu); 0 for Send to.
    pub group: u32,
    pub link: Option<Link>,
    pub shown: bool,
    /// Where it shows, and where it waits while hidden.
    pub home: RegTarget,
    pub hidden_at: RegTarget,
    pub bytes: Vec<u8>,
}

fn menu_files(home_dir: &Path, hidden_dir: &Path, group: u32, strip_order: bool, out: &mut Vec<MenuFile>) {
    let names = localized_names(home_dir);
    let shown = files_in(home_dir);
    let hidden = files_in(hidden_dir);
    for (is_shown, list) in [(true, shown.clone()), (false, hidden)] {
        for (name, bytes) in list {
            if !is_shown && shown.iter().any(|(n, _)| n.eq_ignore_ascii_case(&name)) {
                continue; // Windows put it back: the shown one wins
            }
            let path = if is_shown { home_dir.join(&name) } else { hidden_dir.join(&name) };
            let link = if name.to_lowercase().ends_with(".lnk") { link(&path, &bytes) } else { None };
            out.push(MenuFile {
                title: shown_name(&names, &name, strip_order),
                group,
                link,
                shown: is_shown,
                home: file_target(home_dir, &name),
                hidden_at: file_target(hidden_dir, &name),
                bytes,
                name,
            });
        }
    }
}

/// The Win+X menu, top group first, each group in menu order.
pub fn winx() -> Vec<MenuFile> {
    let (Some(base), Some(hidden)) = (ShellFolder::WinX.path(), ShellFolder::Hidden.path()) else { return Vec::new() };
    let base = PathBuf::from(base);
    let mut groups: Vec<u32> = Vec::new();
    for dir in [base.clone(), Path::new(&hidden).join("winx")] {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            let n = e.file_name().to_string_lossy().to_lowercase();
            if let Some(g) = n.strip_prefix("group").and_then(|d| d.parse::<u32>().ok())
                && !groups.contains(&g)
            {
                groups.push(g);
            }
        }
    }
    groups.sort_unstable_by(|a, b| b.cmp(a));
    let mut out = Vec::new();
    for g in groups {
        let name = format!("Group{g}");
        menu_files(&base.join(&name), &Path::new(&hidden).join("winx").join(&name), g, true, &mut out);
    }
    out
}

/// The Send to menu (the drives Windows adds by itself are not files and not listed).
pub fn send_to() -> Vec<MenuFile> {
    let (Some(base), Some(hidden)) = (ShellFolder::SendTo.path(), ShellFolder::Hidden.path()) else { return Vec::new() };
    let mut out = Vec::new();
    menu_files(Path::new(&base), &Path::new(&hidden).join("sendto"), 0, false, &mut out);
    out.sort_by_key(|f| f.title.to_lowercase());
    out
}

// ------------------------------------------------------------------ Start menu

#[derive(Debug, Clone)]
pub struct StartShortcut {
    pub file: RegTarget,
    /// Shared by every user (removing it needs administrator rights).
    pub common: bool,
    /// The folder inside Programs ("" at the top).
    pub folder: String,
    pub title: String,
    pub link: Option<Link>,
    /// The program it opens is gone.
    pub broken: bool,
    /// Another shortcut opens the same program with the same arguments.
    pub duplicate: bool,
    pub bytes: Vec<u8>,
}

fn walk(base: &Path, dir: &Path, depth: usize, common: bool, out: &mut Vec<StartShortcut>) {
    if depth > 8 {
        return;
    }
    let names = localized_names(dir);
    let folder = dir.strip_prefix(base).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    for (name, bytes) in files_in(dir) {
        let link = if name.to_lowercase().ends_with(".lnk") { link(&dir.join(&name), &bytes) } else { None };
        let broken = link.as_ref().is_some_and(|l| {
            !l.advertised && !l.target.is_empty() && crate::files::is_fixed_drive(&l.target) && !Path::new(&l.target).exists()
        });
        out.push(StartShortcut {
            file: file_target(dir, &name),
            common,
            folder: folder.clone(),
            title: shown_name(&names, &name, false),
            link,
            broken,
            duplicate: false,
            bytes,
        });
    }
    for e in fs::read_dir(dir).into_iter().flatten().flatten() {
        // real folders only: never follow a junction out of the Start menu
        if e.file_type().is_ok_and(|t| t.is_dir() && !t.is_symlink()) {
            walk(base, &e.path(), depth + 1, common, out);
        }
    }
}

/// Every shortcut in both Start menus, with broken and duplicate ones marked.
pub fn start_menu() -> Vec<StartShortcut> {
    let mut out = Vec::new();
    for (folder, common) in [(ShellFolder::UserPrograms, false), (ShellFolder::CommonPrograms, true)] {
        if let Some(p) = folder.path() {
            let base = PathBuf::from(p);
            walk(&base, &base, 0, common, &mut out);
        }
    }
    let mut seen: HashMap<(String, String), usize> = HashMap::new();
    for s in &out {
        if let Some(l) = s.link.as_ref().filter(|l| !l.target.is_empty() && !l.advertised) {
            *seen.entry((l.target.to_lowercase(), l.args.trim().to_lowercase())).or_default() += 1;
        }
    }
    for s in &mut out {
        if let Some(l) = s.link.as_ref().filter(|l| !l.target.is_empty() && !l.advertised) {
            s.duplicate = seen.get(&(l.target.to_lowercase(), l.args.trim().to_lowercase())).is_some_and(|&n| n > 1);
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names() {
        let mut m = HashMap::new();
        m.insert("1 - run.lnk".to_string(), "Run".to_string());
        assert_eq!(shown_name(&m, "1 - Run.lnk", true), "Run");
        assert_eq!(shown_name(&m, "04-1 - NetworkStatus.lnk", true), "NetworkStatus");
        assert_eq!(shown_name(&m, "Media Player Classic.lnk", false), "Media Player Classic");
        assert_eq!(shown_name(&m, "A - B.lnk", false), "A - B", "only Win+X names carry an order");
    }

    #[test]
    fn writes_and_restores_a_shortcut_byte_for_byte() {
        let hidden = ShellFolder::Hidden.path().unwrap();
        let t = RegTarget { hive: Hive::File, key: format!(r"{hidden}\sendto"), value: format!("rwm-test-{}.lnk", std::process::id()) };
        let bytes = RegData::Binary(vec![0x4C, 0, 0, 0, 1, 2, 3]);
        assert_eq!(write(&t, Some(&bytes)).unwrap(), None);
        assert_eq!(read(&t).unwrap().as_ref(), Some(&bytes));
        assert_eq!(write(&t, None).unwrap().as_ref(), Some(&bytes));
        assert_eq!(read(&t).unwrap(), None);
        let outside = RegTarget { key: std::env::temp_dir().to_string_lossy().into_owned(), ..t.clone() };
        assert!(write(&outside, Some(&bytes)).is_err(), "only the managed folders");
    }

    #[test]
    fn reads_the_shell_folders_of_this_machine() {
        let w = winx();
        assert!(w.iter().all(|f| rwm_core::policy::classify(&f.home).is_some() && rwm_core::policy::classify(&f.hidden_at).is_some()));
        let s = start_menu();
        assert!(!s.is_empty());
        assert!(s.iter().all(|f| rwm_core::policy::classify(&f.file).is_some()), "every Start menu shortcut is manageable");
        assert!(s.iter().any(|f| f.link.as_ref().is_some_and(|l| !l.target.is_empty())), "targets are read");
        for f in send_to() {
            assert!(!f.title.is_empty());
        }
    }

    #[test]
    fn writes_a_shortcut_the_shell_reads_back() {
        let exe = std::path::PathBuf::from(std::env::var("SystemRoot").unwrap()).join(r"System32\notepad.exe");
        let bytes = new_link(&exe, "/a").unwrap();
        let dir = std::env::temp_dir();
        let p = dir.join(format!("rwm-read-{}.lnk", std::process::id()));
        fs::write(&p, &bytes).unwrap();
        let l = link(&p, &bytes).unwrap();
        fs::remove_file(&p).unwrap();
        assert!(l.target.eq_ignore_ascii_case(&exe.to_string_lossy()), "{l:?}");
        assert_eq!(l.args, "/a");
        assert!(!l.run_as && !l.advertised);
    }
}
