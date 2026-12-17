//! Installed desktop programs (the "Uninstall" registry keys), running their own
//! uninstaller, and finding the folders an uninstaller left behind.

use crate::registry;
use rwm_core::reg::{Hive, RegData};
use std::collections::HashMap;
use std::io;
use std::path::{Path, PathBuf};

const UNINSTALL: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Uninstall";
const UNINSTALL_32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Uninstall";

#[derive(Debug, Clone, PartialEq)]
pub struct App {
    pub hive: Hive,
    /// Full key path under the hive.
    pub key: String,
    pub name: String,
    pub version: String,
    pub publisher: String,
    /// "20261216"
    pub install_date: String,
    /// Bytes, as the installer estimated them.
    pub size: u64,
    pub location: Option<PathBuf>,
    pub uninstall: String,
    /// Windows Installer product code, e.g. "{…}".
    pub msi: Option<String>,
}

impl App {
    /// Stable id for the UI.
    pub fn id(&self) -> String {
        format!("{:?}\\{}", self.hive, self.key)
    }

    /// Installed for every user (removing it usually needs administrator rights).
    pub fn for_all_users(&self) -> bool {
        self.hive == Hive::LocalMachine
    }

    /// Its registration is still there.
    pub fn still_installed(&self) -> bool {
        registry::values(self.hive, &self.key).is_ok_and(|v| !v.is_empty())
    }
}

fn text(v: &[(String, RegData)], name: &str) -> String {
    v.iter()
        .find(|(n, _)| n.eq_ignore_ascii_case(name))
        .map(|(_, d)| match d {
            RegData::Sz(s) | RegData::ExpandSz(s) => s.trim().trim_matches('\0').to_string(),
            RegData::Dword(n) => n.to_string(),
            _ => String::new(),
        })
        .unwrap_or_default()
}

fn dword(v: &[(String, RegData)], name: &str) -> Option<u32> {
    v.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).and_then(|(_, d)| match d {
        RegData::Dword(n) => Some(*n),
        _ => None,
    })
}

fn is_guid(s: &str) -> bool {
    s.len() == 38 && s.starts_with('{') && s.ends_with('}')
}

/// Programs that show in "Installed apps": named, not a system component, not an update
/// of another program, and with a way to uninstall them.
pub fn list() -> Vec<App> {
    let mut out: Vec<App> = Vec::new();
    for (hive, root) in [(Hive::LocalMachine, UNINSTALL), (Hive::LocalMachine, UNINSTALL_32), (Hive::CurrentUser, UNINSTALL)] {
        for sub in registry::subkeys(hive, root).unwrap_or_default() {
            let key = format!("{root}\\{sub}");
            let v = registry::values(hive, &key).unwrap_or_default();
            let name = text(&v, "DisplayName");
            let release = text(&v, "ReleaseType").to_lowercase();
            if name.is_empty()
                || dword(&v, "SystemComponent") == Some(1)
                || !text(&v, "ParentKeyName").is_empty()
                || ["update", "hotfix", "security update", "service pack"].contains(&release.as_str())
            {
                continue;
            }
            let msi = (dword(&v, "WindowsInstaller") == Some(1) && is_guid(&sub)).then(|| sub.clone());
            let uninstall = text(&v, "UninstallString");
            if uninstall.is_empty() && msi.is_none() {
                continue;
            }
            let location = Some(text(&v, "InstallLocation"))
                .filter(|s| !s.is_empty())
                .map(|s| PathBuf::from(crate::startup::expand(s.trim_matches('"'))));
            out.push(App {
                hive,
                key,
                name,
                version: text(&v, "DisplayVersion"),
                publisher: text(&v, "Publisher"),
                install_date: text(&v, "InstallDate"),
                size: dword(&v, "EstimatedSize").map(|kb| kb as u64 * 1024).unwrap_or(0),
                location,
                uninstall,
                msi,
            });
        }
    }
    // the same program registered twice (e.g. both views of the registry)
    let mut seen = HashMap::new();
    out.retain(|a| seen.insert((a.name.to_lowercase(), a.version.clone()), ()).is_none());
    out.sort_by_key(|a| a.name.to_lowercase());
    out
}

/// Program and arguments of an uninstall command line.
pub fn split_command(cmd: &str) -> (String, String) {
    let cmd = cmd.trim();
    if let Some(rest) = cmd.strip_prefix('"')
        && let Some(end) = rest.find('"')
    {
        return (crate::startup::expand(&rest[..end]), rest[end + 1..].trim().to_string());
    }
    let lower = cmd.to_ascii_lowercase();
    if let Some(i) = lower.find(".exe") {
        let end = i + 4;
        return (crate::startup::expand(&cmd[..end]), cmd[end..].trim().to_string());
    }
    match cmd.split_once(' ') {
        Some((a, b)) => (crate::startup::expand(a), b.trim().to_string()),
        None => (crate::startup::expand(cmd), String::new()),
    }
}

