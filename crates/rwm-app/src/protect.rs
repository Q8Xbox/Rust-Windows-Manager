//! State and wording of the Protection page: activity traces, blocked programs, hidden
//! drives, hidden Settings pages and the programs that keep a file in use.
//! Blocks, drives and Settings pages are staged, reviewed and journaled like every other
//! change. Clearing traces is not: a copy kept to undo it would keep the traces.

use crate::manage::size_ar;
use crate::ui::{MenuItem, ago_ar, count_ar, ltr};
use rwm_core::journal::Change;
use rwm_core::policy::{self, block_target, blocker_command, blocker_path, settings_hidden, settings_pages_target};
use rwm_core::{Hive, RegData, RegTarget};
use rwm_win::locks::Locker;
use rwm_win::protect::{Drive, DriveKind, bit, drive_target};
use rwm_win::traces::{Entry, Found, Trace};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Journal tag of these changes.
pub const TAG: &str = "protect";

pub const TAB_TRACES: i32 = 0;
pub const TAB_BLOCK: i32 = 1;
pub const TAB_DRIVES: i32 = 2;
pub const TAB_SETTINGS: i32 = 3;
pub const TAB_UNLOCK: i32 = 4;

/// Exit code of the blocked handler when told to stay quiet (used by the self-check).
pub const BLOCKED_EXIT: u8 = 77;

/// Entries of one trace listed when it is opened.
const SHOWN_ENTRIES: usize = 40;

/// Catalog tweaks that stop Windows recording the two biggest traces again.
pub const STOP_RECORDING: [&str; 2] = ["start.no_track_apps", "start.no_recent_docs"];

/// One Settings page: (page name, label in Arabic, in English).
pub type SettingsPage = (&'static str, &'static str, &'static str);

/// Settings pages by group: (group in Arabic, in English, pages).
pub const SETTINGS_PAGES: &[(&str, &str, &[SettingsPage])] = &[
    ("النظام", "System", &[
        ("display", "الشاشة", "Display"),
        ("sound", "الصوت", "Sound"),
        ("notifications", "الإشعارات", "Notifications"),
        ("powersleep", "الطاقة والسكون", "Power & sleep"),
        ("storagesense", "التخزين", "Storage"),
        ("multitasking", "تعدد المهام", "Multitasking"),
        ("clipboard", "الحافظة", "Clipboard"),
        ("remotedesktop", "سطح المكتب البعيد", "Remote Desktop"),
        ("recovery", "الاسترداد", "Recovery"),
        ("about", "حول", "About"),
    ]),
    ("الأجهزة", "Devices", &[
        ("bluetooth", "Bluetooth والأجهزة", "Bluetooth & devices"),
        ("printers", "الطابعات والماسحات الضوئية", "Printers & scanners"),
        ("mousetouchpad", "الماوس ولوحة اللمس", "Mouse and touchpad"),
        ("usb", "USB", "USB"),
        ("autoplay", "التشغيل التلقائي", "AutoPlay"),
    ]),
    ("الشبكة والإنترنت", "Network & internet", &[
        ("network-status", "حالة الشبكة", "Network status"),
        ("network-wifi", "Wi-Fi", "Wi-Fi"),
        ("network-ethernet", "Ethernet", "Ethernet"),
        ("network-vpn", "VPN", "VPN"),
        ("network-proxy", "الوكيل", "Proxy"),
        ("network-mobilehotspot", "نقطة الاتصال المحمولة", "Mobile hotspot"),
        ("network-airplanemode", "وضع الطيران", "Airplane mode"),
    ]),
    ("التخصيص", "Personalization", &[
        ("personalization-background", "الخلفية", "Background"),
        ("colors", "الألوان", "Colors"),
        ("themes", "السمات", "Themes"),
        ("lockscreen", "شاشة القفل", "Lock screen"),
        ("personalization-start", "ابدأ", "Start"),
        ("taskbar", "شريط المهام", "Taskbar"),
        ("fonts", "الخطوط", "Fonts"),
    ]),
    ("التطبيقات", "Apps", &[
        ("appsfeatures", "التطبيقات المثبّتة", "Installed apps"),
        ("defaultapps", "التطبيقات الافتراضية", "Default apps"),
        ("optionalfeatures", "الميزات الاختيارية", "Optional features"),
        ("startupapps", "تطبيقات بدء التشغيل", "Startup apps"),
    ]),
    ("الحسابات", "Accounts", &[
        ("yourinfo", "معلوماتك", "Your info"),
        ("emailandaccounts", "البريد والحسابات", "Email & accounts"),
        ("signinoptions", "خيارات تسجيل الدخول", "Sign-in options"),
        ("otherusers", "المستخدمون الآخرون", "Other users"),
        ("backup", "النسخ الاحتياطي", "Windows Backup"),
    ]),
    ("الوقت واللغة", "Time & language", &[
        ("dateandtime", "التاريخ والوقت", "Date & time"),
        ("regionlanguage", "اللغة والمنطقة", "Language & region"),
        ("typing", "الكتابة", "Typing"),
        ("speech", "الكلام", "Speech"),
    ]),
    ("الألعاب وإمكانية الوصول", "Gaming and accessibility", &[
        ("gaming-gamebar", "Game Bar", "Game Bar"),
        ("gaming-gamemode", "وضع اللعب", "Game Mode"),
        ("easeofaccess-narrator", "الراوي", "Narrator"),
        ("easeofaccess-magnifier", "المكبّر", "Magnifier"),
    ]),
    ("الخصوصية والأمان", "Privacy & security", &[
        ("windowsdefender", "أمن Windows", "Windows Security"),
        ("findmydevice", "العثور على جهازي", "Find my device"),
        ("privacy-location", "الموقع", "Location"),
        ("privacy-webcam", "الكاميرا", "Camera"),
        ("privacy-microphone", "الميكروفون", "Microphone"),
        ("developers", "للمطوّرين", "For developers"),
    ]),
    ("Windows Update", "Windows Update", &[
        ("windowsupdate", "Windows Update", "Windows Update"),
        ("windowsupdate-options", "الخيارات المتقدمة", "Advanced options"),
        ("delivery-optimization", "تحسين التسليم", "Delivery Optimization"),
        ("windowsinsider", "برنامج Windows Insider", "Windows Insider Program"),
    ]),
];

fn page_label(name: &str) -> Option<&'static str> {
    SETTINGS_PAGES.iter().flat_map(|(_, _, p)| p.iter()).find(|(n, _, _)| *n == name).map(|(_, ar, en)| l!(*ar, *en))
}

