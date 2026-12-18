//! Program updates through winget (Windows Package Manager): which installed programs have a
//! newer version, and updating one. winget runs hidden, with fixed arguments; the only thing
//! that comes from outside is a package ID, which must look like one.

use std::io;
use std::os::windows::process::CommandExt;
use std::process::{Command, Stdio};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Upgrade {
    pub name: String,
    pub id: String,
    /// What is installed ("< 2.0" when winget can only tell it is older).
    pub version: String,
    pub available: String,
}

/// Package IDs are like `Git.Git` or `Microsoft.VisualStudioCode.Insiders`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty()
        && id.len() <= 128
        && id.contains('.')
        && !id.starts_with(['.', '-'])
        && id.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | '+'))
}

fn winget(args: &[&str]) -> io::Result<(i32, String)> {
    let out = Command::new("winget")
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    let mut text = String::from_utf8_lossy(&out.stdout).into_owned();
    text.push_str(&String::from_utf8_lossy(&out.stderr));
    Ok((out.status.code().unwrap_or(-1), text))
}

/// winget is installed (it comes with App Installer from the Microsoft Store).
pub fn available() -> bool {
    winget(&["--version"]).is_ok_and(|(code, _)| code == 0)
}

/// Programs from the winget catalog that have a newer version. Rows winget cuts short (a "…"
/// in the ID) are left out, since they cannot be named for an update.
pub fn upgrades() -> io::Result<Vec<Upgrade>> {
    let (_, text) = winget(&["upgrade", "--source", "winget", "--disable-interactivity"])?;
    let list = parse(&text);
    if list.is_empty() && text.contains("0x8") {
        let line = text.lines().map(last_part).rfind(|l| !l.trim().is_empty()).unwrap_or_default();
        return Err(io::Error::other(line.trim().to_string()));
    }
    Ok(list)
}

/// The text after the last carriage return: winget redraws its spinner with `\r`.
fn last_part(line: &str) -> &str {
    line.rsplit('\r').next().unwrap_or(line)
}

/// The rows of every table in `winget upgrade --source winget` output (four columns: name,
/// ID, version, available). Columns are read from the right, since only the name has spaces.
pub fn parse(text: &str) -> Vec<Upgrade> {
    let mut out = Vec::new();
    let mut in_table = false;
    for line in text.lines().map(last_part) {
        let t = line.trim();
        if t.len() > 20 && t.chars().all(|c| c == '-') {
            in_table = true;
            continue;
        }
        if !in_table {
            continue;
        }
        if t.is_empty() {
            in_table = false;
            continue;
        }
        let tok: Vec<&str> = t.split_whitespace().collect();
        if tok.len() < 4 {
            continue;
        }
        let n = tok.len();
        let available = tok[n - 1];
        let (version, id_at) = if n >= 5 && matches!(tok[n - 3], "<" | ">") {
            (format!("{} {}", tok[n - 3], tok[n - 2]), n - 4)
        } else {
            (tok[n - 2].to_string(), n - 3)
        };
        let id = tok[id_at];
        if id_at == 0 || !valid_id(id) || available.contains('…') {
            continue;
        }
        out.push(Upgrade { name: tok[..id_at].join(" "), id: id.to_string(), version, available: available.to_string() });
    }
    out
}

/// Update one program with its own installer, silently where the installer allows it. The
/// installer may ask for administrator permission itself. Returns winget's last line on failure.
pub fn upgrade(id: &str) -> Result<(), String> {
    if !valid_id(id) {
        return Err(format!("not a package ID: {id}"));
    }
    let args = [
        "upgrade",
        "--id",
        id,
        "--exact",
        "--source",
        "winget",
        "--silent",
        "--accept-package-agreements",
        "--accept-source-agreements",
        "--disable-interactivity",
    ];
    match winget(&args) {
        Ok((0, _)) => Ok(()),
        Ok((code, text)) => {
            let line = text.lines().map(last_part).map(str::trim).rfind(|l| !l.is_empty() && !l.chars().all(|c| "-\\|/ ".contains(c)));
            Err(format!("{} (0x{:08X})", line.unwrap_or("winget failed"), code as u32))
        }
        Err(e) => Err(e.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "   - \r   \\ \r\
Name                                  Id                         Version            Available\n\
-------------------------------------------------------------------------------------------------\n\
Audacity 3.7.9                        Audacity.Audacity          3.7.9              4.0.2.263060742\n\
Some App                              Vendor.SomeApp             < 20.1.0.292       20.1.0.292\n\
LM Studio 0.4.16+2                    ElementLabs.LMStudio       0.4.16+2           0.4.31+1\n\
Very Long Name That Got Cut Short     Vendor.VeryLongPackageI…   1.0                2.0\n\
3 upgrades available.\n\
\n\
The following packages have an upgrade available, but require explicit targeting for upgrade:\n\
Name      Id             Version Available\n\
------------------------------------------\n\
Pinned    Vendor.Pinned  1.0     1.1\n";

    #[test]
    fn parses_upgrade_tables() {
        let l = parse(SAMPLE);
        let ids: Vec<&str> = l.iter().map(|u| u.id.as_str()).collect();
        assert_eq!(ids, ["Audacity.Audacity", "Vendor.SomeApp", "ElementLabs.LMStudio", "Vendor.Pinned"]);
        assert_eq!(l[0].name, "Audacity 3.7.9");
        assert_eq!((l[1].version.as_str(), l[1].available.as_str()), ("< 20.1.0.292", "20.1.0.292"));
        assert_eq!(l[2].available, "0.4.31+1");
    }

    #[test]
    fn package_ids() {
        assert!(valid_id("Git.Git") && valid_id("Microsoft.VisualStudioCode.Insiders") && valid_id("Notepad++.Notepad++"));
        assert!(!valid_id("Git") && !valid_id("--force") && !valid_id("a.b c") && !valid_id("a.b;calc") && !valid_id(".x.y"));
    }
}
