//! Profiles: sets of catalog tweaks applied together. The built-in ones ship in the
//! executable; a profile file (TOML) carries anyone's own set to another PC or a fresh Windows.
//!
//! A file names tweaks only, never registry values: what a tweak writes always comes
//! from this executable's catalog, so a shared file cannot make the app write anything else.

use crate::catalog::{Catalog, Text};
use serde::{Deserialize, Serialize};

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

/// A profile file as it is saved and shared.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProfileFile {
    pub format: u32,
    #[serde(default)]
    pub title: String,
    #[serde(default)]
    pub on: Vec<String>,
    #[serde(default)]
    pub default: Vec<String>,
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
        Ok(f)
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
}