/// Started by Windows in place of a blocked program: say so, and do not start it.
pub fn blocked_start(args: &[String]) -> std::process::ExitCode {
    let program = args.first().map(|p| p.rsplit(['\\', '/']).next().unwrap_or(p).trim_matches('"').to_string()).unwrap_or_default();
    if std::env::var_os("RWM_BLOCKED_QUIET").is_none() {
        rwm_win::protect::stop_message(
            "Rust Windows Manager",
            &lf!(
                "لا يمكن تشغيل «{program}».\n\nهذا البرنامج ممنوع من العمل على هذا الجهاز. للسماح به: افتح Rust Windows Manager، ثم «الحماية»، ثم «البرامج الممنوعة».",
                "“{program}” can't be started.\n\nThis program is blocked on this PC. To allow it, open Rust Windows Manager, go to Protection, then Blocked programs."
            ),
        );
    }
    std::process::ExitCode::from(BLOCKED_EXIT)
}

/// What a trace is, in the page's words: (title, what it holds, what clearing also does).
pub fn trace_words(t: Trace) -> (&'static str, &'static str, &'static str) {
    match t {
        Trace::RecentFiles => (l!("الملفات الأخيرة", "Recent files"), l!("الملفات التي فتحتها، كما تظهر في ابدأ والمستكشف", "Files you opened, as shown in Start and File Explorer"), ""),
        Trace::UserAssist => (
            l!("البرامج التي شغّلتها", "Programs you ran"),
            l!("يسجّل Windows كل برنامج تفتحه وعدد مرات تشغيله ووقت آخر مرة", "Windows records every program you open, how many times you ran it, and when you last did"),
            l!("يعيد ترتيب «الأكثر استخدامًا» في ابدأ", "Resets “Most used” in Start"),
        ),
        Trace::JumpLists => (
            l!("قوائم الانتقال", "Jump lists"),
            l!("آخر ما فتحته في كل برنامج، عند النقر بالزر الأيمن على أيقونته في شريط المهام", "What you last opened in each program, shown when you right-click its icon on the taskbar"),
            l!("تُحذف معها العناصر المثبّتة في هذه القوائم", "Items pinned to these lists are deleted too"),
        ),
        Trace::ShellBags => (
            l!("المجلدات التي فتحتها", "Folders you opened"),
            l!("يتذكّر المستكشف كل مجلد فتحته وطريقة عرضه، حتى بعد حذف المجلد", "File Explorer remembers every folder you opened and how it was shown, even after the folder is deleted"),
            l!("يعود عرض كل مجلد إلى الافتراضي", "Every folder goes back to its default view"),
        ),
        Trace::RunHistory => (l!("أوامر «تشغيل»", "Run commands"), l!("ما كتبته في نافذة تشغيل (Win+R)", "What you typed in the Run box (Win+R)"), ""),
        Trace::TypedPaths => (l!("عناوين المستكشف", "File Explorer addresses"), l!("المسارات التي كتبتها في شريط عنوان المستكشف", "Paths you typed in the File Explorer address bar"), ""),
        Trace::ExplorerSearch => (l!("عمليات البحث في المستكشف", "File Explorer searches"), l!("ما بحثت عنه في مربع بحث المستكشف", "What you searched for in the File Explorer search box"), ""),
        Trace::Clipboard => (l!("الحافظة", "Clipboard"), l!("آخر ما نسخته، وسجل الحافظة (Win+V) إن كان يعمل", "What you last copied, and clipboard history (Win+V) if it's on"), ""),
    }
}

fn clipboard_kind(name: &str) -> &'static str {
    match name {
        "files" => l!("ملفات منسوخة", "Copied files"),
        "image" => l!("صورة منسوخة", "Copied image"),
        "text" => l!("نص منسوخ", "Copied text"),
        _ => l!("بيانات منسوخة", "Copied data"),
    }
}

/// A name that may be Arabic or Latin (a file, a program): its own direction, kept apart.
fn name_text(s: &str) -> String {
    format!("\u{2068}{s}\u{2069}")
}

fn entry_detail(e: &Entry) -> String {
    let mut parts = Vec::new();
    if e.count > 0 {
        parts.push(match e.count {
            1 => l!("مرة واحدة", "once").to_string(),
            2 => l!("مرتين", "twice").to_string(),
            n => crate::lang::count(n as usize, ["", "", "مرات", "مرة"], ["time", "times"]),
        });
    }
    if let Some(w) = e.when.filter(|w| *w > 0) {
        parts.push(ago_ar(w as u64));
    }
    // RLM: the line may start with a number but reads right to left
    if parts.is_empty() { String::new() } else { format!("{}{}", crate::lang::rlm(), parts.join(crate::lang::comma())) }
}

/// A program name typed or picked: a path or a bare name, ".exe" added when missing.
pub fn parse_program(s: &str) -> Result<String, String> {
    let s = s.trim().trim_matches('"');
    if s.is_empty() {
        return Err(l!("اكتب اسم البرنامج، مثل game.exe، أو اختر ملفه", "Type the program's name, such as game.exe, or choose its file").into());
    }
    let mut name = s.rsplit(['\\', '/']).next().unwrap_or(s).trim().to_lowercase();
    if !name.ends_with(".exe") {
        name.push_str(".exe");
    }
    if !policy::valid_program_name(&name) {
        return Err(lf!("«{}» ليس اسم برنامج صالحًا", "“{}” isn't a valid program name", ltr(&name)));
    }
    if policy::is_protected_program(&name) {
        return Err(lf!("يحتاج Windows إلى {} ليعمل، فلا يمكن منعه", "Windows needs {} to run, so it can't be blocked", ltr(&name)));
    }
    Ok(name)
}

/// What the page reads on a worker thread.
pub struct Snapshot {
    pub traces: Vec<(Trace, Found)>,
    /// (program name, Debugger)
    pub blocked: Vec<(String, String)>,
    pub drives: Vec<Drive>,
    /// (NoDrives, NoViewOnDrive) for this user and for every user.
    pub user: (u32, u32),
    pub machine: (u32, u32),
    /// Drives locked with the PIN on the Folder lock page: this page leaves them alone.
    pub pin: u32,
    /// SettingsPageVisibility, as it is.
    pub pages: Option<String>,
}

pub fn load() -> Snapshot {
    Snapshot {
        traces: Trace::ALL.iter().map(|t| (*t, rwm_win::traces::read(*t))).collect(),
        blocked: rwm_win::protect::blocked(),
        drives: rwm_win::protect::drives(),
        user: rwm_win::protect::drive_policy(Hive::CurrentUser),
        machine: rwm_win::protect::drive_policy(Hive::LocalMachine),
        pin: crate::pinlock::load().drives.iter().fold(0, |m, d| m | bit(d.letter)),
        pages: match rwm_win::registry::read(&settings_pages_target()) {
            Ok(Some(RegData::Sz(s) | RegData::ExpandSz(s))) if !s.trim().is_empty() => Some(s),
            _ => None,
        },
    }
}

