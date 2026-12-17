//! State and wording of the right-click menu page. Entries are shown or hidden through
//! the same tray, review and history as every other change.

use crate::ui::{MenuItem, ltr};
use rwm_core::journal::Change;
use rwm_core::{RegData, RegTarget};
use rwm_win::shellmenu::Entry;
use std::collections::BTreeMap;

/// Journal tag of menu changes.
pub const TAG: &str = "menu";

pub struct Menus {
    pub entries: Option<Vec<Entry>>,
    pub loading: bool,
    /// entry id → wanted state (true = shown)
    pub staged: BTreeMap<String, bool>,
    /// 0 other programs, 1 Windows, 2 all
    pub filter: i32,
}

/// Where an entry appears, in words. Folder and Directory read the same to a user.
pub fn place_ar(loc: &str) -> &'static str {
    match loc {
        "*" => l!("الملفات", "files"),
        "AllFilesystemObjects" => l!("الملفات والمجلدات", "files and folders"),
        "Directory" | "Folder" => l!("المجلدات", "folders"),
        r"Directory\Background" => l!("داخل مجلد", "inside a folder"),
        "DesktopBackground" => l!("سطح المكتب", "the desktop"),
        "Drive" => l!("الأقراص", "drives"),
        r"LibraryFolder\background" => l!("داخل مكتبة", "inside a library"),
        _ => "",
    }
}

fn places_ar(e: &Entry) -> String {
    let mut v: Vec<String> = Vec::new();
    for p in &e.places {
        let w = place_ar(p);
        if !w.is_empty() && !v.iter().any(|x| x == w) {
            v.push(w.to_string());
        }
    }
    // a packaged command for some file types: name a few, count the rest
    match e.file_types.len() {
        0 => {}
        n if n <= 4 => v.push(lf!("ملفات {}", "{} files", ltr(&e.file_types.join(" ")))),
        n => v.push(lf!(
            "ملفات {} و{} أخرى",
            "{} files and {} more",
            ltr(&e.file_types[..3].join(" ")),
            crate::lang::count(n - 3, ["نوع واحد", "نوعين", "أنواع", "نوعًا"], ["type", "types"])
        )),
    }
    v.join(crate::lang::comma())
}

impl Menus {
    pub fn new() -> Self {
        Self { entries: None, loading: false, staged: BTreeMap::new(), filter: 0 }
    }

    fn entry(&self, id: &str) -> Option<&Entry> {
        self.entries.iter().flatten().find(|e| e.id == id)
    }

    pub fn toggle(&mut self, id: &str) {
        let Some(e) = self.entry(id) else { return };
        if e.protected {
            return;
        }
        let (now, wanted) = (e.enabled, !self.staged.get(id).copied().unwrap_or(e.enabled));
        if wanted == now {
            self.staged.remove(id);
        } else {
            self.staged.insert(id.to_string(), wanted);
        }
    }

    fn visible(&self, query: &str) -> Vec<&Entry> {
        let q = query.trim().to_lowercase();
        self.entries
            .iter()
            .flatten()
            .filter(|e| match self.filter {
                0 => !e.microsoft,
                1 => e.microsoft,
                _ => true,
            })
            .filter(|e| q.is_empty() || e.caption.to_lowercase().contains(&q) || e.program().to_lowercase().contains(&q))
            .collect()
    }

    /// Program headings, then their entries.
    pub fn items(&self, query: &str) -> Vec<MenuItem> {
        let mut out: Vec<MenuItem> = Vec::new();
        let list = self.visible(query);
        let mut last = None;
        for e in &list {
            let program = e.program();
            if last.as_deref() != Some(program.as_str()) {
                let n = list.iter().filter(|x| x.program() == program).count();
                out.push(MenuItem {
                    kind: 0,
                    title: if program.is_empty() { l!("برنامج غير معروف", "Unknown app").into() } else { ltr(&program).into() },
                    detail: if n > 1 { crate::lang::count(n, ["عنصر واحد", "عنصران", "عناصر", "عنصرًا"], ["item", "items"]).into() } else { "".into() },
                    ..Default::default()
                });
                last = Some(program.clone());
            }
            let staged = self.staged.get(&e.id).copied();
            let on = staged.unwrap_or(e.enabled);
            out.push(MenuItem {
                kind: 1,
                id: e.id.clone().into(),
                title: ltr(&e.caption).into(),
                places: lf!("يظهر عند النقر على: {}", "Shows when you right-click: {}", places_ar(e)).into(),
                detail: e.file.as_ref().map(|f| ltr(&f.to_string_lossy())).unwrap_or_default().into(),
                tag: if e.extended {
                    l!("مع Shift", "With Shift").into()
                } else if e.packaged {
                    l!("قائمة Windows 11", "Windows 11 menu").into()
                } else {
                    "".into()
                },
                on,
                staged: staged.is_some(),
                locked: e.protected,
                warn: false,
                on_text: l!("يظهر", "Shown").into(),
                off_text: l!("مخفي", "Hidden").into(),
                lock_text: l!("يحتاجه المستكشف", "File Explorer needs it").into(),
                action: "".into(),
                bare: false,
                open: false,
                can_open: false,
                note: match staged {
                    Some(true) => l!("سيظهر في القائمة بعد التطبيق", "Shows in the menu after you apply").into(),
                    Some(false) => l!("سيُخفى من القائمة بعد التطبيق", "Hidden from the menu after you apply").into(),
                    None => "".into(),
                },
            });
        }
        if !out.is_empty() {
            out.push(MenuItem { kind: 2, ..Default::default() });
        }
        out
    }

