//! The classic right-click menu: commands (`shell\<verb>`) and menu extensions
//! (`shellex\ContextMenuHandlers`) registered for files, folders, drives and backgrounds.
//!
//! Windows 11's own menu also lists commands that installed packages declare
//! (`FileExplorerContextMenus` in their manifest); those are listed here too.
//!
//! Everything is read from the registry, manifests and version resources: no extension is
//! loaded or instantiated, so a broken one cannot hang or crash the app. Turning an entry
//! off uses the documented switches (`LegacyDisable`, `Shell Extensions\Blocked`) through
//! the same journal as every other change.

use crate::registry;
use rwm_core::policy::{self, MENU_LOCATIONS};
use rwm_core::{Hive, RegData, RegTarget};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// One line of the menu, possibly registered in several places (and in both hives).
#[derive(Debug, Clone)]
pub struct Entry {
    /// Stable id: `h:{CLSID}` for an extension, `v:<caption>|<program>` for a command.
    pub id: String,
    pub caption: String,
    /// A menu extension (COM handler) rather than a command.
    pub extension: bool,
    pub clsid: Option<String>,
    /// The program file behind it (EXE for a command, DLL for an extension).
    pub file: Option<PathBuf>,
    /// From the file's version resource.
    pub company: String,
    pub product: String,
    pub microsoft: bool,
    /// Shown only with Shift held down.
    pub extended: bool,
    /// Where it appears: keys of [`MENU_LOCATIONS`].
    pub places: Vec<&'static str>,
    /// File types it appears for (".png"), for a packaged command.
    pub file_types: Vec<String>,
    /// Declared by an installed package: shown in the Windows 11 menu itself.
    pub packaged: bool,
    /// Verb names (commands only), for the protection check.
    pub verbs: Vec<String>,
    /// The values that turn it off: `LegacyDisable` on each command key, or the
    /// Blocked-list values for an extension.
    pub targets: Vec<RegTarget>,
    pub enabled: bool,
    /// Explorer needs it: listed, never turned off.
    pub protected: bool,
}

impl Entry {
    /// The program name to group by.
    pub fn program(&self) -> String {
        if !placeholder(&self.product) {
            return self.product.clone();
        }
        if !placeholder(&self.company) {
            return self.company.clone();
        }
        self.file.as_ref().and_then(|f| f.file_stem()).map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    }

    /// The data each target gets to show (`on`, the value is deleted) or hide it.
    pub fn change_data(&self, on: bool) -> Option<RegData> {
        if on {
            None
        } else if self.extension {
            Some(RegData::Sz(self.caption.clone()))
        } else {
            Some(RegData::Sz(String::new()))
        }
    }
}

const ROOTS: [Hive; 2] = [Hive::LocalMachine, Hive::CurrentUser];

fn text(v: &[(String, RegData)], name: &str) -> Option<String> {
    v.iter().find(|(n, _)| n.eq_ignore_ascii_case(name)).and_then(|(_, d)| match d {
        RegData::Sz(s) | RegData::ExpandSz(s) => Some(s.trim_matches('\0').trim().to_string()),
        _ => None,
    })
}

fn has(v: &[(String, RegData)], name: &str) -> bool {
    v.iter().any(|(n, _)| n.eq_ignore_ascii_case(name))
}

/// "&Open with Code" → "Open with Code"; resolves "@dll,-id" strings.
fn caption_text(raw: &str) -> String {
    let s = if raw.starts_with('@') { crate::tasks::indirect(raw) } else { raw.to_string() };
    s.replace("&&", "\u{1}").replace('&', "").replace('\u{1}', "&").trim().to_string()
}

/// Per-user registration first, as COM looks it up.
fn class_values(clsid: &str, sub: &str) -> Vec<(String, RegData)> {
    for h in [Hive::CurrentUser, Hive::LocalMachine] {
        let key = if sub.is_empty() { format!(r"Software\Classes\CLSID\{clsid}") } else { format!(r"Software\Classes\CLSID\{clsid}\{sub}") };
        if let Ok(v) = registry::values(h, &key)
            && !v.is_empty()
        {
            return v;
        }
    }
    Vec::new()
}

fn class_file(clsid: &str) -> Option<PathBuf> {
    // InprocServer32 holds a bare path (spaces and all); LocalServer32 a command line
    if let Some(dll) = text(&class_values(clsid, "InprocServer32"), "").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(crate::startup::expand(dll.trim_matches('"'))));
    }
    let raw = text(&class_values(clsid, "LocalServer32"), "")?;
    let (exe, _) = crate::apps::split_command(&raw);
    (!exe.is_empty()).then(|| PathBuf::from(exe))
}

