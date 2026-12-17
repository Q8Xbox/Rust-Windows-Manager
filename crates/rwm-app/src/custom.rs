//! State and wording of the "menus and shortcuts" page: the Win+X menu, the New menu,
//! Send to, Start menu shortcuts and Run commands. Every entry is a switch over one or
//! more values (registry values or shortcut files), staged, reviewed and journaled like
//! every other change.

use crate::ui::{MenuItem, count_ar, ltr};
use rwm_core::journal::Change;
use rwm_core::{Hive, RegData, RegTarget};
use std::collections::BTreeMap;
use std::path::Path;

/// Journal tag of these changes.
pub const TAG: &str = "custom";

pub const TAB_WINX: i32 = 0;
pub const TAB_NEW: i32 = 1;
pub const TAB_SENDTO: i32 = 2;
pub const TAB_START: i32 = 3;
pub const TAB_RUN: i32 = 4;

/// One value and what it holds with the entry on and off.
#[derive(Debug, Clone)]
pub struct Switch {
    pub target: RegTarget,
    pub on: Option<RegData>,
    pub off: Option<RegData>,
}

#[derive(Debug, Clone)]
pub struct Toggle {
    pub id: String,
    pub tab: i32,
    /// Heading it is listed under (and its order).
    pub group: (u32, String),
    pub title: String,
    pub places: String,
    pub detail: String,
    pub tag: String,
    pub warn: bool,
    pub on: bool,
    pub locked: bool,
    pub switches: Vec<Switch>,
    /// Start menu and Run entries that are not a problem are only listed when searched for.
    pub quiet: bool,
    /// Removing it deletes it (undo from history) rather than hiding it.
    pub removes: bool,
}

impl Toggle {
    fn matches(&self, q: &str) -> bool {
        q.is_empty() || [&self.title, &self.detail, &self.places].iter().any(|s| s.to_lowercase().contains(q))
    }
}

/// The group headings of the Win+X menu, top first.
fn winx_heading(rank: usize, count: usize) -> String {
    match (rank, count) {
        (0, n) if n > 1 => "أعلى القائمة".into(),
        (r, n) if r + 1 == n && n > 1 => "أسفل القائمة".into(),
        (_, 3) => "وسط القائمة".into(),
        (r, _) => format!("المجموعة {}", r + 1),
    }
}

fn link_detail(link: Option<&rwm_win::shortcuts::Link>, fallback: &str) -> String {
    match link {
        Some(l) if !l.target.is_empty() => {
            if l.args.trim().is_empty() { l.target.clone() } else { format!("{} {}", l.target, l.args.trim()) }
        }
        _ => fallback.to_string(),
    }
}

/// A hidden-or-shown menu file: shown = the file in its folder; hidden = the file kept aside.
fn menu_file(tab: i32, f: &rwm_win::shortcuts::MenuFile, group: (u32, String)) -> Toggle {
    let data = Some(RegData::Binary(f.bytes.clone()));
    let mut title = f.title.clone();
    if f.link.as_ref().is_some_and(|l| l.run_as) {
        title.push_str(" (مسؤول)");
    }
    Toggle {
        id: format!("{}:{}", if tab == TAB_WINX { "x" } else { "s" }, f.home),
        tab,
        group,
        title,
        places: String::new(),
        // a Win+X entry without a path opens a Settings or Control Panel page: no file to name
        detail: link_detail(f.link.as_ref(), if tab == TAB_WINX { "" } else { &f.name }),
        tag: String::new(),
        warn: false,
        on: f.shown,
        locked: false,
        // shown: write it in its folder first, then clear the hidden copy (and the reverse)
        switches: vec![
            Switch { target: f.home.clone(), on: data.clone(), off: None },
            Switch { target: f.hidden_at.clone(), on: None, off: data },
        ],
        quiet: false,
        removes: false,
    }
}

fn winx() -> Vec<Toggle> {
    let files = rwm_win::shortcuts::winx();
    let mut groups: Vec<u32> = files.iter().map(|f| f.group).collect();
    groups.dedup();
    files
        .iter()
        .map(|f| {
            let rank = groups.iter().position(|g| *g == f.group).unwrap_or(0);
            menu_file(TAB_WINX, f, (rank as u32, winx_heading(rank, groups.len())))
        })
        .collect()
}

fn send_to() -> Vec<Toggle> {
    rwm_win::shortcuts::send_to().iter().map(|f| menu_file(TAB_SENDTO, f, (0, String::new()))).collect()
}

