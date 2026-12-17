//! State and wording of the "menus and shortcuts" page: the Win+X menu, the New menu,
//! Send to, Start menu shortcuts and Run commands. Every entry is a switch over one or
//! more values (registry values or shortcut files), staged, reviewed and journaled like
//! every other change.

use crate::ui::{MenuItem, ltr};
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

/// Text kept in both languages: the list is read once, and must follow a later language switch.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Bi {
    pub ar: String,
    pub en: String,
}

impl Bi {
    fn new(ar: impl Into<String>, en: impl Into<String>) -> Self {
        Self { ar: ar.into(), en: en.into() }
    }

    /// The text in the interface language.
    pub fn get(&self) -> &str {
        if crate::lang::en() { &self.en } else { &self.ar }
    }

    fn is_empty(&self) -> bool {
        self.ar.is_empty()
    }
}

#[derive(Debug, Clone)]
pub struct Toggle {
    pub id: String,
    pub tab: i32,
    /// Heading it is listed under (and its order).
    pub group: (u32, Bi),
    pub title: String,
    /// The shortcut runs as administrator (shown after the title).
    pub run_as: bool,
    pub places: Bi,
    pub detail: String,
    pub tag: Bi,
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
        q.is_empty() || [self.name().as_str(), &self.detail, self.places.get()].iter().any(|s| s.to_lowercase().contains(q))
    }

    /// The title as shown, with "(Admin)" for a shortcut that runs as administrator.
    pub fn name(&self) -> String {
        if self.run_as { format!("{}{}", self.title, l!(" (مسؤول)", " (Admin)")) } else { self.title.clone() }
    }
}