/// Empty, or a template left in by the vendor ("TODO: <Product name>", "xPFileDescription").
fn placeholder(s: &str) -> bool {
    let u = s.to_ascii_uppercase();
    s.trim().is_empty() || s.contains('<') || u.starts_with("TODO") || u.contains("FILEDESCRIPTION") || u.contains("PRODUCTNAME") || u.contains("COMPANYNAME")
}

/// "Microsoft® Windows® Operating System" → "Windows"; drops ® and ™.
fn product_name(fi: &FileInfo) -> String {
    let raw = [&fi.product, &fi.description, &fi.company].into_iter().find(|s| !placeholder(s)).map(String::as_str).unwrap_or("");
    let p: String = raw.replace(['®', '™'], "").split_whitespace().collect::<Vec<_>>().join(" ");
    if p.eq_ignore_ascii_case("Microsoft Windows Operating System") || p.eq_ignore_ascii_case("Windows Operating System") {
        return "Windows".into();
    }
    p
}

fn blocked(hive: Hive) -> Vec<String> {
    registry::values(hive, policy::BLOCKED_EXTENSIONS).unwrap_or_default().into_iter().map(|(n, _)| n.to_ascii_lowercase()).collect()
}

#[derive(Default, Clone)]
struct FileInfo {
    company: String,
    product: String,
    description: String,
}

/// CompanyName, ProductName and FileDescription from a file's version resource.
fn file_info(path: &Path) -> FileInfo {
    use windows::Win32::Storage::FileSystem::{GetFileVersionInfoSizeW, GetFileVersionInfoW, VerQueryValueW};
    use windows::core::PCWSTR;
    let w = crate::process::wide(path);
    let size = unsafe { GetFileVersionInfoSizeW(PCWSTR(w.as_ptr()), None) };
    if size == 0 {
        return FileInfo::default();
    }
    let mut buf = vec![0u8; size as usize];
    if unsafe { GetFileVersionInfoW(PCWSTR(w.as_ptr()), None, size, buf.as_mut_ptr().cast()) }.is_err() {
        return FileInfo::default();
    }
    let query = |sub: &str| -> Option<(*const u8, u32)> {
        let q = crate::process::wide(sub);
        let mut p: *mut core::ffi::c_void = std::ptr::null_mut();
        let mut len = 0u32;
        let ok = unsafe { VerQueryValueW(buf.as_ptr().cast(), PCWSTR(q.as_ptr()), &mut p, &mut len) }.as_bool();
        (ok && !p.is_null() && len > 0).then_some((p as *const u8, len))
    };
    // the first translation, then US English / Unicode as a fallback
    let mut langs = Vec::new();
    if let Some((p, len)) = query(r"\VarFileInfo\Translation")
        && len >= 4
    {
        let t = unsafe { std::slice::from_raw_parts(p.cast::<u16>(), 2) };
        langs.push(format!("{:04x}{:04x}", t[0], t[1]));
    }
    langs.push("040904b0".into());
    langs.push("040904e4".into());
    let string = |name: &str| -> String {
        for l in &langs {
            if let Some((p, len)) = query(&format!(r"\StringFileInfo\{l}\{name}")) {
                let s = unsafe { std::slice::from_raw_parts(p.cast::<u16>(), len as usize) };
                let s = String::from_utf16_lossy(s).trim_end_matches('\0').trim().to_string();
                if !s.is_empty() {
                    return s;
                }
            }
        }
        String::new()
    };
    FileInfo { company: string("CompanyName"), product: string("ProductName"), description: string("FileDescription") }
}

/// Is `clsid` registered as a menu extension in one of the shared locations, or declared
/// as a menu command by an installed package? The helper checks this before blocking
/// anything, so only menu extensions can be blocked.
pub fn is_menu_handler(clsid: &str) -> bool {
    is_registered_handler(clsid) || crate::appx::menu_commands().unwrap_or_default().iter().any(|c| c.clsid.eq_ignore_ascii_case(clsid))
}

fn is_registered_handler(clsid: &str) -> bool {
    ROOTS.iter().any(|&h| {
        MENU_LOCATIONS.iter().any(|loc| {
            let key = format!(r"Software\Classes\{loc}\shellex\ContextMenuHandlers");
            registry::subkeys(h, &key).unwrap_or_default().iter().any(|name| {
                name.eq_ignore_ascii_case(clsid)
                    || text(&registry::values(h, &format!(r"{key}\{name}")).unwrap_or_default(), "").is_some_and(|v| v.eq_ignore_ascii_case(clsid))
            })
        })
    })
}