/// What a settings file carries from this page: programs this app blocks, this account's
/// hidden and blocked drives (not those locked with the PIN), and hidden Settings pages.
pub fn exported(s: &Snapshot) -> (Vec<String>, std::collections::BTreeMap<String, String>, Vec<String>) {
    let blocked = s.blocked.iter().filter(|(_, d)| blocker_path(d).is_some()).map(|(n, _)| n.clone()).collect();
    let mut drives = std::collections::BTreeMap::new();
    for i in 0..26u8 {
        let b = 1u32 << i;
        if s.pin & b != 0 {
            continue;
        }
        let state = match (s.user.0 & b != 0, s.user.1 & b != 0) {
            (true, true) => "hidden-blocked",
            (true, false) => "hidden",
            (false, true) => "blocked",
            (false, false) => continue,
        };
        drives.insert(((b'A' + i) as char).to_string(), state.to_string());
    }
    let pages = s.pages.as_deref().and_then(settings_hidden).unwrap_or_default();
    (blocked, drives, pages)
}

/// A program name and the debugger Windows starts in its place.
type Debugger = (String, String);

/// A row for a catalog tweak shown on this page: (id, title, on now, staged).
pub type TweakRow = (String, String, bool, bool);

/// A file or folder being checked for programs that use it.
pub struct Unlock {
    pub path: PathBuf,
    pub files: usize,
    /// (locker, its program's file name)
    pub found: Vec<(Locker, String)>,
}

pub struct Protect {
    pub snap: Option<Snapshot>,
    pub loading: bool,
    pub tab: i32,
    /// Trace opened to show its entries.
    pub open: Option<Trace>,
    /// program name → wanted blocked
    pub blocks: BTreeMap<String, bool>,
    /// drive letter → wanted (hidden, no access) for this user
    pub drives: BTreeMap<char, (bool, bool)>,
    /// Settings page → wanted hidden
    pub pages: BTreeMap<String, bool>,
    pub input: String,
    pub form_error: String,
    pub scanning: bool,
    pub unlock: Option<Unlock>,
}

impl Protect {
    pub fn new() -> Self {
        Self {
            snap: None,
            loading: false,
            tab: TAB_TRACES,
            open: None,
            blocks: BTreeMap::new(),
            drives: BTreeMap::new(),
            pages: BTreeMap::new(),
            input: String::new(),
            form_error: String::new(),
            scanning: false,
            unlock: None,
        }
    }

    /// Our own blocks (any copy of this app), and debuggers other programs set.
    fn blocked_split(&self) -> (Vec<Debugger>, Vec<Debugger>) {
        let list = self.snap.as_ref().map(|s| s.blocked.clone()).unwrap_or_default();
        list.into_iter().partition(|(_, d)| blocker_path(d).is_some())
    }

    fn is_blocked_now(&self, name: &str) -> bool {
        self.blocked_split().0.iter().any(|(n, _)| n == name)
    }

    fn hidden_pages_now(&self) -> Option<Vec<String>> {
        match self.snap.as_ref()?.pages.as_deref() {
            None => Some(Vec::new()),
            Some(s) => settings_hidden(s),
        }
    }

    /// The current value lists pages to show only (set by an administrator): left alone.
    pub fn pages_locked(&self) -> bool {
        self.snap.as_ref().is_some_and(|s| s.pages.is_some()) && self.hidden_pages_now().is_none()
    }

    fn drive_now(&self, letter: char) -> (bool, bool) {
        let Some(s) = &self.snap else { return (false, false) };
        (s.user.0 & bit(letter) != 0, s.user.1 & bit(letter) != 0)
    }

    // ------------------------------------------------------------------ traces

    pub fn toggle_open(&mut self, t: Trace) {
        self.open = if self.open == Some(t) { None } else { Some(t) };
    }

    pub fn traces_total(&self) -> usize {
        self.snap.as_ref().map(|s| s.traces.iter().filter(|(t, _)| *t != Trace::Clipboard).map(|(_, f)| f.total).sum()).unwrap_or(0)
    }

    /// Traces that have something to clear.
    pub fn traces_present(&self) -> Vec<Trace> {
        self.snap.as_ref().map(|s| s.traces.iter().filter(|(_, f)| f.total > 0).map(|(t, _)| *t).collect()).unwrap_or_default()
    }

    pub fn trace_items(&self, tweaks: &[TweakRow]) -> Vec<MenuItem> {
        let Some(s) = &self.snap else { return Vec::new() };
        let mut out = vec![MenuItem { kind: 0, title: l!("ما يسجّله Windows عن نشاطك", "What Windows records about your activity").into(), ..Default::default() }];
        for (t, f) in &s.traces {
            let (title, what, also) = trace_words(*t);
            let open = self.open == Some(*t) && !f.entries.is_empty();
            let tag = match (t, f.total) {
                (_, 0) => l!("فارغ", "Empty").to_string(),
                (Trace::Clipboard, _) => clipboard_kind(f.entries.first().map(|e| e.name.as_str()).unwrap_or("")).into(),
                (Trace::JumpLists, n) => crate::lang::count(n, ["قائمة واحدة", "قائمتان", "قوائم", "قائمة"], ["list", "lists"]),
                (Trace::ShellBags, n) => crate::lang::count(n, ["مجلد واحد", "مجلدان", "مجلدات", "مجلدًا"], ["folder", "folders"]),
                (Trace::UserAssist, n) => crate::lang::count(n, ["برنامج واحد", "برنامجان", "برامج", "برنامجًا"], ["program", "programs"]),
                (Trace::RecentFiles, n) => crate::lang::count(n, ["ملف واحد", "ملفان", "ملفات", "ملفًا"], ["file", "files"]),
                (_, n) => crate::lang::count(n, ["عنصر واحد", "عنصران", "عناصر", "عنصرًا"], ["item", "items"]),
            };
            let mut detail = String::new();
            if *t != Trace::Clipboard && !f.entries.is_empty() {
                let names: Vec<String> = f.entries.iter().take(3).map(|e| name_text(&e.name)).collect();
                detail = lf!("آخرها: {}", "Latest: {}", names.join(crate::lang::comma()));
            }
            if f.bytes > 0 && f.entries.is_empty() {
                detail = lf!("حجمها {}", "Size: {}", size_ar(f.bytes));
            }
            out.push(MenuItem {
                kind: 1,
                id: format!("t:{}", t.id()).into(),
                title: title.into(),
                places: what.into(),
                detail: detail.into(),
                tag: tag.into(),
                bare: true,
                on: f.total > 0,
                action: if f.total > 0 { l!("امسح", "Clear").into() } else { "".into() },
                note: if open { "".into() } else if !also.is_empty() && f.total > 0 { lf!("عند المسح: {also}", "When cleared: {also}").into() } else { "".into() },
                open,
                can_open: !f.entries.is_empty() && *t != Trace::Clipboard,
                ..Default::default()
            });
            if open {
                for e in f.entries.iter().take(SHOWN_ENTRIES) {
                    out.push(MenuItem { kind: 3, title: name_text(&e.name).into(), detail: entry_detail(e).into(), ..Default::default() });
                }
                if f.entries.len() > SHOWN_ENTRIES {
                    let more = f.entries.len() - SHOWN_ENTRIES;
                    let rest = crate::lang::count(more, ["عنصر آخر", "عنصران آخران", "عناصر أخرى", "عنصرًا آخر"], ["more", "more"]);
                    out.push(MenuItem { kind: 3, title: lf!("و{}", "and {}", rest).into(), ..Default::default() });
                }
            }
        }
        if !tweaks.is_empty() {
            out.push(MenuItem { kind: 0, title: l!("لكي لا يسجّلها Windows من جديد", "Stop Windows recording them again").into(), ..Default::default() });
            for (id, title, on, staged) in tweaks {
                out.push(MenuItem {
                    kind: 1,
                    id: format!("k:{id}").into(),
                    title: title.as_str().into(),
                    places: l!("من إعدادات قائمة ابدأ، ويمكن التراجع عنه من السجل", "A Start setting; you can undo it from History").into(),
                    on: *on,
                    staged: *staged,
                    on_text: l!("مفعّل", "On").into(),
                    off_text: l!("معطّل", "Off").into(),
                    note: if *staged { l!("سيتغيّر بعد التطبيق", "Changes when you apply").into() } else { "".into() },
                    ..Default::default()
                });
            }
        }
        out.push(MenuItem { kind: 2, ..Default::default() });
        out
    }