/// The group headings of the Win+X menu, top first.
fn winx_heading(rank: usize, count: usize) -> Bi {
    match (rank, count) {
        (0, n) if n > 1 => Bi::new("أعلى القائمة", "Top of the menu"),
        (r, n) if r + 1 == n && n > 1 => Bi::new("أسفل القائمة", "Bottom of the menu"),
        (_, 3) => Bi::new("وسط القائمة", "Middle of the menu"),
        (r, _) => Bi::new(format!("المجموعة {}", r + 1), format!("Group {}", r + 1)),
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
fn menu_file(tab: i32, f: &rwm_win::shortcuts::MenuFile, group: (u32, Bi)) -> Toggle {
    let data = Some(RegData::Binary(f.bytes.clone()));
    Toggle {
        id: format!("{}:{}", if tab == TAB_WINX { "x" } else { "s" }, f.home),
        tab,
        group,
        title: f.title.clone(),
        run_as: f.link.as_ref().is_some_and(|l| l.run_as),
        places: Bi::default(),
        // a Win+X entry without a path opens a Settings or Control Panel page: no file to name
        detail: link_detail(f.link.as_ref(), if tab == TAB_WINX { "" } else { &f.name }),
        tag: Bi::default(),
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
    rwm_win::shortcuts::send_to().iter().map(|f| menu_file(TAB_SENDTO, f, (0, Bi::default()))).collect()
}

fn new_menu() -> Vec<Toggle> {
    rwm_win::shellnew::list()
        .into_iter()
        .map(|i| {
            let places = if i.class == "Folder" {
                Bi::new("ينشئ مجلدًا جديدًا", "Creates a new folder")
            } else {
                let ext = ltr(i.class.trim_start_matches('.'));
                Bi::new(format!("ينشئ ملفًا جديدًا بامتداد {}", ext), format!("Creates a new file with the {} extension", ext))
            };
            Toggle {
                id: format!("n:{}", i.class.to_lowercase()),
                tab: TAB_NEW,
                group: (0, Bi::default()),
                title: i.title.clone(),
                run_as: false,
                places,
                detail: String::new(),
                tag: Bi::default(),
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
            let sub = if s.folder.is_empty() { String::new() } else { format!(" › {}", s.folder.replace('\\', " › ")) };
            let folder = if s.folder.is_empty() { "قائمة ابدأ".to_string() } else { format!("قائمة ابدأ{sub}") };
            let who = if s.common { "، لكل المستخدمين" } else { "" };
            let places = Bi::new(format!("في {}{}", folder, who), format!("In the Start menu{sub}{}", if s.common { ", for all users" } else { "" }));
            let (group, tag) = if s.broken {
                ((0, Bi::new("اختصارات معطوبة", "Broken shortcuts")), Bi::new("البرنامج غير موجود", "App not found"))
            } else if s.duplicate {
                ((1, Bi::new("اختصارات مكررة", "Duplicate shortcuts")), Bi::new("مكرر", "Duplicate"))
            } else {
                ((2, Bi::new("اختصارات أخرى", "Other shortcuts")), Bi::default())
            };
            Toggle {
                id: format!("t:{}", s.file),
                tab: TAB_START,
                quiet: group.0 == 2,
                group,
                title: s.title.clone(),
                run_as: false,
                places,
                detail: link_detail(s.link.as_ref(), &s.file.value),
                tag,
                warn: s.broken,
                on: true,
                locked: false,
                switches: vec![Switch { target: s.file.clone(), on: Some(RegData::Binary(s.bytes)), off: None }],
                removes: true,
            }
        })
        .collect()
}

/// How to use a Run command.
fn run_places(alias: &str) -> Bi {
    Bi::new(format!("اكتب {} في نافذة التشغيل (Win+R)", ltr(alias)), format!("Type {} in the Run box (Win+R)", ltr(alias)))
}

fn run_toggle(c: &rwm_win::apppaths::RunCommand) -> Toggle {
    let mut switches = vec![Switch { target: c.program_target(), on: Some(c.data.clone()), off: None }];
    if let Some(p) = &c.path {
        switches.push(Switch { target: c.path_target(), on: Some(p.clone()), off: None });
    }
    let group = if c.broken {
        (0, Bi::new("أوامر لا تعمل", "Commands that don't work"))
    } else if c.hive == Hive::CurrentUser {
        (2, Bi::new("أوامر حسابك", "Your commands"))
    } else {
        (3, Bi::new("أوامر لكل المستخدمين", "Commands for all users"))
    };
    Toggle {
        id: format!("r:{}:{}", if c.hive == Hive::CurrentUser { "u" } else { "m" }, c.name.to_lowercase()),
        tab: TAB_RUN,
        quiet: group.0 == 3,
        group,
        title: c.alias().to_string(),
        run_as: false,
        places: run_places(c.alias()),
        detail: c.program.clone(),
        tag: if c.broken { Bi::new("البرنامج غير موجود", "App not found") } else { Bi::default() },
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
            return Err(l!("اكتب اسمًا من حروف وأرقام دون مسافات، مثل np", "Type a name of letters and numbers with no spaces, like np").into());
        }
        let name = format!("{}.exe", alias.trim_end_matches(".exe"));
        if self.all().any(|t| t.tab == TAB_RUN && t.title.eq_ignore_ascii_case(alias.trim_end_matches(".exe"))) {
            return Err(lf!("يوجد أمر باسم {} بالفعل", "A command named {} already exists", ltr(&alias)));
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
            group: (1, Bi::new("أوامر جديدة", "New commands")),
            places: run_places(&shown),
            title: shown,
            run_as: false,
            detail: exe.to_string_lossy().into_owned(),
            tag: Bi::default(),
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
        let mut last: Option<&(u32, Bi)> = None;
        for t in &list {
            if last != Some(&t.group) && !t.group.1.is_empty() {
                let n = list.iter().filter(|x| x.group == t.group).count();
                out.push(MenuItem {
                    kind: 0,
                    title: t.group.1.get().into(),
                    detail: if n > 1 { crate::lang::count(n, ["عنصر واحد", "عنصران", "عناصر", "عنصرًا"], ["item", "items"]).into() } else { "".into() },
                    ..Default::default()
                });
            }
            last = Some(&t.group);
            let staged = self.staged.get(&t.id).copied();
            let on = staged.unwrap_or(t.on);
            let (on_text, off_text) = if t.removes { (l!("موجود", "Present"), l!("سيُحذف", "Will be deleted")) } else { (l!("يظهر", "Shown"), l!("مخفي", "Hidden")) };
            out.push(MenuItem {
                kind: 1,
                id: t.id.clone().into(),
                title: ltr(&t.name()).into(),
                places: t.places.get().into(),
                detail: ltr(&t.detail).into(),
                tag: t.tag.get().into(),
                warn: t.warn,
                on,
                staged: staged.is_some(),
                locked: t.locked,
                on_text: on_text.into(),
                off_text: if t.removes && !on && staged.is_none() { l!("محذوف", "Deleted").into() } else { off_text.into() },
                lock_text: l!("يحتاجه المستكشف", "File Explorer needs it").into(),
                action: "".into(),
                bare: false,
                open: false,
                can_open: false,
                note: match staged {
                    Some(true) if t.removes => l!("سيُضاف بعد التطبيق", "Added after you apply").into(),
                    Some(true) => l!("سيظهر بعد التطبيق", "Shows after you apply").into(),
                    Some(false) if t.removes => l!("سيُحذف بعد التطبيق، ويمكن استعادته من السجل", "Deleted after you apply. You can restore it from History.").into(),
                    Some(false) => l!("سيُخفى بعد التطبيق", "Hidden after you apply").into(),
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
                let mut s = l!("ما يظهر عند الضغط على Win+X أو النقر بالزر الأيمن على زر ابدأ.", "What shows when you press Win+X or right-click the Start button.").to_string();
                if hidden > 0 {
                    s.push_str(&lf!(
                        " {} الآن.",
                        " {} now.",
                        crate::lang::count(hidden, ["عنصر واحد مخفي", "عنصران مخفيان", "عناصر مخفية", "عنصرًا مخفيًا"], ["item hidden", "items hidden"])
                    ));
                }
                s.push_str(l!(" يظهر التغيير بعد إعادة تشغيل المستكشف.", " Changes show after File Explorer restarts."));
                s
            }
            TAB_NEW => l!(
                "أنواع الملفات في قائمة «جديد» عند النقر بالزر الأيمن داخل مجلد. «مجلد» و«اختصار» يبقيان دائمًا.",
                "File types in the “New” menu when you right-click inside a folder. “Folder” and “Shortcut” always stay."
            )
            .into(),
            TAB_SENDTO => l!(
                "ما يظهر في «إرسال إلى». الأقراص المحمولة يضيفها Windows بنفسه ولا تظهر هنا.",
                "What shows in “Send to”. Windows adds removable drives itself, so they aren't listed here."
            )
            .into(),
            TAB_START => {
                let broken = of(TAB_START).filter(|t| t.group.0 == 0).count();
                let dup = of(TAB_START).filter(|t| t.group.0 == 1).count();
                let total = of(TAB_START).count();
                let mut problems = Vec::new();
                if broken > 0 {
                    problems.push(crate::lang::count(broken, ["واحد معطوب", "اثنان معطوبان", "معطوبة", "معطوبًا"], ["broken", "broken"]));
                }
                if dup > 0 {
                    problems.push(crate::lang::count(dup, ["واحد مكرر", "اثنان مكرران", "مكررة", "مكررًا"], ["duplicate", "duplicates"]));
                }
                let total = crate::lang::count(total, ["اختصار واحد", "اختصاران", "اختصارات", "اختصارًا"], ["shortcut", "shortcuts"]);
                if problems.is_empty() {
                    lf!("{total} في قائمة ابدأ، ولا شيء معطوب أو مكرر. ابحث لعرض أي اختصار.", "{total} in the Start menu, none broken or duplicated. Search to see any shortcut.")
                } else {
                    lf!(
                        "{total} في قائمة ابدأ، منها {}. ابحث لعرض أي اختصار آخر.",
                        "{total} in the Start menu, including {}. Search to see any other shortcut.",
                        problems.join(l!(" و", " and "))
                    )
                }
            }
            _ => {
                let broken = of(TAB_RUN).filter(|t| t.warn).count();
                let mut s = l!("أسماء تفتح برنامجًا من نافذة التشغيل (Win+R) دون كتابة مساره.", "Names that open an app from the Run box (Win+R) without typing its path.").to_string();
                if broken > 0 {
                    let n = crate::lang::count(broken, ["أمر واحد", "أمران", "أوامر", "أمرًا"], ["command", "commands"]);
                    s.push_str(&if crate::lang::en() {
                        format!(" {n} {} because the app no longer exists.", if broken == 1 { "doesn't work" } else { "don't work" })
                    } else {
                        format!(" {} لا تعمل لأن برنامجها لم يعد موجودًا.", n)
                    });
                }
                s.push_str(l!(" أوامر كل المستخدمين تظهر عند البحث.", " Commands for all users show when you search."));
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
        let tabs = [
            (TAB_WINX, l!("قائمة Win+X", "Win+X menu")),
            (TAB_NEW, l!("قائمة «جديد»", "“New” menu")),
            (TAB_SENDTO, l!("«إرسال إلى»", "“Send to”")),
            (TAB_START, l!("اختصارات قائمة ابدأ", "Start menu shortcuts")),
            (TAB_RUN, l!("أوامر التشغيل", "Run commands")),
        ];
        for (tab, name) in tabs {
            let names = |want: bool| -> Vec<String> {
                self.staged.iter().filter(|(_, on)| **on == want).filter_map(|(id, _)| self.item(id)).filter(|t| t.tab == tab).map(|t| t.name()).collect()
            };
            let (off, on) = (names(false), names(true));
            let removes = tab == TAB_START || tab == TAB_RUN;
            if !off.is_empty() {
                parts.push(lf!("{} من {}: {}", "{} from {}: {}", if removes { l!("حذف", "Delete") } else { l!("إخفاء", "Hide") }, name, off.join(crate::lang::comma())));
            }
            if !on.is_empty() {
                parts.push(lf!("{} {}: {}", "{} {}: {}", if removes { l!("إضافة إلى", "Add to") } else { l!("إظهار في", "Show in") }, name, on.join(crate::lang::comma())));
            }
        }
        parts
    }

    pub fn preview(&self) -> Vec<(String, String, String, String)> {
        self.staged
            .iter()
            .filter_map(|(id, on)| {
                let t = self.item(id)?;
                let word = |b: bool| {
                    if t.removes {
                        if b { l!("موجود", "Present") } else { l!("محذوف", "Deleted") }
                    } else if b {
                        l!("يظهر", "Shown")
                    } else {
                        l!("مخفي", "Hidden")
                    }
                };
                let target = t.switches.first().map(|s| s.target.to_string()).unwrap_or_default();
                Some((t.name(), target, word(t.on).to_string(), word(*on).to_string()))
            })
            .collect()
    }

    pub fn tool_card_status(&self) -> String {
        match &self.items {
            Some(l) => {
                let broken = l.iter().filter(|t| t.warn).count();
                if broken > 0 {
                    lf!(
                        "{} معطوبة في قائمة ابدأ وأوامر التشغيل",
                        "{} broken in the Start menu and Run commands",
                        crate::lang::count(broken, ["عنصر واحد", "عنصران", "عناصر", "عنصرًا"], ["item", "items"])
                    )
                } else {
                    l!("Win+X و«جديد» و«إرسال إلى» وقائمة ابدأ", "Win+X, “New”, “Send to” and Start menu").into()
                }
            }
            None => l!("Win+X و«جديد» و«إرسال إلى» وقائمة ابدأ", "Win+X, “New”, “Send to” and Start menu").into(),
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
            group: (0, Bi::default()),
            title: id.into(),
            run_as: false,
            places: Bi::default(),
            detail: String::new(),
            tag: Bi::default(),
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