/// Every command and extension in the shared locations, merged: the same command added
/// by one program to several places is one entry.
pub fn list() -> Vec<Entry> {
    let mut info_cache: HashMap<PathBuf, FileInfo> = HashMap::new();
    let mut info = |f: &Option<PathBuf>| -> FileInfo {
        match f {
            Some(p) => info_cache.entry(p.clone()).or_insert_with(|| file_info(p)).clone(),
            None => FileInfo::default(),
        }
    };
    let blocked_m = blocked(Hive::LocalMachine);
    let blocked_u = blocked(Hive::CurrentUser);
    let mut out: Vec<Entry> = Vec::new();

    for &hive in &ROOTS {
        for &loc in &MENU_LOCATIONS {
            // ---- commands
            let shell = format!(r"Software\Classes\{loc}\shell");
            for verb in registry::subkeys(hive, &shell).unwrap_or_default() {
                let key = format!(r"{shell}\{verb}");
                let v = registry::values(hive, &key).unwrap_or_default();
                if has(&v, "ProgrammaticAccessOnly") {
                    continue;
                }
                let raw = text(&v, "MUIVerb").filter(|s| !s.is_empty()).or_else(|| text(&v, "").filter(|s| !s.is_empty())).unwrap_or_else(|| verb.clone());
                let mut caption = caption_text(&raw);
                if caption.is_empty() {
                    caption = verb.clone();
                }
                let command = text(&registry::values(hive, &format!(r"{key}\command")).unwrap_or_default(), "");
                let file = match command.filter(|c| !c.is_empty()) {
                    Some(c) => {
                        let (exe, _) = crate::apps::split_command(&c);
                        (!exe.is_empty()).then(|| PathBuf::from(exe))
                    }
                    None => text(&v, "ExplorerCommandHandler")
                        .or_else(|| text(&registry::values(hive, &format!(r"{key}\command")).unwrap_or_default(), "DelegateExecute"))
                        .filter(|c| policy::is_guid(c))
                        .and_then(|c| class_file(&c)),
                };
                let fi = info(&file);
                // by the publisher, not the folder: third-party extensions often sit in System32
                let microsoft = fi.company.to_lowercase().contains("microsoft") || (file.is_none() && policy::is_protected_verb(&verb));
                let product = product_name(&fi);
                let id = format!("v:{}|{}", caption.to_lowercase(), product.to_lowercase());
                let target = policy::menu_verb_target(hive, loc, &verb);
                let enabled = !has(&v, "LegacyDisable");
                let extended = has(&v, "Extended");
                match out.iter_mut().find(|e| e.id == id) {
                    Some(e) => {
                        if !e.places.contains(&loc) {
                            e.places.push(loc);
                        }
                        if !e.verbs.iter().any(|x| x.eq_ignore_ascii_case(&verb)) {
                            e.verbs.push(verb.clone());
                        }
                        e.protected |= policy::is_protected_verb(&verb);
                        e.enabled &= enabled;
                        e.extended &= extended;
                        e.targets.push(target);
                    }
                    None => out.push(Entry {
                        id,
                        caption,
                        extension: false,
                        clsid: None,
                        product,
                        company: fi.company,
                        file,
                        microsoft,
                        extended,
                        places: vec![loc],
                        file_types: Vec::new(),
                        packaged: false,
                        protected: policy::is_protected_verb(&verb),
                        verbs: vec![verb],
                        targets: vec![target],
                        enabled,
                    }),
                }
            }

            // ---- extensions
            let handlers = format!(r"Software\Classes\{loc}\shellex\ContextMenuHandlers");
            for name in registry::subkeys(hive, &handlers).unwrap_or_default() {
                let clsid = if policy::is_guid(&name) {
                    name.clone()
                } else {
                    match text(&registry::values(hive, &format!(r"{handlers}\{name}")).unwrap_or_default(), "") {
                        Some(c) if policy::is_guid(&c) => c,
                        _ => continue, // disabled by another tool (e.g. "-{…}") or not a class
                    }
                };
                let id = format!("h:{}", clsid.to_lowercase());
                if let Some(e) = out.iter_mut().find(|e| e.id == id) {
                    if !e.places.contains(&loc) {
                        e.places.push(loc);
                    }
                    continue;
                }
                let class = class_values(&clsid, "");
                let file = class_file(&clsid);
                if class.is_empty() && file.is_none() {
                    continue; // left behind by an uninstalled program: nothing loads
                }
                let fi = info(&file);
                let named = text(&class, "").filter(|s| !s.is_empty() && !policy::is_guid(s));
                let caption = named.or_else(|| (!policy::is_guid(&name)).then(|| name.clone())).unwrap_or_else(|| {
                    if fi.description.is_empty() { clsid.clone() } else { fi.description.clone() }
                });
                let lower = clsid.to_lowercase();
                let mut targets = vec![policy::menu_block_target(Hive::LocalMachine, &clsid)];
                if blocked_u.contains(&lower) {
                    targets.push(policy::menu_block_target(Hive::CurrentUser, &clsid));
                }
                out.push(Entry {
                    id,
                    caption: {
                        let c = caption_text(&caption);
                        c.strip_suffix(" Class").or_else(|| c.strip_suffix(" class")).map(str::to_string).unwrap_or(c)
                    },
                    extension: true,
                    microsoft: fi.company.to_lowercase().contains("microsoft"),
                    product: product_name(&fi),
                    company: fi.company,
                    file,
                    extended: false,
                    places: vec![loc],
                    file_types: Vec::new(),
                    packaged: false,
                    verbs: Vec::new(),
                    protected: policy::is_protected_menu_handler(&clsid),
                    enabled: !blocked_m.contains(&lower) && !blocked_u.contains(&lower),
                    targets,
                    clsid: Some(clsid),
                });
            }
        }
    }
    packaged(&mut out, &blocked_m, &blocked_u);
    out.sort_by_key(|e| (e.program().to_lowercase(), e.caption.to_lowercase()));
    out
}

