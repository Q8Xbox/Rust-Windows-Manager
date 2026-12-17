//! Programs that start with Windows: the Run keys and the Startup folders,
//! each with the approval switch Task Manager uses to turn it off.

use crate::registry;
use rwm_core::policy::{StartupSource, startup_enabled};
use rwm_core::{Hive, RegData, RegTarget};
use std::path::PathBuf;

#[derive(Debug, Clone)]
pub struct Entry {
    /// The Run value name, or the file name in a Startup folder.
    pub name: String,
    /// What runs: the command line, or the file in the Startup folder.
    pub command: String,
    pub source: StartupSource,
    /// The approval value that turns the entry on or off.
    pub approval: RegTarget,
    pub approval_data: Option<RegData>,
    pub enabled: bool,
    /// The program the command points to was not found on disk.
    pub missing: bool,
}

impl Entry {
    /// Stable id for staging and the journal.
    pub fn id(&self) -> String {
        format!("startup:{:?}:{}", self.source, self.name)
    }
}

const RUN: &str = r"Software\Microsoft\Windows\CurrentVersion\Run";
const RUN32: &str = r"SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run";

fn folder(source: StartupSource) -> Option<PathBuf> {
    let (var, rel) = match source {
        StartupSource::UserFolder => ("APPDATA", r"Microsoft\Windows\Start Menu\Programs\Startup"),
        StartupSource::CommonFolder => ("ProgramData", r"Microsoft\Windows\Start Menu\Programs\StartUp"),
        _ => return None,
    };
    Some(PathBuf::from(std::env::var_os(var)?).join(rel))
}

/// Replace %VAR% with its value (unknown variables are kept as written).
pub fn expand(s: &str) -> String {
    let mut out = String::new();
    let mut rest = s;
    while let Some(a) = rest.find('%') {
        out.push_str(&rest[..a]);
        let after = &rest[a + 1..];
        match after.find('%') {
            Some(b) if b > 0 => {
                let var = &after[..b];
                match std::env::var(var) {
                    Ok(v) => out.push_str(&v),
                    Err(_) => {
                        out.push('%');
                        out.push_str(var);
                        out.push('%');
                    }
                }
                rest = &after[b + 1..];
            }
            _ => {
                out.push('%');
                rest = after;
            }
        }
    }
    out.push_str(rest);
    out
}

/// The program a command line starts: the quoted part, or everything up to ".exe".
pub fn program_of(command: &str) -> Option<PathBuf> {
    let c = expand(command.trim());
    let path = if let Some(q) = c.strip_prefix('"') {
        q.split('"').next()?.to_string()
    } else {
        let lower = c.to_ascii_lowercase();
        match lower.find(".exe") {
            Some(i) => c[..i + 4].to_string(),
            None => c.split_whitespace().next()?.to_string(),
        }
    };
    let p = PathBuf::from(path.trim());
    // A bare name ("ctfmon.exe") is looked up on PATH by Windows; don't call it missing.
    p.is_absolute().then_some(p)
}

fn is_missing(command: &str) -> bool {
    program_of(command).is_some_and(|p| !p.exists())
}

fn entry(source: StartupSource, name: String, command: String, missing: bool) -> Entry {
    let approval = source.approval(&name);
    let approval_data = registry::read(&approval).ok().flatten();
    Entry { enabled: startup_enabled(approval_data.as_ref()), name, command, source, approval, approval_data, missing }
}

pub fn list() -> Vec<Entry> {
    let mut out = Vec::new();
    for (source, hive, key) in [
        (StartupSource::UserRun, Hive::CurrentUser, RUN),
        (StartupSource::MachineRun, Hive::LocalMachine, RUN),
        (StartupSource::MachineRun32, Hive::LocalMachine, RUN32),
    ] {
        for (name, data) in registry::values(hive, key).unwrap_or_default() {
            let command = match data {
                RegData::Sz(s) | RegData::ExpandSz(s) => s,
                _ => continue,
            };
            if name.is_empty() || command.trim().is_empty() {
                continue;
            }
            let missing = is_missing(&command);
            out.push(entry(source, name, command, missing));
        }
    }
    for source in [StartupSource::UserFolder, StartupSource::CommonFolder] {
        let Some(dir) = folder(source) else { continue };
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for f in rd.flatten() {
            let name = f.file_name().to_string_lossy().into_owned();
            if name.eq_ignore_ascii_case("desktop.ini") || f.path().is_dir() {
                continue;
            }
            out.push(entry(source, name, f.path().display().to_string(), false));
        }
    }
    out
}

/// The Startup folder of `source`, for tests that place a file there.
pub fn folder_path(source: StartupSource) -> Option<PathBuf> {
    folder(source)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_commands() {
        let win = std::env::var("SystemRoot").unwrap();
        assert_eq!(program_of(r#""C:\Program Files\A b\x.exe" --tray"#), Some(PathBuf::from(r"C:\Program Files\A b\x.exe")));
        assert_eq!(program_of(r"%SystemRoot%\system32\notepad.exe /min"), Some(PathBuf::from(format!(r"{win}\system32\notepad.exe"))));
        assert_eq!(program_of("ctfmon.exe"), None);
        assert!(!is_missing(r"%SystemRoot%\system32\notepad.exe"));
        assert!(is_missing(r"C:\definitely\not\here.exe -x"));
        assert_eq!(expand("%NO_SUCH_VAR_RWM%\\a"), "%NO_SUCH_VAR_RWM%\\a");
        assert_eq!(expand("100%"), "100%");
    }

    #[test]
    fn lists_without_error() {
        for e in list() {
            assert!(!e.name.is_empty());
            assert!(e.id().starts_with("startup:"));
        }
    }
}