    pub fn clear_prompt(&self, list: &[Trace]) -> (String, String) {
        let title = match list {
            [t] => lf!("مسح «{}»؟", "Clear “{}”?", trace_words(*t).0),
            _ => l!("مسح كل آثار النشاط؟", "Clear all activity traces?").into(),
        };
        let also: Vec<&str> = list.iter().map(|t| trace_words(*t).2).filter(|a| !a.is_empty()).collect();
        let mut body = l!(
            "يُحذف نهائيًا، ولا يُحفظ في السجل، لأن حفظ نسخة منه يُبقي الآثار نفسها.",
            "It's deleted for good and isn't saved in History, because a saved copy would keep the traces."
        )
        .to_string();
        if !also.is_empty() {
            // English: each effect is its own sentence
            body.push_str(&format!(" {}.", also.join(l!("، و", ". "))));
        }
        (title, body)
    }

    // ------------------------------------------------------------------ blocked programs

    /// Stage the program typed or picked in the form.
    pub fn add_block(&mut self) -> Result<(), String> {
        let name = parse_program(&self.input)?;
        let (_, others) = self.blocked_split();
        if let Some((_, d)) = others.iter().find(|(n, _)| *n == name) {
            return Err(lf!("يفتح برنامج آخر {} بدله الآن ({})، فلا يُغيَّر", "{} already opens another program instead ({}), so it's left as is", ltr(&name), ltr(d)));
        }
        if self.is_blocked_now(&name) || self.blocks.get(&name) == Some(&true) {
            return Err(lf!("{} ممنوع بالفعل", "{} is already blocked", ltr(&name)));
        }
        self.blocks.insert(name, true);
        self.input.clear();
        Ok(())
    }

    pub fn toggle_block(&mut self, name: &str) {
        let now = self.is_blocked_now(name);
        let wanted = !self.blocks.get(name).copied().unwrap_or(now);
        if wanted == now {
            self.blocks.remove(name);
        } else {
            self.blocks.insert(name.to_string(), wanted);
        }
    }

    pub fn block_items(&self, query: &str) -> Vec<MenuItem> {
        let q = query.trim().to_lowercase();
        let (ours, others) = self.blocked_split();
        let me = std::env::current_exe().ok();
        let mut names: BTreeSet<String> = ours.iter().map(|(n, _)| n.clone()).collect();
        names.extend(self.blocks.keys().cloned());
        let mut out = Vec::new();
        let shown: Vec<&String> = names.iter().filter(|n| n.contains(&q)).collect();
        if !shown.is_empty() {
            out.push(MenuItem {
                kind: 0,
                title: l!("برامج ممنوعة", "Blocked programs").into(),
                detail: if shown.len() > 1 { crate::lang::count(shown.len(), ["", "برنامجان", "برامج", "برنامجًا"], ["program", "programs"]).into() } else { "".into() },
                ..Default::default()
            });
        }
        for name in shown {
            let now = self.is_blocked_now(name);
            let staged = self.blocks.get(name).copied();
            let on = staged.unwrap_or(now);
            // a block made by a copy of this app elsewhere still works while that copy exists
            let elsewhere = ours
                .iter()
                .find(|(n, _)| n == name)
                .and_then(|(_, d)| blocker_path(d))
                .filter(|p| me.as_ref().is_none_or(|m| !rwm_win::process::same_file(std::path::Path::new(p), m)))
                .map(|p| lf!("يرسله إلى نسخة أخرى من هذا البرنامج: {}", "Sends it to another copy of this app: {}", ltr(p)))
                .unwrap_or_default();
            out.push(MenuItem {
                kind: 1,
                id: format!("b:{name}").into(),
                title: ltr(name).into(),
                places: l!("لا يعمل لأي مستخدم على هذا الجهاز، أينما كان ملفه", "Won't run for any user on this PC, wherever its file is").into(),
                detail: elsewhere.into(),
                on,
                staged: staged.is_some(),
                on_text: l!("ممنوع", "Blocked").into(),
                off_text: l!("مسموح", "Allowed").into(),
                note: match staged {
                    Some(true) => l!("سيُمنع بعد التطبيق", "Blocked when you apply").into(),
                    Some(false) => l!("سيُسمح به بعد التطبيق", "Allowed when you apply").into(),
                    None => "".into(),
                },
                ..Default::default()
            });
        }
        let others: Vec<&(String, String)> = others.iter().filter(|(n, _)| n.contains(&q)).collect();
        if !others.is_empty() {
            out.push(MenuItem { kind: 0, title: l!("برامج يفتح Windows برنامجًا آخر بدلها", "Programs Windows replaces with another program").into(), ..Default::default() });
            for (name, d) in others {
                out.push(MenuItem {
                    kind: 1,
                    id: format!("x:{name}").into(),
                    title: ltr(name).into(),
                    places: l!("ضبطها برنامج آخر، مثل أدوات المطوّرين أو بديل لمدير المهام", "Set by another program, such as developer tools or a Task Manager replacement").into(),
                    detail: ltr(d).into(),
                    locked: true,
                    lock_text: l!("يديره برنامج آخر", "Managed by another program").into(),
                    on: true,
                    ..Default::default()
                });
            }
        }
        if !out.is_empty() {
            out.push(MenuItem { kind: 2, ..Default::default() });
        }
        out
    }

    // ------------------------------------------------------------------ drives

    fn pin_locked(&self, letter: char) -> bool {
        self.snap.as_ref().is_some_and(|s| s.pin & bit(letter) != 0)
    }