fn new_menu() -> Vec<Toggle> {
    rwm_win::shellnew::list()
        .into_iter()
        .map(|i| {
            let places = if i.class == "Folder" { "ينشئ مجلدًا جديدًا".to_string() } else { format!("ينشئ ملفًا جديدًا بامتداد {}", ltr(i.class.trim_start_matches('.'))) };
            Toggle {
                id: format!("n:{}", i.class.to_lowercase()),
                tab: TAB_NEW,
                group: (0, String::new()),
                title: i.title.clone(),
                places,
                detail: String::new(),
                tag: String::new(),
                warn: false,
                on: i.shown,
                locked: i.protected,
                // shown: the maker under its own name; hidden: under its twin
                switches: i
                    .makers
                    .iter()
                    .flat_map(|m| {
                        [
                            Switch { target: m.visible.clone(), on: Some(m.data.clone()), off: None },
                            Switch { target: m.hidden.clone(), on: None, off: Some(m.data.clone()) },
                        ]
                    })
                    .collect(),
                quiet: false,
                removes: false,
            }
        })
        .collect()
}

fn start_menu() -> Vec<Toggle> {
    let mut list = rwm_win::shortcuts::start_menu();
    // duplicates side by side
    list.sort_by_key(|s| (s.link.as_ref().map(|l| l.target.to_lowercase()).unwrap_or_default(), s.common, s.title.to_lowercase()));
    list.into_iter()
        .map(|s| {
            let folder = if s.folder.is_empty() { "قائمة ابدأ".to_string() } else { format!("قائمة ابدأ › {}", s.folder.replace('\\', " › ")) };
            let who = if s.common { "، لكل المستخدمين" } else { "" };
            let (group, tag) = if s.broken {
                ((0, "اختصارات معطوبة".to_string()), "البرنامج غير موجود")
            } else if s.duplicate {
                ((1, "اختصارات مكررة".to_string()), "مكرر")
            } else {
                ((2, "اختصارات أخرى".to_string()), "")
            };
            Toggle {
                id: format!("t:{}", s.file),
                tab: TAB_START,
                quiet: group.0 == 2,
                group,
                title: s.title.clone(),
                places: format!("في {}{}", folder, who),
                detail: link_detail(s.link.as_ref(), &s.file.value),
                tag: tag.into(),
                warn: s.broken,
                on: true,
                locked: false,
                switches: vec![Switch { target: s.file.clone(), on: Some(RegData::Binary(s.bytes)), off: None }],
                removes: true,
            }
        })
        .collect()
}

fn run_toggle(c: &rwm_win::apppaths::RunCommand) -> Toggle {
    let mut switches = vec![Switch { target: c.program_target(), on: Some(c.data.clone()), off: None }];
    if let Some(p) = &c.path {
        switches.push(Switch { target: c.path_target(), on: Some(p.clone()), off: None });
    }
    let group = if c.broken {
        (0, "أوامر لا تعمل".to_string())
    } else if c.hive == Hive::CurrentUser {
        (2, "أوامر حسابك".to_string())
    } else {
        (3, "أوامر لكل المستخدمين".to_string())
    };
    Toggle {
        id: format!("r:{}:{}", if c.hive == Hive::CurrentUser { "u" } else { "m" }, c.name.to_lowercase()),
        tab: TAB_RUN,
        quiet: group.0 == 3,
        group,
        title: c.alias().to_string(),
        places: format!("اكتب {} في نافذة التشغيل (Win+R)", ltr(c.alias())),
        detail: c.program.clone(),
        tag: if c.broken { "البرنامج غير موجود".into() } else { String::new() },
        warn: c.broken,
        on: true,
        locked: false,
        switches,
        removes: true,
    }
}

/// Everything the page lists; read on a worker thread.
pub fn load() -> Vec<Toggle> {
    let mut out = winx();
    out.extend(new_menu());
    out.extend(send_to());
    out.extend(start_menu());
    out.extend(rwm_win::apppaths::list().iter().map(run_toggle));
    out
}

pub struct Custom {
    pub items: Option<Vec<Toggle>>,
    pub loading: bool,
    /// id → wanted state (true = present / shown)
    pub staged: BTreeMap<String, bool>,
    /// New Run commands waiting to be applied (staged on).
    pub added: Vec<Toggle>,
    pub tab: i32,
    /// The name typed for a new Run command.
    pub alias: String,
    pub form_error: String,
}

