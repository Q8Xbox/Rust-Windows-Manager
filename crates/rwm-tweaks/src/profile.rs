//! Profiles: sets of catalog tweaks applied together. The built-in ones ship in the
//! executable; a profile file (TOML) carries anyone's own set to another PC or a fresh Windows.
//!
//! A file names tweaks only, never registry values: what a tweak writes always comes
//! from this executable's catalog, so a shared file cannot make the app write anything else.
//! Since 0.7.4 a file can also carry what the other pages changed (services, startup apps,
//! blocked programs, hidden drives and Settings pages, DNS, the modes and weekly cleanup), again
//! by name only: the app stages each one through that page's own checks, for review. Older
//! versions skip those sections and read the tweaks.

use crate::catalog::{Catalog, Text};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

pub const BUILTIN_PROFILES: &str = include_str!("../catalog/profiles.toml");

/// The format number written into profile files.
pub const FORMAT: u32 = 1;
/// Profile files larger than this are refused.
pub const MAX_FILE_BYTES: usize = 64 * 1024;

#[derive(Debug, Clone, Deserialize)]
pub struct Profile {
    pub id: String,
    #[serde(default)]
    pub icon: String,
    pub title: Text,
    pub desc: Text,
    /// Tweaks turned on.
    #[serde(default)]
    pub on: Vec<String>,
    /// Tweaks set back to the Windows default.
    #[serde(default)]
    pub default: Vec<String>,
}

#[derive(Deserialize)]
struct RawProfiles {
    profile: Vec<Profile>,
}

pub fn builtin() -> Vec<Profile> {
    toml::from_str::<RawProfiles>(BUILTIN_PROFILES)
        .expect("built-in profiles are valid (checked by tests)")
        .profile
}

/// A service start mode in a file.
pub const SERVICE_MODES: [&str; 4] = ["auto", "delayed", "manual", "disabled"];
/// A drive in a file: hidden from This PC, blocked from opening, or both.
pub const DRIVE_STATES: [&str; 3] = ["hidden", "blocked", "hidden-blocked"];

/// One mode's choices in a file.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ModeFile {
    /// The power plan's GUID; absent keeps the current plan.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub plan: Option<String>,
    /// Services stopped while the mode is on.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub services: Vec<String>,
}

/// A profile file as it is saved and shared. Plain values come before the tables, as TOML
/// needs.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct ProfileFile {
    pub format: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub on: Vec<String>,
    #[serde(default)]
    pub default: Vec<String>,
    /// Startup apps turned off, by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub startup_off: Vec<String>,
    /// Programs blocked from running (file names such as game.exe).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub blocked: Vec<String>,
    /// Settings app pages hidden (names such as "about").
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings_pages: Vec<String>,
    /// A DNS choice by name (Cloudflare, Google, Quad9, AdGuard).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dns: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub weekly_cleanup: Option<bool>,
    /// Service name → start mode (one of `SERVICE_MODES`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub services: BTreeMap<String, String>,
    /// Drive letter → state (one of `DRIVE_STATES`).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub drives: BTreeMap<String, String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub game: Option<ModeFile>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub work: Option<ModeFile>,
}

/// A name from a file: short, one line, no control characters.
fn plain(s: &str) -> bool {
    !s.trim().is_empty() && s.len() <= 260 && !s.chars().any(char::is_control)
}

impl ProfileFile {
    pub fn parse(src: &str) -> Result<Self, String> {
        if src.len() > MAX_FILE_BYTES {
            return Err("the file is too large to be a profile".into());
        }
        let f: ProfileFile =
            toml::from_str(src).map_err(|e| format!("not a profile file: {}", e.message()))?;
        if f.format != FORMAT {
            return Err(format!(
                "profile format {} is not supported (this version reads {FORMAT})",
                f.format
            ));
        }
        if f.on.len() + f.default.len() > 1000 {
            return Err("the file lists too many tweaks".into());
        }
        {
            let modes = [&f.game, &f.work].into_iter().flatten();
            let names: Vec<&String> = f
                .startup_off
                .iter()
                .chain(&f.blocked)
                .chain(&f.settings_pages)
                .chain(f.services.keys())
                .chain(f.dns.iter())
                .chain(modes.flat_map(|m| m.services.iter().chain(m.plan.iter())))
                .collect();
            if names.len() > 2000 {
                return Err("the file lists too many settings".into());
            }
            if names.iter().any(|n| !plain(n)) {
                return Err("the file has a name that isn't plain text".into());
            }
        }
        if let Some(m) = f.services.values().find(|m| !SERVICE_MODES.contains(&m.as_str())) {
            return Err(format!("unknown service start mode {m:?}"));
        }
        for (letter, state) in &f.drives {
            let one = letter.len() == 1 && letter.as_bytes()[0].is_ascii_alphabetic();
            if !one || !DRIVE_STATES.contains(&state.as_str()) {
                return Err(format!("unknown drive setting {letter:?} = {state:?}"));
            }
        }
        Ok(f)
    }