/// The command that removes `app`. Windows Installer packages run `msiexec /x`
/// (their registered command is often `/i`, which opens the repair screen instead).
pub fn uninstall_command(app: &App) -> (PathBuf, String) {
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    if let Some(code) = &app.msi {
        return (PathBuf::from(format!(r"{sys}\System32\msiexec.exe")), format!("/x{code}"));
    }
    let (exe, args) = split_command(&app.uninstall);
    if Path::new(&exe).file_name().is_some_and(|n| n.eq_ignore_ascii_case("msiexec.exe") || n.eq_ignore_ascii_case("msiexec")) {
        let args = args.replace("/I{", "/X{").replace("/i{", "/X{");
        return (PathBuf::from(format!(r"{sys}\System32\msiexec.exe")), args);
    }
    (PathBuf::from(exe), args)
}

/// Start the program's own uninstaller, visible to the user.
pub fn run_uninstaller(app: &App) -> Result<crate::process::ProcessHandle, crate::process::LaunchError> {
    let (exe, args) = uninstall_command(app);
    crate::process::launch_shown(&exe, &args)
}

// ------------------------------------------------------------------ leftovers

/// Folder names too general to belong to one program.
const GENERIC: [&str; 24] = [
    "microsoft", "windows", "google", "mozilla", "apple", "adobe", "intel", "nvidia", "amd", "packages", "programs", "temp",
    "common files", "microsoft shared", "windowsapps", "installer", "package cache", "updates", "update", "setup", "app", "data",
    "cache", "crashdumps",
];

#[derive(Debug, Clone, PartialEq)]
pub struct Leftover {
    pub path: PathBuf,
    pub bytes: u64,
    /// Inside the user's own AppData: removable without administrator rights.
    pub user: bool,
}

fn env(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn size_of_dir(dir: &Path) -> u64 {
    let mut total = 0;
    let mut stack = vec![dir.to_path_buf()];
    while let Some(d) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&d) else { continue };
        for e in rd.flatten() {
            let Ok(md) = e.metadata() else { continue };
            use std::os::windows::fs::MetadataExt;
            if md.file_attributes() & 0x400 != 0 {
                continue;
            }
            if md.is_dir() {
                stack.push(e.path());
            } else {
                total += md.len();
            }
        }
    }
    total
}

/// Name without a trailing version, e.g. "Foo Editor 3.2.1 (x64)" → "Foo Editor".
fn base_name(name: &str) -> String {
    let mut words: Vec<&str> = name.split_whitespace().collect();
    while let Some(last) = words.last() {
        let w = last.trim_matches(|c| c == '(' || c == ')');
        let versionish = w.chars().next().is_some_and(|c| c.is_ascii_digit() || c == 'v') && w.chars().any(|c| c.is_ascii_digit())
            || ["x64", "x86", "64-bit", "32-bit", "arm64"].contains(&w.to_ascii_lowercase().as_str());
        if versionish && words.len() > 1 {
            words.pop();
        } else {
            break;
        }
    }
    words.join(" ")
}

/// Bases where programs keep their own folders, and whether each belongs to the user.
fn bases() -> Vec<(PathBuf, bool)> {
    let mut v = Vec::new();
    if let Some(a) = env("APPDATA") {
        v.push((a, true));
    }
    if let Some(l) = env("LOCALAPPDATA") {
        if let Some(low) = l.parent().map(|p| p.join("LocalLow")) {
            v.push((low, true));
        }
        v.push((l.join("Programs"), true));
        v.push((l, true));
    }
    for name in ["ProgramData", "ProgramFiles", "ProgramFiles(x86)"] {
        if let Some(p) = env(name) {
            v.push((p, false));
        }
    }
    v
}

/// True when `path` is one folder (or one publisher folder and one program folder)
/// inside a base where programs keep their folders, and not one of the shared names.
pub fn leftover_allowed(path: &Path) -> bool {
    let lower = |p: &Path| p.to_string_lossy().to_lowercase().trim_end_matches('\\').to_string();
    let p = lower(path);
    bases().iter().any(|(b, _)| {
        let b = lower(b);
        let Some(rest) = p.strip_prefix(&(b + "\\")) else { return false };
        let parts: Vec<&str> = rest.split('\\').collect();
        (1..=2).contains(&parts.len()) && parts.iter().all(|s| !s.is_empty() && !GENERIC.contains(s) && *s != "rwm")
    })
}