/// "OpenTerminalHere" → "Open Terminal Here"; "AskM365Copilot" → "Ask M365 Copilot";
/// a leading sort letter ("ATopItem…") is dropped.
fn verb_words(id: &str) -> String {
    let c: Vec<char> = id.chars().collect();
    let start = if c.len() > 2 && c[0] == 'A' && c[1].is_uppercase() && c[2].is_lowercase() { 1 } else { 0 };
    let mut out = String::new();
    for i in start..c.len() {
        let (prev, next) = (if i > start { Some(c[i - 1]) } else { None }, c.get(i + 1).copied());
        // a word starts at a capital after a small letter or a digit, or at the last capital of an acronym
        let gap = c[i].is_uppercase()
            && prev.is_some_and(|p| p.is_lowercase() || p.is_ascii_digit() || (p.is_uppercase() && next.is_some_and(char::is_lowercase)));
        if gap {
            out.push(' ');
        }
        out.push(c[i]);
    }
    out.replace('_', " ")
}

/// Commands declared by installed packages for the Windows 11 menu.
fn packaged(out: &mut Vec<Entry>, blocked_m: &[String], blocked_u: &[String]) {
    for c in crate::appx::menu_commands().unwrap_or_default() {
        let id = format!("p:{}", c.clsid.to_lowercase());
        if out.iter().any(|e| e.id == id || e.clsid.as_deref().is_some_and(|x| x.eq_ignore_ascii_case(&c.clsid))) {
            continue;
        }
        let lower = c.clsid.to_lowercase();
        let mut targets = vec![policy::menu_block_target(Hive::LocalMachine, &c.clsid)];
        if blocked_u.contains(&lower) {
            targets.push(policy::menu_block_target(Hive::CurrentUser, &c.clsid));
        }
        let mut places = Vec::new();
        let mut file_types = Vec::new();
        for t in &c.types {
            match MENU_LOCATIONS.iter().find(|l| l.eq_ignore_ascii_case(t)) {
                Some(l) if !places.contains(l) => places.push(*l),
                Some(_) => {}
                None if t.starts_with('.') => file_types.push(t.to_lowercase()),
                None => {}
            }
        }
        out.push(Entry {
            id,
            caption: verb_words(&c.verb),
            extension: true,
            clsid: Some(c.clsid.clone()),
            file: Some(c.location.clone()),
            company: c.publisher.clone(),
            product: c.display.clone(),
            microsoft: c.windows,
            extended: false,
            places,
            file_types,
            packaged: true,
            verbs: Vec::new(),
            targets,
            enabled: !blocked_m.contains(&lower) && !blocked_u.contains(&lower),
            protected: false,
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn captions() {
        assert_eq!(caption_text("&Open with Code"), "Open with Code");
        assert_eq!(caption_text("Save && Run"), "Save & Run");
        assert_eq!(verb_words("OpenTerminalHere"), "Open Terminal Here");
        assert_eq!(verb_words("AskM365Copilot"), "Ask M365 Copilot");
        assert_eq!(verb_words("ATopItemWinRAR"), "Top Item Win RAR");
        assert_eq!(verb_words("AShellEdit"), "Shell Edit");
        assert_eq!(verb_words("EditInPaint"), "Edit In Paint");
    }

    #[test]
    fn reads_the_menu_of_this_machine() {
        let l = list();
        assert!(!l.is_empty());
        // every entry can be turned off through a value the helper accepts
        for e in &l {
            assert!(!e.targets.is_empty(), "{e:?}");
            for t in &e.targets {
                assert!(policy::classify(t).is_some(), "{t}");
            }
            if let Some(c) = &e.clsid {
                assert!(is_menu_handler(c), "{c}");
            }
        }
        assert!(!is_menu_handler("{20D04FE0-3AEA-1069-A2D8-08002B30309D}"), "This PC is not a menu extension");
    }
}