impl Custom {
    pub fn new() -> Self {
        Self { items: None, loading: false, staged: BTreeMap::new(), added: Vec::new(), tab: TAB_WINX, alias: String::new(), form_error: String::new() }
    }

    fn all(&self) -> impl Iterator<Item = &Toggle> {
        self.added.iter().chain(self.items.iter().flatten())
    }

    fn item(&self, id: &str) -> Option<&Toggle> {
        self.all().find(|t| t.id == id)
    }

    pub fn toggle(&mut self, id: &str) {
        if let Some(i) = self.added.iter().position(|t| t.id == id) {
            // un-adding a new command drops it
            self.added.remove(i);
            self.staged.remove(id);
            return;
        }
        let Some(t) = self.item(id) else { return };
        if t.locked {
            return;
        }
        let (now, wanted) = (t.on, !self.staged.get(id).copied().unwrap_or(t.on));
        if wanted == now {
            self.staged.remove(id);
        } else {
            self.staged.insert(id.to_string(), wanted);
        }
    }

    /// Stage a new Run command for `exe` (named `alias`, or after the program when empty).
    pub fn add_run_command(&mut self, exe: &Path) -> Result<(), String> {
        let stem = exe.file_stem().map(|s| s.to_string_lossy().to_lowercase()).unwrap_or_default();
        let alias = if self.alias.trim().is_empty() { stem } else { self.alias.trim().to_string() };
        if !rwm_win::apppaths::valid_alias(&alias) {
            return Err("اكتب اسمًا من حروف وأرقام دون مسافات، مثل np".into());
        }
        let name = format!("{}.exe", alias.trim_end_matches(".exe"));
        if self.all().any(|t| t.tab == TAB_RUN && t.title.eq_ignore_ascii_case(alias.trim_end_matches(".exe"))) {
            return Err(format!("يوجد أمر باسم {} بالفعل", ltr(&alias)));
        }
        let switches: Vec<Switch> = rwm_win::apppaths::new_command(&alias, exe)
            .into_iter()
            .map(|(target, data)| Switch { target, on: Some(data), off: None })
            .collect();
        let id = format!("r:u:{}", name.to_lowercase());
        let shown = alias.trim_end_matches(".exe").to_string();
        self.added.push(Toggle {
            id: id.clone(),
            tab: TAB_RUN,
            group: (1, "أوامر جديدة".into()),
            places: format!("اكتب {} في نافذة التشغيل (Win+R)", ltr(&shown)),
            title: shown,
            detail: exe.to_string_lossy().into_owned(),
            tag: String::new(),
            warn: false,
            on: false,
            locked: false,
            switches,
            quiet: false,
            removes: true,
        });
        self.staged.insert(id, true);
        self.alias.clear();
        Ok(())
    }

