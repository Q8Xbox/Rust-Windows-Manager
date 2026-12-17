//! The New menu (right-click → New): file types with a `ShellNew` key under
//! `.ext` or `.ext\<ProgID>`, in either hive. A type is listed by one of its maker values
//! (`NullFile`, `Data`, `FileName`, …). Hiding moves each maker to a twin named
//! `RwmHidden.<name>` in the same key, which Explorer ignores; showing moves it back.
//! Nothing else in the key is touched.

use crate::registry;
use rwm_core::policy::{self, HIDDEN_PREFIX};
use rwm_core::{Hive, RegData, RegTarget};

/// One maker value, in whichever of its two names it currently has.
#[derive(Debug, Clone)]
pub struct Maker {
    /// The name Explorer reads.
    pub visible: RegTarget,
    /// The twin that keeps it while hidden.
    pub hidden: RegTarget,
    pub data: RegData,
    pub shown: bool,
}

#[derive(Debug, Clone)]
pub struct NewItem {
    /// ".txt", or "Folder" for New folder.
    pub class: String,
    pub title: String,
    pub shown: bool,
    /// New folder and New shortcut: listed, never hidden.
    pub protected: bool,
    pub makers: Vec<Maker>,
}

const HIVES: [Hive; 2] = [Hive::CurrentUser, Hive::LocalMachine];

fn text(h: Hive, key: &str, name: &str) -> Option<String> {
    registry::values(h, key).ok()?.into_iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).and_then(|(_, d)| match d {
        RegData::Sz(s) | RegData::ExpandSz(s) => Some(s.trim_matches('\0').trim().to_string()).filter(|s| !s.is_empty()),
        _ => None,
    })
}

/// Per-user first, as the merged HKCR view reads it.
fn class_text(class: &str, name: &str) -> Option<String> {
    HIVES.iter().find_map(|&h| text(h, &format!(r"Software\Classes\{class}"), name))
}

fn resolve(s: &str) -> String {
    let t = if s.starts_with('@') { crate::tasks::indirect(s) } else { s.to_string() };
    t.replace('&', "").trim().to_string()
}

fn class_exists(class: &str) -> bool {
    HIVES.iter().any(|&h| registry::values(h, &format!(r"Software\Classes\{class}")).is_ok_and(|v| !v.is_empty()) || registry::subkeys(h, &format!(r"Software\Classes\{class}")).is_ok_and(|v| !v.is_empty()))
}

/// The makers in one ShellNew key, shown or hidden.
fn makers_in(h: Hive, key: &str, out: &mut Vec<Maker>) {
    for (name, data) in registry::values(h, key).unwrap_or_default() {
        let Some((maker, hidden)) = policy::shellnew_value(&name) else { continue };
        let at = |v: String| RegTarget { hive: h, key: key.to_string(), value: v };
        out.push(Maker { visible: at(maker.to_string()), hidden: at(format!("{HIDDEN_PREFIX}{maker}")), data, shown: !hidden });
    }
}

fn item(class: &str, keys: &[String], progid: Option<&str>) -> Option<NewItem> {
    let mut makers = Vec::new();
    let mut named = None;
    for k in keys {
        for &h in &HIVES {
            let before = makers.len();
            makers_in(h, k, &mut makers);
            if makers.len() > before && named.is_none() {
                named = text(h, k, "MenuText").or_else(|| text(h, k, "ItemName")).map(|s| resolve(&s)).filter(|s| !s.is_empty());
            }
        }
    }
    if makers.is_empty() {
        return None;
    }
    // a value shown and its twin both present: the shown one counts
    let title = named
        .or_else(|| progid.and_then(|p| class_text(p, "FriendlyTypeName").map(|s| resolve(&s)).filter(|s| !s.is_empty())))
        .or_else(|| progid.and_then(|p| class_text(p, "")))
        .unwrap_or_else(|| class.to_string());
    Some(NewItem {
        class: class.to_string(),
        shown: makers.iter().any(|m| m.shown),
        protected: policy::is_protected_shellnew(class),
        title,
        makers,
    })
}

/// Every type in the New menu, by title.
pub fn list() -> Vec<NewItem> {
    let mut exts: Vec<String> = Vec::new();
    for &h in &HIVES {
        for k in registry::subkeys(h, "Software\\Classes").unwrap_or_default() {
            if k.starts_with('.') && k.len() > 1 && !exts.iter().any(|e| e.eq_ignore_ascii_case(&k)) {
                exts.push(k);
            }
        }
    }
    let mut out = Vec::new();
    if let Some(i) = item("Folder", &[r"Software\Classes\Folder\ShellNew".to_string()], None) {
        out.push(i);
    }
    for ext in exts {
        // Explorer reads `.ext\ShellNew` and `.ext\<its ProgID>\ShellNew`, and only for a registered type
        let progid = class_text(&ext, "");
        let mut keys = vec![format!(r"Software\Classes\{ext}\ShellNew")];
        if let Some(p) = &progid {
            keys.push(format!(r"Software\Classes\{ext}\{p}\ShellNew"));
        }
        let quick = keys.iter().any(|k| HIVES.iter().any(|&h| registry::values(h, k).is_ok_and(|v| !v.is_empty())));
        if !quick || !progid.as_deref().is_some_and(class_exists) {
            continue;
        }
        if let Some(i) = item(&ext, &keys, progid.as_deref()) {
            out.push(i);
        }
    }
    out.sort_by_key(|i| i.title.to_lowercase());
    out
}

/// Explorer keeps the New menu in a cache; dropping it makes Explorer read the types again.
pub fn clear_cache() {
    let hkcu = winreg::RegKey::predef(winreg::enums::HKEY_CURRENT_USER);
    let _ = hkcu.delete_subkey_all(r"Software\Microsoft\Windows\CurrentVersion\Explorer\Discardable\PostSetup\ShellNew");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_new_menu_of_this_machine() {
        let l = list();
        assert!(l.iter().any(|i| i.class == "Folder" && i.protected), "New folder is listed and kept");
        for i in &l {
            for m in &i.makers {
                assert!(policy::classify(&m.visible).is_some() && policy::classify(&m.hidden).is_some(), "{}", m.visible);
            }
        }
    }
}