/// Folders `app` probably left behind after its uninstaller ran. Only exact folder names
/// are matched, and never a folder that still holds another installed program.
pub fn leftovers(app: &App, still_installed: &[App]) -> Vec<Leftover> {
    let mut names: Vec<String> = vec![app.name.clone(), base_name(&app.name)];
    if let Some(last) = app.location.as_ref().and_then(|l| l.file_name()) {
        names.push(last.to_string_lossy().into_owned());
    }
    names.retain(|n| n.chars().count() >= 4 && !GENERIC.contains(&n.to_lowercase().as_str()));
    names.sort();
    names.dedup();
    let publisher = base_name(app.publisher.trim_end_matches('.').trim_end_matches(", Inc").trim_end_matches(" Inc"));

    let mut found: Vec<PathBuf> = Vec::new();
    if let Some(l) = &app.location
        && l.is_dir()
    {
        found.push(l.clone());
    }
    for (base, _) in bases() {
        for n in &names {
            found.push(base.join(n));
            if publisher.chars().count() >= 3 {
                found.push(base.join(&publisher).join(n));
            }
        }
    }
    let others: Vec<String> = still_installed
        .iter()
        .filter(|a| a.id() != app.id())
        .filter_map(|a| a.location.as_ref())
        .map(|l| l.to_string_lossy().to_lowercase().trim_end_matches('\\').to_string())
        .collect();
    let user_bases: Vec<String> = bases().into_iter().filter(|b| b.1).map(|b| b.0.to_string_lossy().to_lowercase()).collect();
    let mut out: Vec<Leftover> = Vec::new();
    for path in found {
        let lower = path.to_string_lossy().to_lowercase().trim_end_matches('\\').to_string();
        let is_dir = std::fs::symlink_metadata(&path).is_ok_and(|m| {
            use std::os::windows::fs::MetadataExt;
            m.is_dir() && m.file_attributes() & 0x400 == 0
        });
        if !is_dir
            || !leftover_allowed(&path)
            || others.iter().any(|o| *o == lower || o.starts_with(&format!("{lower}\\")))
            || out.iter().any(|x| x.path.to_string_lossy().to_lowercase() == lower)
        {
            continue;
        }
        let user = user_bases.iter().any(|b| lower.starts_with(&format!("{b}\\")));
        out.push(Leftover { bytes: size_of_dir(&path), path, user });
    }
    // a folder inside another found folder is covered by it
    let all = out.clone();
    out.retain(|x| {
        let l = x.path.to_string_lossy().to_lowercase();
        !all.iter().any(|y| y.path != x.path && l.starts_with(&format!("{}\\", y.path.to_string_lossy().to_lowercase())))
    });
    out
}

/// Move a leftover folder to the Recycle Bin. Only folders `leftover_allowed` accepts.
pub fn recycle_leftover(path: &Path) -> io::Result<()> {
    if !leftover_allowed(path) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{} is not a program folder", path.display())));
    }
    crate::files::recycle_unchecked(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splits_command_lines() {
        assert_eq!(split_command(r#""C:\Program Files\Foo\unins000.exe" /SILENT"#), (r"C:\Program Files\Foo\unins000.exe".into(), "/SILENT".into()));
        assert_eq!(split_command(r"C:\Program Files\Foo\uninst.exe /S"), (r"C:\Program Files\Foo\uninst.exe".into(), "/S".into()));
        assert_eq!(split_command("MsiExec.exe /I{12345678-1234-1234-1234-123456789012}").1, "/I{12345678-1234-1234-1234-123456789012}");
    }

    #[test]
    fn msi_uninstall_is_remove_not_repair() {
        let app = App {
            hive: Hive::LocalMachine,
            key: "k".into(),
            name: "Foo".into(),
            version: String::new(),
            publisher: String::new(),
            install_date: String::new(),
            size: 0,
            location: None,
            uninstall: "MsiExec.exe /I{12345678-1234-1234-1234-123456789012}".into(),
            msi: None,
        };
        let (exe, args) = uninstall_command(&app);
        assert!(exe.ends_with("msiexec.exe"));
        assert_eq!(args, "/X{12345678-1234-1234-1234-123456789012}");
    }

    #[test]
    fn names_and_allowed_folders() {
        assert_eq!(base_name("Foo Editor 3.2.1 (x64)"), "Foo Editor");
        assert_eq!(base_name("7-Zip 24.08 (x64)"), "7-Zip");
        assert_eq!(base_name("Notepad++"), "Notepad++");
        if let Some(a) = env("APPDATA") {
            assert!(leftover_allowed(&a.join("FooEditor")));
            assert!(leftover_allowed(&a.join("FooCorp").join("FooEditor")));
            assert!(!leftover_allowed(&a));
            assert!(!leftover_allowed(&a.join("Microsoft")));
            assert!(!leftover_allowed(&a.join("a").join("b").join("c")));
        }
        if let Some(p) = env("ProgramFiles") {
            assert!(!leftover_allowed(&p.join("Common Files")));
            assert!(leftover_allowed(&p.join("FooEditor")));
        }
        assert!(!leftover_allowed(Path::new(r"C:\Windows\System32")));
    }

    #[test]
    fn lists_installed_programs() {
        let apps = list();
        assert!(apps.iter().all(|a| !a.name.is_empty()));
    }
}
