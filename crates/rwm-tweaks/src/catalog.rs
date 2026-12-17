use rwm_core::{RegData, RegTarget};
use serde::Deserialize;
use std::collections::HashSet;

#[derive(Debug, Clone, Deserialize)]
pub struct Text {
    pub ar: String,
    pub en: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Risk {
    Safe,
    Advanced,
    Expert,
}

/// When the change becomes visible.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Effect {
    Immediate,
    Explorer,
    Signout,
    NextBoot,
}

#[derive(Debug, Clone, Deserialize)]
struct RawSet {
    key: String,
    value: String,
    on: RegData,
    off: Option<RegData>,
    /// A fresh Windows may lack the value; treat "absent" as the default too.
    #[serde(default)]
    absent_is_off: bool,
}

#[derive(Debug, Clone, Deserialize)]
struct RawTweak {
    id: String,
    page: String,
    section: Text,
    title: Text,
    desc: Text,
    /// Symbolic icon name; the UI maps it to a glyph.
    #[serde(default)]
    icon: String,
    risk: Risk,
    effect: Effect,
    set: Vec<RawSet>,
}

#[derive(Debug, Deserialize)]
struct RawCatalog {
    tweak: Vec<RawTweak>,
}

#[derive(Debug, Clone)]
pub struct Setting {
    pub target: RegTarget,
    pub on: RegData,
    /// Windows default; `None` = value absent.
    pub off: Option<RegData>,
    /// An absent value also counts as the default (Windows then uses `off` internally).
    pub absent_is_off: bool,
}

#[derive(Debug, Clone)]
pub struct Tweak {
    pub id: String,
    pub page: String,
    pub section: Text,
    pub title: Text,
    pub desc: Text,
    pub icon: String,
    pub risk: Risk,
    pub effect: Effect,
    pub settings: Vec<Setting>,
}

/// The page of the Security check's own tweaks. Each one describes a risky state (for example
/// "User Account Control turned off"); the check only ever turns them off, back to the Windows
/// default. They are not shown on any settings page, in search, in counts or in profiles.
pub const CHECKUP_PAGE: &str = "checkup";

impl Tweak {
    pub fn needs_admin(&self) -> bool {
        self.settings.iter().any(|s| s.target.needs_admin())
    }

    /// Shown with the other settings (every tweak except the Security check's own).
    pub fn listed(&self) -> bool {
        self.page != CHECKUP_PAGE
    }
}

#[derive(Debug, thiserror::Error)]
pub enum CatalogError {
    #[error("catalog syntax: {0}")]
    Syntax(#[from] toml::de::Error),
    #[error("tweak {0}: {1}")]
    Invalid(String, String),
}

#[derive(Debug, Clone)]
pub struct Catalog {
    pub tweaks: Vec<Tweak>,
}

/// The catalog compiled into the executable.
pub const BUILTIN: &str = include_str!("../catalog/core.toml");

impl Catalog {
    pub fn builtin() -> Self {
        Self::parse(BUILTIN).expect("built-in catalog is valid (checked by tests)")
    }

    pub fn parse(src: &str) -> Result<Self, CatalogError> {
        let raw: RawCatalog = toml::from_str(src)?;
        let mut ids = HashSet::new();
        // One registry value belongs to one tweak, so states never contradict each other.
        let mut targets_seen = HashSet::new();
        let mut tweaks = Vec::new();
        for t in raw.tweak {
            if !ids.insert(t.id.clone()) {
                return Err(CatalogError::Invalid(t.id, "duplicate id".into()));
            }
            if t.set.is_empty() {
                return Err(CatalogError::Invalid(t.id, "no registry values".into()));
            }
            let mut settings = Vec::new();
            for s in t.set {
                let target = RegTarget::parse(&s.key, &s.value)
                    .map_err(|e| CatalogError::Invalid(t.id.clone(), e))?;
                if Some(&s.on) == s.off.as_ref() {
                    return Err(CatalogError::Invalid(
                        t.id.clone(),
                        "on and off are identical".into(),
                    ));
                }
                if s.absent_is_off && s.off.is_none() {
                    return Err(CatalogError::Invalid(
                        t.id.clone(),
                        "absent_is_off needs an explicit off value".into(),
                    ));
                }
                if !targets_seen.insert(target.clone()) {
                    return Err(CatalogError::Invalid(
                        t.id.clone(),
                        format!("{target} is already used by another tweak"),
                    ));
                }
                settings.push(Setting {
                    target,
                    on: s.on,
                    off: s.off,
                    absent_is_off: s.absent_is_off,
                });
            }
            tweaks.push(Tweak {
                id: t.id,
                page: t.page,
                section: t.section,
                title: t.title,
                desc: t.desc,
                icon: t.icon,
                risk: t.risk,
                effect: t.effect,
                settings,
            });
        }
        Ok(Self { tweaks })
    }

    pub fn get(&self, id: &str) -> Option<&Tweak> {
        self.tweaks.iter().find(|t| t.id == id)
    }

    /// Every registry target any tweak may write: the broker's allow-list.
    pub fn targets(&self) -> HashSet<RegTarget> {
        self.tweaks
            .iter()
            .flat_map(|t| t.settings.iter().map(|s| s.target.clone()))
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builtin_catalog_is_valid() {
        let c = Catalog::parse(BUILTIN).unwrap();
        assert!(c.tweaks.len() >= 6);
        assert!(c.get("boot.fast_startup_off").unwrap().needs_admin());
        assert!(!c.get("explorer.show_extensions").unwrap().needs_admin());
        // HKCU, but under the ACL-protected policy branch.
        assert!(c.get("privacy.search_web_off").unwrap().needs_admin());
    }

    #[test]
    fn rejects_duplicates() {
        let one = r#"[[tweak]]
id = "a"
page = "p"
section = { ar = "x", en = "x" }
title = { ar = "x", en = "x" }
desc = { ar = "x", en = "x" }
risk = "safe"
effect = "immediate"
[[tweak.set]]
key = 'HKCU\Software\X'
value = "v"
on = { dword = 1 }
"#;
        assert!(Catalog::parse(&format!("{one}\n{one}")).is_err());
    }
}