    /// Headings, then their entries, for the current tab.
    pub fn items(&self, query: &str) -> Vec<MenuItem> {
        let q = query.trim().to_lowercase();
        let mut list: Vec<&Toggle> = self.all().filter(|t| t.tab == self.tab && t.matches(&q) && (!t.quiet || !q.is_empty() || self.staged.contains_key(&t.id))).collect();
        list.sort_by_key(|t| t.group.0);
        let mut out: Vec<MenuItem> = Vec::new();
        let mut last: Option<&(u32, String)> = None;
        for t in &list {
            if last != Some(&t.group) && !t.group.1.is_empty() {
                let n = list.iter().filter(|x| x.group == t.group).count();
                out.push(MenuItem {
                    kind: 0,
                    title: t.group.1.clone().into(),
                    detail: if n > 1 { count_ar(n, "عنصر واحد", "عنصران", "عناصر", "عنصرًا").into() } else { "".into() },
                    ..Default::default()
                });
            }
            last = Some(&t.group);
            let staged = self.staged.get(&t.id).copied();
            let on = staged.unwrap_or(t.on);
            let (on_text, off_text) = if t.removes { ("موجود", "سيُحذف") } else { ("يظهر", "مخفي") };
            out.push(MenuItem {
                kind: 1,
                id: t.id.clone().into(),
                title: ltr(&t.title).into(),
                places: t.places.clone().into(),
                detail: ltr(&t.detail).into(),
                tag: t.tag.clone().into(),
                warn: t.warn,
                on,
                staged: staged.is_some(),
                locked: t.locked,
                on_text: on_text.into(),
                off_text: if t.removes && !on && staged.is_none() { "محذوف".into() } else { off_text.into() },
                lock_text: "يحتاجه المستكشف".into(),
                action: "".into(),
                bare: false,
                open: false,
                can_open: false,
                note: match staged {
                    Some(true) if t.removes => "سيُضاف بعد التطبيق".into(),
                    Some(true) => "سيظهر بعد التطبيق".into(),
                    Some(false) if t.removes => "سيُحذف بعد التطبيق، ويمكن استعادته من السجل".into(),
                    Some(false) => "سيُخفى بعد التطبيق".into(),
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
        let Some(all) = &self.items else { return String::new() };
        let of = |tab| all.iter().filter(move |t| t.tab == tab);
        match self.tab {
            TAB_WINX => {
                let hidden = of(TAB_WINX).filter(|t| !t.on).count();
                let mut s = "ما يظهر عند الضغط على Win+X أو النقر بالزر الأيمن على زر ابدأ.".to_string();
                if hidden > 0 {
                    s.push_str(&format!(" {} الآن.", count_ar(hidden, "عنصر واحد مخفي", "عنصران مخفيان", "عناصر مخفية", "عنصرًا مخفيًا")));
                }
                s.push_str(" يظهر التغيير بعد إعادة تشغيل المستكشف.");
                s
            }
            TAB_NEW => "أنواع الملفات في قائمة «جديد» عند النقر بالزر الأيمن داخل مجلد. «مجلد» و«اختصار» يبقيان دائمًا.".into(),
            TAB_SENDTO => "ما يظهر في «إرسال إلى». الأقراص المحمولة يضيفها Windows بنفسه ولا تظهر هنا.".into(),
            TAB_START => {
                let broken = of(TAB_START).filter(|t| t.group.0 == 0).count();
                let dup = of(TAB_START).filter(|t| t.group.0 == 1).count();
                let total = of(TAB_START).count();
                let mut problems = Vec::new();
                if broken > 0 {
                    problems.push(count_ar(broken, "واحد معطوب", "اثنان معطوبان", "معطوبة", "معطوبًا"));
                }
                if dup > 0 {
                    problems.push(count_ar(dup, "واحد مكرر", "اثنان مكرران", "مكررة", "مكررًا"));
                }
                let total = count_ar(total, "اختصار واحد", "اختصاران", "اختصارات", "اختصارًا");
                if problems.is_empty() {
                    format!("{total} في قائمة ابدأ، ولا شيء معطوب أو مكرر. ابحث لعرض أي اختصار.")
                } else {
                    format!("{total} في قائمة ابدأ، منها {}. ابحث لعرض أي اختصار آخر.", problems.join(" و"))
                }
            }
            _ => {
                let broken = of(TAB_RUN).filter(|t| t.warn).count();
                let mut s = "أسماء تفتح برنامجًا من نافذة التشغيل (Win+R) دون كتابة مساره.".to_string();
                if broken > 0 {
                    s.push_str(&format!(" {} لا تعمل لأن برنامجها لم يعد موجودًا.", count_ar(broken, "أمر واحد", "أمران", "أوامر", "أمرًا")));
                }
                s.push_str(" أوامر كل المستخدمين تظهر عند البحث.");
                s
            }
        }
    }

    pub fn needs_admin(&self) -> bool {
        self.staged.keys().filter_map(|id| self.item(id)).any(|t| t.switches.iter().any(|s| s.target.needs_admin()))
    }

    /// Only the values that change, files and values created before any is removed.
    pub fn changes(&self, read: &mut dyn FnMut(&RegTarget) -> Result<Option<RegData>, String>) -> Result<Vec<Change>, String> {
        let mut out = Vec::new();
        for (id, on) in &self.staged {
            let Some(t) = self.item(id) else { continue };
            for s in &t.switches {
                let after = if *on { s.on.clone() } else { s.off.clone() };
                let before = read(&s.target)?;
                if before != after {
                    out.push(Change { tweak: TAG.into(), target: s.target.clone(), before, after });
                }
            }
        }
        out.sort_by_key(|c| c.after.is_none());
        Ok(out)
    }

    /// Did these changes touch the New menu (whose cache Explorer must drop)?
    pub fn touches_new_menu(changes: &[Change]) -> bool {
        changes.iter().any(|c| matches!(rwm_core::policy::classify(&c.target), Some(rwm_core::policy::Managed::ShellNew(_))))
    }

    /// Win+X is read when Explorer starts.
    pub fn touches_winx(changes: &[Change]) -> bool {
        changes.iter().any(|c| matches!(rwm_core::policy::classify(&c.target), Some(rwm_core::policy::Managed::Shortcut(rwm_core::policy::ShellFolder::WinX))))
    }

    pub fn label_parts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        let tabs = [(TAB_WINX, "قائمة Win+X"), (TAB_NEW, "قائمة «جديد»"), (TAB_SENDTO, "«إرسال إلى»"), (TAB_START, "اختصارات قائمة ابدأ"), (TAB_RUN, "أوامر التشغيل")];
        for (tab, name) in tabs {
            let names = |want: bool| -> Vec<String> {
                self.staged.iter().filter(|(_, on)| **on == want).filter_map(|(id, _)| self.item(id)).filter(|t| t.tab == tab).map(|t| t.title.clone()).collect()
            };
            let (off, on) = (names(false), names(true));
            let removes = tab == TAB_START || tab == TAB_RUN;
            if !off.is_empty() {
                parts.push(format!("{} من {}: {}", if removes { "حذف" } else { "إخفاء" }, name, off.join("، ")));
            }
            if !on.is_empty() {
                parts.push(format!("{} {}: {}", if removes { "إضافة إلى" } else { "إظهار في" }, name, on.join("، ")));
            }
        }
        parts
    }

    pub fn preview(&self) -> Vec<(String, String, String, String)> {
        self.staged
            .iter()
            .filter_map(|(id, on)| {
                let t = self.item(id)?;
                let word = |b: bool| if t.removes { if b { "موجود" } else { "محذوف" } } else if b { "يظهر" } else { "مخفي" };
                let target = t.switches.first().map(|s| s.target.to_string()).unwrap_or_default();
                Some((t.title.clone(), target, word(t.on).to_string(), word(*on).to_string()))
            })
            .collect()
    }

    pub fn tool_card_status(&self) -> String {
        match &self.items {
            Some(l) => {
                let broken = l.iter().filter(|t| t.warn).count();
                if broken > 0 {
                    format!("{} معطوبة في قائمة ابدأ وأوامر التشغيل", count_ar(broken, "عنصر واحد", "عنصران", "عناصر", "عنصرًا"))
                } else {
                    "Win+X و«جديد» و«إرسال إلى» وقائمة ابدأ".into()
                }
            }
            None => "Win+X و«جديد» و«إرسال إلى» وقائمة ابدأ".into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn t(id: &str, tab: i32, on: bool, switches: Vec<Switch>) -> Toggle {
        Toggle {
            id: id.into(),
            tab,
            group: (0, String::new()),
            title: id.into(),
            places: String::new(),
            detail: String::new(),
            tag: String::new(),
            warn: false,
            on,
            locked: false,
            switches,
            quiet: false,
            removes: false,
        }
    }

    #[test]
    fn hiding_writes_the_kept_copy_before_removing_the_original() {
        let home = RegTarget { hive: Hive::File, key: r"C:\a".into(), value: "x.lnk".into() };
        let kept = RegTarget { hive: Hive::File, key: r"C:\b".into(), value: "x.lnk".into() };
        let bytes = Some(RegData::Binary(vec![1]));
        let mut c = Custom::new();
        c.items = Some(vec![t(
            "x",
            TAB_WINX,
            true,
            vec![Switch { target: home.clone(), on: bytes.clone(), off: None }, Switch { target: kept.clone(), on: None, off: bytes.clone() }],
        )]);
        c.toggle("x");
        let mut read = |tg: &RegTarget| Ok(if *tg == home { bytes.clone() } else { None });
        let ch = c.changes(&mut read).unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].target, kept, "copy first");
        assert_eq!(ch[1].after, None);
        c.toggle("x");
        assert!(c.staged.is_empty(), "toggling back unstages");
    }

    #[test]
    fn adding_a_run_command() {
        let mut c = Custom::new();
        c.items = Some(Vec::new());
        c.alias = "np".into();
        c.add_run_command(Path::new(r"C:\Tools\np.exe")).unwrap();
        assert_eq!(c.staged.len(), 1);
        let ch = c.changes(&mut |_| Ok(None)).unwrap();
        assert_eq!(ch.len(), 2);
        c.alias = "np".into();
        assert!(c.add_run_command(Path::new(r"C:\Tools\np.exe")).is_err(), "no two commands with one name");
        c.alias = "bad name".into();
        assert!(c.add_run_command(Path::new(r"C:\x.exe")).is_err());
        let id = c.added[0].id.clone();
        c.toggle(&id);
        assert!(c.added.is_empty() && c.staged.is_empty(), "un-adding drops it");
    }
}