    pub fn toggle_drive(&mut self, letter: char, access: bool) {
        // opening a drive locked with the PIN needs the PIN
        if self.pin_locked(letter) {
            return;
        }
        let now = self.drive_now(letter);
        let mut want = self.drives.get(&letter).copied().unwrap_or(now);
        if access {
            // the drive Windows runs from always opens
            if letter == rwm_win::protect::system_letter() && !want.1 {
                return;
            }
            want.1 = !want.1;
        } else {
            want.0 = !want.0;
        }
        if want == now {
            self.drives.remove(&letter);
        } else {
            self.drives.insert(letter, want);
        }
    }

    pub fn drive_items(&self) -> Vec<MenuItem> {
        let Some(s) = &self.snap else { return Vec::new() };
        let mut letters: BTreeSet<char> = s.drives.iter().map(|d| d.letter).collect();
        for i in 0..26u8 {
            if (s.user.0 | s.user.1) & (1 << i) != 0 {
                letters.insert((b'A' + i) as char);
            }
        }
        let mut out = vec![MenuItem { kind: 0, title: l!("الأقراص", "Drives").into(), ..Default::default() }];
        for l in letters {
            let d = s.drives.iter().find(|d| d.letter == l);
            let now = self.drive_now(l);
            let staged = self.drives.get(&l).copied();
            let (hide, deny) = staged.unwrap_or(now);
            let by_admin = (s.machine.0 | s.machine.1) & bit(l) != 0;
            // "(C:)" kept left to right beside an Arabic name
            let letter = ltr(&format!("({l}:)"));
            let name = match d {
                Some(d) if !d.label.is_empty() => format!("{} {letter}", name_text(&d.label)),
                Some(d) => format!(
                    "{} {letter}",
                    match d.kind {
                        DriveKind::Fixed => l!("قرص محلي", "Local disk"),
                        DriveKind::Removable => l!("قرص قابل للإزالة", "Removable disk"),
                        DriveKind::Network => l!("قرص شبكة", "Network drive"),
                        DriveKind::Optical => l!("قرص مضغوط", "CD/DVD drive"),
                        DriveKind::Other => l!("قرص", "Drive"),
                    }
                ),
                None => lf!("القرص {letter}، غير موصول الآن", "Drive {letter}, not connected"),
            };
            let mut places = Vec::new();
            if let Some(d) = d
                && d.total > 0
            {
                places.push(lf!("سعته {}، والمتاح {}", "{} total, {} free", size_ar(d.total), size_ar(d.free)));
            }
            if d.is_some_and(|d| d.system) {
                places.push(l!("يعمل منه Windows", "Windows runs from it").into());
            }
            let system = d.is_some_and(|d| d.system);
            let pin = self.pin_locked(l);
            let state = match (hide, deny) {
                (false, false) => "",
                (true, false) => l!("مخفي من «هذا الكمبيوتر»، ويفتح إن كتبت مساره", "Hidden from This PC; opens if you type its path"),
                (false, true) => l!("ظاهر، لكنه لا يفتح", "Shown, but won't open"),
                (true, true) => l!("مخفي، ولا يفتح حتى بكتابة مساره", "Hidden, and won't open even if you type its path"),
            };
            out.push(MenuItem {
                kind: 1,
                id: format!("d:{l}").into(),
                title: name.into(),
                places: places.join(crate::lang::comma()).into(),
                locked: pin,
                lock_text: if pin { l!("مقفل برمز، ويُفتح من صفحة «قفل المجلدات»", "Locked with a PIN; open it on the Folder lock page").into() } else { "".into() },
                detail: if by_admin { l!("تخفيه أيضًا سياسة لكل المستخدمين، لا تغيّرها هذه الصفحة", "Also hidden by a policy for all users, which this page doesn't change").into() } else { state.into() },
                on: !hide,
                staged: staged.is_some(),
                on_text: l!("ظاهر", "Shown").into(),
                off_text: l!("مخفي", "Hidden").into(),
                action: if pin || (system && !deny) { "".into() } else if deny { l!("اسمح بفتحه", "Allow opening").into() } else { l!("امنع فتحه", "Block opening").into() },
                tag: if deny { l!("لا يفتح", "Won't open").into() } else { "".into() },
                warn: deny,
                note: if staged.is_some() { l!("يتغيّر بعد التطبيق وإعادة فتح نوافذ المستكشف", "Changes when you apply and reopen File Explorer windows").into() } else { "".into() },
                ..Default::default()
            });
        }
        out.push(MenuItem { kind: 2, ..Default::default() });
        out
    }

    // ------------------------------------------------------------------ settings files

    /// Stages a blocked program named in a settings file, through the same checks as the form.
    /// Ok(false) when it is blocked already.
    pub fn stage_block_named(&mut self, raw: &str) -> Result<bool, String> {
        let name = parse_program(raw)?;
        if self.is_blocked_now(&name) || self.blocks.get(&name) == Some(&true) {
            return Ok(false);
        }
        self.input = raw.into();
        let r = self.add_block();
        self.input.clear();
        r.map(|()| true)
    }

    /// Stages a drive's state from a settings file. A drive locked with the PIN is left alone,
    /// and the Windows drive is never blocked. True when something was staged.
    pub fn stage_drive(&mut self, letter: char, hide: bool, deny: bool) -> bool {
        let letter = letter.to_ascii_uppercase();
        if !letter.is_ascii_uppercase() || self.pin_locked(letter) || self.snap.is_none() {
            return false;
        }
        let deny = deny && letter != rwm_win::protect::system_letter();
        let now = self.drive_now(letter);
        if (hide, deny) == now {
            self.drives.remove(&letter);
            false
        } else {
            self.drives.insert(letter, (hide, deny));
            true
        }
    }

    /// Stages a Settings page from a file as hidden. False for a name this app doesn't know.
    pub fn stage_page_hidden(&mut self, name: &str) -> bool {
        let known = SETTINGS_PAGES.iter().flat_map(|(_, _, p)| p.iter()).any(|(n, _, _)| *n == name);
        if !known || self.pages_locked() || self.hidden_pages_now().unwrap_or_default().iter().any(|p| p == name) {
            return false;
        }
        self.pages.insert(name.to_string(), true);
        true
    }

    // ------------------------------------------------------------------ Settings pages

    pub fn toggle_page(&mut self, name: &str) {
        if self.pages_locked() {
            return;
        }
        let now = self.hidden_pages_now().unwrap_or_default().iter().any(|p| p == name);
        let wanted = !self.pages.get(name).copied().unwrap_or(now);
        if wanted == now {
            self.pages.remove(name);
        } else {
            self.pages.insert(name.to_string(), wanted);
        }
    }

