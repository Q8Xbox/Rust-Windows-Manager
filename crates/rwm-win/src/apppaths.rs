//! Run commands: names that Run (Win+R) and the shell open without a path, registered under
//! `App Paths` for this user or for every user. Read-only here; changes go through the journal.

use crate::registry;
use rwm_core::policy::{APP_PATHS, app_path_target};
use rwm_core::{Hive, RegData, RegTarget};
use std::path::Path;

#[derive(Debug, Clone)]
pub struct RunCommand {
    /// The key name, e.g. "chrome.exe" (typed as "chrome").
    pub name: String,
    pub hive: Hive,
    /// The program, as registered and as a plain path.
    pub data: RegData,
    pub program: String,
    /// The `Path` value (folders added to PATH for the program), when there is one.
    pub path: Option<RegData>,
    /// The program file is gone (only judged on fixed drives).
    pub broken: bool,
}

impl RunCommand {
    pub fn program_target(&self) -> RegTarget {
        app_path_target(self.hive, &self.name, "")
    }

    pub fn path_target(&self) -> RegTarget {
        app_path_target(self.hive, &self.name, "Path")
    }

    /// What Run types: the name without ".exe".
    pub fn alias(&self) -> &str {
        let n = self.name.as_str();
        if n.len() > 4 && n[n.len() - 4..].eq_ignore_ascii_case(".exe") { &n[..n.len() - 4] } else { n }
    }
}

/// `"C:\x y\a.exe" /arg` or `%ProgramFiles%\a.exe` → `C:\x y\a.exe`.
pub fn program_path(raw: &str) -> String {
    let t = raw.trim();
    let p = match t.strip_prefix('"') {
        Some(r) => r.split('"').next().unwrap_or(r),
        None => t,
    };
    crate::startup::expand(p)
}

fn fixed_drive_missing(p: &str) -> bool {
    let b = p.as_bytes();
    b.len() > 3 && b[1] == b':' && b[2] == b'\\' && crate::files::is_fixed_drive(p) && !Path::new(p).exists()
}

/// Every Run command, this user's first, by name.
pub fn list() -> Vec<RunCommand> {
    let mut out = Vec::new();
    for hive in [Hive::CurrentUser, Hive::LocalMachine] {
        for name in registry::subkeys(hive, APP_PATHS).unwrap_or_default() {
            let values = registry::values(hive, &format!(r"{APP_PATHS}\{name}")).unwrap_or_default();
            let get = |v: &str| values.iter().find(|(n, _)| n.eq_ignore_ascii_case(v)).map(|(_, d)| d.clone());
            let Some(data @ (RegData::Sz(_) | RegData::ExpandSz(_))) = get("") else { continue };
            let (RegData::Sz(raw) | RegData::ExpandSz(raw)) = &data else { continue };
            if raw.trim().is_empty() {
                continue;
            }
            let program = program_path(raw);
            out.push(RunCommand { broken: fixed_drive_missing(&program), path: get("Path"), program, data, hive, name });
        }
    }
    out.sort_by_key(|c| (c.hive == Hive::LocalMachine, c.name.to_lowercase()));
    out
}

/// The two values that make `alias` open `exe` for this user.
pub fn new_command(alias: &str, exe: &Path) -> Vec<(RegTarget, RegData)> {
    let name = format!("{}.exe", alias.trim().trim_end_matches(".exe"));
    let mut v = vec![(app_path_target(Hive::CurrentUser, &name, ""), RegData::Sz(exe.to_string_lossy().into_owned()))];
    if let Some(dir) = exe.parent() {
        v.push((app_path_target(Hive::CurrentUser, &name, "Path"), RegData::Sz(dir.to_string_lossy().into_owned())));
    }
    v
}

/// A name Run can take: letters, digits and `-_.`, not already a Windows command.
pub fn valid_alias(alias: &str) -> bool {
    let a = alias.trim();
    !a.is_empty() && a.len() <= 40 && a.chars().all(|c| c.is_alphanumeric() || "-_.".contains(c)) && !a.starts_with('.')
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_and_names() {
        assert_eq!(program_path(r#""C:\Program Files\A\a.exe" /x"#), r"C:\Program Files\A\a.exe");
        assert_eq!(program_path(r"C:\A\a.exe"), r"C:\A\a.exe");
        assert!(valid_alias("np"));
        assert!(valid_alias("my-tool_2"));
        assert!(!valid_alias("a b"));
        assert!(!valid_alias(r"..\x"));
        let v = new_command("np", Path::new(r"C:\Tools\np.exe"));
        assert_eq!(v[0].0.key, format!(r"{APP_PATHS}\np.exe"));
        assert_eq!(v[1].1, RegData::Sz(r"C:\Tools".into()));
        for (t, d) in &v {
            assert!(rwm_core::policy::check(t, Some(d)).is_ok());
        }
    }

    #[test]
    fn reads_the_run_commands_of_this_machine() {
        for c in list() {
            assert!(rwm_core::policy::classify(&c.program_target()).is_some(), "{}", c.name);
        }
    }
}