    /// Settings from the other pages besides tweaks.
    pub fn extras(&self) -> usize {
        let modes = [&self.game, &self.work].iter().filter(|m| m.is_some()).count();
        self.startup_off.len()
            + self.blocked.len()
            + self.settings_pages.len()
            + self.dns.is_some() as usize
            + self.weekly_cleanup.is_some() as usize
            + self.services.len()
            + self.drives.len()
            + modes
    }

    pub fn to_toml(&self) -> String {
        let body = toml::to_string_pretty(self).unwrap_or_default();
        format!(
            "# Rust Windows Manager profile: tweaks by name, applied from the app's own catalog.\n{body}"
        )
    }

    /// Wanted states by tweak (true = on), and the names this catalog does not know.
    /// A tweak listed both ways counts as on.
    pub fn resolve(&self, catalog: &Catalog) -> (Vec<(String, bool)>, Vec<String>) {
        let mut wanted: Vec<(String, bool)> = Vec::new();
        let mut unknown = Vec::new();
        for (list, on) in [(&self.on, true), (&self.default, false)] {
            for id in list {
                // the Security check's own tweaks never come from a file
                if !catalog.get(id).is_some_and(|t| t.listed()) {
                    if !unknown.contains(id) {
                        unknown.push(id.clone());
                    }
                } else if !wanted.iter().any(|(w, _)| w == id) {
                    wanted.push((id.clone(), on));
                }
            }
        }
        (wanted, unknown)
    }
}

impl From<&Profile> for ProfileFile {
    fn from(p: &Profile) -> Self {
        Self {
            format: FORMAT,
            title: p.title.ar.clone(),
            on: p.on.clone(),
            default: p.default.clone(),
            ..Default::default()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::catalog::Risk;

    #[test]
    fn builtin_profiles_are_safe_and_known() {
        let c = Catalog::builtin();
        let list = builtin();
        assert!(list.len() >= 4);
        for p in &list {
            let (wanted, unknown) = ProfileFile::from(p).resolve(&c);
            assert!(unknown.is_empty(), "{}: unknown {unknown:?}", p.id);
            assert_eq!(
                wanted.len(),
                p.on.len() + p.default.len(),
                "{}: listed twice",
                p.id
            );
            for (id, _) in wanted {
                assert_eq!(
                    c.get(&id).unwrap().risk,
                    Risk::Safe,
                    "{}: {id} is not safe",
                    p.id
                );
            }
        }
    }

    #[test]
    fn files_round_trip_and_refuse_junk() {
        let f = ProfileFile {
            format: FORMAT,
            title: "إعداداتي".into(),
            on: vec!["explorer.show_extensions".into()],
            default: vec!["no.such.tweak".into()],
            ..Default::default()
        };
        let text = f.to_toml();
        assert_eq!(ProfileFile::parse(&text).unwrap(), f);
        let (wanted, unknown) = f.resolve(&Catalog::builtin());
        assert_eq!(wanted, vec![("explorer.show_extensions".to_string(), true)]);
        assert_eq!(unknown, vec!["no.such.tweak".to_string()]);
        assert!(ProfileFile::parse("format = 2").is_err());
        assert!(ProfileFile::parse("not toml at all [").is_err());
        assert!(ProfileFile::parse(&"#".repeat(MAX_FILE_BYTES + 1)).is_err());
    }

    #[test]
    fn other_pages_round_trip_and_are_checked() {
        let f = ProfileFile {
            format: FORMAT,
            title: "Full".into(),
            on: vec!["explorer.show_extensions".into()],
            startup_off: vec!["OneDrive".into()],
            blocked: vec!["game.exe".into()],
            settings_pages: vec!["about".into()],
            dns: Some("Cloudflare".into()),
            weekly_cleanup: Some(true),
            services: [("DiagTrack".to_string(), "disabled".to_string())].into(),
            drives: [("E".to_string(), "hidden".to_string())].into(),
            game: Some(ModeFile { plan: Some("e9a42b02-d5df-448d-aa00-03f14749eb61".into()), services: vec!["SysMain".into()] }),
            ..Default::default()
        };
        let text = f.to_toml();
        assert_eq!(ProfileFile::parse(&text).unwrap(), f, "{text}");
        assert_eq!(f.extras(), 8);
        // a file from 0.7.3 and before still reads, with nothing extra
        let old = ProfileFile::parse("format = 1\non = [\"explorer.show_extensions\"]").unwrap();
        assert_eq!(old.extras(), 0);
        for bad in [
            "format = 1\n[services]\nDiagTrack = \"gone\"",
            "format = 1\n[drives]\nEF = \"hidden\"",
            "format = 1\n[drives]\nE = \"open\"",
            "format = 1\nblocked = [\"a\\nb.exe\"]",
        ] {
            assert!(ProfileFile::parse(bad).is_err(), "{bad}");
        }
    }
}