    pub fn page_items(&self, query: &str) -> Vec<MenuItem> {
        if self.snap.is_none() {
            return Vec::new();
        }
        let q = query.trim().to_lowercase();
        let locked = self.pages_locked();
        let hidden = self.hidden_pages_now().unwrap_or_default();
        let item = |name: &str, label: &str| {
            let now = hidden.iter().any(|p| p == name);
            let staged = self.pages.get(name).copied();
            let hide = staged.unwrap_or(now);
            MenuItem {
                kind: 1,
                id: format!("s:{name}").into(),
                title: label.into(),
                places: ltr(&format!("ms-settings:{name}")).into(),
                on: !hide,
                staged: staged.is_some(),
                on_text: l!("ظاهرة", "Shown").into(),
                off_text: l!("مخفية", "Hidden").into(),
                locked,
                lock_text: l!("يحددها مسؤول الجهاز", "Set by your administrator").into(),
                note: match staged {
                    Some(true) => l!("ستختفي من الإعدادات بعد التطبيق", "Hidden from Settings when you apply").into(),
                    Some(false) => l!("ستظهر بعد التطبيق", "Shown when you apply").into(),
                    None => "".into(),
                },
                ..Default::default()
            }
        };
        let matches = |name: &str, label: &str| q.is_empty() || name.contains(&q) || label.to_lowercase().contains(&q);
        let mut out = Vec::new();
        for (group_ar, group_en, pages) in SETTINGS_PAGES {
            let list: Vec<(&str, &str)> = pages.iter().map(|(n, ar, en)| (*n, l!(*ar, *en))).filter(|(n, l)| matches(n, l)).collect();
            if list.is_empty() {
                continue;
            }
            out.push(MenuItem { kind: 0, title: l!(*group_ar, *group_en).into(), ..Default::default() });
            out.extend(list.into_iter().map(|(n, l)| item(n, l)));
        }
        let others: Vec<&String> = hidden.iter().filter(|p| page_label(p).is_none() && matches(p, p)).collect();
        if !others.is_empty() {
            out.push(MenuItem { kind: 0, title: l!("صفحات أخرى مخفية", "Other hidden pages").into(), ..Default::default() });
            out.extend(others.into_iter().map(|p| item(p, p)));
        }
        if !out.is_empty() {
            out.push(MenuItem { kind: 2, ..Default::default() });
        }
        out
    }

    fn pages_value(&self) -> Option<String> {
        let mut hidden: BTreeSet<String> = self.hidden_pages_now().unwrap_or_default().into_iter().collect();
        for (p, h) in &self.pages {
            if *h {
                hidden.insert(p.clone());
            } else {
                hidden.remove(p);
            }
        }
        (!hidden.is_empty()).then(|| format!("hide:{}", hidden.into_iter().collect::<Vec<_>>().join(";")))
    }

    // ------------------------------------------------------------------ files in use

    pub fn unlock_items(&self) -> Vec<MenuItem> {
        let Some(u) = &self.unlock else { return Vec::new() };
        if u.found.is_empty() {
            return Vec::new();
        }
        let mut out = vec![MenuItem {
            kind: 0,
            title: l!("برامج تستعمله الآن", "Programs using it now").into(),
            detail: if u.found.len() > 1 { crate::lang::count(u.found.len(), ["", "برنامجان", "برامج", "برنامجًا"], ["program", "programs"]).into() } else { "".into() },
            ..Default::default()
        }];
        for (l, exe) in &u.found {
            let critical = l.is_critical() || rwm_win::procs::is_critical(exe, l.pid);
            let title = if l.app.is_empty() { exe.clone() } else { l.app.clone() };
            let places = if l.is_service() {
                lf!("خدمة {} ({})، أوقفها مؤقتًا من صفحة الخدمات", "Service {} ({}); stop it for now from the Services page", ltr(&l.service), ltr(exe))
            } else if l.is_explorer() {
                l!("مستكشف الملفات: أغلق نوافذه المفتوحة على هذا المكان", "File Explorer: close its windows open on this location").into()
            } else {
                lf!("{}، المعرّف {}", "{}, process ID {}", ltr(exe), l.pid)
            };
            out.push(MenuItem {
                kind: 1,
                id: format!("l:{}", l.pid).into(),
                title: ltr(&title).into(),
                places: places.into(),
                bare: !critical,
                locked: critical,
                lock_text: l!("جزء من Windows", "Part of Windows").into(),
                // a service is stopped from its page; ending its process would only restart it
                action: if critical || l.is_explorer() || l.is_service() { "".into() } else { l!("أنهِ البرنامج", "End program").into() },
                on: true,
                ..Default::default()
            });
        }
        out.push(MenuItem { kind: 2, ..Default::default() });
        out
    }

    /// The program of a locker, for the end-process prompt: (pid, name).
    pub fn locker(&self, pid: u32) -> Option<(u32, String)> {
        let u = self.unlock.as_ref()?;
        u.found.iter().find(|(l, _)| l.pid == pid).map(|(l, exe)| (l.pid, if l.app.is_empty() { exe.clone() } else { l.app.clone() }))
    }

    // ------------------------------------------------------------------ staging

    pub fn staged_count(&self) -> usize {
        self.blocks.len() + self.drives.len() + self.pages.len()
    }

    pub fn clear_staged(&mut self) {
        self.blocks.clear();
        self.drives.clear();
        self.pages.clear();
    }

    /// Blocks and Settings pages apply to every user; hidden drives to this user only.
    pub fn needs_admin(&self) -> bool {
        !self.blocks.is_empty() || !self.pages.is_empty()
    }

    pub fn touches_explorer(&self) -> bool {
        !self.drives.is_empty()
    }

    pub fn changes(&self, read: &mut dyn FnMut(&RegTarget) -> Result<Option<RegData>, String>) -> Result<Vec<Change>, String> {
        let mut want: Vec<(RegTarget, Option<RegData>)> = Vec::new();
        if !self.blocks.is_empty() {
            let me = std::env::current_exe().map_err(|e| e.to_string())?;
            for (name, on) in &self.blocks {
                want.push((block_target(name), on.then(|| RegData::Sz(blocker_command(&me.to_string_lossy())))));
            }
        }
        if let Some(s) = &self.snap
            && !self.drives.is_empty()
        {
            let (mut hide, mut deny) = s.user;
            for (l, (h, d)) in &self.drives {
                let b = bit(*l);
                // locked with the PIN since it was staged: left as it is
                if s.pin & b != 0 {
                    continue;
                }
                hide = if *h { hide | b } else { hide & !b };
                deny = if *d { deny | b } else { deny & !b };
            }
            for (value, mask, was) in [("NoDrives", hide, s.user.0), ("NoViewOnDrive", deny, s.user.1)] {
                if mask != was {
                    want.push((drive_target(Hive::CurrentUser, value), (mask != 0).then_some(RegData::Dword(mask))));
                }
            }
        }
        if !self.pages.is_empty() && !self.pages_locked() {
            want.push((settings_pages_target(), self.pages_value().map(RegData::Sz)));
        }
        let mut out = Vec::new();
        for (target, after) in want {
            let before = read(&target)?;
            if before != after {
                out.push(Change { tweak: TAG.into(), target, before, after });
            }
        }
        Ok(out)
    }