    pub fn summary(&self) -> String {
        let Some(all) = &self.entries else { return String::new() };
        let others = all.iter().filter(|e| !e.microsoft).count();
        let off = all.iter().filter(|e| !e.enabled).count();
        let mut s = lf!(
            "{} في القائمة، منها {} من برامج أخرى",
            "{} in the menu, {} of them from other apps",
            crate::lang::count(all.len(), ["عنصر واحد", "عنصران", "عناصر", "عنصرًا"], ["item", "items"]),
            others
        );
        if off > 0 {
            s.push_str(&lf!("، و{} مخفية", ", {} hidden", off));
        }
        s.push_str(l!(
            ". في Windows 11 تظهر أغلبها تحت «عرض مزيد من الخيارات»، وما عليه وسم «قائمة Windows 11» يظهر في القائمة الأولى.",
            ". In Windows 11 most of them are under “Show more options”; entries tagged “Windows 11 menu” show in the first menu."
        ));
        s
    }

    pub fn needs_admin(&self) -> bool {
        self.staged.keys().filter_map(|id| self.entry(id)).any(|e| e.targets.iter().any(RegTarget::needs_admin))
    }

    /// Only the values that actually change: a command already hidden in one place is left as it is.
    pub fn changes(&self, read: &mut dyn FnMut(&RegTarget) -> Result<Option<RegData>, String>) -> Result<Vec<Change>, String> {
        let mut out = Vec::new();
        for (id, on) in &self.staged {
            let Some(e) = self.entry(id) else { continue };
            let after = e.change_data(*on);
            for t in &e.targets {
                let before = read(t)?;
                if before.is_some() != after.is_some() {
                    out.push(Change { tweak: TAG.into(), target: t.clone(), before, after: after.clone() });
                }
            }
        }
        Ok(out)
    }

    pub fn label_parts(&self) -> Vec<String> {
        let name = |id: &String| self.entry(id).map(|e| e.caption.clone()).unwrap_or_default();
        let hide: Vec<_> = self.staged.iter().filter(|(_, on)| !**on).map(|(id, _)| name(id)).collect();
        let show: Vec<_> = self.staged.iter().filter(|(_, on)| **on).map(|(id, _)| name(id)).collect();
        let mut parts = Vec::new();
        if !hide.is_empty() {
            parts.push(lf!("إخفاء من قائمة الزر الأيمن: {}", "Hide from the context menu: {}", hide.join(crate::lang::comma())));
        }
        if !show.is_empty() {
            parts.push(lf!("إظهار في قائمة الزر الأيمن: {}", "Show in the context menu: {}", show.join(crate::lang::comma())));
        }
        parts
    }

    pub fn preview(&self) -> Vec<(String, String, String, String)> {
        let word = |b: bool| if b { l!("يظهر", "Shown") } else { l!("مخفي", "Hidden") };
        self.staged
            .iter()
            .filter_map(|(id, on)| {
                let e = self.entry(id)?;
                let target = e.targets.first().map(|t| t.to_string()).unwrap_or_default();
                Some((e.caption.clone(), target, word(e.enabled).to_string(), word(*on).to_string()))
            })
            .collect()
    }

    pub fn tool_card_status(&self) -> String {
        match &self.entries {
            Some(l) => {
                let n = l.iter().filter(|e| !e.microsoft && e.enabled).count();
                lf!("{} من برامج أخرى", "{} from other apps", crate::lang::count(n, ["عنصر واحد", "عنصران", "عناصر", "عنصرًا"], ["item", "items"]))
            }
            None => l!("ما تضيفه البرامج إلى قائمة الزر الأيمن", "What apps add to the context menu").into(),
        }
    }
}
