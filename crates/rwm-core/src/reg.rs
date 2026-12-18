use serde::{Deserialize, Serialize};
use std::fmt;

/// Registry root. Only the hives the app writes to are modelled, plus two virtual roots:
/// `Task` addresses a scheduled task (key = task path, value = "Enabled"), and `File` a
/// shortcut in one of the shell folders the app manages (key = folder, value = file name,
/// data = the file's bytes), `Hosts` one name in the HOSTS file (value = host name, data = its
/// address, `#` first when the line is commented out) and `Wifi` a saved Wi-Fi profile (key =
/// interface GUID, value = profile name, data = the profile XML with its key still encrypted),
/// `Service` whether a service runs now (key = service name, value = "Running", data = 1 or 0)
/// `Power` the active power plan (value = "ActiveScheme", data = the plan's GUID) and `Device`
/// whether a device is turned on (key = its instance ID, value = "Enabled", data = 1 or 0).
/// All of them are journaled and undone exactly like a registry value.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub enum Hive {
    #[serde(rename = "HKLM")]
    LocalMachine,
    #[serde(rename = "HKCU")]
    CurrentUser,
    #[serde(rename = "TASK")]
    Task,
    #[serde(rename = "FILE")]
    File,
    #[serde(rename = "HOSTS")]
    Hosts,
    #[serde(rename = "WIFI")]
    Wifi,
    #[serde(rename = "SERVICE")]
    Service,
    #[serde(rename = "POWER")]
    Power,
    #[serde(rename = "DEVICE")]
    Device,
}

impl Hive {
    /// Writes to this hive always need an elevated process.
    pub fn needs_admin(self) -> bool {
        matches!(
            self,
            Hive::LocalMachine | Hive::Task | Hive::Hosts | Hive::Wifi | Hive::Service | Hive::Device
        )
    }

    /// Not a registry hive: the value lives elsewhere (Task Scheduler, a file, HOSTS, WLAN).
    pub fn is_virtual(self) -> bool {
        !matches!(self, Hive::LocalMachine | Hive::CurrentUser)
    }
}

/// Is `path` inside `base` (or `base` itself)? Case-insensitive, `\` separated.
pub fn path_within(path: &str, base: &str) -> bool {
    let (p, b) = (
        path.to_lowercase(),
        base.trim_end_matches('\\').to_lowercase(),
    );
    !b.is_empty() && (p == b || p.strip_prefix(&b).is_some_and(|r| r.starts_with('\\')))
}

/// One registry value: hive + key path + value name ("" = default value).
#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct RegTarget {
    pub hive: Hive,
    pub key: String,
    pub value: String,
}

impl RegTarget {
    /// Parse `HKLM\Path\To\Key` (or `HKEY_LOCAL_MACHINE\...`, `HKCU\...`) plus a value name.
    pub fn parse(full_key: &str, value: &str) -> Result<Self, String> {
        let (root, rest) = full_key
            .split_once('\\')
            .ok_or_else(|| format!("registry key without a hive: {full_key}"))?;
        let hive = match root.to_ascii_uppercase().as_str() {
            "HKLM" | "HKEY_LOCAL_MACHINE" => Hive::LocalMachine,
            "HKCU" | "HKEY_CURRENT_USER" => Hive::CurrentUser,
            other => return Err(format!("unsupported hive: {other}")),
        };
        let key = rest.trim_matches('\\').to_string();
        if key.is_empty() {
            return Err(format!("empty key path: {full_key}"));
        }
        Ok(Self {
            hive,
            key,
            value: value.to_string(),
        })
    }

    /// Writing needs an elevated token: all of HKLM, and the per-user policy branch,
    /// which Windows protects with an ACL (users may only read `HKCU\Software\Policies`).
    pub fn needs_admin(&self) -> bool {
        match self.hive {
            Hive::LocalMachine | Hive::Task | Hive::Hosts | Hive::Wifi | Hive::Service | Hive::Device => true,
            // switching plans is open to every user, as in Settings
            Hive::Power => false,
            // a file outside the user's own profile (the Start menu shared by every user)
            Hive::File => {
                !std::env::var("USERPROFILE").is_ok_and(|home| path_within(&self.key, &home))
            }
            Hive::CurrentUser => {
                let k = self.key.to_ascii_lowercase();
                k == "software\\policies" || k.starts_with("software\\policies\\")
            }
        }
    }
}

impl fmt::Display for RegTarget {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let h = match self.hive {
            Hive::LocalMachine => "HKLM",
            Hive::CurrentUser => "HKCU",
            Hive::Task => return write!(f, "Task Scheduler {} → {}", self.key, self.value),
            Hive::File => return write!(f, "{}\\{}", self.key, self.value),
            Hive::Hosts => return write!(f, "HOSTS → {}", self.value),
            Hive::Wifi => return write!(f, "Wi-Fi → {}", self.value),
            Hive::Service => return write!(f, "Service {} → running", self.key),
            Hive::Power => return write!(f, "Power plan → active"),
            Hive::Device => return write!(f, "Device {} → enabled", self.key),
        };
        write!(
            f,
            "{h}\\{} → {}",
            self.key,
            if self.value.is_empty() {
                "(Default)"
            } else {
                &self.value
            }
        )
    }
}

/// Typed registry data. Serialized as `{ dword = 0 }`, `{ sz = "2000" }`, …
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum RegData {
    Dword(u32),
    Qword(u64),
    Sz(String),
    ExpandSz(String),
    MultiSz(Vec<String>),
    Binary(Vec<u8>),
}

impl fmt::Display for RegData {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            RegData::Dword(v) => write!(f, "{v}"),
            RegData::Qword(v) => write!(f, "{v}"),
            RegData::Sz(s) | RegData::ExpandSz(s) => write!(f, "\"{s}\""),
            RegData::MultiSz(v) => write!(f, "[{}]", v.join(", ")),
            RegData::Binary(b) => write!(f, "{} bytes", b.len()),
        }
    }
}

/// Human-readable value, with `None` meaning "value absent".
pub fn show(v: &Option<RegData>) -> String {
    v.as_ref()
        .map(|d| d.to_string())
        .unwrap_or_else(|| "—".into())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_hives() {
        let t = RegTarget::parse(r"HKLM\SYSTEM\Foo\", "Bar").unwrap();
        assert_eq!(t.hive, Hive::LocalMachine);
        assert_eq!(t.key, r"SYSTEM\Foo");
        assert!(RegTarget::parse(r"HKCR\x", "y").is_err());
        assert!(RegTarget::parse("HKCU", "y").is_err());
    }

    #[test]
    fn paths_within() {
        assert!(path_within(r"C:\Users\A\AppData", r"c:\users\a"));
        assert!(path_within(r"C:\Users\A", r"C:\Users\A\"));
        assert!(!path_within(r"C:\Users\AB", r"C:\Users\A"));
        assert!(!path_within(r"C:\x", ""));
        let shared = RegTarget {
            hive: Hive::File,
            key: r"C:\ProgramData\Microsoft\Windows\Start Menu\Programs".into(),
            value: "a.lnk".into(),
        };
        assert!(shared.needs_admin());
        let own = RegTarget {
            key: format!(r"{}\x", std::env::var("USERPROFILE").unwrap()),
            ..shared.clone()
        };
        assert!(!own.needs_admin());
        assert_eq!(
            own.to_string(),
            format!(r"{}\x\a.lnk", std::env::var("USERPROFILE").unwrap())
        );
    }
}