    pub fn label_parts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        for (on, word) in [(true, l!("منع البرامج", "Block programs")), (false, l!("السماح بالبرامج", "Allow programs"))] {
            let names: Vec<String> = self.blocks.iter().filter(|(_, v)| **v == on).map(|(n, _)| n.clone()).collect();
            if !names.is_empty() {
                parts.push(format!("{word}: {}", names.join(crate::lang::comma())));
            }
        }
        if !self.drives.is_empty() {
            let letters = self.drives.keys().map(|l| format!("{l}:")).collect::<Vec<_>>().join(crate::lang::comma());
            parts.push(lf!("إخفاء الأقراص: {}", "Hide drives: {}", letters));
        }
        for (hide, word) in [(true, l!("إخفاء صفحات الإعدادات", "Hide Settings pages")), (false, l!("إظهار صفحات الإعدادات", "Show Settings pages"))] {
            let names: Vec<String> = self.pages.iter().filter(|(_, v)| **v == hide).map(|(n, _)| page_label(n).unwrap_or(n).to_string()).collect();
            if !names.is_empty() {
                parts.push(format!("{word}: {}", names.join(crate::lang::comma())));
            }
        }
        parts
    }

    pub fn preview(&self) -> Vec<(String, String, String, String)> {
        let mut out = Vec::new();
        let word = |b: bool| if b { l!("ممنوع", "Blocked") } else { l!("مسموح", "Allowed") };
        for (name, on) in &self.blocks {
            out.push((name.clone(), block_target(name).to_string(), word(!on).into(), word(*on).into()));
        }
        for (l, (h, d)) in &self.drives {
            let state = |h: bool, d: bool| match (h, d) {
                (false, false) => l!("ظاهر", "Shown"),
                (true, false) => l!("مخفي", "Hidden"),
                (false, true) => l!("ظاهر ولا يفتح", "Shown, won't open"),
                (true, true) => l!("مخفي ولا يفتح", "Hidden, won't open"),
            };
            let now = self.drive_now(*l);
            out.push((lf!("القرص {}", "Drive {}", ltr(&format!("{l}:"))), drive_target(Hive::CurrentUser, "NoDrives").to_string(), state(now.0, now.1).into(), state(*h, *d).into()));
        }
        let (shown, hidden) = (l!("ظاهرة", "Shown"), l!("مخفية", "Hidden"));
        for (p, hide) in &self.pages {
            let label = page_label(p).unwrap_or(p).to_string();
            out.push((label, settings_pages_target().to_string(), if *hide { shown } else { hidden }.into(), if *hide { hidden } else { shown }.into()));
        }
        out
    }

    pub fn summary(&self) -> String {
        if self.snap.is_none() && self.tab != TAB_UNLOCK {
            return String::new();
        }
        match self.tab {
            TAB_TRACES => {
                let n = self.traces_total();
                if n == 0 {
                    l!("لا آثار نشاط مسجّلة الآن.", "No activity traces are recorded right now.").into()
                } else {
                    l!(
                        "هذه آثار يحفظها Windows لحسابك وحده. افتح أي بطاقة لترى ما فيها. المسح نهائي، ولا يمسّ ملفاتك نفسها.",
                        "Windows keeps these traces for your account only. Open any card to see what's in it. Clearing is permanent and doesn't touch your files."
                    )
                    .into()
                }
            }
            TAB_BLOCK => l!(
                "البرنامج الممنوع لا يعمل لأي مستخدم، أينما نُقل ملفه، ما دام اسم ملفه كما هو. البرامج التي يحتاجها Windows لا يمكن منعها.",
                "A blocked program won't run for any user, wherever its file is moved, as long as its file name stays the same. Programs Windows needs can't be blocked."
            )
            .into(),
            TAB_DRIVES => l!(
                "الإخفاء يخص حسابك وحده، ويمكن الوصول إلى القرص المخفي بكتابة مساره. منع الفتح يرفض الوصول إليه من المستكشف أيضًا. قرص Windows لا يُمنع فتحه.",
                "Hiding applies to your account only, and you can still reach a hidden drive by typing its path. Blocking opening refuses access, even from File Explorer. The Windows drive can't be blocked."
            )
            .into(),
            TAB_SETTINGS => {
                if self.pages_locked() {
                    l!(
                        "حدّد مسؤول هذا الجهاز الصفحات التي تظهر في الإعدادات، فلا تغيّرها هذه الصفحة.",
                        "Your administrator has set which pages appear in Settings, so this page doesn't change them."
                    )
                    .into()
                } else {
                    l!(
                        "الصفحة المخفية تختفي من تطبيق الإعدادات لكل المستخدمين، ولا تُفتح من روابطها. التغيير يظهر عند فتح الإعدادات من جديد.",
                        "A hidden page disappears from the Settings app for all users and can't be opened from its links. The change shows the next time Settings opens."
                    )
                    .into()
                }
            }
            _ => match &self.unlock {
                _ if self.scanning => l!("جارٍ البحث عن البرامج التي تستعمله…", "Looking for programs that use it…").into(),
                None => l!(
                    "اختر ملفًا أو مجلدًا لا يُحذف أو يُنقل لأن «برنامجًا آخر يستعمله»، لتعرف أي برنامج هو.",
                    "Choose a file or folder that can't be deleted or moved because “another program is using it” to find out which program it is."
                )
                .into(),
                Some(u) if u.files == 0 => lf!("لم يُعثر على «{}».", "“{}” wasn't found.", ltr(&u.path.to_string_lossy())),
                Some(u) if u.found.is_empty() => lf!(
                    "لا يستعمل أي برنامج «{}» الآن، فيمكنك نقله أو حذفه.",
                    "No program is using “{}” now, so you can move or delete it.",
                    ltr(&u.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default())
                ),
                Some(u) => {
                    let path = ltr(&u.path.to_string_lossy());
                    if crate::lang::en() {
                        let what = if u.files > 1 { format!("files in “{path}”") } else { format!("“{path}”") };
                        let n = u.found.len();
                        if n == 1 {
                            format!("1 program is using {what}. Close it or end it here, then try again.")
                        } else {
                            format!("{n} programs are using {what}. Close them or end them here, then try again.")
                        }
                    } else {
                        let what = if u.files > 1 { format!("ملفات «{}»", path) } else { format!("«{}»", path) };
                        format!("{} {what}. أغلقها، أو أنهِها هنا، ثم أعد المحاولة.", count_ar(u.found.len(), "يستعمل برنامج واحد", "يستعمل برنامجان", "برامج تستعمل", "برنامجًا يستعمل"))
                    }
                }
            },
        }
    }

    pub fn tool_card_status(&self) -> String {
        if self.snap.is_none() {
            return l!("آثار النشاط والبرامج الممنوعة والأقراص", "Activity traces, blocked programs and drives").into();
        }
        let blocked = self.blocked_split().0.len();
        let n = self.traces_total();
        let traces = if n == 0 {
            l!("لا آثار نشاط", "No activity traces").to_string()
        } else {
            lf!("{} من آثار النشاط", "{}", crate::lang::count(n, ["أثر واحد", "أثران", "آثار", "أثرًا"], ["activity trace", "activity traces"]))
        };
        if blocked > 0 {
            lf!("{traces}، و{}", "{traces}, {}", crate::lang::count(blocked, ["برنامج ممنوع", "برنامجان ممنوعان", "برامج ممنوعة", "برنامجًا ممنوعًا"], ["blocked program", "blocked programs"]))
        } else {
            traces
        }
    }
}

/// Look for the programs that use `path` (a worker-thread job).
pub fn scan(path: PathBuf) -> Unlock {
    let files = rwm_win::locks::files_of(&path);
    let names: std::collections::HashMap<u32, String> = rwm_win::procs::list().unwrap_or_default().into_iter().map(|p| (p.pid, p.name)).collect();
    let found = rwm_win::locks::lockers(&files)
        .unwrap_or_default()
        .into_iter()
        .filter(|l| l.pid != std::process::id())
        .map(|l| {
            let exe = names.get(&l.pid).cloned().unwrap_or_else(|| lf!("عملية {}", "Process {}", l.pid));
            (l, exe)
        })
        .collect();
    Unlock { path, files: files.len(), found }
}

/// Made-up traces for screenshots, so the user's own activity never appears in them.
#[cfg(feature = "shots")]
pub fn sample_traces() -> Vec<(Trace, Found)> {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    let e = |name: &str, ago: i64, count: u32| Entry { name: name.into(), when: Some(now - ago), count };
    let programs = vec![e("chrome.exe", 120, 214), e("Code.exe", 3_600, 96), e("WINWORD.EXE", 7_200, 41), e("Microsoft.WindowsCalculator", 90_000, 12), e("notepad.exe", 260_000, 7)];
    let files = vec![
        e(l!("التقرير السنوي.docx", "Annual report.docx"), 900, 0),
        e(l!("الميزانية 2026.xlsx", "Budget 2026.xlsx"), 5_000, 0),
        e(l!("صورة الهوية.jpg", "ID photo.jpg"), 86_000, 0),
    ];
    let f = |entries: Vec<Entry>, total: usize, bytes: u64| Found { entries, total, bytes };
    vec![
        (Trace::RecentFiles, f(files, 3, 4_096)),
        (Trace::UserAssist, f(programs, 5, 0)),
        (Trace::JumpLists, f(Vec::new(), 38, 2_400_000)),
        (Trace::ShellBags, f(Vec::new(), 412, 0)),
        (Trace::RunHistory, f(vec![e("cmd", 0, 0), e("regedit", 0, 0)].into_iter().map(|mut x| { x.when = None; x }).collect(), 2, 0)),
        (Trace::TypedPaths, f(vec![Entry { name: r"D:\Reports".into(), ..Default::default() }], 1, 0)),
        (Trace::ExplorerSearch, f(Vec::new(), 0, 0)),
        (Trace::Clipboard, f(vec![Entry { name: "text".into(), ..Default::default() }], 1, 0)),
    ]
}

/// Made-up programs using a file, for screenshots.
#[cfg(feature = "shots")]
pub fn sample_unlock() -> Unlock {
    let l = |pid: u32, app: &str, service: &str, kind: i32| Locker { pid, app: app.into(), service: service.into(), kind };
    Unlock {
        path: PathBuf::from(r"D:\Reports\2026.docx"),
        files: 1,
        found: vec![
            (l(8412, "Microsoft Word", "", 1), "WINWORD.EXE".into()),
            (l(3120, "Windows Search", "WSearch", 3), "SearchIndexer.exe".into()),
            (l(5072, "", "", 4), "explorer.exe".into()),
        ],
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap() -> Snapshot {
        let me = std::env::current_exe().unwrap();
        Snapshot {
            traces: Vec::new(),
            blocked: vec![("game.exe".into(), blocker_command(&me.to_string_lossy())), ("taskmgr.exe".into(), r"C:\Tools\procexp.exe".into())],
            drives: vec![Drive { letter: 'C', label: String::new(), kind: DriveKind::Fixed, total: 1, free: 1, system: true }],
            user: (0, 0),
            machine: (0, 0),
            pin: 0,
            pages: Some("hide:about".into()),
        }
    }

    #[test]
    fn programs() {
        assert_eq!(parse_program(r#""C:\Games\Game.EXE""#).unwrap(), "game.exe");
        assert_eq!(parse_program("chat").unwrap(), "chat.exe");
        assert!(parse_program("explorer").is_err());
        assert!(parse_program("").is_err());
        let mut p = Protect::new();
        p.snap = Some(snap());
        p.input = "game".into();
        assert!(p.add_block().is_err(), "already blocked");
        p.input = "taskmgr.exe".into();
        assert!(p.add_block().is_err(), "another program's debugger is left alone");
        p.input = "chat.exe".into();
        p.add_block().unwrap();
        p.toggle_block("game.exe");
        let ch = p.changes(&mut |t| Ok(if t.key.ends_with("game.exe") { Some(RegData::Sz("x".into())) } else { None })).unwrap();
        assert_eq!(ch.len(), 2);
        assert!(ch[0].target.key.ends_with("chat.exe") && blocker_path(match &ch[0].after { Some(RegData::Sz(s)) => s, _ => "" }).is_some());
        assert_eq!(ch[1].after, None);
        p.toggle_block("chat.exe");
        p.toggle_block("game.exe");
        assert_eq!(p.staged_count(), 0);
    }

    #[test]
    fn drives_and_pages() {
        let mut p = Protect::new();
        p.snap = Some(snap());
        p.toggle_drive('C', true);
        assert!(p.drives.is_empty(), "the Windows drive always opens");
        p.toggle_drive('C', false);
        p.toggle_drive('E', false);
        p.toggle_drive('E', true);
        let ch = p.changes(&mut |_| Ok(None)).unwrap();
        assert_eq!(ch.iter().map(|c| (c.target.value.as_str(), c.after.clone())).collect::<Vec<_>>(), [("NoDrives", Some(RegData::Dword(4 | 16))), ("NoViewOnDrive", Some(RegData::Dword(16)))]);
        assert!(!p.needs_admin());
        p.clear_staged();
        p.toggle_page("about");
        p.toggle_page("windowsupdate");
        assert_eq!(p.pages_value().as_deref(), Some("hide:windowsupdate"));
        p.toggle_page("windowsupdate");
        assert_eq!(p.pages_value(), None, "nothing hidden: the value goes");
        p.snap.as_mut().unwrap().pages = Some("showonly:about".into());
        assert!(p.pages_locked());
    }
}
