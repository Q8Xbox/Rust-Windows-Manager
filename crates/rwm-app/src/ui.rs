//! Window glue: keeps the staged changes, builds view models and runs
//! apply / undo on a worker thread so the window never freezes (the UAC prompt can take a while).

use crate::cleaner::{Cleaner, Pending};
use crate::custom::Custom;
use crate::menus::Menus;
use crate::network::Network;
use crate::programs::{Programs, Removing};
use crate::protect::Protect;
use crate::router::Router;
use crate::tools::Tools;
use rwm_core::journal::{Change, Journal, Session};
use rwm_core::reg::show;
use rwm_core::{RegData, RegTarget};
use rwm_tweaks::{Catalog, Effect, Engine, Executor, Risk, State};
use slint::{ComponentHandle, ModelRc, SharedString, VecModel};
use std::cell::RefCell;
use std::collections::{BTreeMap, HashMap};
use std::process::ExitCode;
use std::rc::Rc;
use std::sync::{Arc, Mutex};

slint::include_modules!();

/// (id, Arabic label, English label, Arabic subtitle, English subtitle, icon glyph)
const PAGES: &[(&str, &str, &str, &str, &str, &str)] = &[
    ("home", "الرئيسية", "Home", "", "", "\u{E80F}"),
    (
        "speed",
        "السرعة",
        "Speed",
        "الإقلاع والاستجابة والخدمات التي تعمل في الخلفية.",
        "Startup time, responsiveness and the services that run in the background.",
        "\u{EC4A}",
    ),
    (
        "explorer",
        "مستكشف الملفات",
        "File Explorer",
        "كيف يعرض Windows ملفاتك ومجلداتك.",
        "How Windows shows your files and folders.",
        "\u{EC50}",
    ),
    (
        "taskbar",
        "شريط المهام وابدأ",
        "Taskbar and Start",
        "ما يظهر في شريط المهام وقائمة ابدأ.",
        "What appears on the taskbar and in the Start menu.",
        "\u{E71D}",
    ),
    (
        "appearance",
        "المظهر",
        "Appearance",
        "الألوان والوضع الداكن وتفاصيل سطح المكتب.",
        "Colors, dark mode and desktop details.",
        "\u{E790}",
    ),
    (
        "privacy",
        "الخصوصية",
        "Privacy",
        "ما يسجّله Windows عن استخدامك وما يقترحه عليك.",
        "What Windows records about how you use it, and what it suggests to you.",
        "\u{E72E}",
    ),
    (
        "security",
        "الأمان",
        "Security",
        "إعدادات تصعّب الوصول غير المصرّح به إلى جهازك.",
        "Settings that make unauthorized access to your PC harder.",
        "\u{EA18}",
    ),
    (
        "updates",
        "التحديثات",
        "Updates",
        "متى ينزّل Windows التحديثات وكيف يثبّتها.",
        "When Windows downloads updates and how it installs them.",
        "\u{E895}",
    ),
    (
        "system",
        "النظام",
        "System",
        "مواصفات جهازك وحالته الآن.",
        "Your PC's specs and how it is doing right now.",
        "\u{E7F8}",
    ),
    (
        "processes",
        "العمليات",
        "Processes",
        "البرامج التي تعمل الآن، وما تستهلكه من المعالج والذاكرة.",
        "The programs running now, and how much processor and memory they use.",
        "\u{E9D9}",
    ),
    (
        "startup",
        "بدء التشغيل",
        "Startup apps",
        "البرامج التي تبدأ عند تسجيل الدخول. إيقافها يسرّع بدء Windows ولا يحذفها.",
        "Programs that start when you sign in. Turning them off makes Windows start faster and doesn't delete them.",
        "\u{E768}",
    ),
    (
        "services",
        "الخدمات",
        "Services",
        "اختر متى تبدأ كل خدمة. الخدمات الأساسية للنظام مقفلة لحمايتك.",
        "Choose when each service starts. Services Windows depends on are locked to protect you.",
        "\u{E912}",
    ),
    (
        "tasks",
        "المهام المجدولة",
        "Scheduled tasks",
        "ما يشغّله Windows والبرامج بجدول زمني. تعطيل المهمة يوقفها ولا يحذفها.",
        "What Windows and your programs run on a schedule. Turning a task off stops it without deleting it.",
        "\u{E787}",
    ),
    (
        "events",
        "الأحداث",
        "Events",
        "الأخطاء والتحذيرات التي سجّلها Windows في آخر 7 أيام، مجمّعة حسب مصدرها.",
        "Errors and warnings Windows logged in the last 7 days, grouped by source.",
        "\u{E7BA}",
    ),
    (
        "repair",
        "إصلاح",
        "Repair",
        "أدوات Windows نفسها لفحص ملفات النظام والقرص والشبكة وإصلاحها، ونقاط الاستعادة. يعمل إصلاح واحد في كل مرة.",
        "Windows' own tools for checking and repairing system files, the disk and the network, plus restore points. One repair runs at a time.",
        "\u{E90F}",
    ),
    (
        "checkup",
        "فحص الأمان",
        "Security check",
        "يقرأ حالة مكافحة الفيروسات والجدار والتحديثات وغيرها دون أن يغيّر شيئًا. كل إصلاح يُراجع قبل تطبيقه، ويمكن التراجع عنه من السجل.",
        "Reads how antivirus, the firewall, updates and more are set, without changing anything. Every fix is reviewed before it is applied, and you can undo it from History.",
        "\u{E83D}",
    ),
    (
        "health",
        "صحة الأقراص والإقلاع",
        "Disk health and boot time",
        "حالة كل قرص كما يسجّلها Windows، وحرارته واستهلاكه، وكم يستغرق تشغيل الجهاز وما الذي يبطئه. قراءة فقط.",
        "How each disk is doing as Windows reports it, its temperature and wear, how long your PC takes to start and what slows it down. Read only.",
        "\u{E95E}",
    ),
    (
        "devices",
        "الأجهزة والتعريفات",
        "Devices and drivers",
        "الأجهزة التي لا تعمل كما تراها «إدارة الأجهزة»، ومعنى كل رمز خطأ وما يمكن تجربته، والتعريفات التي مضى عليها أكثر من ثلاث سنوات. والجهاز الموقوف يمكن تشغيله من هنا.",
        "Devices that aren't working as Device Manager sees them, what each error code means and what to try, and drivers more than three years old. A device that was turned off can be turned on here.",
        "\u{E772}",
    ),
    (
        "modes",
        "أوضاع الألعاب والعمل",
        "Game and work modes",
        "بنقرة واحدة: خطة طاقة أخرى وإيقاف الخدمات التي تختارها، ثم يعود كل شيء كما كان بنقرة أخرى.",
        "One click switches the power plan and stops the services you choose. Another click puts everything back.",
        "\u{E7FC}",
    ),
    (
        "lock",
        "قفل المجلدات",
        "Folder lock",
        "اقفل المجلدات والملفات والأقراص برمز، فلا يفتحها أحد حتى يُكتب الرمز. ملفاتك لا تتغيّر ولا تُشفَّر.",
        "Lock folders, files and drives with a PIN, so no one opens them until the PIN is typed. Your files aren't changed or encrypted.",
        "\u{E72E}",
    ),
    (
        "cleaner",
        "التنظيف",
        "Cleanup",
        "ملفات مؤقتة وذاكرات تخزين تعيد البرامج إنشاءها. لا يُلمس أي ملف شخصي.",
        "Temporary files and caches that programs create again. Your personal files are never touched.",
        "\u{E74D}",
    ),
    (
        "disk",
        "مساحة القرص",
        "Disk space",
        "ما يشغل أقراصك، مجلدًا مجلدًا. الفحص قراءة فقط، والحذف إلى سلة المحذوفات.",
        "What fills your drives, folder by folder. Scanning is read-only, and deleting goes to the Recycle Bin.",
        "\u{EDA2}",
    ),
    (
        "duplicates",
        "الملفات المكررة",
        "Duplicate files",
        "نسخ متطابقة المحتوى تمامًا، لا بالاسم فقط. تبقى نسخة من كل ملف، والباقي إلى سلة المحذوفات.",
        "Copies with exactly the same content, not just the same name. One copy of each file stays; the rest go to the Recycle Bin.",
        "\u{E8C8}",
    ),
    (
        "apps",
        "البرامج",
        "Apps",
        "إزالة البرامج وتطبيقات Store، ثم البحث عما تتركه خلفها من مجلدات.",
        "Uninstall programs and Store apps, then find the folders they leave behind.",
        "\u{ECAA}",
    ),
    (
        "menus",
        "قائمة الزر الأيمن",
        "Context menu",
        "ما تضيفه البرامج وWindows إلى القائمة عند النقر بالزر الأيمن. الإخفاء لا يحذف شيئًا، ويمكن التراجع عنه.",
        "What programs and Windows add to the menu you get when you right-click. Hiding deletes nothing, and you can undo it.",
        "\u{E8FD}",
    ),
    (
        "custom",
        "القوائم والاختصارات",
        "Menus and shortcuts",
        "قائمة Win+X و«جديد» و«إرسال إلى» واختصارات قائمة ابدأ وأوامر التشغيل. كل إخفاء أو حذف يمكن التراجع عنه من السجل.",
        "The Win+X menu, “New”, “Send to”, Start menu shortcuts and Run commands. You can undo any hide or delete from History.",
        "\u{E80A}",
    ),
    (
        "network",
        "الشبكة",
        "Network",
        "بطاقات الشبكة وحركة بياناتها، وخوادم DNS، وملف HOSTS، وشبكات Wi-Fi المحفوظة، والبرامج المتصلة الآن.",
        "Network adapters and their traffic, DNS servers, the HOSTS file, saved Wi-Fi networks, and the programs connected now.",
        "\u{E968}",
    ),
    (
        "protect",
        "الحماية",
        "Protection",
        "آثار نشاطك على الجهاز، والبرامج الممنوعة، والأقراص المخفية، وصفحات الإعدادات، والملفات التي يستعملها برنامج آخر.",
        "Activity traces on your PC, blocked programs, hidden drives, Settings pages, and files in use by another program.",
        "\u{E8D7}",
    ),
    (
        "history",
        "السجل",
        "History",
        "كل تغيير طبّقته، مع إمكانية التراجع عنه.",
        "Every change you applied, ready to undo.",
        "\u{E81C}",
    ),
    (
        "about",
        "عن البرنامج",
        "About",
        "الإصدار والتحديثات، وأين يحفظ البرنامج بياناته.",
        "Version, updates, and where the app keeps its data.",
        "\u{E946}",
    ),
];

type PageRow = (
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
    &'static str,
);

/// A page's label in the interface language.
fn page_title(p: &PageRow) -> &'static str {
    l!(p.1, p.2)
}

/// A page's subtitle in the interface language.
fn page_subtitle(p: &PageRow) -> &'static str {
    l!(p.3, p.4)
}

/// Catalog icon names → Segoe Fluent Icons / MDL2 code points.
fn glyph(name: &str) -> &'static str {
    match name {
        "power" => "\u{E7E8}",
        "timer" => "\u{E916}",
        "list" => "\u{E8FD}",
        "menu" => "\u{E700}",
        "mouse" => "\u{E962}",
        "window" => "\u{E8A7}",
        "apps" => "\u{E71D}",
        "battery" => "\u{E83F}",
        "service" => "\u{E90F}",
        "search" => "\u{E721}",
        "game" => "\u{E7FC}",
        "store" => "\u{E719}",
        "disk" => "\u{EDA2}",
        "file" => "\u{E7C3}",
        "eye" => "\u{E890}",
        "eye_off" => "\u{ED1A}",
        "lock" => "\u{E72E}",
        "check" => "\u{E73E}",
        "folder" => "\u{E8B7}",
        "pc" => "\u{E977}",
        "restore" => "\u{E777}",
        "history" => "\u{E81C}",
        "cloud" => "\u{E753}",
        "cancel" => "\u{E711}",
        "grid" => "\u{E8A9}",
        "bulb" => "\u{EA80}",
        "pin" => "\u{E718}",
        "user" => "\u{E77B}",
        "moon" => "\u{E708}",
        "color" => "\u{E790}",
        "image" => "\u{E91B}",
        "sound" => "\u{E767}",
        "ad" => "\u{E789}",
        "globe" => "\u{E774}",
        "info" => "\u{E946}",
        "bug" => "\u{EBE8}",
        "chat" => "\u{E8BD}",
        "keyboard" => "\u{E765}",
        "location" => "\u{E81D}",
        "usb" => "\u{E88E}",
        "camera" => "\u{E722}",
        "notify" => "\u{EA8F}",
        "network" => "\u{E968}",
        "update" => "\u{E895}",
        "download" => "\u{E896}",
        "shield" => "\u{EA18}",
        _ => "\u{E713}",
    }
}

const TOOL_PAGES: [&str; 20] = [
    "system",
    "processes",
    "startup",
    "services",
    "tasks",
    "events",
    "repair",
    "checkup",
    "health",
    "devices",
    "modes",
    "lock",
    "cleaner",
    "disk",
    "duplicates",
    "apps",
    "menus",
    "custom",
    "network",
    "protect",
];

fn is_category(id: &str) -> bool {
    id != "home" && id != "history" && id != "about" && !TOOL_PAGES.contains(&id)
}

const TRAY_HIDDEN: i32 = 0;
const TRAY_STAGED: i32 = 1;
const TRAY_BUSY: i32 = 2;
const TRAY_APPLIED: i32 = 3;
const TRAY_ERROR: i32 = 4;
const TRAY_INFO: i32 = 5;
/// Done, nothing to undo (e.g. a process was ended).
const TRAY_DONE: i32 = 6;

/// Reads only; used on the UI thread while the router may be busy on the worker.
struct Reader;

impl Executor for Reader {
    fn read(&mut self, t: &RegTarget) -> Result<Option<RegData>, String> {
        rwm_win::setting::read(t).map_err(|e| e.to_string())
    }
    fn write(&mut self, _: &RegTarget, _: Option<&RegData>) -> Result<Option<RegData>, String> {
        Err("read-only".into())
    }
}

struct Model {
    engine: Arc<Engine>,
    router: Arc<Mutex<Router>>,
    states: HashMap<String, State>,
    /// tweak id → wanted state (true = on)
    staged: BTreeMap<String, bool>,
    page: String,
    query: String,
    busy: bool,
    tray: (i32, String, String),
    last_session: Option<String>,
    tools: Tools,
    cleaner: Cleaner,
    programs: Programs,
    menus: Menus,
    custom: Custom,
    network: Network,
    protect: Protect,
    /// The ready-made profiles.
    profiles: Vec<rwm_tweaks::Profile>,
    /// Tweaks turned on by a session still in effect that something changed back.
    reverted: Vec<rwm_tweaks::engine::Chosen>,
    /// "tweak@session" pairs the user chose to leave as they are.
    ignored: std::collections::BTreeSet<String>,
    /// A crash report saved since Home last showed one.
    crash: Option<crate::crash::Unseen>,
    /// The welcome screen of the first run, while it is open.
    welcome: Option<Welcome>,
    updates: crate::update::Updates,
    repairs: crate::repair::Repairs,
    checkup: crate::checkup::Checkup,
    scan: crate::scan::Scan,
    modes: crate::modes::Modes,
    health: crate::health::HealthPage,
    devices: crate::devices::DevicesPage,
    upgrades: crate::upgrades::Upgrades,
    lock: crate::pinlock::LockPage,
}

thread_local! {
    static MODEL: RefCell<Option<Model>> = const { RefCell::new(None) };
}

fn with<R>(f: impl FnOnce(&mut Model) -> R) -> R {
    MODEL.with(|m| f(m.borrow_mut().as_mut().expect("model initialised")))
}

// ------------------------------------------------------------------ Arabic wording

/// "n <noun>" with Arabic number agreement (1, 2, 3–10, 11+).
pub(crate) fn count_ar(n: usize, one: &str, two: &str, few: &str, many: &str) -> String {
    match n {
        1 => one.to_string(),
        2 => two.to_string(),
        3..=10 => format!("{n} {few}"),
        _ => format!("{n} {many}"),
    }
}

fn changes_ar(n: usize) -> String {
    crate::lang::count(
        n,
        ["تغيير واحد", "تغييران", "تغييرات", "تغييرًا"],
        ["change", "changes"],
    )
}

pub(crate) fn ago_ar(unix: u64) -> String {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs())
        .unwrap_or(unix);
    let s = now.saturating_sub(unix);
    match s {
        0..60 => l!("الآن", "just now").into(),
        60..3600 => lf!(
            "قبل {}",
            "{} ago",
            crate::lang::count(
                (s / 60) as usize,
                ["دقيقة", "دقيقتين", "دقائق", "دقيقة"],
                ["minute", "minutes"]
            )
        ),
        3600..86400 => lf!(
            "قبل {}",
            "{} ago",
            crate::lang::count(
                (s / 3600) as usize,
                ["ساعة", "ساعتين", "ساعات", "ساعة"],
                ["hour", "hours"]
            )
        ),
        86400..172800 => l!("أمس", "yesterday").into(),
        _ => lf!(
            "قبل {}",
            "{} ago",
            crate::lang::count(
                (s / 86400) as usize,
                ["يوم", "يومين", "أيام", "يومًا"],
                ["day", "days"]
            )
        ),
    }
}

fn effect_note(e: Effect) -> &'static str {
    match e {
        Effect::Immediate => "",
        Effect::Explorer => l!(
            "ويظهر أثره بعد إعادة فتح نوافذ المستكشف",
            "and shows once you reopen File Explorer windows"
        ),
        Effect::Signout => l!(
            "ويسري بعد تسجيل الخروج",
            "and takes effect after you sign out"
        ),
        Effect::NextBoot => l!(
            "ويسري بعد إعادة تشغيل الجهاز",
            "and takes effect after you restart your PC"
        ),
    }
}

/// A session label from the journal, as shown. Labels keep the language they were written in,
/// except the engine's own "undo of «…»" wording, which follows the interface.
fn session_label(label: &str) -> String {
    if crate::lang::en()
        && let Some(inner) = label
            .strip_prefix("التراجع عن «")
            .and_then(|r| r.strip_suffix('»'))
    {
        return format!("Undo of “{}”", session_label(inner));
    }
    label.to_string()
}

// ------------------------------------------------------------------ view models

impl Model {
    fn refresh_states(&mut self) {
        let mut r = Reader;
        for t in &self.engine.catalog.tweaks {
            if let Ok(s) = self.engine.state(&mut r, &t.id) {
                self.states.insert(t.id.clone(), s);
            }
        }
        self.reverted = self.engine.reverted(&mut r).unwrap_or_default();
    }

    // ------------------------------------------------------------------ profiles

    /// Is a tweak already in the wanted state (on, or the Windows default)?
    fn is_as_wanted(&self, id: &str, on: bool) -> bool {
        match self.states.get(id) {
            Some(State::On) => on,
            Some(State::Off) => !on,
            _ => false,
        }
    }

    /// Stage what a list asks for, except what is already so. Returns how many were staged.
    fn stage_wanted(&mut self, wanted: &[(String, bool)]) -> usize {
        let mut n = 0;
        for (id, on) in wanted {
            if !self.is_as_wanted(id, *on) {
                self.staged.insert(id.clone(), *on);
                n += 1;
            }
        }
        n
    }

    fn profile_wanted(&self, id: &str) -> Vec<(String, bool)> {
        self.profiles
            .iter()
            .find(|p| p.id == id)
            .map(|p| {
                rwm_tweaks::ProfileFile::from(p)
                    .resolve(&self.engine.catalog)
                    .0
            })
            .unwrap_or_default()
    }

    /// Stage a ready-made profile, or take it back out when all of it is staged already.
    fn toggle_profile(&mut self, id: &str) {
        let wanted = self.profile_wanted(id);
        let missing: Vec<&(String, bool)> = wanted
            .iter()
            .filter(|(t, on)| !self.is_as_wanted(t, *on))
            .collect();
        if !missing.is_empty() && missing.iter().all(|(t, on)| self.staged.get(t) == Some(on)) {
            for (t, _) in missing {
                self.staged.remove(t);
            }
        } else {
            self.stage_wanted(&wanted);
        }
    }

    fn profile_items(&self) -> Vec<ProfileItem> {
        self.profiles
            .iter()
            .map(|p| {
                let wanted = self.profile_wanted(&p.id);
                let done = wanted
                    .iter()
                    .filter(|(t, on)| self.is_as_wanted(t, *on))
                    .count();
                let missing: Vec<&(String, bool)> = wanted
                    .iter()
                    .filter(|(t, on)| !self.is_as_wanted(t, *on))
                    .collect();
                let staged = missing
                    .iter()
                    .filter(|(t, on)| self.staged.get(t) == Some(on))
                    .count();
                let n = wanted.len();
                ProfileItem {
                    id: p.id.clone().into(),
                    icon: glyph(&p.icon).into(),
                    title: crate::lang::pick(&p.title).into(),
                    desc: crate::lang::pick(&p.desc).into(),
                    status: if done == n {
                        l!("مطبّق كله على هذا الجهاز", "All applied on this PC").to_string()
                    } else {
                        lf!("{done} من {n} مطبّقة", "{done} of {n} applied")
                    }
                    .into(),
                    progress: if n == 0 { 0.0 } else { done as f32 / n as f32 },
                    // highlighted only when the whole profile waits to be applied,
                    // not when another profile staged some of the same tweaks
                    staged: if !missing.is_empty() && staged == missing.len() {
                        staged as i32
                    } else {
                        0
                    },
                    action: if missing.is_empty() {
                        "".into()
                    } else if staged == missing.len() {
                        l!("أزل من التغييرات", "Remove from changes").into()
                    } else {
                        lf!(
                            "أضف {}",
                            "Add {}",
                            crate::lang::count(
                                missing.len() - staged,
                                ["تعديلًا واحدًا", "تعديلين", "تعديلات", "تعديلًا"],
                                ["tweak", "tweaks"]
                            )
                        )
                        .into()
                    },
                }
            })
            .collect()
    }

    /// Your own profile: every tweak that is on now.
    fn own_profile(&self) -> rwm_tweaks::ProfileFile {
        let on: Vec<String> = self
            .engine
            .catalog
            .tweaks
            .iter()
            .filter(|t| t.listed() && self.actual_on(&t.id))
            .map(|t| t.id.clone())
            .collect();
        rwm_tweaks::ProfileFile {
            format: rwm_tweaks::profile::FORMAT,
            title: lf!(
                "إعداداتي من {}",
                "My settings from {}",
                rwm_win::system::os_info().computer
            ),
            on,
            ..Default::default()
        }
    }

    fn reverted_shown(&self) -> Vec<&rwm_tweaks::engine::Chosen> {
        self.reverted
            .iter()
            .filter(|c| !self.ignored.contains(&format!("{}@{}", c.tweak, c.session)))
            .collect()
    }

    /// Startup entries that are on but whose program is gone.
    fn scan_broken_startup(&self) -> impl Iterator<Item = &rwm_win::startup::Entry> {
        self.tools
            .startup
            .iter()
            .filter(|e| e.enabled && e.missing && !self.tools.staged_startup.contains_key(&e.id()))
    }

    /// What the full scan has read so far.
    fn scan_found(&self) -> crate::scan::Found {
        use crate::checkup::Status;
        if let Some(f) = &self.scan.sample {
            return f.clone();
        }
        use crate::scan::Tone;
        let state = |id: &str| self.states.get(id).copied();
        let security = (!self.checkup.probing && self.checkup.probe.is_some()).then(|| {
            let list = self.checkup.checks(&state);
            let bad: Vec<_> = list
                .iter()
                .filter(|c| matches!(c.status, Status::Risk | Status::Advice))
                .collect();
            let tone = if bad.iter().any(|c| c.status == Status::Risk) {
                Tone::Risk
            } else if bad.is_empty() {
                Tone::Good
            } else {
                Tone::Advice
            };
            (tone, bad.iter().map(|c| c.title.to_string()).collect())
        });
        let c = &self.cleaner;
        let junk = (c.measuring.is_empty() && !c.cleaning && !c.sizes.is_empty()).then(|| {
            c.to_clean()
                .iter()
                .filter_map(|k| c.sizes.get(k))
                .map(|s| s.bytes)
                .sum()
        });
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
        crate::scan::Found {
            security,
            junk,
            startup: Some((
                self.tools.startup.iter().filter(|e| e.enabled).count(),
                self.tools
                    .startup
                    .iter()
                    .filter(|e| e.enabled && e.missing)
                    .count(),
            )),
            disk: c
                .drives
                .iter()
                .find(|d| d.letter.eq_ignore_ascii_case(&system))
                .map(|d| (d.free, d.total)),
            health: self.health.worst().map(|h| (h, self.health.disks.as_ref().and_then(|d| d.as_ref().ok()).map_or(0, Vec::len))),
            devices: self.devices.needing_attention(),
            reverted: self.reverted_shown().len(),
        }
    }

    fn actual_on(&self, id: &str) -> bool {
        self.states.get(id) == Some(&State::On)
    }

    fn toggle(&mut self, id: &str) {
        let current = self
            .staged
            .get(id)
            .copied()
            .unwrap_or_else(|| self.actual_on(id));
        let wanted = !current;
        if wanted == self.actual_on(id) {
            self.staged.remove(id);
        } else {
            self.staged.insert(id.to_string(), wanted);
        }
    }

    fn items(&self) -> Vec<TweakItem> {
        let q = self.query.trim().to_lowercase();
        let tweaks: Vec<_> = self
            .engine
            .catalog
            .tweaks
            .iter()
            .filter(|t| {
                if q.is_empty() {
                    t.page == self.page && t.listed()
                } else {
                    t.listed()
                        && [&t.title.ar, &t.title.en, &t.desc.ar, &t.desc.en]
                            .iter()
                            .any(|s| s.to_lowercase().contains(&q))
                }
            })
            .collect();
        let mut out = Vec::new();
        let mut last_heading = String::new();
        for t in tweaks {
            let heading = if q.is_empty() {
                crate::lang::pick(&t.section).to_string()
            } else {
                PAGES
                    .iter()
                    .find(|p| p.0 == t.page)
                    .map(|p| page_title(p).to_string())
                    .unwrap_or_default()
            };
            if heading != last_heading {
                out.push(TweakItem {
                    kind: 0,
                    title: heading.clone().into(),
                    ..Default::default()
                });
                last_heading = heading;
            }
            let staged = self.staged.get(&t.id).copied();
            let state = self.states.get(&t.id).copied().unwrap_or(State::Off);
            let note = match staged {
                Some(true) => lf!(
                    "سيُفعَّل عند التطبيق {}",
                    "Turns on when you apply {}",
                    effect_note(t.effect)
                ),
                Some(false) => lf!(
                    "سيعود إلى إعداد Windows الافتراضي عند التطبيق {}",
                    "Goes back to the Windows default when you apply {}",
                    effect_note(t.effect)
                ),
                None if state == State::Custom => l!(
                    "مضبوط حاليًا على قيمة تختلف عن الإعداد الافتراضي",
                    "Currently set to a value that differs from the default"
                )
                .into(),
                None => String::new(),
            };
            out.push(TweakItem {
                kind: 1,
                id: t.id.clone().into(),
                icon: glyph(&t.icon).into(),
                title: crate::lang::pick(&t.title).into(),
                desc: crate::lang::pick(&t.desc).into(),
                note: note.trim().to_string().into(),
                risk: match t.risk {
                    Risk::Safe => 0,
                    Risk::Advanced => 1,
                    Risk::Expert => 2,
                },
                on: staged.unwrap_or(state == State::On),
                staged: staged.is_some(),
                custom: state == State::Custom,
            });
        }
        if !out.is_empty() {
            // room for the floating tray below the last card
            out.push(TweakItem {
                kind: 2,
                ..Default::default()
            });
        }
        out
    }

    fn categories(&self) -> Vec<CategoryItem> {
        PAGES
            .iter()
            .filter(|p| is_category(p.0))
            .map(|p| {
                let (id, icon) = (&p.0, &p.5);
                let tweaks: Vec<_> = self
                    .engine
                    .catalog
                    .tweaks
                    .iter()
                    .filter(|t| t.page == *id)
                    .collect();
                let on = tweaks.iter().filter(|t| self.actual_on(&t.id)).count();
                let staged = tweaks
                    .iter()
                    .filter(|t| self.staged.contains_key(&t.id))
                    .count();
                CategoryItem {
                    id: (*id).into(),
                    label: page_title(p).into(),
                    desc: page_subtitle(p).into(),
                    icon: (*icon).into(),
                    status: lf!("{on} من {} مفعّلة", "{on} of {} on", tweaks.len()).into(),
                    progress: if tweaks.is_empty() {
                        0.0
                    } else {
                        on as f32 / tweaks.len() as f32
                    },
                    staged: staged as i32,
                }
            })
            .collect()
    }

    fn nav(&self) -> Vec<NavItem> {
        PAGES
            .iter()
            .map(|p @ (id, _, _, _, _, icon)| NavItem {
                id: (*id).into(),
                label: page_title(p).into(),
                icon: (*icon).into(),
                staged: match *id {
                    "startup" => self.tools.staged_startup.len() as i32,
                    "services" => self.tools.staged_services.len() as i32,
                    "tasks" => self.tools.staged_tasks.len() as i32,
                    "menus" => self.menus.staged.len() as i32,
                    "custom" => self.custom.staged.len() as i32,
                    "network" => self.network.staged_count() as i32,
                    "protect" => self.protect.staged_count() as i32,
                    _ => self
                        .staged
                        .keys()
                        .filter(|k| self.engine.catalog.get(k).is_some_and(|t| t.page == *id))
                        .count() as i32,
                },
                gap: matches!(*id, "system" | "cleaner" | "menus" | "network"),
            })
            .collect()
    }

    fn sessions(&self) -> Vec<SessionItem> {
        self.engine
            .journal
            .list()
            .unwrap_or_default()
            .into_iter()
            .filter(|s| !s.changes.is_empty())
            .map(|s| SessionItem {
                id: s.id.clone().into(),
                label: session_label(&s.label).into(),
                when: ago_ar(s.created_unix).into(),
                count: changes_ar(s.changes.len()).into(),
                status: if s.undoes.is_some() {
                    2
                } else if s.undone_by.is_some() {
                    1
                } else {
                    0
                },
            })
            .collect()
    }

    /// Concrete registry changes for everything staged.
    fn staged_changes(&self) -> Result<Vec<Change>, String> {
        let mut r = Reader;
        let mut out = Vec::new();
        for (id, on) in &self.staged {
            out.extend(
                self.engine
                    .plan(&mut r, id, *on)
                    .map_err(|e| e.to_string())?
                    .changes,
            );
        }
        out.extend(self.tools.changes(&mut r)?);
        out.extend(
            self.menus
                .changes(&mut |t| rwm_win::setting::read(t).map_err(|e| e.to_string()))?,
        );
        out.extend(
            self.custom
                .changes(&mut |t| rwm_win::setting::read(t).map_err(|e| e.to_string()))?,
        );
        out.extend(
            self.network
                .changes(&mut |t| rwm_win::setting::read(t).map_err(|e| e.to_string()))?,
        );
        out.extend(
            self.protect
                .changes(&mut |t| rwm_win::setting::read(t).map_err(|e| e.to_string()))?,
        );
        Ok(out)
    }

    fn staged_label(&self) -> String {
        let name = |id: &String| {
            self.engine
                .catalog
                .get(id)
                .map(|t| crate::lang::pick(&t.title).to_string())
                .unwrap_or_else(|| id.clone())
        };
        let on: Vec<_> = self
            .staged
            .iter()
            .filter(|(_, v)| **v)
            .map(|(k, _)| name(k))
            .collect();
        let off: Vec<_> = self
            .staged
            .iter()
            .filter(|(_, v)| !**v)
            .map(|(k, _)| name(k))
            .collect();
        let mut parts = Vec::new();
        if !on.is_empty() {
            parts.push(on.join(crate::lang::comma()));
        }
        if !off.is_empty() {
            parts.push(lf!(
                "إعادة إلى الافتراضي: {}",
                "Back to default: {}",
                off.join(crate::lang::comma())
            ));
        }
        parts.extend(self.tools.label_parts());
        parts.extend(self.menus.label_parts());
        parts.extend(self.custom.label_parts());
        parts.extend(self.network.label_parts());
        parts.extend(self.protect.label_parts());
        parts.join(l!("؛ ", "; "))
    }

    fn staged_needs_admin(&self) -> bool {
        self.staged
            .keys()
            .any(|id| self.engine.catalog.get(id).is_some_and(|t| t.needs_admin()))
            || self.tools.needs_admin()
            || self.menus.needs_admin()
            || self.custom.needs_admin()
            || self.network.needs_admin()
            || self.protect.needs_admin()
    }

    fn staged_total(&self) -> usize {
        self.staged.len()
            + self.tools.staged_count()
            + self.menus.staged.len()
            + self.custom.staged.len()
            + self.network.staged_count()
            + self.protect.staged_count()
    }

    fn clear_staged(&mut self) {
        self.staged.clear();
        self.tools.clear_staged();
        self.menus.staged.clear();
        self.custom.staged.clear();
        self.custom.added.clear();
        self.network.clear_staged();
        self.protect.clear_staged();
    }

    fn tray(&self) -> (i32, String, String) {
        // An error stays visible (the staged changes are kept) until dismissed or the user edits again.
        if self.busy || self.tray.0 == TRAY_ERROR {
            return self.tray.clone();
        }
        if self.staged_total() > 0 {
            let n = self.staged_total();
            let text = if crate::lang::en() {
                format!(
                    "{} ready to apply",
                    crate::lang::count(n, ["", "", "", ""], ["change", "changes"])
                )
            } else {
                match n {
                    1 => "تغيير واحد جاهز للتطبيق".to_string(),
                    2 => "تغييران جاهزان للتطبيق".to_string(),
                    3..=10 => format!("{n} تغييرات جاهزة للتطبيق"),
                    _ => format!("{n} تغييرًا جاهزًا للتطبيق"),
                }
            };
            let detail = if self.staged_needs_admin() {
                l!(
                    "سيطلب Windows إذن المسؤول مرة واحدة عند التطبيق.",
                    "Windows will ask for administrator permission once when you apply."
                )
            } else {
                l!(
                    "لن يتغيّر شيء قبل أن تضغط تطبيق.",
                    "Nothing changes until you select Apply."
                )
            };
            return (TRAY_STAGED, text, detail.into());
        }
        self.tray.clone()
    }
}

thread_local! {
    // Long lists keep one model so a refresh does not reset scrolling.
    static PROCS: Rc<VecModel<ProcItem>> = Rc::new(VecModel::default());
    static SERVICES: Rc<VecModel<ServiceItem>> = Rc::new(VecModel::default());
    static TASKS: Rc<VecModel<TaskItem>> = Rc::new(VecModel::default());
    static EVENTS: Rc<VecModel<EventItem>> = Rc::new(VecModel::default());
    static DISK: Rc<VecModel<DiskItem>> = Rc::new(VecModel::default());
    static DUPS: Rc<VecModel<DupItem>> = Rc::new(VecModel::default());
    static MENUS: Rc<VecModel<MenuItem>> = Rc::new(VecModel::default());
    static CUSTOM: Rc<VecModel<MenuItem>> = Rc::new(VecModel::default());
    static NET: Rc<VecModel<NetItem>> = Rc::new(VecModel::default());
    static NET_LIST: Rc<VecModel<MenuItem>> = Rc::new(VecModel::default());
    static CONNS: Rc<VecModel<ConnItem>> = Rc::new(VecModel::default());
    static PROT: Rc<VecModel<MenuItem>> = Rc::new(VecModel::default());
    static APPS: Rc<VecModel<AppItem>> = Rc::new(VecModel::default());
    static CHECKS: Rc<VecModel<CheckItem>> = Rc::new(VecModel::default());
    static TICKER: slint::Timer = slint::Timer::default();
}

fn view_of(page: &str, searching: bool) -> i32 {
    if searching {
        return 1;
    }
    match page {
        "home" => 0,
        "history" => 2,
        "system" => 3,
        "processes" => 4,
        "startup" => 5,
        "services" => 6,
        "tasks" => 7,
        "events" => 8,
        "cleaner" => 9,
        "disk" => 10,
        "duplicates" => 11,
        "apps" => 12,
        "menus" => 13,
        "custom" => 14,
        "network" => 15,
        "protect" => 16,
        "about" => 17,
        "repair" => 18,
        "checkup" => 19,
        "modes" => 20,
        "health" => 21,
        "lock" => 22,
        "devices" => 23,
        _ => 1,
    }
}

/// The parts of the tool pages that change on their own (load, memory, processes).
fn render_live(ui: &AppWindow, m: &Model) {
    match view_of(&m.page, !m.query.trim().is_empty()) {
        3 => ui.set_sys_rows(ModelRc::new(VecModel::from(m.tools.sys_rows()))),
        4 => {
            PROCS.with(|p| p.set_vec(m.tools.proc_items()));
            ui.set_proc_summary(m.tools.proc_summary().into());
        }
        10 => ui.set_scan_text(m.cleaner.scan_text().into()),
        11 => ui.set_scan_text(m.cleaner.dup_text().into()),
        15 => render_network(m),
        _ => {}
    }
}

/// The Network page's list for its tab (adapters and connections change every tick).
fn render_network(m: &Model) {
    let n = &m.network;
    match n.tab {
        crate::network::TAB_ADAPTERS => NET.with(|s| s.set_vec(n.adapter_items())),
        crate::network::TAB_CONNS => CONNS.with(|s| s.set_vec(n.conn_items(&m.tools.query))),
        crate::network::TAB_HOSTS => NET_LIST.with(|s| s.set_vec(n.hosts_items(&m.tools.query))),
        _ => NET_LIST.with(|s| s.set_vec(n.wifi_items(&m.tools.query))),
    }
}

fn render(ui: &AppWindow) {
    with(|m| render_updates(ui, m));
    with(|m| {
        let page = PAGES
            .iter()
            .find(|p| p.0 == m.page)
            .copied()
            .unwrap_or(PAGES[0]);
        let searching = !m.query.trim().is_empty();
        let home = page.0 == "home" && !searching;
        ui.set_view(view_of(page.0, searching));
        ui.set_page(if searching {
            "search".into()
        } else {
            page.0.into()
        });
        ui.set_page_title(if searching {
            l!("نتائج البحث", "Search results").into()
        } else if home {
            greeting().into()
        } else {
            page_title(&page).into()
        });
        ui.set_page_subtitle(if searching {
            lf!("الإعدادات التي تطابق «{}»", "Settings that match “{}”", m.query.trim()).into()
        } else if home {
            l!(
                "اضبط Windows على طريقتك. لا يتغيّر شيء قبل أن تراجع وتطبّق، وكل تغيير يمكن التراجع عنه.",
                "Set up Windows your way. Nothing changes until you review and apply, and you can undo every change."
            )
            .into()
        } else {
            page_subtitle(&page).into()
        });
        if home {
            let total = m
                .engine
                .catalog
                .tweaks
                .iter()
                .filter(|t| t.listed())
                .count();
            let on = m
                .engine
                .catalog
                .tweaks
                .iter()
                .filter(|t| t.listed() && m.actual_on(&t.id))
                .count();
            ui.set_summary(
                lf!(
                    "{on} من {total} إعدادات مفعّلة على هذا الجهاز",
                    "{on} of {total} settings on for this PC"
                )
                .into(),
            );
            // Rows of three; the last row is padded with invisible cards so widths stay equal.
            let rows: Vec<CategoryRow> = m
                .categories()
                .chunks(3)
                .map(|c| {
                    let mut items = c.to_vec();
                    items.resize(3, CategoryItem::default());
                    CategoryRow {
                        items: ModelRc::new(VecModel::from(items)),
                    }
                })
                .collect();
            ui.set_category_rows(ModelRc::new(VecModel::from(rows)));
            ui.set_profile_items(ModelRc::new(VecModel::from(m.profile_items())));
            let reverted = if m.scan.at.is_some() {
                Vec::new()
            } else {
                m.reverted_shown()
            };
            let names: Vec<String> = reverted
                .iter()
                .take(3)
                .filter_map(|c| m.engine.catalog.get(&c.tweak))
                .map(|t| lf!("«{}»", "“{}”", crate::lang::pick(&t.title)))
                .collect();
            let more = reverted.len().saturating_sub(3);
            ui.set_reverted_title(
                match reverted.len() {
                    0 => String::new(),
                    1 => l!(
                        "تغيّر أحد تعديلاتك بعد أن طبّقته",
                        "One of your tweaks changed after you applied it"
                    )
                    .into(),
                    2 => l!(
                        "تغيّر اثنان من تعديلاتك بعد أن طبّقتهما",
                        "Two of your tweaks changed after you applied them"
                    )
                    .into(),
                    n => lf!(
                        "تغيّرت {n} من تعديلاتك بعد أن طبّقتها",
                        "{n} of your tweaks changed after you applied them"
                    ),
                }
                .into(),
            );
            ui.set_reverted_detail(
                lf!(
                    "{}{}. ربما أعادها تحديث Windows، أو غيّرتها أنت من الإعدادات.",
                    "{}{}. A Windows update may have changed them back, or you changed them in Settings.",
                    names.join(crate::lang::comma()),
                    if more > 0 {
                        lf!(" و{}", " and {}", crate::lang::count(more, ["تعديل آخر", "تعديلان آخران", "تعديلات أخرى", "تعديلًا آخر"], ["other", "others"]))
                    } else {
                        String::new()
                    }
                )
                .into(),
            );
            ui.set_show_welcome(m.welcome.is_some());
            if let Some(w) = &m.welcome {
                let mut choices: Vec<WelcomeChoice> = m
                    .profiles
                    .iter()
                    .map(|p| WelcomeChoice {
                        id: p.id.clone().into(),
                        title: crate::lang::pick(&p.title).into(),
                        desc: crate::lang::pick(&p.desc).into(),
                        suggested: p.id == w.reason.profile(),
                    })
                    .collect();
                choices.push(WelcomeChoice {
                    id: SharedString::new(),
                    title: l!("لا شيء الآن", "Nothing for now").into(),
                    desc: l!("تختار بنفسك من الصفحات، أو من الرئيسية لاحقًا.", "Choose for yourself on the pages, or from Home later.").into(),
                    suggested: false,
                });
                ui.set_welcome_choices(ModelRc::new(VecModel::from(choices)));
                ui.set_welcome_pick(w.pick.clone().into());
                ui.set_welcome_reason(w.reason.text().into());
                ui.set_welcome_restore_now(w.restore_now);
                ui.set_welcome_restore_before(w.restore_before);
            }
            ui.set_crash_title(match m.crash.as_ref().map(|c| c.count) {
                None => SharedString::new(),
                Some(1) => l!("توقّف البرنامج على نحو غير متوقّع", "The app stopped unexpectedly").into(),
                Some(n) => lf!("توقّف البرنامج على نحو غير متوقّع {}", "The app stopped unexpectedly {}", crate::lang::count(n, ["مرة", "مرتين", "مرات", "مرة"], ["time", "times"])).into(),
            });
            ui.set_crash_detail(
                m.crash
                    .as_ref()
                    .map(|c| {
                        lf!(
                            "الأخير {}. حُفظ تقرير على هذا الجهاز ولم يُرسل شيء. يمكنك نسخه ومشاركته مع المطوّر إن أردت.",
                            "Last one: {}. A report was saved on this PC and nothing was sent. You can copy it to share with the developer.",
                            ago_ar(c.at)
                        )
                    })
                    .unwrap_or_default()
                    .into(),
            );
            let tools: Vec<CategoryRow> = m
                .tools
                .tool_cards()
                .into_iter()
                .chain(m.cleaner.tool_cards())
                .chain(std::iter::once(CategoryItem {
                    id: "apps".into(),
                    label: l!("البرامج", "Apps").into(),
                    icon: "\u{ECAA}".into(),
                    status: m.programs.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .chain(std::iter::once(CategoryItem {
                    id: "menus".into(),
                    label: l!("قائمة الزر الأيمن", "Context menu").into(),
                    icon: "\u{E8FD}".into(),
                    status: m.menus.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .chain(std::iter::once(CategoryItem {
                    id: "custom".into(),
                    label: l!("القوائم والاختصارات", "Menus and shortcuts").into(),
                    icon: "\u{E80A}".into(),
                    status: m.custom.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .chain(std::iter::once(CategoryItem {
                    id: "network".into(),
                    label: l!("الشبكة", "Network").into(),
                    icon: "\u{E968}".into(),
                    status: m.network.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .chain(std::iter::once(CategoryItem {
                    id: "protect".into(),
                    label: l!("الحماية", "Protection").into(),
                    icon: "\u{E8D7}".into(),
                    status: m.protect.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .chain(std::iter::once(CategoryItem {
                    id: "repair".into(),
                    label: l!("إصلاح", "Repair").into(),
                    icon: "\u{E90F}".into(),
                    status: m.repairs.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .chain(std::iter::once(CategoryItem {
                    id: "checkup".into(),
                    label: l!("فحص الأمان", "Security check").into(),
                    icon: "\u{E83D}".into(),
                    status: m
                        .checkup
                        .tool_card_status(&|id| m.states.get(id).copied())
                        .into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .collect::<Vec<_>>()
                .chunks(3)
                .map(|c| {
                    let mut items = c.to_vec();
                    items.resize(3, CategoryItem::default());
                    CategoryRow {
                        items: ModelRc::new(VecModel::from(items)),
                    }
                })
                .collect();
            ui.set_tool_rows(ModelRc::new(VecModel::from(tools)));
            let started = m.scan.at.is_some();
            let rows = if started {
                crate::scan::rows(&m.scan_found())
            } else {
                Vec::new()
            };
            let (head, tone) = if started {
                crate::scan::headline(&rows)
            } else {
                (l!("فحص شامل", "Full scan").into(), 0)
            };
            let running = started && tone == 0;
            ui.set_scan_rows(ModelRc::new(VecModel::from(crate::scan::ui_rows(
                &rows,
                m.busy || m.cleaner.cleaning,
            ))));
            ui.set_scan_head(head.into());
            ui.set_scan_sub(
                if !started {
                    l!(
                        "الأمان، والملفات غير اللازمة، وبرامج بدء التشغيل، ومساحة القرص، وتعديلاتك، في فحص واحد. يقرأ فقط ولا يغيّر شيئًا.",
                        "Security, unneeded files, startup programs, disk space and your tweaks in one scan. It only reads and changes nothing."
                    )
                    .to_string()
                } else if running {
                    l!("يقرأ فقط ولا يغيّر شيئًا.", "It only reads and changes nothing.").to_string()
                } else {
                    lf!("آخر فحص: {}. «أصلح الكل» يجهّز التغييرات للمراجعة، ويسأل قبل حذف أي ملف.", "Last scan: {}. “Fix all” gets changes ready for review and asks before deleting any file.", ago_ar(m.scan.at.unwrap_or_default()))
                }
                .into(),
            );
            ui.set_scan_tone(tone);
            ui.set_scan_started(started);
            ui.set_scan_running(running);
            ui.set_scan_can_fix(
                !running
                    && rows.iter().any(|r| {
                        r.key != "disk"
                            && r.key != "health"
                            && r.key != "devices"
                            && r.key != "startup"
                            && matches!(r.tone, crate::scan::Tone::Advice | crate::scan::Tone::Risk)
                    })
                    || (!running && m.scan_broken_startup().next().is_some()),
            );
            ui.set_scan_busy(m.busy || m.cleaner.cleaning);
            let last = m.sessions().into_iter().next();
            ui.set_has_last(last.is_some());
            ui.set_last(last.unwrap_or_default());
        }
        ui.set_nav(ModelRc::new(VecModel::from(m.nav())));
        ui.set_items(ModelRc::new(VecModel::from(m.items())));
        ui.set_empty_text(
            if searching {
                lf!(
                    "لا توجد إعدادات تطابق «{}». جرّب كلمة أخرى أو امسح البحث.",
                    "No settings match “{}”. Try another word or clear the search.",
                    m.query.trim()
                )
            } else {
                l!(
                    "لا توجد إعدادات في هذه الصفحة بعد.",
                    "There are no settings on this page yet."
                )
                .to_string()
            }
            .into(),
        );
        if page.0 == "history" && !searching {
            let mut sessions = m.sessions();
            if !sessions.is_empty() {
                // room for the floating tray below the last card
                sessions.push(SessionItem {
                    status: 3,
                    ..Default::default()
                });
            }
            ui.set_sessions(ModelRc::new(VecModel::from(sessions)));
        }
        render_live(ui, m);
        ui.set_proc_sort(m.tools.proc_sort);
        ui.set_startup_items(ModelRc::new(VecModel::from(m.tools.startup_items())));
        if page.0 == "services" {
            SERVICES.with(|s| s.set_vec(m.tools.service_items()));
            ui.set_services_loading(m.tools.services.is_none());
            ui.set_service_filter(m.tools.svc_filter);
            ui.set_list_summary(m.tools.services_summary().into());
        }
        if page.0 == "tasks" {
            TASKS.with(|s| s.set_vec(m.tools.task_items()));
            ui.set_tasks_loading(m.tools.tasks.is_none());
            ui.set_task_filter(m.tools.task_filter);
            ui.set_list_summary(m.tools.tasks_summary().into());
        }
        if page.0 == "cleaner" {
            let c = &m.cleaner;
            ui.set_junk(ModelRc::new(VecModel::from(c.junk_items())));
            let (head, sub) = c.junk_headline();
            ui.set_junk_headline(head.into());
            ui.set_junk_sub(sub.into());
            ui.set_junk_busy(c.cleaning || !c.measuring.is_empty());
            ui.set_junk_can_clean(
                !c.cleaning && c.measuring.is_empty() && !c.to_clean().is_empty() && !m.busy,
            );
            let (head, detail, can) = c.sxs_text();
            ui.set_sxs_head(head.into());
            ui.set_sxs_detail(detail.into());
            ui.set_sxs_busy(c.sxs_busy.is_some());
            ui.set_sxs_can_clean(can);
            let (on, system, status) = c.maint_text();
            ui.set_maint_on(on);
            ui.set_maint_system(system);
            ui.set_maint_busy(c.maint_busy);
            ui.set_maint_status(status.into());
        }
        if page.0 == "repair" {
            let r = &m.repairs;
            ui.set_repair_items(ModelRc::new(VecModel::from(r.items(m.busy))));
            let (status, tone, off) = r.restore_status();
            ui.set_rp_status(status.into());
            ui.set_rp_tone(tone);
            ui.set_rp_off(off);
            ui.set_rp_busy(r.restoring);
            ui.set_rp_before(r.saved.restore_before_apply);
            ui.set_repair_busy(r.busy() || m.busy);
        }
        if page.0 == "health" {
            let h = &m.health;
            ui.set_disk_rows(ModelRc::new(VecModel::from(h.disk_rows())));
            ui.set_health_loading(h.disks.is_none());
            ui.set_health_reading(h.reading);
            ui.set_health_read(h.details.is_some());
            let (head, sub, tone) = h.summary();
            ui.set_health_head(head.into());
            ui.set_health_sub(sub.into());
            ui.set_health_tone(tone);
            let (bh, bs, boots, slow) = h.boot_text();
            ui.set_boot_head(bh.into());
            ui.set_boot_sub(bs.into());
            ui.set_boot_rows(ModelRc::new(VecModel::from(boots)));
            ui.set_slow_rows(ModelRc::new(VecModel::from(slow)));
        }
        if page.0 == "devices" {
            let d = &m.devices;
            ui.set_dev_loading(d.list.is_none() || d.loading);
            ui.set_dev_busy(d.turning_on.is_some() || m.busy);
            let (head, sub, tone) = d.summary();
            ui.set_dev_head(head.into());
            ui.set_dev_sub(sub.into());
            ui.set_dev_tone(tone);
            ui.set_dev_problems(ModelRc::new(VecModel::from(d.problem_rows())));
            ui.set_dev_old(ModelRc::new(VecModel::from(d.old_rows())));
            ui.set_dev_kinds(ModelRc::new(VecModel::from(d.kind_rows())));
        }
        if page.0 == "lock" {
            let l = &m.lock;
            ui.set_lock_has_pin(l.has_pin());
            ui.set_lock_loading(l.state.is_none());
            ui.set_lock_busy(l.busy.is_some());
            ui.set_lock_strong(l.strong);
            ui.set_lock_hide(l.hide);
            let (head, sub) = l.head();
            ui.set_lock_head(head.into());
            ui.set_lock_sub(sub.into());
            ui.set_lock_rows(ModelRc::new(VecModel::from(l.rows())));
            ui.set_lock_drives(ModelRc::new(VecModel::from(l.drive_rows())));
        }
        match m.lock.dialog().filter(|_| page.0 == "lock") {
            Some((heading, body, mode, action, forgot)) => {
                ui.set_pin_heading(heading.into());
                ui.set_pin_body(body.into());
                ui.set_pin_mode(mode);
                ui.set_pin_action(action.into());
                ui.set_pin_forgot_text(forgot.into());
                ui.set_pin_error(m.lock.error.clone().into());
                ui.set_pin_busy(m.lock.busy.is_some());
                ui.set_pin_attempt(m.lock.attempt);
                ui.set_show_pin(true);
            }
            None => ui.set_show_pin(false),
        }
        // a mode undone from History is no longer on
        m.modes.sync(&m.engine.journal);
        if page.0 == "modes" {
            let svc = m.tools.services.as_deref();
            ui.set_mode_cards(ModelRc::new(VecModel::from(m.modes.cards(
                svc,
                m.busy,
                crate::update::now(),
            ))));
            ui.set_pick_rows(ModelRc::new(VecModel::from(
                svc.map(|l| m.modes.pick_rows(l)).unwrap_or_default(),
            )));
            ui.set_pick_loading(svc.is_none());
        }
        match m.modes.saved.active.as_ref().filter(|_| m.modes.carried) {
            Some(a) => {
                ui.set_mode_banner(lf!("{} لا يزال يعمل", "{} is still on", a.kind.title()).into());
                ui.set_mode_banner_detail(
                    lf!(
                        "شُغّل {}، ثم أُغلق التطبيق أو أُعيد تشغيل الجهاز. «أعد كل شيء» يرجع خطة الطاقة والخدمات كما كانت.",
                        "It was turned on {}, then the app closed or the PC restarted. “Restore everything” puts the power plan and services back.",
                        ago_ar(a.at)
                    )
                    .into(),
                );
            }
            None => ui.set_mode_banner("".into()),
        }
        if page.0 == "checkup" {
            let state = |id: &str| m.states.get(id).copied();
            let staged = |id: &str| m.staged.get(id).copied();
            let c = &m.checkup;
            CHECKS.with(|l| l.set_vec(c.items(&state, &staged, m.busy)));
            let (head, sub, tone, fixable) = c.summary(&state, &staged);
            ui.set_check_head(head.into());
            ui.set_check_sub(sub.into());
            ui.set_check_tone(tone);
            ui.set_check_fixable(fixable as i32);
            ui.set_check_probing(c.probing);
        }
        if page.0 == "disk" {
            let c = &m.cleaner;
            ui.set_drives(ModelRc::new(VecModel::from(c.drive_chips())));
            ui.set_drive(c.drive.clone().into());
            ui.set_disk_state(if c.scanning.is_some() {
                1
            } else if c.tree.is_some() {
                2
            } else {
                0
            });
            ui.set_crumbs(ModelRc::new(VecModel::from(c.crumbs())));
            ui.set_disk_mode(c.mode);
            ui.set_list_summary(c.disk_summary().into());
            DISK.with(|d| d.set_vec(c.disk_items()));
        }
        if page.0 == "duplicates" {
            let c = &m.cleaner;
            ui.set_dup_places(ModelRc::new(VecModel::from(c.dup_places())));
            ui.set_dup_where(c.dup_where.clone().into());
            ui.set_dup_state(if c.dup_scan.is_some() {
                1
            } else if c.dups.is_some() {
                2
            } else {
                0
            });
            ui.set_scan_text(c.dup_text().into());
            ui.set_dup_can_move(c.dup_scan.is_none() && !c.extra_copies().is_empty() && !m.busy);
            DUPS.with(|d| d.set_vec(c.dup_items()));
        }
        if page.0 == "apps" {
            let p = &m.programs;
            ui.set_apps_tab(p.tab);
            ui.set_apps_loading(p.apps.is_none() || p.store.is_none());
            ui.set_list_summary(p.summary().into());
            ui.set_removing_name(
                p.removing
                    .as_ref()
                    .map(|r| r.app.name.clone())
                    .unwrap_or_default()
                    .into(),
            );
            APPS.with(|a| a.set_vec(p.items(&m.tools.query)));
            let up = &m.upgrades;
            ui.set_upd_rows(ModelRc::new(VecModel::from(up.rows(&m.tools.query))));
            ui.set_upd_loading(up.loading);
            ui.set_upd_missing(up.missing);
            ui.set_upd_busy(up.busy());
            ui.set_upd_count(up.all_ids().len() as i32);
            let (head, sub) = up.head();
            ui.set_upd_head(head.into());
            ui.set_upd_sub(sub.into());
        }
        ui.set_show_leftovers(m.programs.leftovers.is_some());
        if let Some((name, _)) = &m.programs.leftovers {
            ui.set_leftover_title(
                lf!(
                    "بقيت مجلدات بعد إزالة «{name}»",
                    "Folders left behind after uninstalling “{name}”"
                )
                .into(),
            );
            ui.set_leftovers(ModelRc::new(VecModel::from(m.programs.leftover_items())));
        }
        if page.0 == "menus" {
            MENUS.with(|s| s.set_vec(m.menus.items(&m.tools.query)));
            ui.set_menus_loading(m.menus.entries.is_none());
            ui.set_menu_filter(m.menus.filter);
            ui.set_list_summary(m.menus.summary().into());
        }
        if page.0 == "custom" {
            let c = &m.custom;
            CUSTOM.with(|s| s.set_vec(c.items(&m.tools.query)));
            ui.set_custom_loading(c.items.is_none());
            ui.set_custom_tab(c.tab);
            ui.set_list_summary(c.summary().into());
            ui.set_run_error(c.form_error.clone().into());
            if ui.get_run_alias() != c.alias.as_str() {
                ui.set_run_alias(c.alias.clone().into());
            }
        }
        if page.0 == "network" {
            let n = &m.network;
            ui.set_net_loading(
                n.snap.is_none() || (n.tab == crate::network::TAB_CONNS && n.conns.is_none()),
            );
            ui.set_net_tab(n.tab);
            ui.set_list_summary(n.summary().into());
            ui.set_host_error(n.form_error.clone().into());
            if ui.get_host_input() != n.input.as_str() {
                ui.set_host_input(n.input.clone().into());
            }
        }
        if page.0 == "protect" {
            let p = &m.protect;
            let items = match p.tab {
                crate::protect::TAB_TRACES => {
                    let tweaks: Vec<crate::protect::TweakRow> = crate::protect::STOP_RECORDING
                        .iter()
                        .filter_map(|id| m.engine.catalog.get(id))
                        .map(|t| {
                            (
                                t.id.clone(),
                                crate::lang::pick(&t.title).to_string(),
                                m.staged
                                    .get(&t.id)
                                    .copied()
                                    .unwrap_or_else(|| m.actual_on(&t.id)),
                                m.staged.contains_key(&t.id),
                            )
                        })
                        .collect();
                    p.trace_items(&tweaks)
                }
                crate::protect::TAB_BLOCK => p.block_items(&m.tools.query),
                crate::protect::TAB_DRIVES => p.drive_items(),
                crate::protect::TAB_SETTINGS => p.page_items(&m.tools.query),
                _ => p.unlock_items(),
            };
            PROT.with(|s| s.set_vec(items));
            ui.set_prot_loading(p.snap.is_none() && p.tab != crate::protect::TAB_UNLOCK);
            ui.set_prot_tab(p.tab);
            ui.set_prot_scanning(p.scanning);
            ui.set_prot_can_clear(!p.traces_present().is_empty());
            ui.set_list_summary(p.summary().into());
            ui.set_prot_error(p.form_error.clone().into());
            if ui.get_prot_input() != p.input.as_str() {
                ui.set_prot_input(p.input.clone().into());
            }
        }
        if page.0 == "events" {
            EVENTS.with(|s| s.set_vec(m.tools.event_items()));
            ui.set_events_loading(m.tools.events.is_none());
            ui.set_event_log(m.tools.event_log);
            ui.set_errors_only(m.tools.errors_only);
            ui.set_list_summary(m.tools.events_summary().into());
        }
        let (mode, text, detail) = m.tray();
        ui.set_tray_mode(mode);
        ui.set_tray_text(text.into());
        ui.set_tray_detail(detail.into());
        ui.set_needs_admin(m.staged_needs_admin());
    });
}

/// Lists that take a moment to read (services, tasks, events) load on a worker thread
/// the first time their page opens; the page shows a placeholder meanwhile.
fn ensure_loaded(ui: &AppWindow) {
    enum Load {
        Services,
        Tasks,
        Events(i32),
        Apps,
        Menus,
        Custom,
        Network,
        Protect,
    }
    let job = with(|m| {
        let t = &mut m.tools;
        match m.page.as_str() {
            "services" | "modes" if t.services.is_none() && !t.services_loading => {
                t.services_loading = true;
                Some(Load::Services)
            }
            "tasks" if t.tasks.is_none() && !t.tasks_loading => {
                t.tasks_loading = true;
                Some(Load::Tasks)
            }
            "events" if t.events.is_none() && !t.events_loading => {
                t.events_loading = true;
                Some(Load::Events(t.event_log))
            }
            "apps"
                if (m.programs.apps.is_none() || m.programs.store.is_none())
                    && !m.programs.loading =>
            {
                m.programs.loading = true;
                Some(Load::Apps)
            }
            "menus" if m.menus.entries.is_none() && !m.menus.loading => {
                m.menus.loading = true;
                Some(Load::Menus)
            }
            "custom" if m.custom.items.is_none() && !m.custom.loading => {
                m.custom.loading = true;
                Some(Load::Custom)
            }
            "network" if m.network.snap.is_none() && !m.network.loading => {
                m.network.loading = true;
                Some(Load::Network)
            }
            "protect" if m.protect.snap.is_none() && !m.protect.loading => {
                m.protect.loading = true;
                Some(Load::Protect)
            }
            _ => None,
        }
    });
    let Some(job) = job else { return };
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        type Done = Box<dyn FnOnce(&mut Model) + Send>;
        let done: Done = match job {
            Load::Services => {
                let r = Tools::load_services(&mut Reader);
                Box::new(move |m| {
                    m.tools.services_loading = false;
                    match r {
                        Ok(list) => m.tools.services = Some(list),
                        Err(e) => {
                            m.tools.services = Some(Vec::new());
                            m.tray = (
                                TRAY_ERROR,
                                l!("تعذّرت قراءة الخدمات.", "Couldn't read the services.").into(),
                                e,
                            );
                        }
                    }
                })
            }
            Load::Tasks => {
                let r = rwm_win::tasks::list();
                Box::new(move |m| {
                    m.tools.tasks_loading = false;
                    match r {
                        Ok(list) => m.tools.tasks = Some(list),
                        Err(e) => {
                            m.tools.tasks = Some(Vec::new());
                            m.tray = (
                                TRAY_ERROR,
                                l!(
                                    "تعذّرت قراءة المهام المجدولة.",
                                    "Couldn't read the scheduled tasks."
                                )
                                .into(),
                                e.to_string(),
                            );
                        }
                    }
                })
            }
            Load::Menus => {
                let list = rwm_win::shellmenu::list();
                Box::new(move |m| {
                    m.menus.loading = false;
                    // ids that no longer exist (e.g. after an uninstall) drop out of the staging
                    m.menus
                        .staged
                        .retain(|id, _| list.iter().any(|e| e.id == *id));
                    m.menus.entries = Some(list);
                })
            }
            Load::Custom => {
                let list = crate::custom::load();
                Box::new(move |m| {
                    m.custom.loading = false;
                    m.custom.staged.retain(|id, _| {
                        list.iter().any(|t| t.id == *id)
                            || m.custom.added.iter().any(|t| t.id == *id)
                    });
                    m.custom.items = Some(list);
                })
            }
            Load::Network => {
                let snap = crate::network::load();
                Box::new(move |m| {
                    m.network.loading = false;
                    m.network.snap = Some(snap);
                    // a staged entry that is gone (a profile deleted elsewhere) drops out
                    let ids: Vec<String> = m
                        .network
                        .forget
                        .iter()
                        .filter(|id| m.network.wifi_of(id).is_none())
                        .cloned()
                        .collect();
                    for id in ids {
                        m.network.forget.remove(&id);
                    }
                    m.network.tick();
                })
            }
            Load::Protect => {
                let snap = crate::protect::load();
                Box::new(move |m| {
                    m.protect.loading = false;
                    m.protect.snap = Some(snap);
                })
            }
            Load::Apps => {
                let apps = rwm_win::apps::list();
                let store = rwm_win::appx::list();
                Box::new(move |m| {
                    m.programs.loading = false;
                    m.programs.apps = Some(apps);
                    match store {
                        Ok(s) => m.programs.store = Some(s),
                        Err(e) => {
                            m.programs.store = Some(Vec::new());
                            m.tray = (
                                TRAY_ERROR,
                                l!(
                                    "تعذّرت قراءة تطبيقات Store.",
                                    "Couldn't read the Store apps."
                                )
                                .into(),
                                e.to_string(),
                            );
                        }
                    }
                })
            }
            Load::Events(log) => {
                let r = rwm_win::events::problems(
                    crate::tools::log_name(log),
                    crate::tools::EVENT_DAYS,
                    20_000,
                );
                Box::new(move |m| {
                    m.tools.events_loading = false;
                    // the log was switched while reading: drop this result, the next load follows
                    if m.tools.event_log != log {
                        return;
                    }
                    match r {
                        Ok(list) => m.tools.events = Some(list),
                        Err(e) => {
                            m.tools.events = Some(Vec::new());
                            m.tray = (
                                TRAY_ERROR,
                                l!("تعذّرت قراءة سجل الأحداث.", "Couldn't read the event log.")
                                    .into(),
                                e.to_string(),
                            );
                        }
                    }
                })
            }
        };
        let _ = slint::invoke_from_event_loop(move || {
            with(done);
            if let Some(ui) = weak.upgrade() {
                ensure_loaded(&ui);
                render(&ui);
            }
        });
    });
}

// ------------------------------------------------------------------ cleaner

/// Measure every junk category, each on its own thread so the quick ones show at once.
/// Read the security state on a worker thread (Security Center can take a moment to answer).
fn probe_checkup(ui: &AppWindow) {
    if with(|m| std::mem::replace(&mut m.checkup.probing, true)) {
        return;
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let probe = rwm_win::posture::probe();
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.checkup.probe = Some(probe);
                m.checkup.probing = false;
                m.checkup.at = Some(crate::update::now());
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
    render(ui);
}

fn measure_junk(ui: &AppWindow) {
    use rwm_core::junk::{Junk, JunkSize};
    let Some(router) = with(|m| {
        if !m.cleaner.measuring.is_empty() || m.cleaner.cleaning {
            return None;
        }
        m.cleaner.measuring = Junk::ALL.into_iter().collect();
        Some(m.router.clone())
    }) else {
        return;
    };
    fn deliver(weak: slint::Weak<AppWindow>, sizes: Vec<(Junk, JunkSize)>) {
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                for (k, s) in sizes {
                    m.cleaner.measuring.remove(&k);
                    m.cleaner.sizes.insert(k, s);
                }
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    }
    for k in Junk::ALL.into_iter().filter(|k| !k.for_all_users()) {
        let weak = ui.as_weak();
        std::thread::spawn(move || deliver(weak, vec![(k, rwm_win::clean::measure(k))]));
    }
    let machine: Vec<Junk> = Junk::ALL
        .into_iter()
        .filter(|k| k.for_all_users())
        .collect();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // Through the helper only if it already runs: measuring never asks for permission.
        // A long repair may hold the helper: measure here then rather than wait for it.
        let sizes = router
            .try_lock()
            .ok()
            .and_then(|mut r| r.measure_machine(&machine));
        deliver(
            weak,
            sizes.unwrap_or_else(|| {
                machine
                    .iter()
                    .map(|&k| (k, rwm_win::clean::measure(k)))
                    .collect()
            }),
        );
    });
    render(ui);
}

fn clean_junk(ui: &AppWindow, kinds: Vec<rwm_core::junk::Junk>) {
    let router = with(|m| {
        m.busy = true;
        m.cleaner.cleaning = true;
        let admin = kinds.iter().any(|k| k.for_all_users()) && !rwm_win::process::is_elevated();
        m.tray = (
            TRAY_BUSY,
            l!("جارٍ التنظيف…", "Cleaning up…").into(),
            if admin {
                l!(
                    "وافق على طلب إذن المسؤول إن ظهر.",
                    "Approve the administrator permission request if it appears."
                )
                .into()
            } else {
                String::new()
            },
        );
        m.router.clone()
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = router
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .clean(&kinds);
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.busy = false;
                m.cleaner.cleaning = false;
                m.cleaner.sizes.clear();
                // the full scan shows the system drive's free space
                m.cleaner.drives = rwm_win::hardware::disks();
                m.tray = match result {
                    Ok(r) => (
                        TRAY_DONE,
                        if r.bytes > 0 {
                            lf!("تم تحرير {}", "Freed {}", crate::manage::size_ar(r.bytes))
                        } else {
                            l!("لم يكن هناك ما يُحذف", "There was nothing to delete").into()
                        },
                        if r.skipped > 0 {
                            lf!(
                                "بقي {} لأنها مفتوحة في برامج تعمل الآن.",
                                "Skipped {} that running programs have open.",
                                crate::lang::count(
                                    r.skipped as usize,
                                    ["ملف واحد", "ملفان", "ملفات", "ملفًا"],
                                    ["file", "files"]
                                )
                            )
                        } else {
                            String::new()
                        },
                    ),
                    Err(e) => (
                        TRAY_ERROR,
                        l!("لم يكتمل التنظيف.", "Cleanup didn't finish.").into(),
                        e,
                    ),
                };
            });
            if let Some(ui) = weak.upgrade() {
                measure_junk(&ui);
            }
        });
    });
}

fn scan_disk(ui: &AppWindow) {
    use std::sync::atomic::Ordering;
    let Some((root, progress)) = with(|m| {
        if m.cleaner.scanning.is_some() {
            return None;
        }
        let p = Arc::new(rwm_win::diskscan::Progress::default());
        m.cleaner.scanning = Some(p.clone());
        m.cleaner.tree = None;
        m.cleaner.dir = 0;
        Some((
            std::path::PathBuf::from(format!("{}\\", m.cleaner.drive)),
            p,
        ))
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = rwm_win::diskscan::scan(&root, &progress);
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                // a cancelled or replaced scan
                if !m
                    .cleaner
                    .scanning
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(p, &progress))
                    || progress.cancel.load(Ordering::Relaxed)
                {
                    return;
                }
                m.cleaner.scanning = None;
                match result {
                    Ok(t) => m.cleaner.tree = Some(t),
                    Err(e) => {
                        m.tray = (
                            TRAY_ERROR,
                            lf!("تعذّر فحص {}", "Couldn't scan {}", ltr(&m.cleaner.drive)),
                            e.to_string(),
                        )
                    }
                }
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

fn recycle(ui: &AppWindow, key: String, path: std::path::PathBuf, name: String) {
    with(|m| {
        m.busy = true;
        m.tray = (
            TRAY_BUSY,
            lf!(
                "جارٍ نقل «{name}» إلى سلة المحذوفات…",
                "Moving “{name}” to the Recycle Bin…"
            ),
            String::new(),
        );
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = rwm_win::files::to_recycle_bin(&path);
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.busy = false;
                m.tray = match result {
                    Ok(()) => {
                        m.cleaner.forget(&key);
                        (
                            TRAY_DONE,
                            lf!(
                                "نُقل «{name}» إلى سلة المحذوفات",
                                "Moved “{name}” to the Recycle Bin"
                            ),
                            l!(
                                "تتحرّر المساحة حين تُفرغ سلة المحذوفات.",
                                "The space is freed when you empty the Recycle Bin."
                            )
                            .into(),
                        )
                    }
                    Err(e) => (
                        TRAY_ERROR,
                        lf!("لم يُنقل «{name}»", "“{name}” wasn't moved"),
                        e.to_string(),
                    ),
                };
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

fn find_dups(ui: &AppWindow) {
    use std::sync::atomic::Ordering;
    let Some((roots, progress)) = with(|m| {
        if m.cleaner.dup_scan.is_some() {
            return None;
        }
        let p = Arc::new(rwm_win::dupes::Progress::default());
        m.cleaner.dup_scan = Some(p.clone());
        m.cleaner.dups = None;
        Some((m.cleaner.dup_roots(), p))
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = rwm_win::dupes::find(&roots, 1 << 20, &progress);
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                if !m
                    .cleaner
                    .dup_scan
                    .as_ref()
                    .is_some_and(|p| Arc::ptr_eq(p, &progress))
                    || progress.cancel.load(Ordering::Relaxed)
                {
                    return;
                }
                m.cleaner.dup_scan = None;
                match result {
                    Ok(groups) => m.cleaner.set_dups(groups),
                    Err(e) => {
                        m.tray = (
                            TRAY_ERROR,
                            l!(
                                "تعذّر البحث عن الملفات المكررة",
                                "Couldn't search for duplicate files"
                            )
                            .into(),
                            e.to_string(),
                        )
                    }
                }
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

fn dedupe(ui: &AppWindow, paths: Vec<std::path::PathBuf>) {
    with(|m| {
        m.busy = true;
        m.tray = (
            TRAY_BUSY,
            l!(
                "جارٍ نقل النسخ الزائدة إلى سلة المحذوفات…",
                "Moving the extra copies to the Recycle Bin…"
            )
            .into(),
            String::new(),
        );
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = rwm_win::files::to_recycle_bin_many(&paths);
        let gone: Vec<std::path::PathBuf> = paths.iter().filter(|p| !p.exists()).cloned().collect();
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.busy = false;
                m.cleaner.forget_copies(&gone);
                let n = crate::lang::count(
                    gone.len(),
                    ["نسخة واحدة", "نسختان", "نسخ", "نسخة"],
                    ["copy", "copies"],
                );
                m.tray = match result {
                    Ok(()) => (
                        TRAY_DONE,
                        lf!("نُقلت {n} إلى سلة المحذوفات", "Moved {n} to the Recycle Bin"),
                        l!(
                            "تتحرّر المساحة حين تُفرغ سلة المحذوفات.",
                            "The space is freed when you empty the Recycle Bin."
                        )
                        .into(),
                    ),
                    Err(e) => (
                        TRAY_ERROR,
                        lf!("نُقلت {n} فقط", "Only {n} moved"),
                        e.to_string(),
                    ),
                };
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

/// Analyze the component store, cleaning it first when asked. DISM takes minutes.
fn component_store(ui: &AppWindow, cleanup: bool) {
    let Some(router) = with(|m| {
        if m.cleaner.sxs_busy.is_some() {
            return None;
        }
        m.cleaner.sxs_busy = Some(cleanup);
        Some(m.router.clone())
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let before = system_free_space();
        let result = router
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .component_store(cleanup);
        let freed = system_free_space().saturating_sub(before);
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.cleaner.sxs_busy = None;
                match result {
                    Ok(r) => {
                        m.cleaner.sxs = Some(r);
                        if cleanup {
                            m.tray = (
                                TRAY_DONE,
                                l!(
                                    "انتهى تنظيف مخزن المكونات",
                                    "Component store cleanup finished"
                                )
                                .into(),
                                if freed > 0 {
                                    lf!(
                                        "زادت المساحة الفارغة {}.",
                                        "Free space grew by {}.",
                                        crate::manage::size_ar(freed)
                                    )
                                } else {
                                    String::new()
                                },
                            );
                        }
                    }
                    Err(e) => {
                        m.tray = (
                            TRAY_ERROR,
                            l!("لم يكتمل عمل DISM.", "DISM didn't finish.").into(),
                            e,
                        )
                    }
                }
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

/// Ask before deleting junk.
fn prompt_clean(ui: &AppWindow) {
    let prompt = with(|m| {
        let kinds = m.cleaner.to_clean();
        if m.busy || m.cleaner.cleaning {
            return None;
        }
        if kinds.is_empty() {
            return None;
        }
        let p = m.cleaner.clean_prompt(&kinds);
        m.cleaner.pending = Some(Pending::Clean(kinds));
        m.tools.confirm = None;
        Some(p)
    });
    if let Some((title, body)) = prompt {
        ui.set_confirm_title(title.into());
        ui.set_confirm_body(body.into());
        ui.set_confirm_action(l!("احذف", "Delete").into());
        ui.set_show_confirm(true);
    }
}

/// Run one repair on a worker thread; its progress shows on the Repair page.
fn run_repair(ui: &AppWindow, repair: rwm_core::repair::Repair) {
    let Some(router) = with(|m| {
        if m.repairs.busy() || (m.busy && repair.needs_admin()) {
            return None;
        }
        m.repairs.start(repair);
        if repair.needs_admin()
            && !m.repairs.elevated
            && !m.router.try_lock().is_ok_and(|r| r.broker_running())
        {
            m.tray = (
                TRAY_INFO,
                l!(
                    "وافق على طلب إذن المسؤول إن ظهر.",
                    "Approve the administrator permission request if it appears."
                )
                .into(),
                String::new(),
            );
        }
        Some(m.router.clone())
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // redraw only when the figure moves
        let mut shown = None;
        let mut progress = |p: u8| {
            if shown == Some(p) {
                return;
            }
            shown = Some(p);
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                with(|m| m.repairs.percent = Some(p));
                if let Some(ui) = weak.upgrade() {
                    render(&ui);
                }
            });
        };
        let result = if repair.needs_admin() {
            router
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .repair(repair, &mut progress)
        } else {
            rwm_win::repair::run(repair, &mut progress).map_err(|e| e.to_string())
        };
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.repairs.finish(repair, &result, crate::update::now());
                let (ok, head, detail) = crate::repair::Repairs::tray(repair, &result);
                m.tray = (if ok { TRAY_DONE } else { TRAY_ERROR }, head, detail);
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

/// Ask Windows for a restore point now (from the Repair page).
fn make_restore_point(ui: &AppWindow) {
    let Some(router) = with(|m| {
        if m.repairs.busy() || m.busy {
            return None;
        }
        m.repairs.restoring = true;
        Some(m.router.clone())
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = router
            .lock()
            .unwrap_or_else(|p| p.into_inner())
            .restore_point("Rust Windows Manager");
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.repairs.finish_restore(&result, crate::update::now());
                m.tray = match crate::repair::restore_failure(&result) {
                    None => (
                        TRAY_DONE,
                        l!("أُنشئت نقطة استعادة", "Restore point created").into(),
                        String::new(),
                    ),
                    Some(why) => (
                        TRAY_ERROR,
                        l!("لم تُنشأ نقطة استعادة", "No restore point was created").into(),
                        why,
                    ),
                };
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

/// The name a restore point gets in System Restore: the app and what is being applied.
fn restore_description(label: &str) -> String {
    let full = format!("Rust Windows Manager: {label}");
    full.chars().filter(|c| !c.is_control()).take(64).collect()
}

/// Free bytes on the system drive.
fn system_free_space() -> u64 {
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    rwm_win::hardware::disks()
        .into_iter()
        .find(|d| d.letter.eq_ignore_ascii_case(&system))
        .map(|d| d.free)
        .unwrap_or(0)
}

/// Run a program's own uninstaller, wait for it, then look for the folders it left.
fn uninstall(ui: &AppWindow, id: &str) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let Some(app) = with(|m| {
        m.programs
            .apps
            .iter()
            .flatten()
            .find(|a| a.id() == id)
            .cloned()
    }) else {
        return;
    };
    let handle = match rwm_win::apps::run_uninstaller(&app) {
        Ok(h) => h,
        Err(rwm_win::process::LaunchError::Cancelled) => {
            with(|m| {
                m.tray = (
                    TRAY_INFO,
                    lf!("لم تُزل «{}»", "“{}” wasn't uninstalled", app.name),
                    l!(
                        "رُفض إذن المسؤول، فلم يتغيّر شيء.",
                        "Administrator permission was declined, so nothing changed."
                    )
                    .into(),
                )
            });
            render(ui);
            return;
        }
        Err(e) => {
            with(|m| {
                m.tray = (
                    TRAY_ERROR,
                    lf!(
                        "تعذّر تشغيل برنامج إزالة «{}»",
                        "Couldn't start the uninstaller for “{}”",
                        app.name
                    ),
                    e.to_string(),
                )
            });
            render(ui);
            return;
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    with(|m| {
        m.programs.removing = Some(Removing {
            app: app.clone(),
            stop: stop.clone(),
        })
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // Many uninstallers hand over to a copy of themselves and exit at once, so after
        // the process ends, wait for the registration to go (or for "Done").
        while handle.wait_exit(500).is_none() && !stop.load(Ordering::Relaxed) {}
        let start = std::time::Instant::now();
        while app.still_installed()
            && !stop.load(Ordering::Relaxed)
            && start.elapsed().as_secs() < 30 * 60
        {
            std::thread::sleep(std::time::Duration::from_millis(1000));
        }
        let gone = !app.still_installed();
        let list = rwm_win::apps::list();
        let leftovers = if gone {
            rwm_win::apps::leftovers(&app, &list)
        } else {
            Vec::new()
        };
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.programs.removing = None;
                m.programs.apps = Some(list);
                let elevated = rwm_win::process::is_elevated();
                if !gone {
                    m.tray = (
                        TRAY_INFO,
                        lf!("لم تكتمل إزالة «{}»", "Uninstalling “{}” didn't finish", app.name),
                        l!(
                            "ما زال البرنامج مثبّتًا. إن أغلقت برنامج الإزالة قبل نهايته فلم يتغيّر شيء.",
                            "The program is still installed. If you closed the uninstaller before it finished, nothing changed."
                        )
                        .into(),
                    );
                } else if leftovers.is_empty() {
                    m.tray = (
                        TRAY_DONE,
                        lf!("أُزيل «{}»", "Uninstalled “{}”", app.name),
                        l!("ولم يترك خلفه مجلدات.", "It left no folders behind.").into(),
                    );
                } else {
                    m.tray = (
                        TRAY_DONE,
                        lf!("أُزيل «{}»", "Uninstalled “{}”", app.name),
                        String::new(),
                    );
                    let rows = leftovers.into_iter().map(|l| {
                        let on = l.user || elevated;
                        (l, on)
                    });
                    m.programs.leftovers = Some((app.name.clone(), rows.collect()));
                }
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

fn recycle_leftovers(ui: &AppWindow) {
    let Some(paths) = with(|m| {
        let (_, l) = m.programs.leftovers.take()?;
        Some(
            l.into_iter()
                .filter(|x| x.1)
                .map(|x| x.0.path)
                .collect::<Vec<_>>(),
        )
    }) else {
        return;
    };
    render(ui);
    if paths.is_empty() {
        return;
    }
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let failed: Vec<String> = paths
            .iter()
            .filter(|p| rwm_win::apps::recycle_leftover(p).is_err())
            .map(|p| p.to_string_lossy().into_owned())
            .collect();
        let moved = paths.len() - failed.len();
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.tray = if failed.is_empty() {
                    (
                        TRAY_DONE,
                        lf!(
                            "نُقل {} إلى سلة المحذوفات",
                            "Moved {} to the Recycle Bin",
                            crate::lang::count(
                                moved,
                                ["مجلد واحد", "مجلدان", "مجلدات", "مجلدًا"],
                                ["folder", "folders"]
                            )
                        ),
                        String::new(),
                    )
                } else {
                    (
                        TRAY_ERROR,
                        lf!(
                            "بقي {} في مكانه",
                            "Couldn't move {}",
                            crate::lang::count(
                                failed.len(),
                                ["مجلد واحد", "مجلدان", "مجلدات", "مجلدًا"],
                                ["folder", "folders"]
                            )
                        ),
                        failed.join(crate::lang::comma()),
                    )
                };
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

fn remove_store_app(ui: &AppWindow, full_name: String, name: String) {
    with(|m| {
        m.busy = true;
        m.tray = (
            TRAY_BUSY,
            lf!("جارٍ إزالة «{name}»…", "Uninstalling “{name}”…"),
            String::new(),
        );
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = rwm_win::appx::remove(&full_name);
        let store = rwm_win::appx::list().ok();
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.busy = false;
                if let Some(s) = store {
                    m.programs.store = Some(s);
                }
                m.tray = match result {
                    Ok(()) => (
                        TRAY_DONE,
                        lf!("أُزيل «{name}»", "Uninstalled “{name}”"),
                        l!(
                            "يمكنك تثبيته من جديد من Microsoft Store.",
                            "You can install it again from Microsoft Store."
                        )
                        .into(),
                    ),
                    Err(e) => (
                        TRAY_ERROR,
                        lf!("لم يُزل «{name}»", "“{name}” wasn't uninstalled"),
                        e.to_string(),
                    ),
                };
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

// ------------------------------------------------------------------ updates

fn render_updates(ui: &AppWindow, m: &Model) {
    let u = &m.updates;
    ui.set_app_version(lf!("الإصدار {}", "Version {}", ltr(crate::update::CURRENT)).into());
    ui.set_developer(
        if crate::lang::en() {
            format!("By {}", crate::update::DEVELOPER_EN)
        } else {
            format!("تطوير {}", crate::update::DEVELOPER)
        }
        .into(),
    );
    ui.set_instagram(format!("@{}", crate::update::INSTAGRAM).into());
    ui.set_up_phase(u.phase_code());
    let (title, detail) = u.texts();
    ui.set_up_title(title.into());
    ui.set_up_detail(detail.into());
    ui.set_up_progress(match u.phase {
        crate::update::Phase::Downloading(done, total) if total > 0 => done as f32 / total as f32,
        _ => 0.0,
    });
    let notes: Vec<slint::SharedString> = u
        .offer
        .as_ref()
        .map(|o| {
            o.manifest
                .notes_in(crate::lang::en())
                .iter()
                .map(|n| n.into())
                .collect()
        })
        .unwrap_or_default();
    ui.set_up_notes(ModelRc::new(VecModel::from(notes)));
    ui.set_up_auto(u.settings.auto_check);
    let (banner, banner_detail) = u.banner();
    ui.set_update_banner(banner.into());
    ui.set_update_banner_detail(banner_detail.into());
    if m.page == "about" {
        let data = crate::journal_dir()
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default();
        let exe = std::env::current_exe().unwrap_or_default();
        let lines = [
            (
                l!("هذه النسخة", "This copy"),
                if crate::portable_dir().is_some() {
                    l!(
                        "محمولة: بياناتها في مجلد بجانب البرنامج",
                        "Portable: its data is in a folder next to the app"
                    )
                    .to_string()
                } else if crate::install::is_installed_copy() {
                    l!(
                        "مثبّتة لحسابك. تُزال من الإعدادات، ثم «التطبيقات المثبّتة»",
                        "Installed for your account. Uninstall it from Settings > “Installed apps”"
                    )
                    .to_string()
                } else {
                    l!("غير مثبّتة: تعمل من مكانها، وبياناتها في مجلد حسابك", "Not installed: it runs from where it is, and its data is in your account folder").to_string()
                },
            ),
            (
                l!("مكان البرنامج", "App location"),
                format!("\u{2068}{}\u{2069}", exe.display()),
            ),
            (
                l!("مكان البيانات", "Data location"),
                format!("\u{2068}{}\u{2069}", data.display()),
            ),
            (
                l!("التوقيع", "Signature"),
                lf!(
                    "شهادة Rust Windows Manager، بصمتها {}",
                    "Rust Windows Manager certificate, fingerprint {}",
                    ltr("E64D1D20 … 7E42EB4F")
                ),
            ),
            (
                l!("موقع التحديثات", "Update site"),
                ltr("https://apps.fsworx.com/rwm/"),
            ),
        ];
        let lines: Vec<InfoLine> = lines
            .into_iter()
            .map(|(l, v)| InfoLine {
                label: l.into(),
                value: v.into(),
            })
            .collect();
        ui.set_about_lines(ModelRc::new(VecModel::from(lines)));
    }
}

/// Ask the update site for a newer release. `manual`: the user pressed the button, so a
/// failure is shown; an automatic check fails quietly.
fn check_update(ui: &AppWindow, manual: bool) {
    use crate::update::Phase;
    if with(|m| m.updates.busy()) {
        return;
    }
    with(|m| m.updates.phase = Phase::Checking);
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let r = crate::update::check();
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                let u = &mut m.updates;
                u.settings.last_check = crate::update::now();
                u.settings.save();
                match r {
                    Ok(Some(offer)) => {
                        u.offer = Some(offer);
                        u.phase = Phase::Available;
                    }
                    Ok(None) => {
                        u.offer = None;
                        u.phase = Phase::Current;
                    }
                    Err(e) => {
                        u.phase = if manual {
                            Phase::Failed(e)
                        } else {
                            Phase::Idle
                        }
                    }
                }
            });
            let go_on = with(|m| {
                std::mem::take(&mut m.updates.then_install) && m.updates.phase == Phase::Available
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
                if go_on {
                    install_update(&ui);
                }
            }
        });
    });
}

/// "Update the program": install the release already found, or look for one and install it.
fn update_now(ui: &AppWindow) {
    use crate::update::Phase;
    match with(|m| m.updates.phase.clone()) {
        Phase::Available => install_update(ui),
        Phase::Idle | Phase::Current | Phase::Failed(_) => {
            with(|m| m.updates.then_install = true);
            check_update(ui, true);
        }
        _ => {}
    }
}

/// Download the offered release, check it, and put it in place of this exe.
fn install_update(ui: &AppWindow) {
    use crate::update::Phase;
    use std::sync::atomic::Ordering;
    let Some((offer, router, cancel)) = with(|m| {
        let u = &mut m.updates;
        if u.busy() {
            return None;
        }
        let offer = u.offer.clone()?;
        u.cancel.store(false, Ordering::Relaxed);
        u.phase = Phase::Downloading(0, offer.manifest.file.size);
        Some((offer, m.router.clone(), u.cancel.clone()))
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let set = |weak: &slint::Weak<AppWindow>, phase: Phase| {
            let weak = weak.clone();
            let _ = slint::invoke_from_event_loop(move || {
                with(|m| m.updates.phase = phase);
                if let Some(ui) = weak.upgrade() {
                    render(&ui);
                }
            });
        };
        let total = offer.manifest.file.size;
        let mut shown = 0u64;
        let r = crate::update::download(&offer, &mut |done, _| {
            // Redraw at every whole percent, not at every packet.
            if done * 100 / total.max(1) != shown * 100 / total.max(1) {
                shown = done;
                set(&weak, Phase::Downloading(done, total));
            }
            !cancel.load(Ordering::Relaxed)
        });
        let data = match r {
            Ok(d) => d,
            Err(e) => return set(&weak, Phase::Failed(e)),
        };
        set(&weak, Phase::Installing);
        let r = match router.lock() {
            Ok(mut router) => crate::update::install(&offer, &data, &mut router),
            Err(_) => Err("the helper is unavailable".into()),
        };
        set(
            &weak,
            match r {
                Ok(()) => Phase::Installed,
                Err(e) => Phase::Failed(e),
            },
        );
    });
}

/// Where the changes the user chose to leave as they are are remembered.
fn ignored_path() -> std::path::PathBuf {
    crate::journal_dir().with_file_name("ignored-changes.json")
}

fn load_ignored() -> std::collections::BTreeSet<String> {
    std::fs::read(ignored_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// Clear activity traces (confirmed by the user; not journaled).
fn clear_traces(ui: &AppWindow, list: Vec<rwm_win::traces::Trace>) {
    let mut removed = 0;
    let mut failed = Vec::new();
    for t in &list {
        match rwm_win::traces::clear(*t) {
            Ok(n) => removed += n,
            Err(e) => failed.push(format!("{}: {e}", crate::protect::trace_words(*t).0)),
        }
    }
    let snap = crate::protect::load();
    with(|m| {
        m.protect.snap = Some(snap);
        m.protect.open = None;
        let left = m.protect.traces_total();
        m.tray = if !failed.is_empty() {
            (
                TRAY_ERROR,
                l!("لم يُمسح كل شيء.", "Not everything was cleared.").into(),
                failed.join(l!("؛ ", "; ")),
            )
        } else if left > 0 && list.len() > 1 {
            (
                TRAY_DONE,
                lf!("مُسح {}", "Cleared {}", crate::lang::count(removed, ["أثر واحد", "أثران", "آثار", "أثرًا"], ["trace", "traces"])),
                l!(
                    "بقيت ملفات يستعملها برنامج مفتوح الآن، وتُمسح بعد إغلاقه.",
                    "Some files are in use by a program that is open now. They're cleared after you close it."
                )
                .into(),
            )
        } else {
            (
                TRAY_DONE,
                if list.len() == 1 {
                    lf!(
                        "مُسح «{}»",
                        "Cleared “{}”",
                        crate::protect::trace_words(list[0]).0
                    )
                } else {
                    l!("مُسحت آثار النشاط", "Activity traces cleared").into()
                },
                String::new(),
            )
        };
    });
    render(ui);
}

/// Look for the programs that use a file or folder, on a worker thread.
fn scan_locks(ui: &AppWindow, path: std::path::PathBuf) {
    with(|m| {
        m.protect.scanning = true;
        m.protect.form_error.clear();
    });
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let u = crate::protect::scan(path);
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.protect.scanning = false;
                m.protect.unlock = Some(u);
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

// ------------------------------------------------------------------ actions

enum Job {
    /// `restore`: ask Windows for a restore point first.
    Apply {
        label: String,
        changes: Vec<Change>,
        effects: Vec<Effect>,
        restore: bool,
    },
    Undo {
        session: String,
    },
}

fn run_job(ui: &AppWindow, job: Job) {
    let (engine, router) = with(|m| {
        m.busy = true;
        m.tray = (
            TRAY_BUSY,
            l!("جارٍ التطبيق…", "Applying…").into(),
            if m.staged_needs_admin() {
                l!(
                    "وافق على طلب إذن المسؤول إن ظهر.",
                    "Approve the administrator permission request if it appears."
                )
                .into()
            } else {
                String::new()
            },
        );
        (m.engine.clone(), m.router.clone())
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut restore_point = None;
        let result: Result<(Session, Option<Vec<Effect>>), String> = {
            let mut r = router.lock().unwrap_or_else(|p| p.into_inner());
            match job {
                Job::Apply {
                    label,
                    changes,
                    effects,
                    restore,
                } => {
                    if restore {
                        let weak = weak.clone();
                        let _ = slint::invoke_from_event_loop(move || {
                            with(|m| {
                                m.repairs.restoring = true;
                                m.tray.1 =
                                    l!("جارٍ إنشاء نقطة استعادة…", "Creating a restore point…")
                                        .into();
                            });
                            if let Some(ui) = weak.upgrade() {
                                render(&ui);
                            }
                        });
                        restore_point = Some(r.restore_point(&restore_description(&label)));
                    }
                    engine
                        .apply(&mut *r, &label, changes)
                        .map(|s| (s, Some(effects)))
                        .map_err(|e| e.to_string())
                }
                Job::Undo { session } => engine
                    .undo(&mut *r, &session)
                    .map(|s| (s, None))
                    .map_err(|e| e.to_string()),
            }
        };
        // Explorer caches the New menu: drop the cache whenever its entries changed
        if let Ok((s, _)) = &result
            && Custom::touches_new_menu(&s.changes)
        {
            rwm_win::shellnew::clear_cache();
        }
        // hidden drives and Settings pages are policies: tell Explorer to read them again
        if let Ok((s, _)) = &result
            && s.changes.iter().any(|c| {
                c.target
                    .key
                    .eq_ignore_ascii_case(rwm_core::policy::EXPLORER_POLICIES)
            })
        {
            rwm_win::protect::notify_policy_change();
        }
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.busy = false;
                let restore_failed = restore_point.as_ref().and_then(|rp| {
                    m.repairs.finish_restore(rp, crate::update::now());
                    crate::repair::restore_failure(rp)
                });
                match result {
                    Ok((session, Some(effects))) => {
                        m.clear_staged();
                        m.last_session = Some(session.id.clone());
                        let detail = if Custom::touches_winx(&session.changes) {
                            l!(
                                "تظهر قائمة Win+X الجديدة بعد إعادة تشغيل المستكشف أو تسجيل الخروج.",
                                "The new Win+X menu appears after File Explorer restarts or you sign out."
                            )
                        } else if effects.contains(&Effect::NextBoot) {
                            l!(
                                "بعض التغييرات تسري بعد إعادة تشغيل الجهاز.",
                                "Some changes take effect after you restart your PC."
                            )
                        } else if effects.contains(&Effect::Signout) {
                            l!(
                                "بعض التغييرات تسري بعد تسجيل الخروج.",
                                "Some changes take effect after you sign out."
                            )
                        } else if effects.contains(&Effect::Explorer) {
                            l!(
                                "أعد فتح نوافذ المستكشف لرؤية التغيير.",
                                "Reopen File Explorer windows to see the change."
                            )
                        } else {
                            l!(
                                "يمكنك التراجع عنها في أي وقت من السجل.",
                                "You can undo them at any time from History."
                            )
                        };
                        let detail = match restore_failed {
                            Some(why) => lf!(
                                "{} لم تُنشأ نقطة استعادة: {}",
                                "{} No restore point was created: {}",
                                detail,
                                why
                            ),
                            None => detail.to_string(),
                        };
                        m.tray = (
                            TRAY_APPLIED,
                            lf!(
                                "تم تطبيق {}",
                                "Applied {}",
                                changes_ar(session.changes.len())
                            ),
                            detail,
                        );
                    }
                    Ok((session, None)) => {
                        m.last_session = None;
                        m.tray = (
                            TRAY_INFO,
                            lf!(
                                "تم التراجع عن {}",
                                "Undid {}",
                                changes_ar(session.changes.len())
                            ),
                            l!(
                                "عادت القيم كما كانت قبل التطبيق.",
                                "The values are back to what they were before you applied."
                            )
                            .into(),
                        );
                    }
                    Err(e) => {
                        m.tray = (
                            TRAY_ERROR,
                            l!("لم يُطبَّق أي تغيير.", "No changes were applied.").into(),
                            e,
                        );
                    }
                }
                m.refresh_states();
                m.tools.startup = rwm_win::startup::list();
                m.tools.refresh_service_modes(&mut Reader);
                m.tools.tasks = None;
                m.menus.entries = None;
                m.custom.items = None;
                m.network.snap = None;
                m.protect.snap = None;
            });
            ensure_loaded(&ui);
            if with(|m| m.checkup.probe.is_some()) {
                probe_checkup(&ui);
            }
            // an undo may have turned a device off again
            if with(|m| matches!(m.devices.list, Some(Ok(_)))) {
                load_devices(&ui, true);
            }
            render(&ui);
        });
    });
}

/// Turn a mode on (`Some`), turning off whichever mode is on first, or turn the mode off (`None`).
fn run_mode(ui: &AppWindow, turn_on: Option<crate::modes::Kind>) {
    use crate::modes::{Active, Kind};
    let (engine, router, active, setup) = with(|m| {
        let setup = turn_on.map(|k| m.modes.setup(k));
        let on_services = m
            .modes
            .active()
            .is_some_and(|k| !m.modes.setup(k).services.is_empty());
        let admin = (on_services || setup.as_ref().is_some_and(|s| !s.services.is_empty()))
            && !rwm_win::process::is_elevated();
        m.busy = true;
        m.modes.picking = None;
        m.tray = (
            TRAY_BUSY,
            if turn_on.is_some() {
                l!("جارٍ تشغيل الوضع…", "Turning the mode on…")
            } else {
                l!("جارٍ إعادة كل شيء…", "Putting everything back…")
            }
            .into(),
            if admin {
                l!(
                    "وافق على طلب إذن المسؤول إن ظهر.",
                    "Approve the administrator permission request if it appears."
                )
                .into()
            } else {
                String::new()
            },
        );
        (
            m.engine.clone(),
            m.router.clone(),
            m.modes.saved.active.clone(),
            setup,
        )
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let mut r = router.lock().unwrap_or_else(|p| p.into_inner());
        // whichever mode is on goes off first, so the other one starts from how things were
        let undo: Option<Result<(), String>> = active.as_ref().map(|a| {
            if a.session.is_empty() {
                Ok(())
            } else {
                engine
                    .undo(&mut *r, &a.session)
                    .map(|_| ())
                    .map_err(|e| e.to_string())
            }
        });
        let undo_ok = !matches!(undo, Some(Err(_)));
        let on: Option<(Kind, Result<Option<Session>, String>)> = match (turn_on, setup) {
            (Some(k), Some(s)) if undo_ok => {
                let changes = crate::modes::changes(k, &s);
                let label = lf!("تشغيل {}", "Turn on {}", k.title());
                let res = if changes.is_empty() {
                    Ok(None)
                } else {
                    engine
                        .apply(&mut *r, &label, changes)
                        .map(Some)
                        .map_err(|e| e.to_string())
                };
                Some((k, res))
            }
            _ => None,
        };
        drop(r);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.busy = false;
                m.modes.carried = false;
                let mut error = None;
                match undo {
                    Some(Err(e)) => error = Some(e),
                    Some(Ok(())) => m.modes.saved.active = None,
                    None => {}
                }
                match on {
                    Some((k, Ok(session))) => {
                        let none = session.is_none();
                        m.modes.saved.active = Some(Active {
                            kind: k,
                            session: session.map(|s| s.id).unwrap_or_default(),
                            at: crate::update::now(),
                        });
                        m.tray = (
                            TRAY_APPLIED,
                            lf!("{} يعمل الآن", "{} is on", k.title()),
                            if none {
                                l!("كانت خطة الطاقة والخدمات كما يريدها الوضع بالفعل.", "The power plan and services were already set the way this mode wants.").into()
                            } else {
                                l!(
                                    "لإعادة كل شيء كما كان، أوقفه من «أوضاع الألعاب والعمل».",
                                    "To put everything back, turn it off in Game and work modes."
                                )
                                .into()
                            },
                        );
                    }
                    Some((_, Err(e))) => error = Some(e),
                    None if error.is_none() => {
                        m.tray = (
                            TRAY_INFO,
                            l!("عاد كل شيء كما كان", "Everything is back as it was").into(),
                            l!("عادت خطة الطاقة، وعادت الخدمات التي توقفت إلى العمل.", "The power plan is back, and the services that were stopped are running again.").into(),
                        );
                    }
                    None => {}
                }
                if let Some(e) = error {
                    m.tray = (
                        TRAY_ERROR,
                        l!("لم يتغيّر الوضع.", "The mode did not change.").into(),
                        e,
                    );
                }
                m.modes.save();
                m.refresh_states();
                // the running state changed: read the services again
                m.tools.services = None;
            });
            ensure_loaded(&ui);
            render(&ui);
        });
    });
}

/// Turn on a device that was turned off in Device Manager: one change through the helper,
/// recorded in History so it can be undone (which turns the device off again).
fn turn_on_device(ui: &AppWindow, id: String) {
    let Some((engine, router, name)) = with(|m| {
        if m.busy || m.devices.turning_on.is_some() || !rwm_core::policy::valid_device_id(&id) {
            return None;
        }
        let name = m.devices.name_of(&id);
        m.busy = true;
        m.devices.turning_on = Some(id.clone());
        m.tray = (
            TRAY_BUSY,
            lf!("جارٍ تشغيل {}…", "Turning on {}…", name),
            if rwm_win::process::is_elevated() {
                String::new()
            } else {
                l!("وافق على طلب إذن المسؤول إن ظهر.", "Approve the administrator permission request if it appears.").into()
            },
        );
        Some((m.engine.clone(), m.router.clone(), name))
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let change = Change {
            tweak: "devices.turn-on".into(),
            target: rwm_core::policy::device_enabled_target(&id),
            before: None,
            after: Some(RegData::Dword(1)),
        };
        let label = lf!("تشغيل الجهاز {}", "Turn on the device {}", name);
        let result = {
            let mut r = router.lock().unwrap_or_else(|p| p.into_inner());
            engine.apply(&mut *r, &label, vec![change]).map_err(|e| e.to_string())
        };
        // some devices only start after a restart
        let on_now = rwm_win::devices::enabled(&id).ok().flatten() == Some(true);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.busy = false;
                m.devices.turning_on = None;
                m.tray = match result {
                    Ok(_) if on_now => (
                        TRAY_APPLIED,
                        lf!("{} يعمل الآن", "{} is on", name),
                        l!("يمكنك إيقافه مرة أخرى بالتراجع عن هذا التغيير في «السجل».", "To turn it off again, undo this change in History.").into(),
                    ),
                    Ok(_) => (
                        TRAY_APPLIED,
                        lf!("سيعمل {} بعد إعادة التشغيل", "{} turns on after a restart", name),
                        l!("أعد تشغيل الكمبيوتر ليكمل Windows تشغيله. ويمكنك التراجع عنه في «السجل».", "Restart your PC so Windows can finish turning it on. You can undo this in History.").into(),
                    ),
                    Err(e) => (TRAY_ERROR, lf!("لم يعمل {}.", "{} wasn't turned on.", name), e),
                };
            });
            load_devices(&ui, true);
            render(&ui);
        });
    });
}

/// Ask winget which programs have a newer version (a few seconds; read only).
fn load_upgrades(ui: &AppWindow) {
    if with(|m| m.upgrades.loading || m.upgrades.busy()) {
        return;
    }
    with(|m| {
        m.upgrades.loading = true;
        m.upgrades.list = None;
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let missing = !rwm_win::winget::available();
        let list = if missing { Ok(Vec::new()) } else { rwm_win::winget::upgrades().map_err(|e| e.to_string()) };
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                let u = &mut m.upgrades;
                u.loading = false;
                u.missing = missing;
                u.list = Some(list);
                // a fresh list: what was updated is gone from it, what failed can be tried again
                u.done.retain(|_, r| r.is_err());
            });
            render(&ui);
        });
    });
}

/// Update these programs one after another, each with its own installer.
fn run_upgrades(ui: &AppWindow, ids: Vec<String>) {
    if ids.is_empty() || with(|m| m.upgrades.busy() || m.upgrades.loading) {
        return;
    }
    with(|m| {
        m.upgrades.queue = ids.clone();
        for id in &ids {
            m.upgrades.done.remove(id);
        }
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        for id in &ids {
            let (w, now) = (weak.clone(), id.clone());
            let _ = slint::invoke_from_event_loop(move || {
                with(|m| {
                    m.upgrades.queue.retain(|i| *i != now);
                    m.upgrades.running = Some(now);
                });
                if let Some(ui) = w.upgrade() {
                    render(&ui);
                }
            });
            let result = rwm_win::winget::upgrade(id);
            let (w, now) = (weak.clone(), id.clone());
            let _ = slint::invoke_from_event_loop(move || {
                with(|m| {
                    m.upgrades.running = None;
                    m.upgrades.done.insert(now, result);
                });
                if let Some(ui) = w.upgrade() {
                    render(&ui);
                }
            });
        }
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                let (title, detail, failed) = m.upgrades.finished(&ids);
                m.tray = (if failed { TRAY_ERROR } else { TRAY_DONE }, title, detail);
                // installed programs changed: read them again on the next visit
                m.programs.apps = None;
            });
            ensure_loaded(&ui);
            render(&ui);
        });
    });
}

/// Reads the lock list and brings it in line with the disk, on a worker thread.
fn load_locks(ui: &AppWindow) {
    if with(|m| m.lock.loading) {
        return;
    }
    with(|m| m.lock.loading = true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let snap = crate::pinlock::snapshot();
        if snap.state.pin.is_some() {
            crate::pinlock::refresh_menu();
        }
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.lock.loading = false;
                lock_take(m, snap);
            });
            render(&ui);
        });
    });
}

/// Puts a fresh read of the lock list in place, and tells the Protection page which drives
/// are locked now, so it never writes over them.
fn lock_take(m: &mut Model, snap: crate::pinlock::Snapshot) {
    let pin = snap.state.drives.iter().fold(0, |a, d| a | rwm_core::lock::drive_bit(d.letter));
    if let Some(p) = &mut m.protect.snap {
        p.user = snap.masks;
        p.pin = pin;
    }
    m.lock.take(snap);
}

/// Locks or opens on a worker thread (`busy` names the listed item), then reads the list again.
fn lock_job(ui: &AppWindow, busy: String, job: impl FnOnce(&mut Router) -> Result<(String, String), String> + Send + 'static) {
    let Some(router) = with(|m| {
        if m.lock.busy.is_some() {
            return None;
        }
        m.lock.busy = Some(busy);
        Some(m.router.clone())
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let r = job(&mut router.lock().unwrap_or_else(|p| p.into_inner()));
        let snap = crate::pinlock::snapshot();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.lock.busy = None;
                lock_take(m, snap);
                m.tray = match r {
                    Ok((text, detail)) => (TRAY_DONE, text, detail),
                    Err(e) => (TRAY_ERROR, l!("لم يتغيّر شيء.", "Nothing changed.").into(), e),
                };
            });
            render(&ui);
        });
    });
}

/// Stages an imported settings file: its tweaks, then what it carries for the other pages,
/// which may need those pages read first (on a worker thread). Everything waits in the tray
/// for review; only the modes' choices are saved straight away.
fn import_settings(ui: &AppWindow, path: std::path::PathBuf, f: rwm_tweaks::ProfileFile) {
    let name = if f.title.trim().is_empty() {
        path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
    } else {
        f.title.clone()
    };
    let (have_s, have_p, have_n) = with(|m| (m.tools.services.is_some(), m.protect.snap.is_some(), m.network.snap.is_some()));
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let loaded = (f.extras() > 0).then(|| crate::setupfile::load(&f, have_s, have_p, have_n));
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                let (wanted, unknown) = f.resolve(&m.engine.catalog);
                let mut n = m.stage_wanted(&wanted);
                let mut skipped = unknown.len();
                let mut notes = Vec::new();
                if let Some(l) = loaded {
                    let mut pages = crate::setupfile::Pages { tools: &mut m.tools, protect: &mut m.protect, network: &mut m.network, modes: &mut m.modes };
                    let (plans, weekly_on, error) = crate::setupfile::take(l, &mut pages);
                    let r = crate::setupfile::stage(&f, &mut pages, &plans, weekly_on, true);
                    n += r.staged;
                    skipped += r.skipped.len();
                    notes = r.notes;
                    if let Some(e) = error {
                        notes.push(lf!("تعذّرت قراءة الخدمات: {}", "Couldn't read the services: {}", e));
                    }
                }
                let mut detail = if n == 0 {
                    l!("كل ما فيه مطبّق على هذا الجهاز بالفعل.", "Everything in it is already set on this PC.").to_string()
                } else {
                    l!("راجع التغييرات ثم طبّقها.", "Review the changes, then apply them.").to_string()
                };
                if skipped > 0 {
                    detail.push_str(&lf!(
                        " تُخطّي {} لا يعرفه هذا الجهاز أو هذا الإصدار.",
                        " Skipped {} this PC or this version doesn't have.",
                        crate::lang::count(skipped, ["إعداد واحد", "إعدادان", "إعدادات", "إعدادًا"], ["setting", "settings"])
                    ));
                }
                for note in notes {
                    detail.push(' ');
                    detail.push_str(&note);
                }
                m.tray = (TRAY_INFO, lf!("استُورد «{name}»", "Imported “{name}”"), detail);
            });
            render(&ui);
        });
    });
}

/// Locks an open BitLocker drive through the helper. When apps are using it, the button turns
/// into "Lock anyway", which takes the drive from them.
fn bitlocker_lock(ui: &AppWindow, letter: char) {
    let key = crate::pinlock::drive_key(letter);
    let Some((router, force)) = with(|m| {
        if m.lock.busy.is_some() {
            return None;
        }
        m.lock.busy = Some(key);
        Some((m.router.clone(), m.lock.force == Some(letter)))
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let code = router.lock().unwrap_or_else(|p| p.into_inner()).bitlocker_lock(letter, force);
        let snap = crate::pinlock::snapshot();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.lock.busy = None;
                lock_take(m, snap);
                m.lock.force = None;
                m.tray = match code.and_then(|c| if c == rwm_win::bitlocker::LOCK_IN_USE { Err(String::new()) } else { crate::pinlock::bitlocker_result(c) }) {
                    Ok(()) => (
                        TRAY_DONE,
                        lf!("أقفل BitLocker القرص {}.", "BitLocker locked drive {}.", crate::ui::ltr(&format!("{letter}:"))),
                        l!("يُفتح بكلمة مرور BitLocker أو مفتاح الاسترداد.", "It opens with its BitLocker password or recovery key.").into(),
                    ),
                    Err(e) if e.is_empty() => {
                        m.lock.force = Some(letter);
                        (TRAY_ERROR, l!("لم يُقفل القرص.", "The drive wasn't locked.").into(), crate::pinlock::bitlocker_result(rwm_win::bitlocker::LOCK_IN_USE).unwrap_err())
                    }
                    Err(e) => (TRAY_ERROR, l!("لم يُقفل القرص.", "The drive wasn't locked.").into(), e),
                };
            });
            render(&ui);
        });
    });
}

/// The PIN dialog's button: saves or checks the PIN on a worker thread (it takes a moment on
/// purpose), then goes on with what it was asked for.
fn pin_submit(ui: &AppWindow, first: String, second: String) {
    use crate::pinlock::{Ask, PinCheck};
    let Some(ask) = with(|m| if m.lock.busy.is_some() { None } else { m.lock.ask.clone() }) else { return };
    with(|m| {
        m.lock.busy = Some(String::new());
        m.lock.error.clear();
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        enum Next {
            Done(String),
            Ask(Ask),
            Wrong(String),
            Open(String),
            OpenDrive(char),
        }
        let next = match &ask {
            Ask::NewPin | Ask::ChangeNew | Ask::AfterForgot => match crate::pinlock::set_pin(&first, &second) {
                Ok(()) => Next::Done(l!("حُفظ الرمز.", "PIN saved.").into()),
                Err(e) => Next::Wrong(e),
            },
            Ask::ChangeOld | Ask::Open(_) | Ask::OpenDrive(_) => match crate::pinlock::check_pin(&first) {
                PinCheck::Right if ask == Ask::ChangeOld => Next::Ask(Ask::ChangeNew),
                PinCheck::Right => match &ask {
                    Ask::Open(p) => Next::Open(p.clone()),
                    Ask::OpenDrive(c) => Next::OpenDrive(*c),
                    _ => unreachable!(),
                },
                other => Next::Wrong(crate::pinlock::pin_error(&other)),
            },
        };
        let s = crate::pinlock::load();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            let open = with(|m| {
                m.lock.busy = None;
                m.lock.state = Some(s);
                match next {
                    Next::Done(text) => {
                        m.lock.ask = None;
                        m.tray = (TRAY_DONE, text, String::new());
                        None
                    }
                    Next::Ask(a) => {
                        m.lock.ask = Some(a);
                        m.lock.attempt += 1;
                        None
                    }
                    Next::Wrong(e) => {
                        m.lock.error = e;
                        m.lock.attempt += 1;
                        None
                    }
                    Next::Open(p) => {
                        m.lock.ask = None;
                        Some(Ok(p))
                    }
                    Next::OpenDrive(c) => {
                        m.lock.ask = None;
                        Some(Err(c))
                    }
                }
            });
            match open {
                Some(Ok(p)) => lock_job(&ui, p.clone(), move |r| {
                    let item = crate::pinlock::open(r, &p)?;
                    Ok((lf!("فُتح «{}».", "“{}” is open.", item.name()), l!("يبقى مفتوحًا حتى تقفله.", "It stays open until you lock it.").into()))
                }),
                Some(Err(c)) => lock_job(&ui, crate::pinlock::drive_key(c), move |_| {
                    crate::pinlock::open_drive(c)?;
                    Ok((
                        lf!("فُتح القرص {}.", "Drive {} is open.", crate::ui::ltr(&format!("{c}:"))),
                        l!("أعد فتح نوافذ المستكشف لتراه. يبقى مفتوحًا حتى تقفله.", "Reopen File Explorer windows to see it. It stays open until you lock it.").into(),
                    ))
                }),
                None => {}
            }
            render(&ui);
        });
    });
}

/// "Forgot your PIN?": Windows Hello or administrator permission, then a new PIN.
fn pin_forgot(ui: &AppWindow) {
    if with(|m| m.lock.busy.is_some()) {
        return;
    }
    let window = window_handle(ui).unwrap_or(0);
    with(|m| {
        m.lock.busy = Some(String::new());
        m.lock.error.clear();
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let r = crate::pinlock::confirm_owner(window);
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.lock.busy = None;
                match r {
                    Ok(()) => {
                        m.lock.ask = Some(crate::pinlock::Ask::AfterForgot);
                        m.lock.attempt += 1;
                    }
                    Err(e) => {
                        if m.lock.ask.is_none() {
                            m.tray = (TRAY_ERROR, l!("لم يُغيَّر الرمز.", "The PIN wasn't changed.").into(), e);
                        } else {
                            m.lock.error = e;
                        }
                    }
                }
            });
            render(&ui);
        });
    });
}

/// Read the disks' health (no permission needed) on a worker thread, once per visit.
fn load_disks(ui: &AppWindow) {
    if with(|m| m.health.loading || matches!(m.health.disks, Some(Ok(_)))) {
        return;
    }
    with(|m| m.health.loading = true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let disks = rwm_win::health::disks().map_err(|e| e.to_string());
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.health.loading = false;
                m.health.disks = Some(disks);
            });
            render(&ui);
        });
    });
}

/// Read the devices in the background; `again` reads them even when they were read before.
fn load_devices(ui: &AppWindow, again: bool) {
    if with(|m| m.devices.loading || (!again && matches!(m.devices.list, Some(Ok(_))))) {
        return;
    }
    with(|m| m.devices.loading = true);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let list = rwm_win::devices::devices().map_err(|e| e.to_string());
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.devices.loading = false;
                m.devices.list = Some(list);
            });
            render(&ui);
        });
    });
}

/// The counters and boot history: one administrator prompt (through the helper).
fn read_health_details(ui: &AppWindow) {
    let Some(router) = with(|m| {
        if m.health.reading {
            return None;
        }
        m.health.reading = true;
        Some(m.router.clone())
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let disks = rwm_win::health::disks().map_err(|e| e.to_string());
        let details = router.lock().unwrap_or_else(|p| p.into_inner()).health();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.health.reading = false;
                m.health.disks = Some(disks);
                match details {
                    Ok(d) => {
                        m.health.details = Some(d);
                        m.health.at = Some(crate::update::now());
                    }
                    Err(e) => m.tray = (TRAY_ERROR, l!("تعذّرت قراءة التفاصيل.", "Couldn't read the details.").into(), e),
                }
            });
            render(&ui);
        });
    });
}

/// Turn the weekly cleanup on or off (`system`: its Windows-files task) on a worker thread.
fn set_maintenance(ui: &AppWindow, system: bool) {
    use crate::maintenance as mt;
    let Some((user_on, system_on)) = with(|m| {
        if m.cleaner.maint_busy {
            return None;
        }
        let st = m.cleaner.maint.clone().unwrap_or_else(mt::status);
        m.cleaner.maint_busy = true;
        Some((st.user.is_some(), st.system))
    }) else {
        return;
    };
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let elevated = rwm_win::process::is_elevated();
        let set_system = |on: bool| -> Result<(), String> {
            if elevated {
                if on {
                    mt::enable_system()
                } else {
                    mt::disable_system()
                }
                .map_err(|e| e.to_string())
            } else {
                mt::set_system_elevated(on)
            }
        };
        // (turned on, result): turning the weekly cleanup off takes its Windows-files task with it
        let (now_on, result) = if system {
            (!system_on, set_system(!system_on))
        } else if user_on {
            let r = mt::disable_user().map_err(|e| e.to_string());
            (
                false,
                r.and_then(|_| if system_on { set_system(false) } else { Ok(()) }),
            )
        } else {
            (true, mt::enable_user().map_err(|e| e.to_string()))
        };
        let st = mt::status();
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.cleaner.maint_busy = false;
                m.cleaner.maint = Some(st);
                m.tray = match result {
                    Err(e) => (TRAY_ERROR, l!("لم يتغيّر التنظيف الأسبوعي.", "The weekly cleanup did not change.").into(), e),
                    Ok(()) if system && now_on => (
                        TRAY_DONE,
                        l!("ستُنظَّف ملفات Windows أيضًا", "Windows files will be cleaned too").into(),
                        l!("تعمل المهمة باسم النظام من نسخة في Program Files لا يغيّرها إلا المسؤول.", "The task runs as System from a copy in Program Files that only administrators can change.").into(),
                    ),
                    Ok(()) if now_on => (
                        TRAY_DONE,
                        l!("التنظيف الأسبوعي يعمل", "Weekly cleanup is on").into(),
                        l!("يعمل يوم الأحد ظهرًا حين يكون الجهاز غير مستخدم، أو بعد ذلك بقليل إن كان مطفأً.", "It runs on Sundays at noon when the PC is idle, or soon after if the PC was off.").into(),
                    ),
                    Ok(()) => (
                        TRAY_DONE,
                        if system { l!("لن تُنظَّف ملفات Windows", "Windows files won't be cleaned") } else { l!("أُوقف التنظيف الأسبوعي", "Weekly cleanup is off") }.into(),
                        l!("حُذفت المهمة من «جدولة المهام».", "The task was removed from Task Scheduler.").into(),
                    ),
                };
                m.tools.tasks = None;
            });
            ensure_loaded(&ui);
            render(&ui);
        });
    });
}

fn install_shortcut_layout_fix(ui: &AppWindow) {
    // With a non-Latin layout (e.g. Arabic) winit reports Ctrl+A as Ctrl+"ش", so the
    // built-in editing shortcuts never fire. Map the physical key back to its Latin letter.
    use slint::winit_030::winit::event::WindowEvent as WE;
    use slint::winit_030::winit::keyboard::{Key, KeyCode, PhysicalKey};
    use slint::winit_030::{EventResult, WinitWindowAccessor};
    use std::cell::Cell;
    use std::rc::Rc;

    let ctrl = Rc::new(Cell::new(false));
    ui.window().on_winit_window_event(move |w, ev| match ev {
        WE::ModifiersChanged(m) => {
            ctrl.set(m.state().control_key());
            EventResult::Propagate
        }
        WE::KeyboardInput { event, .. } if ctrl.get() => {
            let latin = match event.physical_key {
                PhysicalKey::Code(KeyCode::KeyA) => "a",
                PhysicalKey::Code(KeyCode::KeyC) => "c",
                PhysicalKey::Code(KeyCode::KeyV) => "v",
                PhysicalKey::Code(KeyCode::KeyX) => "x",
                PhysicalKey::Code(KeyCode::KeyZ) => "z",
                PhysicalKey::Code(KeyCode::KeyY) => "y",
                PhysicalKey::Code(KeyCode::KeyF) => "f",
                _ => return EventResult::Propagate,
            };
            if matches!(&event.logical_key, Key::Character(s) if s.is_ascii()) {
                return EventResult::Propagate;
            }
            let text = SharedString::from(latin);
            w.dispatch_event(if event.state.is_pressed() {
                slint::platform::WindowEvent::KeyPressed { text }
            } else {
                slint::platform::WindowEvent::KeyReleased { text }
            });
            EventResult::PreventDefault
        }
        _ => EventResult::Propagate,
    });
}

fn greeting() -> &'static str {
    match rwm_win::system::local_hour() {
        5..=11 => l!("صباح الخير", "Good morning"),
        _ => l!("مساء الخير", "Good evening"),
    }
}

/// Left-to-right run inside Arabic text (Unicode isolate), so "24H2" cannot be reordered.
pub(crate) fn ltr(s: &str) -> String {
    format!("\u{2066}{s}\u{2069}")
}

fn os_line(os: &rwm_win::system::OsInfo) -> String {
    // RLM first: the line starts with a Latin word but must read right to left.
    let mut parts = vec![format!("{}{}", crate::lang::rlm(), ltr(&os.product))];
    if !os.version.is_empty() {
        parts.push(lf!("الإصدار {}", "Version {}", ltr(&os.version)));
    }
    if os.build > 0 {
        parts.push(lf!("البناء {}", "Build {}", os.build));
    }
    parts.join(crate::lang::comma())
}

fn rgb(c: u32) -> slint::Color {
    slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// A laptop screen at 125% or 150% has less room than the window's usual size: open it as
/// large as the work area allows, centred, so its bottom isn't under the taskbar.
fn fit_to_screen(ui: &AppWindow) {
    let Some((left, top, w, h, scale)) = rwm_win::system::work_area() else { return };
    let (want_w, want_h) = (1180.0_f32, 780.0_f32);
    let margin = 16.0;
    let (room_w, room_h) = (w as f32 / scale - margin, h as f32 / scale - margin);
    if want_w <= room_w && want_h <= room_h {
        return;
    }
    let (fit_w, fit_h) = (want_w.min(room_w), want_h.min(room_h));
    ui.window().set_size(slint::LogicalSize::new(fit_w, fit_h));
    ui.window().set_position(slint::PhysicalPosition::new(
        left + ((w as f32 - fit_w * scale) / 2.0) as i32,
        top + ((h as f32 - fit_h * scale) / 2.0) as i32,
    ));
}

/// Use a Windows contrast theme's own colours while one is on (or `None` to leave it).
fn apply_contrast(theme: &Theme, hc: Option<rwm_win::system::HighContrast>) {
    theme.set_hc(hc.is_some());
    let Some(c) = hc else { return };
    let luminance = |c: u32| 0.2126 * (c >> 16 & 0xff) as f32 + 0.7152 * (c >> 8 & 0xff) as f32 + 0.0722 * (c & 0xff) as f32;
    theme.set_hc_dark(luminance(c.window) < 128.0);
    theme.set_hc_window(rgb(c.window));
    theme.set_hc_text(rgb(c.text));
    theme.set_hc_gray(rgb(c.gray));
    theme.set_hc_highlight(rgb(c.highlight));
    theme.set_hc_highlight_text(rgb(c.highlight_text));
    theme.set_hc_hotlight(rgb(c.hotlight));
    theme.set_hc_button(rgb(c.button));
    theme.set_hc_button_text(rgb(c.button_text));
}

/// Follows contrast themes as they are turned on and off, while the window is open.
fn follow_contrast(ui: &AppWindow) {
    thread_local! {
        static WATCH: slint::Timer = slint::Timer::default();
        static LAST: std::cell::Cell<Option<rwm_win::system::HighContrast>> = const { std::cell::Cell::new(None) };
    }
    let now = rwm_win::system::high_contrast();
    LAST.with(|l| l.set(now));
    apply_contrast(&ui.global::<Theme>(), now);
    let weak = ui.as_weak();
    WATCH.with(|t| {
        t.start(slint::TimerMode::Repeated, std::time::Duration::from_secs(2), move || {
            let now = rwm_win::system::high_contrast();
            if LAST.with(|l| l.replace(now)) != now
                && let Some(ui) = weak.upgrade()
            {
                apply_contrast(&ui.global::<Theme>(), now);
                style_title_bar(&ui, ui.global::<Theme>().get_dark());
            }
        })
    });
}

/// A contrast theme like Windows' Night sky, for the screenshots.
#[cfg(feature = "shots")]
fn sample_contrast() -> rwm_win::system::HighContrast {
    rwm_win::system::HighContrast {
        window: 0x000000,
        text: 0xffffff,
        gray: 0xa6a6a6,
        highlight: 0xd6b4fd,
        highlight_text: 0x2b2b2b,
        hotlight: 0x8080ff,
        button: 0x000000,
        button_text: 0xffffff,
    }
}

/// Follow the user's Windows accent, unless it is amber/yellow: that hue means "waiting" here.
fn apply_accent(ui: &AppWindow) {
    if let Some((light, dark)) = accent_pair() {
        let theme = ui.global::<Theme>();
        theme.set_accent_light(light);
        theme.set_accent_dark(dark);
    }
}

/// The accent for light and for dark backgrounds, unless the Windows accent is amber/yellow.
fn accent_pair() -> Option<(slint::Color, slint::Color)> {
    let p = rwm_win::system::accent_palette()?;
    let base = rgb(p[3]);
    let (r, g, b) = (
        base.red() as f32 / 255.0,
        base.green() as f32 / 255.0,
        base.blue() as f32 / 255.0,
    );
    let (max, min) = (r.max(g).max(b), r.min(g).min(b));
    let sat = if max == 0.0 { 0.0 } else { (max - min) / max };
    let hue = if max == min {
        0.0
    } else if max == r {
        60.0 * (((g - b) / (max - min)).rem_euclid(6.0))
    } else if max == g {
        60.0 * ((b - r) / (max - min) + 2.0)
    } else {
        60.0 * ((r - g) / (max - min) + 4.0)
    };
    if sat > 0.3 && (20.0..=70.0).contains(&hue) {
        return None;
    }
    // Dark1 on light backgrounds, Light2 on dark backgrounds
    Some((rgb(p[4]), rgb(p[1])))
}

/// The native window handle, for dialogs owned by the window.
fn window_handle<C: ComponentHandle>(ui: &C) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    use slint::winit_030::WinitWindowAccessor;
    ui.window()
        .with_winit_window(|w| match w.window_handle().ok()?.as_raw() {
            RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
            _ => None,
        })
        .flatten()
}

/// Paint the system title bar like the window's canvas so the frame and content read as one surface.
fn style_title_bar(ui: &AppWindow, dark: bool) {
    if let Some(h) = window_handle(ui) {
        if dark {
            rwm_win::system::style_title_bar(h, true, 0x202020, 0xffffff, 0x3a3a3a);
        } else {
            rwm_win::system::style_title_bar(h, false, 0xf3f3f3, 0x1a1a1a, 0xcfcfcf);
        }
    }
}

/// The language switch and the text that is set once rather than on every render.
/// Runs at start-up and again whenever the language changes.
fn label_static(ui: &AppWindow) {
    ui.global::<L>().set_en(crate::lang::en());
    let os = rwm_win::system::os_info();
    ui.set_device_name(if os.computer.is_empty() {
        l!("هذا الجهاز", "This PC").into()
    } else {
        os.computer.clone().into()
    });
    ui.set_os_line(os_line(&os).into());
}

/// The choices on the welcome screen.
struct Welcome {
    reason: crate::welcome::Reason,
    /// a profile id, or "" for none
    pick: String,
    restore_now: bool,
    restore_before: bool,
}

impl Welcome {
    fn new() -> Self {
        let reason = crate::welcome::suggest();
        Welcome { reason, pick: reason.profile().into(), restore_now: true, restore_before: true }
    }
}

/// Create the window, its model and every callback. Shared by the real window and the off-screen renderer.
fn build() -> Option<AppWindow> {
    // before anything is saved, so a first run is told apart from an update
    let first_run = crate::welcome::due();
    let journal = Journal::open(crate::journal_dir()).ok()?;
    let mut model = Model {
        engine: Arc::new(Engine::new(Catalog::builtin(), journal)),
        router: Arc::new(Mutex::new(Router::new())),
        states: HashMap::new(),
        staged: BTreeMap::new(),
        page: PAGES[0].0.to_string(),
        query: String::new(),
        busy: false,
        tray: (TRAY_HIDDEN, String::new(), String::new()),
        last_session: None,
        tools: Tools::new(),
        cleaner: Cleaner::new(),
        programs: Programs::new(),
        menus: Menus::new(),
        custom: Custom::new(),
        network: Network::new(),
        protect: Protect::new(),
        profiles: rwm_tweaks::profile::builtin(),
        reverted: Vec::new(),
        ignored: load_ignored(),
        crash: crate::crash::unseen(),
        welcome: first_run.then(Welcome::new),
        updates: crate::update::Updates::new(),
        repairs: crate::repair::Repairs::load(rwm_win::process::is_elevated()),
        checkup: crate::checkup::Checkup::default(),
        scan: crate::scan::Scan::default(),
        health: crate::health::HealthPage::default(),
        devices: crate::devices::DevicesPage::default(),
        upgrades: crate::upgrades::Upgrades::default(),
        lock: crate::pinlock::LockPage::default(),
        modes: {
            let mut md = crate::modes::Modes::load();
            md.load_plans();
            md
        },
    };
    model.refresh_states();
    MODEL.with(|m| *m.borrow_mut() = Some(model));

    let ui = AppWindow::new().ok()?;
    install_shortcut_layout_fix(&ui);
    ui.global::<Theme>()
        .set_icon_font(rwm_win::system::icon_font().into());
    apply_accent(&ui);
    label_static(&ui);

    let w = ui.as_weak();
    ui.on_language_changed(move |en| {
        if let Some(ui) = w.upgrade() {
            crate::lang::set(en);
            label_static(&ui);
            render(&ui);
        }
    });

    let w = ui.as_weak();
    ui.on_check_update(move || {
        if let Some(ui) = w.upgrade() {
            check_update(&ui, true);
        }
    });
    let w = ui.as_weak();
    ui.on_update_now(move || {
        if let Some(ui) = w.upgrade() {
            update_now(&ui);
        }
    });
    ui.on_open_instagram(|| {
        let _ = rwm_win::files::open_url(crate::update::INSTAGRAM_URL);
    });
    let w = ui.as_weak();
    ui.on_install_update(move || {
        if let Some(ui) = w.upgrade() {
            install_update(&ui);
        }
    });
    ui.on_cancel_update(|| {
        with(|m| {
            m.updates
                .cancel
                .store(true, std::sync::atomic::Ordering::Relaxed)
        })
    });
    let w = ui.as_weak();
    ui.on_restart_app(move || match crate::update::restart() {
        Ok(()) => {
            let _ = slint::quit_event_loop();
        }
        Err(e) => {
            with(|m| m.updates.phase = crate::update::Phase::Failed(e));
            if let Some(ui) = w.upgrade() {
                render(&ui);
            }
        }
    });
    let w = ui.as_weak();
    ui.on_dev_turn_on(move |id| {
        if let Some(ui) = w.upgrade() {
            turn_on_device(&ui, id.to_string());
        }
    });
    let w = ui.as_weak();
    ui.on_dev_action(move |what| {
        let Some(ui) = w.upgrade() else { return };
        let failed = match what.as_str() {
            "manager" => rwm_win::devices::open_device_manager().err(),
            "updates" => rwm_win::files::open_settings("ms-settings:windowsupdate-optionalupdates").err(),
            "copy" => {
                let text = with(|m| m.devices.report());
                with(|m| {
                    m.tray = match rwm_win::files::copy_text(&text) {
                        Ok(()) => (
                            TRAY_INFO,
                            l!("نُسخت القائمة", "List copied").into(),
                            l!("فيها الأجهزة التي لا تعمل والتعريفات القديمة، مع معرّف كل جهاز.", "It has the devices that aren't working and the old drivers, with each device's ID.").into(),
                        ),
                        Err(e) => (TRAY_ERROR, l!("تعذّر نسخ القائمة.", "Couldn't copy the list.").into(), e.to_string()),
                    }
                });
                None
            }
            "refresh" => {
                load_devices(&ui, true);
                None
            }
            _ => None,
        };
        if let Some(e) = failed {
            with(|m| m.tray = (TRAY_ERROR, l!("تعذّر الفتح.", "Couldn't open it.").into(), e.to_string()));
        }
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_health_read_details(move || {
        if let Some(ui) = w.upgrade() {
            read_health_details(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_lock_new_pin(move || {
        let Some(ui) = w.upgrade() else { return };
        with(|m| {
            m.lock.ask = Some(crate::pinlock::Ask::NewPin);
            m.lock.error.clear();
        });
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_lock_change_pin(move || {
        let Some(ui) = w.upgrade() else { return };
        with(|m| {
            m.lock.ask = Some(crate::pinlock::Ask::ChangeOld);
            m.lock.error.clear();
        });
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_lock_forgot(move || {
        if let Some(ui) = w.upgrade() {
            pin_forgot(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_pin_forgot(move || {
        if let Some(ui) = w.upgrade() {
            pin_forgot(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_pin_cancel(move || {
        let Some(ui) = w.upgrade() else { return };
        with(|m| {
            if m.lock.busy.as_deref() != Some("") {
                m.lock.ask = None;
                m.lock.error.clear();
            }
        });
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_pin_submit(move |a, b| {
        if let Some(ui) = w.upgrade() {
            pin_submit(&ui, a.to_string(), b.to_string());
        }
    });
    let w = ui.as_weak();
    ui.on_lock_option(move |i| {
        let Some(ui) = w.upgrade() else { return };
        with(|m| {
            if i == 0 {
                m.lock.strong = !m.lock.strong;
            } else {
                m.lock.hide = !m.lock.hide;
            }
        });
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_lock_open(move |path| {
        let Some(ui) = w.upgrade() else { return };
        with(|m| {
            m.lock.ask = Some(crate::pinlock::Ask::Open(path.to_string()));
            m.lock.error.clear();
        });
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_lock_drive(move |letter| {
        let Some(ui) = w.upgrade() else { return };
        let Some(c) = letter.chars().next() else { return };
        let label = with(|m| {
            m.protect.drives.remove(&c);
            m.lock.drives.iter().find(|d| d.letter == c).map(|d| d.label.clone()).unwrap_or_default()
        });
        lock_job(&ui, crate::pinlock::drive_key(c), move |_| {
            crate::pinlock::lock_drive(c, &label)?;
            Ok((
                lf!("قُفل القرص {}.", "Drive {} is locked.", crate::ui::ltr(&format!("{c}:"))),
                l!("لا يظهر في نوافذ المستكشف الجديدة ولا يفتح فيها حتى تفتحه بالرمز.", "New File Explorer windows won't show it or open it until you open it with your PIN.").into(),
            ))
        });
    });
    let w = ui.as_weak();
    ui.on_lock_drive_open(move |letter| {
        let Some(ui) = w.upgrade() else { return };
        let Some(c) = letter.chars().next() else { return };
        with(|m| {
            m.lock.ask = Some(crate::pinlock::Ask::OpenDrive(c));
            m.lock.error.clear();
        });
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_lock_bitlocker(move |letter| {
        if let (Some(ui), Some(c)) = (w.upgrade(), letter.chars().next()) {
            bitlocker_lock(&ui, c);
        }
    });
    let w = ui.as_weak();
    ui.on_lock_bitlocker_open(move |letter| {
        let Some(ui) = w.upgrade() else { return };
        let Some(c) = letter.chars().next() else { return };
        match rwm_win::bitlocker::ask_password(c) {
            // read the drives again once Windows' window closes
            Ok(mut child) => {
                let weak = ui.as_weak();
                std::thread::spawn(move || {
                    let _ = child.wait();
                    let _ = slint::invoke_from_event_loop(move || {
                        if let Some(ui) = weak.upgrade() {
                            load_locks(&ui);
                        }
                    });
                });
            }
            Err(e) => {
                with(|m| m.tray = (TRAY_ERROR, l!("تعذّر فتح نافذة BitLocker.", "Couldn't open the BitLocker window.").into(), e.to_string()));
                render(&ui);
            }
        }
    });
    let w = ui.as_weak();
    ui.on_lock_relock(move |path| {
        let Some(ui) = w.upgrade() else { return };
        let p = path.to_string();
        lock_job(&ui, p.clone(), move |r| {
            let item = crate::pinlock::lock(r, std::path::Path::new(&p), false, false)?;
            Ok((lf!("قُفل «{}».", "“{}” is locked.", item.name()), String::new()))
        });
    });
    let w = ui.as_weak();
    ui.on_lock_forget(move |path| {
        let Some(ui) = w.upgrade() else { return };
        let r = crate::pinlock::forget(&path);
        with(|m| {
            if let Err(e) = r {
                m.tray = (TRAY_ERROR, l!("لم يتغيّر شيء.", "Nothing changed.").into(), e);
            }
            m.lock.state = Some(crate::pinlock::load());
        });
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_lock_pick(move |folder| {
        let Some(ui) = w.upgrade() else { return };
        let owner = window_handle(&ui).unwrap_or(0);
        let (strong, hide) = with(|m| (m.lock.strong, m.lock.hide));
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            let picked = rwm_win::files::pick_path(
                owner,
                if folder { l!("اختر المجلد الذي تريد قفله", "Choose the folder to lock") } else { l!("اختر الملف الذي تريد قفله", "Choose the file to lock") },
                folder,
            );
            let _ = slint::invoke_from_event_loop(move || {
                let Some(path) = picked else { return };
                let Some(ui) = weak.upgrade() else { return };
                let key = path.to_string_lossy().into_owned();
                lock_job(&ui, key, move |r| {
                    let item = crate::pinlock::lock(r, &path, strong, hide)?;
                    Ok((
                        lf!("قُفل «{}».", "“{}” is locked.", item.name()),
                        if item.hidden {
                            l!("ولا يظهر في المستكشف حتى تفتحه.", "File Explorer won't show it until you open it.").into()
                        } else {
                            l!("يُفتح من هنا أو بالزر الأيمن ثم «قفل أو فتح بالرمز».", "Open it here, or right-click it and choose “Lock or open with PIN”.").into()
                        },
                    ))
                });
            });
        });
    });
    let w = ui.as_weak();
    ui.on_maint_toggle(move || {
        if let Some(ui) = w.upgrade() {
            set_maintenance(&ui, false);
        }
    });
    let w = ui.as_weak();
    ui.on_maint_system_toggle(move || {
        if let Some(ui) = w.upgrade() {
            set_maintenance(&ui, true);
        }
    });
    let w = ui.as_weak();
    ui.on_mode_toggle(move |i| {
        let Some(ui) = w.upgrade() else { return };
        let Some(k) = crate::modes::Kind::from_index(i) else {
            return;
        };
        if with(|m| m.busy) {
            return;
        }
        let on = with(|m| m.modes.active() == Some(k));
        run_mode(&ui, (!on).then_some(k));
    });
    let w = ui.as_weak();
    ui.on_mode_plan(move |i, id| {
        let Some(ui) = w.upgrade() else { return };
        if let Some(k) = crate::modes::Kind::from_index(i) {
            with(|m| m.modes.set_plan(k, &id));
            render(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_mode_pick_open(move |i| {
        let Some(ui) = w.upgrade() else { return };
        with(|m| m.modes.picking = crate::modes::Kind::from_index(i));
        ensure_loaded(&ui);
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_mode_pick(move |name| {
        let Some(ui) = w.upgrade() else { return };
        with(|m| {
            if let Some(k) = m.modes.picking {
                m.modes.toggle_service(k, &name);
            }
        });
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_mode_restore(move || {
        let Some(ui) = w.upgrade() else { return };
        if with(|m| !m.busy && m.modes.active().is_some()) {
            run_mode(&ui, None);
        }
    });
    let w = ui.as_weak();
    ui.on_mode_keep(move || {
        let Some(ui) = w.upgrade() else { return };
        with(|m| m.modes.carried = false);
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_check_refresh(move || {
        if let Some(ui) = w.upgrade() {
            probe_checkup(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_check_fix(move |key| {
        use crate::checkup::Fix;
        let Some(fix) = with(|m| {
            let state = |id: &str| m.states.get(id).copied();
            m.checkup.find(&key, &state).map(|c| c.fix)
        }) else {
            return;
        };
        match fix {
            Fix::Stage(list) => edit(&w, |m| {
                // the same button stages the fix and takes it back out
                if list.iter().all(|(id, on)| m.staged.get(*id) == Some(on)) {
                    for (id, _) in &list {
                        m.staged.remove(*id);
                    }
                } else {
                    for (id, on) in list {
                        m.staged.insert(id.to_string(), on);
                    }
                }
            }),
            Fix::Page(uri) => {
                let _ = rwm_win::files::open_settings(uri);
            }
            Fix::Program(exe) => {
                let exe = std::path::Path::new(
                    &std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()),
                )
                .join("System32")
                .join(exe);
                let _ = rwm_win::process::launch_shown(&exe, "");
            }
            Fix::None => {}
        }
    });
    let w = ui.as_weak();
    ui.on_check_fix_all(move || {
        edit(&w, |m| {
            let state = |id: &str| m.states.get(id).copied();
            for (id, on) in m.checkup.fix_all(&state) {
                m.staged.insert(id.to_string(), on);
            }
        })
    });
    let w = ui.as_weak();
    ui.on_run_repair(move |key| {
        let Some(ui) = w.upgrade() else { return };
        let Some(r) = rwm_core::repair::Repair::from_key(&key) else {
            return;
        };
        match crate::repair::confirm_text(r) {
            Some((title, body, action)) => ask(&ui, Pending::Repair(r), title, body, action),
            None => run_repair(&ui, r),
        }
    });
    let w = ui.as_weak();
    ui.on_repair_extra(move |key| {
        let Some(ui) = w.upgrade() else { return };
        // the disk row's second button: a full check at the next restart
        if key == rwm_core::repair::Repair::DiskScan.key()
            && let Some((title, body, action)) =
                crate::repair::confirm_text(rwm_core::repair::Repair::DiskAtRestart)
        {
            ask(
                &ui,
                Pending::Repair(rwm_core::repair::Repair::DiskAtRestart),
                title,
                body,
                action,
            );
        }
    });
    let w = ui.as_weak();
    ui.on_make_restore_point(move || {
        if let Some(ui) = w.upgrade() {
            make_restore_point(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_restore_before_changed(move |on| {
        with(|m| m.repairs.set_restore_before_apply(on));
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });
    ui.on_open_protection(|| {
        let exe = std::path::Path::new(
            &std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()),
        )
        .join(r"System32\SystemPropertiesProtection.exe");
        let _ = rwm_win::process::launch_shown(&exe, "");
    });
    let w = ui.as_weak();
    ui.on_auto_update_changed(move |on| {
        with(|m| {
            m.updates.settings.auto_check = on;
            m.updates.settings.save();
        });
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_hide_update_banner(move || {
        with(|m| m.updates.banner_hidden = true);
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });

    let w = ui.as_weak();
    ui.on_theme_changed(move |dark| {
        if let Some(ui) = w.upgrade() {
            style_title_bar(&ui, dark);
        }
    });

    let w = ui.as_weak();
    ui.on_select_page(move |id| {
        with(|m| {
            m.page = id.to_string();
            m.query.clear();
            m.tools.query.clear();
            match id.as_str() {
                "system" => {
                    m.tools.load_system();
                    m.tools.tick();
                }
                "processes" => m.tools.tick(),
                "startup" => m.tools.startup = rwm_win::startup::list(),
                "disk" | "duplicates" => m.cleaner.drives = rwm_win::hardware::disks(),
                _ => {}
            }
        });
        let Some(ui) = w.upgrade() else { return };
        ensure_loaded(&ui);
        if id == "health" {
            load_disks(&ui);
        }
        if id == "devices" {
            load_devices(&ui, false);
        }
        if id == "lock" {
            load_locks(&ui);
        }
        if id == "cleaner" && with(|m| m.cleaner.maint.is_none() && !m.cleaner.maint_busy) {
            with(|m| m.cleaner.maint = Some(crate::maintenance::status()));
        }
        if id == "cleaner" && with(|m| m.cleaner.sizes.is_empty() && m.cleaner.measuring.is_empty())
        {
            measure_junk(&ui);
        }
        if id == "checkup" {
            probe_checkup(&ui);
        }
        render(&ui);
    });

    // Small edits on the tool pages: staging a startup entry or a service, filters and sorting.
    fn edit(w: &slint::Weak<AppWindow>, f: impl FnOnce(&mut Model)) {
        with(|m| {
            if m.busy {
                return;
            }
            if m.tray.0 == TRAY_ERROR || m.tray.0 == TRAY_DONE {
                m.tray = (TRAY_HIDDEN, String::new(), String::new());
            }
            f(m);
        });
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    }
    let w = ui.as_weak();
    ui.on_toggle_startup(move |id| edit(&w, |m| m.tools.toggle_startup(&id)));
    let w = ui.as_weak();
    ui.on_pick_service(move |id, mode| edit(&w, |m| m.tools.pick_service(&id, mode)));
    let w = ui.as_weak();
    ui.on_filter_services(move |f| edit(&w, |m| m.tools.svc_filter = f));
    let w = ui.as_weak();
    ui.on_toggle_task(move |id| edit(&w, |m| m.tools.toggle_task(&id)));
    let w = ui.as_weak();
    ui.on_filter_tasks(move |f| edit(&w, |m| m.tools.task_filter = f));
    let w = ui.as_weak();
    ui.on_toggle_menu(move |id| edit(&w, |m| m.menus.toggle(&id)));
    let w = ui.as_weak();
    ui.on_filter_menus(move |f| edit(&w, |m| m.menus.filter = f));
    let w = ui.as_weak();
    ui.on_toggle_custom(move |id| edit(&w, |m| m.custom.toggle(&id)));
    let w = ui.as_weak();
    ui.on_pick_custom_tab(move |t| edit(&w, |m| m.custom.tab = t));
    let w = ui.as_weak();
    ui.on_run_alias_edited(move |t| {
        with(|m| {
            m.custom.alias = t.to_string();
            m.custom.form_error.clear();
        });
        if let Some(ui) = w.upgrade() {
            ui.set_run_error("".into());
        }
    });
    let w = ui.as_weak();
    ui.on_add_run_command(move || {
        let Some(ui) = w.upgrade() else { return };
        let owner = window_handle(&ui).unwrap_or(0);
        let weak = ui.as_weak();
        // the Open dialog is modal to the window but must not block its event loop
        std::thread::spawn(move || {
            let picked = rwm_win::files::pick_program(
                owner,
                l!(
                    "اختر البرنامج الذي يفتحه الأمر",
                    "Choose the program the command opens"
                ),
            );
            let _ = slint::invoke_from_event_loop(move || {
                let Some(path) = picked else { return };
                edit(&weak, |m| {
                    m.custom.form_error = match m.custom.add_run_command(&path) {
                        Ok(()) => String::new(),
                        Err(e) => e,
                    };
                });
            });
        });
    });
    let w = ui.as_weak();
    ui.on_pick_net_tab(move |t| {
        edit(&w, |m| {
            m.network.tab = t;
            if t == crate::network::TAB_CONNS && m.network.conns.is_none() {
                m.network.read_connections();
            }
        })
    });
    let w = ui.as_weak();
    ui.on_pick_dns(move |guid, p| edit(&w, |m| m.network.pick_dns(&guid, p.max(0) as usize)));
    let w = ui.as_weak();
    ui.on_toggle_net(move |id| {
        edit(&w, |m| {
            if id.starts_with("w:") {
                m.network.toggle_wifi(&id);
            } else {
                m.network.toggle_host(&id);
            }
        })
    });
    let w = ui.as_weak();
    ui.on_host_input_edited(move |t| {
        with(|m| {
            m.network.input = t.to_string();
            m.network.form_error.clear();
        });
        if let Some(ui) = w.upgrade() {
            ui.set_host_error("".into());
        }
    });
    let w = ui.as_weak();
    ui.on_add_host(move || {
        edit(&w, |m| {
            m.network.form_error = match m.network.add_host() {
                Ok(()) => String::new(),
                Err(e) => e,
            };
        })
    });
    let w = ui.as_weak();
    ui.on_net_action(move |id| {
        // a revealed password: copy it; otherwise read it (the helper asks for permission if Windows requires it)
        let copy = with(|m| {
            m.network
                .revealed
                .as_ref()
                .filter(|r| *r.0 == *id.as_str())
                .and_then(|r| r.1.clone())
        });
        if let Some(pw) = copy {
            let ok = rwm_win::files::copy_text(&pw).is_ok();
            edit(&w, |m| m.network.copied = ok);
            return;
        }
        let Some((interface, name, router)) = with(|m| {
            m.network
                .wifi_of(&id)
                .map(|(i, n)| (i, n, m.router.clone()))
        }) else {
            return;
        };
        let weak = w.clone();
        std::thread::spawn(move || {
            let r = router
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .wifi_password(&interface, &name);
            let _ = slint::invoke_from_event_loop(move || {
                edit(&weak, |m| match r {
                    Ok(pw) => {
                        m.network.revealed = Some((id.to_string(), pw, std::time::Instant::now()));
                        m.network.copied = false;
                    }
                    Err(e) => {
                        m.tray = (
                            TRAY_ERROR,
                            l!("تعذّر عرض كلمة المرور.", "Couldn't show the password.").into(),
                            e,
                        )
                    }
                });
            });
        });
    });
    let w = ui.as_weak();
    ui.on_profile_action(move |id| edit(&w, |m| m.toggle_profile(&id)));
    let w = ui.as_weak();
    ui.on_reapply_reverted(move || {
        edit(&w, |m| {
            let wanted: Vec<(String, bool)> = m
                .reverted_shown()
                .iter()
                .map(|c| (c.tweak.clone(), true))
                .collect();
            m.stage_wanted(&wanted);
        })
    });
    let w = ui.as_weak();
    ui.on_crash_copy(move || {
        edit(&w, |m| {
            let Some(c) = m.crash.take() else { return };
            let _ = crate::crash::mark_seen(&c.name);
            m.tray = match rwm_win::files::copy_text(&c.text) {
                Ok(()) => (
                    TRAY_INFO,
                    l!("نُسخ التقرير", "Report copied").into(),
                    l!(
                        "الصقه في بلاغ جديد على GitHub، أو أينما تريد. راجعه قبل مشاركته، فقد يذكر اسم ملف.",
                        "Paste it into a new issue on GitHub, or wherever you like. Read it before you share it: it can name a file."
                    )
                    .into(),
                ),
                Err(e) => (TRAY_ERROR, l!("تعذّر نسخ التقرير.", "Couldn't copy the report.").into(), e.to_string()),
            };
        })
    });
    let w = ui.as_weak();
    ui.on_welcome_picked(move |id| {
        with(|m| {
            if let Some(c) = m.welcome.as_mut() {
                c.pick = id.to_string();
            }
        });
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_welcome_restore_now_toggled(move || {
        with(|m| {
            if let Some(c) = m.welcome.as_mut() {
                c.restore_now = !c.restore_now;
            }
        });
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_welcome_restore_before_toggled(move || {
        with(|m| {
            if let Some(c) = m.welcome.as_mut() {
                c.restore_before = !c.restore_before;
            }
        });
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_welcome_start(move || {
        let Some(ui) = w.upgrade() else { return };
        let Some(choice) = with(|m| m.welcome.take()) else { return };
        crate::welcome::mark_done();
        with(|m| {
            m.repairs.set_restore_before_apply(choice.restore_before);
            if !choice.pick.is_empty() {
                let wanted = m.profile_wanted(&choice.pick);
                m.stage_wanted(&wanted);
            }
        });
        render(&ui);
        // asks for administrator permission; the tray says how it went
        if choice.restore_now {
            make_restore_point(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_welcome_skip(move || {
        if with(|m| m.welcome.take()).is_some() {
            crate::welcome::mark_done();
        }
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_crash_dismiss(move || {
        edit(&w, |m| {
            if let Some(c) = m.crash.take() {
                let _ = crate::crash::mark_seen(&c.name);
            }
        })
    });
    let w = ui.as_weak();
    ui.on_dismiss_reverted(move || {
        edit(&w, |m| {
            let keys: Vec<String> = m
                .reverted_shown()
                .iter()
                .map(|c| format!("{}@{}", c.tweak, c.session))
                .collect();
            m.ignored.extend(keys);
            let saved = serde_json::to_vec_pretty(&m.ignored)
                .map_err(|e| e.to_string())
                .and_then(|b| std::fs::write(ignored_path(), b).map_err(|e| e.to_string()));
            if let Err(e) = saved {
                m.tray = (
                    TRAY_ERROR,
                    l!("تعذّر حفظ اختيارك.", "Couldn't save your choice.").into(),
                    e,
                );
            }
        })
    });
    let w = ui.as_weak();
    ui.on_import_profile(move || {
        let Some(ui) = w.upgrade() else { return };
        let owner = window_handle(&ui).unwrap_or(0);
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            let picked = rwm_win::files::pick_file(
                owner,
                l!("اختر ملف التعريف", "Choose a profile"),
                (
                    l!(
                        "ملفات تعريف Rust Windows Manager",
                        "Rust Windows Manager profiles"
                    ),
                    "*.toml",
                ),
            );
            let _ = slint::invoke_from_event_loop(move || {
                let Some(path) = picked else { return };
                let read = std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|t| rwm_tweaks::ProfileFile::parse(&t));
                match read {
                    Err(e) => edit(&weak, |m| {
                        m.tray = (
                            TRAY_ERROR,
                            l!("لم يُستورد الملف.", "The file wasn't imported.").into(),
                            e,
                        )
                    }),
                    Ok(f) => {
                        if let Some(ui) = weak.upgrade() {
                            import_settings(&ui, path, f);
                        }
                    }
                }
            });
        });
    });
    let w = ui.as_weak();
    ui.on_export_profile(move || {
        let Some(ui) = w.upgrade() else { return };
        let owner = window_handle(&ui).unwrap_or(0);
        let (file, saved) = with(|m| (m.own_profile(), m.modes.saved.clone()));
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            let mut file = file;
            crate::setupfile::gather(&mut file, &saved);
            let n = file.on.len() + file.extras();
            let picked = if n == 0 {
                None
            } else {
                rwm_win::files::pick_save(
                    owner,
                    l!("احفظ إعداداتك", "Save your settings"),
                    (l!("ملفات تعريف Rust Windows Manager", "Rust Windows Manager profiles"), "*.toml"),
                    l!("إعداداتي.toml", "My settings.toml"),
                )
            };
            let saved = picked.map(|path| std::fs::write(&path, file.to_toml()));
            let _ = slint::invoke_from_event_loop(move || {
                edit(&weak, |m| {
                    m.tray = match saved {
                        _ if n == 0 => (TRAY_INFO, l!("لا إعدادات مغيّرة لتصديرها.", "There are no changed settings to export.").into(), String::new()),
                        None => return,
                        Some(Ok(())) => (
                            TRAY_DONE,
                            lf!("حُفظ {} في ملف", "Saved {} to a file", crate::lang::count(n, ["إعداد واحد", "إعدادان", "إعدادات", "إعدادًا"], ["setting", "settings"])),
                            l!(
                                "فيه التعديلات وما غيّرته في الصفحات الأخرى. استورده على أي جهاز بعد تثبيت Windows من جديد، من «ملفات تعريف جاهزة» في الرئيسية.",
                                "It has your tweaks and what you changed on the other pages. Import it on any PC after you reinstall Windows, from “Ready-made profiles” on Home."
                            )
                            .into(),
                        ),
                        Some(Err(e)) => (TRAY_ERROR, l!("لم يُحفظ الملف.", "The file wasn't saved.").into(), e.to_string()),
                    };
                });
            });
        });
    });
    let w = ui.as_weak();
    ui.on_pick_prot_tab(move |t| {
        edit(&w, |m| {
            if m.protect.tab != t {
                m.protect.tab = t;
                m.protect.input.clear();
                m.protect.form_error.clear();
            }
        })
    });
    let w = ui.as_weak();
    ui.on_toggle_prot(move |id| {
        edit(&w, |m| {
            let (kind, rest) = id.split_once(':').unwrap_or(("", ""));
            match kind {
                "t" => {
                    if let Some(t) = rwm_win::traces::Trace::from_id(rest) {
                        m.protect.toggle_open(t);
                    }
                }
                "k" => m.toggle(rest),
                "b" => m.protect.toggle_block(rest),
                "d" => {
                    if let Some(l) = rest.chars().next() {
                        m.protect.toggle_drive(l, false);
                    }
                }
                "s" => m.protect.toggle_page(rest),
                _ => {}
            }
        })
    });
    let w = ui.as_weak();
    ui.on_prot_action(move |id| {
        let Some(ui) = w.upgrade() else { return };
        let (kind, rest) = id.split_once(':').unwrap_or(("", ""));
        match kind {
            "t" => {
                let Some(t) = rwm_win::traces::Trace::from_id(rest) else {
                    return;
                };
                let (title, body) = with(|m| m.protect.clear_prompt(&[t]));
                ask(
                    &ui,
                    Pending::ClearTraces(vec![t]),
                    title,
                    body,
                    l!("امسح", "Clear"),
                );
            }
            "d" => {
                if let Some(l) = rest.chars().next() {
                    edit(&w, |m| m.protect.toggle_drive(l, true));
                }
            }
            "l" => {
                if let Some((pid, name)) = rest
                    .parse::<u32>()
                    .ok()
                    .and_then(|p| with(|m| m.protect.locker(p)))
                {
                    ui.invoke_end_process(pid as i32, name.into());
                }
            }
            _ => {}
        }
    });
    let w = ui.as_weak();
    ui.on_prot_clear_all(move || {
        let Some(ui) = w.upgrade() else { return };
        let list = with(|m| m.protect.traces_present());
        if list.is_empty() || with(|m| m.busy) {
            return;
        }
        let (title, body) = with(|m| m.protect.clear_prompt(&list));
        ask(
            &ui,
            Pending::ClearTraces(list),
            title,
            body,
            l!("امسح الكل", "Clear all"),
        );
    });
    let w = ui.as_weak();
    ui.on_prot_input_edited(move |t| {
        with(|m| {
            m.protect.input = t.to_string();
            m.protect.form_error.clear();
        });
        if let Some(ui) = w.upgrade() {
            ui.set_prot_error("".into());
        }
    });
    let w = ui.as_weak();
    ui.on_prot_submit(move || {
        let Some(ui) = w.upgrade() else { return };
        let tab = with(|m| m.protect.tab);
        if tab == crate::protect::TAB_UNLOCK {
            let input = with(|m| m.protect.input.trim().trim_matches('"').to_string());
            if input.is_empty() || with(|m| m.protect.scanning) {
                return;
            }
            scan_locks(&ui, std::path::PathBuf::from(input));
            render(&ui);
            return;
        }
        edit(&w, |m| {
            m.protect.form_error = match m.protect.add_block() {
                Ok(()) => String::new(),
                Err(e) => e,
            };
        })
    });
    let w = ui.as_weak();
    ui.on_prot_pick(move |folder| {
        let Some(ui) = w.upgrade() else { return };
        let owner = window_handle(&ui).unwrap_or(0);
        let tab = with(|m| m.protect.tab);
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            let picked = if tab == crate::protect::TAB_UNLOCK {
                rwm_win::files::pick_path(
                    owner,
                    if folder {
                        l!("اختر المجلد", "Choose the folder")
                    } else {
                        l!("اختر الملف", "Choose the file")
                    },
                    folder,
                )
            } else {
                rwm_win::files::pick_program(
                    owner,
                    l!(
                        "اختر البرنامج الذي تريد منعه",
                        "Choose the program to block"
                    ),
                )
            };
            let _ = slint::invoke_from_event_loop(move || {
                let Some(path) = picked else { return };
                let Some(ui) = weak.upgrade() else { return };
                if tab == crate::protect::TAB_UNLOCK {
                    with(|m| m.protect.input = path.to_string_lossy().into_owned());
                    scan_locks(&ui, path);
                    render(&ui);
                } else {
                    edit(&weak, |m| {
                        m.protect.input = path.to_string_lossy().into_owned();
                        m.protect.form_error = match m.protect.add_block() {
                            Ok(()) => String::new(),
                            Err(e) => e,
                        };
                    });
                }
            });
        });
    });
    let w = ui.as_weak();
    ui.on_errors_only_changed(move |on| edit(&w, |m| m.tools.errors_only = on));
    let w = ui.as_weak();
    ui.on_pick_log(move |log| {
        edit(&w, |m| {
            if m.tools.event_log != log {
                m.tools.event_log = log;
                m.tools.events = None;
            }
        });
        if let Some(ui) = w.upgrade() {
            ensure_loaded(&ui);
        }
    });
    // Ask before an action that cannot be undone.
    fn ask(ui: &AppWindow, pending: Pending, title: String, body: String, action: &str) {
        with(|m| {
            m.cleaner.pending = Some(pending);
            m.tools.confirm = None;
        });
        ui.set_confirm_title(title.into());
        ui.set_confirm_body(body.into());
        ui.set_confirm_action(action.into());
        ui.set_show_confirm(true);
    }
    let w = ui.as_weak();
    ui.on_pick_dup_place(move |p| {
        edit(&w, |m| {
            if m.cleaner.dup_scan.is_none() && m.cleaner.dup_where != p.as_str() {
                m.cleaner.dup_where = p.to_string();
                m.cleaner.dups = None;
            }
        })
    });
    let w = ui.as_weak();
    ui.on_find_dups(move || {
        if let Some(ui) = w.upgrade() {
            find_dups(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_cancel_dups(move || {
        edit(&w, |m| {
            if let Some(p) = m.cleaner.dup_scan.take() {
                p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        })
    });
    let w = ui.as_weak();
    ui.on_keep_copy(move |key| edit(&w, |m| m.cleaner.keep(&key)));
    ui.on_dup_show(move |key| {
        if let Some(p) = with(|m| m.cleaner.dup_path(&key)) {
            let _ = rwm_win::files::show_in_explorer(&p);
        }
    });
    let w = ui.as_weak();
    ui.on_dedupe(move || {
        let Some(ui) = w.upgrade() else { return };
        let (paths, bytes) = with(|m| (m.cleaner.extra_copies(), m.cleaner.extra_bytes()));
        if paths.is_empty() {
            return;
        }
        let n = paths.len();
        ask(
            &ui,
            Pending::Dedupe(paths),
            lf!("نقل {} إلى سلة المحذوفات؟", "Move {} to the Recycle Bin?", crate::lang::count(n, ["نسخة واحدة", "نسختين", "نسخ", "نسخة"], ["copy", "copies"])),
            lf!(
                "تبقى من كل ملف النسخة التي اخترتها، وتُنقل الأخرى. حجمها {}، وتتحرّر المساحة حين تُفرغ سلة المحذوفات. ويمكنك استرجاع أي نسخة منها.",
                "The copy you chose of each file stays, and the others are moved. They take up {}, which is freed when you empty the Recycle Bin. You can restore any of them.",
                crate::manage::size_ar(bytes)
            ),
            l!("نقل إلى سلة المحذوفات", "Move to Recycle Bin"),
        );
    });
    let w = ui.as_weak();
    ui.on_analyze_sxs(move || {
        if let Some(ui) = w.upgrade() {
            component_store(&ui, false);
        }
    });
    let w = ui.as_weak();
    ui.on_clean_sxs(move || {
        let Some(ui) = w.upgrade() else { return };
        ask(
            &ui,
            Pending::CleanComponentStore,
            l!("تنظيف مخزن مكونات Windows؟", "Clean up the Windows component store?").into(),
            l!(
                "يحذف DISM النسخ القديمة من مكونات Windows التي حلّت محلها تحديثات أحدث. تبقى التحديثات المثبّتة قابلة للإزالة. قد يستغرق ذلك من دقائق إلى نصف ساعة، فلا تُطفئ الجهاز أثناءه.",
                "DISM deletes old versions of Windows components that newer updates have replaced. Installed updates can still be uninstalled. This can take from a few minutes to half an hour, so don't turn off your PC while it runs."
            )
            .into(),
            l!("نظّف", "Clean up"),
        );
    });
    let w = ui.as_weak();
    ui.on_set_apps_tab(move |t| {
        let Some(ui) = w.upgrade() else { return };
        with(|m| m.programs.tab = t);
        if t == 2 && with(|m| m.upgrades.list.is_none()) {
            load_upgrades(&ui);
        }
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_upd_refresh(move || {
        if let Some(ui) = w.upgrade() {
            load_upgrades(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_upd_one(move |id| {
        if let Some(ui) = w.upgrade() {
            run_upgrades(&ui, vec![id.to_string()]);
        }
    });
    let w = ui.as_weak();
    ui.on_upd_all(move || {
        if let Some(ui) = w.upgrade() {
            let ids = with(|m| m.upgrades.all_ids());
            run_upgrades(&ui, ids);
        }
    });
    ui.on_get_app_installer(|| {
        let _ = rwm_win::files::open_settings(rwm_win::files::APP_INSTALLER);
    });
    let w = ui.as_weak();
    ui.on_uninstall_app(move |id| {
        let Some(ui) = w.upgrade() else { return };
        let Some(app) = with(|m| m.programs.apps.iter().flatten().find(|a| a.id() == id.as_str()).cloned()) else { return };
        ask(
            &ui,
            Pending::Uninstall(id.to_string()),
            lf!("إزالة «{}»؟", "Uninstall “{}”?", app.name),
            l!(
                "سيفتح برنامج الإزالة الخاص به، وقد يطلب Windows إذن المسؤول. أكمل خطواته، وبعدها نبحث عن المجلدات التي تركها خلفه.",
                "Its own uninstaller opens, and Windows may ask for administrator permission. Finish its steps, and then we look for the folders it left behind."
            )
            .into(),
            l!("إزالة", "Uninstall"),
        );
    });
    let w = ui.as_weak();
    ui.on_remove_store_app(move |full| {
        let Some(ui) = w.upgrade() else { return };
        let Some(app) = with(|m| m.programs.store.iter().flatten().find(|a| a.full_name == full.as_str()).cloned()) else { return };
        if !app.removable {
            return;
        }
        ask(
            &ui,
            Pending::RemoveStoreApp { full_name: app.full_name.clone(), name: app.display.clone() },
            lf!("إزالة «{}»؟", "Uninstall “{}”?", app.display),
            l!(
                "يُزال لهذا المستخدم مع بياناته. يمكنك تثبيته من جديد من Microsoft Store متى شئت.",
                "It's removed for this user, along with its data. You can install it again from Microsoft Store at any time."
            )
            .into(),
            l!("إزالة", "Uninstall"),
        );
    });
    let w = ui.as_weak();
    ui.on_finish_removal(move || {
        edit(&w, |m| {
            if let Some(r) = &m.programs.removing {
                r.stop.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        })
    });
    let w = ui.as_weak();
    ui.on_toggle_leftover(move |i| {
        edit(&w, |m| {
            if let Some((_, l)) = &mut m.programs.leftovers
                && let Some(x) = l.get_mut(i as usize)
            {
                x.1 = !x.1;
            }
        })
    });
    let w = ui.as_weak();
    ui.on_skip_leftovers(move || edit(&w, |m| m.programs.leftovers = None));
    let w = ui.as_weak();
    ui.on_recycle_leftovers(move || {
        let Some(ui) = w.upgrade() else { return };
        recycle_leftovers(&ui);
    });
    let w = ui.as_weak();
    ui.on_toggle_junk(move |id| edit(&w, |m| m.cleaner.toggle(&id)));
    let w = ui.as_weak();
    ui.on_measure_junk(move || {
        if let Some(ui) = w.upgrade() {
            measure_junk(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_clean_junk(move || {
        if let Some(ui) = w.upgrade() {
            prompt_clean(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_start_scan(move || {
        let Some(ui) = w.upgrade() else { return };
        with(|m| {
            m.scan.at = Some(crate::update::now());
            m.tools.startup = rwm_win::startup::list();
            m.cleaner.drives = rwm_win::hardware::disks();
            m.health.disks = None;
        });
        probe_checkup(&ui);
        measure_junk(&ui);
        load_disks(&ui);
        load_devices(&ui, true);
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_scan_action(move |key| {
        let Some(ui) = w.upgrade() else { return };
        match key.as_str() {
            "security" => ui.invoke_select_page("checkup".into()),
            "junk" => prompt_clean(&ui),
            "startup" => ui.invoke_select_page("startup".into()),
            "disk" => ui.invoke_select_page("disk".into()),
            "health" => ui.invoke_select_page("health".into()),
            "devices" => ui.invoke_select_page("devices".into()),
            "reverted" => ui.invoke_reapply_reverted(),
            _ => {}
        }
    });
    let w = ui.as_weak();
    ui.on_scan_fix_all(move || {
        let Some(ui) = w.upgrade() else { return };
        // settings and startup entries are staged for review; deleting files asks first
        let clean = with(|m| {
            if m.busy || m.cleaner.cleaning {
                return false;
            }
            let state = |id: &str| m.states.get(id).copied();
            for (id, on) in m.checkup.fix_all(&state) {
                m.staged.insert(id.to_string(), on);
            }
            let wanted: Vec<(String, bool)> = m
                .reverted_shown()
                .iter()
                .map(|c| (c.tweak.clone(), true))
                .collect();
            m.stage_wanted(&wanted);
            let broken: Vec<String> = m.scan_broken_startup().map(|e| e.id()).collect();
            for id in broken {
                m.tools.staged_startup.insert(id, false);
            }
            m.scan_found()
                .junk
                .is_some_and(|b| b >= crate::scan::JUNK_WORTH)
        });
        if clean {
            prompt_clean(&ui);
        }
        render(&ui);
    });
    let w = ui.as_weak();
    ui.on_pick_drive(move |d| {
        edit(&w, |m| {
            if m.cleaner.scanning.is_none() && m.cleaner.drive != d.as_str() {
                m.cleaner.drive = d.to_string();
                m.cleaner.tree = None;
                m.cleaner.dir = 0;
            }
        })
    });
    let w = ui.as_weak();
    ui.on_scan_disk(move || {
        if let Some(ui) = w.upgrade() {
            scan_disk(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_cancel_scan(move || {
        edit(&w, |m| {
            if let Some(p) = m.cleaner.scanning.take() {
                p.cancel.store(true, std::sync::atomic::Ordering::Relaxed);
            }
        })
    });
    let w = ui.as_weak();
    ui.on_open_dir(move |id| edit(&w, |m| m.cleaner.open_dir(id)));
    let w = ui.as_weak();
    ui.on_disk_open(move |key| {
        if let Some(id) = key.strip_prefix("d:").and_then(|d| d.parse::<i32>().ok()) {
            edit(&w, |m| m.cleaner.open_dir(id));
        }
    });
    let w = ui.as_weak();
    ui.on_set_disk_mode(move |mode| edit(&w, |m| m.cleaner.mode = mode));
    let w = ui.as_weak();
    ui.on_disk_show(move |key| {
        let target = with(|m| m.cleaner.resolve(&key));
        if let Some((path, name)) = target
            && rwm_win::files::show_in_explorer(&path).is_err()
        {
            edit(&w, |m| {
                m.tray = (
                    TRAY_ERROR,
                    lf!(
                        "تعذّر فتح موقع «{name}»",
                        "Couldn't open the location of “{name}”"
                    ),
                    String::new(),
                )
            });
        }
    });
    let w = ui.as_weak();
    ui.on_disk_delete(move |key| {
        let Some(ui) = w.upgrade() else { return };
        let prompt = with(|m| {
            let (path, name) = m.cleaner.resolve(&key)?;
            if rwm_win::files::is_protected(&path) || m.busy {
                return None;
            }
            let size = m.cleaner.size_of(&key);
            m.cleaner.pending = Some(Pending::Recycle { key: key.to_string(), path, name: name.clone() });
            m.tools.confirm = None;
            Some((name, size))
        });
        if let Some((name, size)) = prompt {
            ui.set_confirm_title(lf!("نقل «{name}» إلى سلة المحذوفات؟", "Move “{name}” to the Recycle Bin?").into());
            ui.set_confirm_body(
                lf!(
                    "الحجم {}. يمكنك استرجاعه من سلة المحذوفات ما لم تفرغها. وإن كان أكبر من سعة السلة فسيسألك Windows قبل حذفه نهائيًا.",
                    "Size: {}. You can restore it from the Recycle Bin until you empty it. If it's too big for the Recycle Bin, Windows asks you before deleting it permanently.",
                    crate::manage::size_ar(size)
                )
                .into(),
            );
            ui.set_confirm_action(l!("نقل إلى سلة المحذوفات", "Move to Recycle Bin").into());
            ui.set_show_confirm(true);
        }
    });
    let w = ui.as_weak();
    ui.on_sort_procs(move |s| edit(&w, |m| m.tools.proc_sort = s));
    let w = ui.as_weak();
    ui.on_page_query(move |q| edit(&w, |m| m.tools.query = q.to_string()));

    let w = ui.as_weak();
    ui.on_end_process(move |pid, name| {
        let Some(ui) = w.upgrade() else { return };
        with(|m| {
            m.tools.confirm = Some((pid as u32, name.to_string()));
            m.cleaner.pending = None;
        });
        ui.set_confirm_title(lf!("إنهاء «{name}»؟", "End “{name}”?").into());
        ui.set_confirm_body(
            lf!(
                "ستُغلق العملية فورًا (المعرّف {pid}). يضيع أي عمل غير محفوظ فيها، ولا يمكن التراجع عن ذلك.",
                "The process closes right away (ID {pid}). Any unsaved work in it is lost, and this can't be undone."
            )
            .into(),
        );
        ui.set_confirm_action(l!("إنهاء العملية", "End process").into());
        ui.set_show_confirm(true);
    });
    let w = ui.as_weak();
    ui.on_confirm_accepted(move || {
        let Some(ui) = w.upgrade() else { return };
        if let Some(p) = with(|m| m.cleaner.pending.take()) {
            match p {
                Pending::Clean(kinds) => clean_junk(&ui, kinds),
                Pending::Recycle { key, path, name } => recycle(&ui, key, path, name),
                Pending::Dedupe(paths) => dedupe(&ui, paths),
                Pending::CleanComponentStore => component_store(&ui, true),
                Pending::Uninstall(id) => uninstall(&ui, &id),
                Pending::RemoveStoreApp { full_name, name } => remove_store_app(&ui, full_name, name),
                Pending::ClearTraces(list) => clear_traces(&ui, list),
                Pending::Repair(r) => run_repair(&ui, r),
            }
            return;
        }
        with(|m| {
            let Some((pid, name)) = m.tools.confirm.take() else { return };
            m.tray = match rwm_win::procs::terminate(pid) {
                Ok(()) => (TRAY_DONE, lf!("تم إنهاء «{name}»", "Ended “{name}”"), String::new()),
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => (
                    TRAY_ERROR,
                    lf!("تعذّر إنهاء «{name}»", "Couldn't end “{name}”"),
                    l!(
                        "تعمل هذه العملية بصلاحيات أعلى. شغّل البرنامج كمسؤول لإنهائها.",
                        "This process runs with higher permissions. Run the app as administrator to end it."
                    )
                    .into(),
                ),
                Err(e) if e.raw_os_error() == Some(87) => (TRAY_INFO, lf!("«{name}» انتهت بالفعل", "“{name}” had already ended"), String::new()),
                Err(e) => (TRAY_ERROR, lf!("تعذّر إنهاء «{name}»", "Couldn't end “{name}”"), e.to_string()),
            };
            std::thread::sleep(std::time::Duration::from_millis(150));
            m.tools.tick();
        });
        // the Protection page shows who uses a file: look again now one has ended
        if let Some(path) = with(|m| (m.page == "protect").then(|| m.protect.unlock.as_ref().map(|u| u.path.clone())).flatten()) {
            scan_locks(&ui, path);
        }
        render(&ui);
    });

    PROCS.with(|p| ui.set_procs(ModelRc::from(p.clone())));
    SERVICES.with(|s| ui.set_services(ModelRc::from(s.clone())));
    TASKS.with(|s| ui.set_tasks(ModelRc::from(s.clone())));
    MENUS.with(|s| ui.set_menus(ModelRc::from(s.clone())));
    CUSTOM.with(|s| ui.set_custom_items(ModelRc::from(s.clone())));
    NET.with(|s| ui.set_net_items(ModelRc::from(s.clone())));
    NET_LIST.with(|s| ui.set_net_list(ModelRc::from(s.clone())));
    CONNS.with(|s| ui.set_conns(ModelRc::from(s.clone())));
    PROT.with(|s| ui.set_prot_list(ModelRc::from(s.clone())));
    DISK.with(|s| ui.set_disk_items(ModelRc::from(s.clone())));
    EVENTS.with(|s| ui.set_events(ModelRc::from(s.clone())));
    let w = ui.as_weak();
    DUPS.with(|s| ui.set_dups(ModelRc::from(s.clone())));
    APPS.with(|s| ui.set_apps(ModelRc::from(s.clone())));
    CHECKS.with(|s| ui.set_check_items(ModelRc::from(s.clone())));
    TICKER.with(|t| {
        t.start(
            slint::TimerMode::Repeated,
            std::time::Duration::from_millis(1500),
            move || {
                let Some(ui) = w.upgrade() else { return };
                with(|m| {
                    let view = view_of(&m.page, !m.query.trim().is_empty());
                    if view == 15 {
                        m.network.tick();
                        render_live(&ui, m);
                        return;
                    }
                    if matches!(view, 3 | 4)
                        || (view == 10 && m.cleaner.scanning.is_some())
                        || (view == 11 && m.cleaner.dup_scan.is_some())
                    {
                        m.tools.tick();
                        render_live(&ui, m);
                    }
                });
            },
        );
    });
    let w = ui.as_weak();
    ui.on_toggle(move |id| {
        with(|m| {
            if !m.busy {
                if m.tray.0 != TRAY_BUSY {
                    m.tray = (TRAY_HIDDEN, String::new(), String::new());
                }
                m.toggle(&id);
            }
        });
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_search(move |q| {
        with(|m| m.query = q.to_string());
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_review(move || {
        let Some(ui) = w.upgrade() else { return };
        let preview = with(|m| match m.staged_changes() {
            Ok(changes) => changes
                .iter()
                .filter(|c| m.engine.catalog.get(&c.tweak).is_some())
                .map(|c| PreviewItem {
                    title: m
                        .engine
                        .catalog
                        .get(&c.tweak)
                        .map(|t| crate::lang::pick(&t.title).to_string())
                        .unwrap_or_default()
                        .into(),
                    target: c.target.to_string().into(),
                    before: if c.before.is_none() {
                        l!("غير موجودة", "Not set").into()
                    } else {
                        show(&c.before).into()
                    },
                    after: if c.after.is_none() {
                        l!("حذف القيمة", "Delete the value").into()
                    } else {
                        show(&c.after).into()
                    },
                })
                .chain(
                    m.tools
                        .preview()
                        .into_iter()
                        .chain(m.menus.preview())
                        .chain(m.custom.preview())
                        .chain(m.network.preview())
                        .chain(m.protect.preview())
                        .map(|(title, target, before, after)| PreviewItem {
                            title: title.into(),
                            target: target.into(),
                            before: before.into(),
                            after: after.into(),
                        }),
                )
                .collect::<Vec<_>>(),
            Err(_) => Vec::new(),
        });
        ui.set_preview(ModelRc::new(VecModel::from(preview)));
        ui.set_show_preview(true);
    });
    let w = ui.as_weak();
    ui.on_apply(move || {
        let Some(ui) = w.upgrade() else { return };
        let job = with(|m| {
            if m.busy || m.staged_total() == 0 {
                return None;
            }
            if let Some(r) = m.repairs.running.filter(|_| m.repairs.holds_router()) {
                m.tray = (
                    TRAY_INFO,
                    l!("التطبيق ينتظر انتهاء الإصلاح", "Applying waits for the repair to finish").into(),
                    lf!("يعمل «{}» الآن بإذن المسؤول. طبّق بعد أن ينتهي.", "“{}” is running with administrator permission now. Apply once it finishes.", crate::repair::title(r)),
                );
                return None;
            }
            if m.repairs.restoring {
                return None;
            }
            match m.staged_changes() {
                Ok(changes) if changes.is_empty() => {
                    m.clear_staged();
                    None
                }
                Ok(changes) => {
                    let mut effects: Vec<Effect> = m.staged.keys().filter_map(|id| m.engine.catalog.get(id).map(|t| t.effect)).collect();
                    if !m.tools.staged_startup.is_empty() {
                        effects.push(Effect::Signout);
                    }
                    if !m.tools.staged_services.is_empty() {
                        effects.push(Effect::NextBoot);
                    }
                    if !m.menus.staged.is_empty() || !m.custom.staged.is_empty() || m.protect.touches_explorer() {
                        effects.push(Effect::Explorer);
                    }
                    let restore = m.repairs.saved.restore_before_apply && m.staged_needs_admin();
                    Some(Job::Apply { label: m.staged_label(), changes, effects, restore })
                }
                Err(e) => {
                    m.tray = (TRAY_ERROR, l!("تعذّرت قراءة الإعدادات الحالية.", "Couldn't read the current settings.").into(), e);
                    None
                }
            }
        });
        match job {
            Some(job) => run_job(&ui, job),
            None => render(&ui),
        }
    });
    let w = ui.as_weak();
    ui.on_discard(move || {
        with(|m| m.clear_staged());
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });
    let w = ui.as_weak();
    ui.on_undo_last(move || {
        let Some(ui) = w.upgrade() else { return };
        if let Some(id) = with(|m| if m.busy { None } else { m.last_session.clone() }) {
            run_job(&ui, Job::Undo { session: id });
        }
    });
    let w = ui.as_weak();
    ui.on_undo_session(move |id| {
        let Some(ui) = w.upgrade() else { return };
        if !with(|m| m.busy) {
            run_job(
                &ui,
                Job::Undo {
                    session: id.to_string(),
                },
            );
        }
    });
    let w = ui.as_weak();
    ui.on_dismiss_tray(move || {
        with(|m| m.tray = (TRAY_HIDDEN, String::new(), String::new()));
        if let Some(ui) = w.upgrade() {
            render(&ui);
        }
    });

    render(&ui);
    Some(ui)
}

/// What the right-click window is doing.
#[derive(Clone, Copy, PartialEq)]
enum PinStep {
    /// Choose a PIN, then lock.
    NewPin,
    /// Lock (no PIN needed).
    Confirm,
    /// Type the PIN to open.
    Open,
    /// A new PIN after Windows Hello or an administrator confirmed it's the owner.
    AfterForgot,
    /// This can't be locked: say why.
    Refused,
}

struct PinFlow {
    path: std::path::PathBuf,
    name: String,
    step: PinStep,
    strong: bool,
    hide: bool,
    error: String,
    attempt: i32,
    busy: bool,
    refusal: String,
    router: Arc<Mutex<Router>>,
}

fn pin_render(win: &PinWindow, f: &PinFlow) {
    let name = if crate::lang::en() { f.name.clone() } else { format!("\u{2068}{}\u{2069}", f.name) };
    let strong_note = l!("هذا قفل قوي: بعد الرمز يطلب Windows إذن المسؤول.", "This is a strong lock: after the PIN, Windows asks for administrator permission.");
    let (heading, body, mode, action) = match f.step {
        PinStep::NewPin => (
            lf!("اقفل «{}»", "Lock “{}”", name),
            l!("اختر أولًا رمزًا من 4 إلى 8 أرقام. ستكتبه كل مرة تفتح فيها شيئًا مقفلًا.", "First choose a PIN of 4 to 8 digits. You'll type it each time you open something locked.").to_string(),
            1,
            l!("احفظ واقفل", "Save and lock"),
        ),
        PinStep::Confirm => (
            lf!("اقفل «{}»", "Lock “{}”", name),
            l!("لن يفتحه أحد حتى يُكتب الرمز. ملفاتك لا تتغيّر ولا تُشفَّر.", "No one opens it until the PIN is typed. Your files aren't changed or encrypted.").to_string(),
            2,
            l!("اقفل", "Lock"),
        ),
        PinStep::Open => (lf!("افتح «{}»", "Open “{}”", name), if f.strong { strong_note.to_string() } else { String::new() }, 0, l!("افتح", "Open")),
        PinStep::AfterForgot => (
            l!("اختر رمزًا جديدًا", "Choose a new PIN").to_string(),
            l!("من 4 إلى 8 أرقام. يبقى ما هو مقفل مقفلًا، ويُفتح بالرمز الجديد.", "4 to 8 digits. What's locked stays locked, and opens with the new PIN.").to_string(),
            1,
            l!("احفظ الرمز", "Save PIN"),
        ),
        PinStep::Refused => (lf!("لا يمكن قفل «{}»", "“{}” can't be locked", name), f.refusal.clone(), 2, l!("حسنًا", "OK")),
    };
    win.set_heading(heading.into());
    win.set_body(body.into());
    win.set_mode(mode);
    win.set_action(action.into());
    win.set_forgot(if f.step == PinStep::Open { l!("نسيت الرمز؟", "Forgot your PIN?") } else { "" }.into());
    win.set_options(matches!(f.step, PinStep::NewPin | PinStep::Confirm));
    win.set_strong(f.strong);
    win.set_hidden_too(f.hide);
    win.set_error(f.error.clone().into());
    win.set_busy(f.busy);
    win.set_attempt(f.attempt);
}

/// `rwm.exe pin-lock <path>`: the window of the right-click command "Lock or open with PIN".
pub fn pin_lock(arg: Option<&str>) -> ExitCode {
    use crate::pinlock::PinCheck;
    let Some(arg) = arg.filter(|a| !a.is_empty()) else { return ExitCode::FAILURE };
    let path = std::path::PathBuf::from(arg);
    let Ok(win) = PinWindow::new() else { return ExitCode::FAILURE };
    win.global::<L>().set_en(crate::lang::en());
    win.global::<Theme>().set_icon_font(rwm_win::system::icon_font().into());
    if let Some((light, dark)) = accent_pair() {
        win.global::<Theme>().set_accent_light(light);
        win.global::<Theme>().set_accent_dark(dark);
    }
    let mut s = crate::pinlock::load();
    let _ = crate::pinlock::refresh(&mut s);
    let listed = s.find(&path.to_string_lossy()).map(|i| s.items[i].clone());
    let name = path.file_name().map_or_else(|| arg.to_string(), |n| n.to_string_lossy().into_owned());
    let mut flow = PinFlow {
        path: path.clone(),
        name,
        step: PinStep::Confirm,
        strong: false,
        hide: false,
        error: String::new(),
        attempt: 0,
        busy: false,
        refusal: String::new(),
        router: Arc::new(Mutex::new(Router::new())),
    };
    match &listed {
        Some(item) if item.locked => {
            flow.step = PinStep::Open;
            flow.strong = item.strong;
        }
        Some(item) => {
            flow.strong = item.strong;
            flow.hide = item.hidden;
        }
        None => {}
    }
    if flow.step != PinStep::Open {
        if let Some(why) = crate::pinlock::why_not(&s, &path) {
            flow.step = PinStep::Refused;
            flow.refusal = why;
        } else if s.pin.is_none() {
            flow.step = PinStep::NewPin;
        }
    }
    pin_render(&win, &flow);
    let flow = Arc::new(Mutex::new(flow));

    let f = flow.clone();
    let w = win.as_weak();
    win.on_toggle_option(move |i| {
        let Some(win) = w.upgrade() else { return };
        let mut f = f.lock().unwrap_or_else(|p| p.into_inner());
        if i == 0 {
            f.strong = !f.strong;
        } else {
            f.hide = !f.hide;
        }
        pin_render(&win, &f);
    });
    win.on_cancel(|| {
        let _ = slint::quit_event_loop();
    });
    let f = flow.clone();
    let w = win.as_weak();
    win.on_forgot_pin(move || {
        let Some(win) = w.upgrade() else { return };
        let window = window_handle(&win).unwrap_or(0);
        {
            let mut g = f.lock().unwrap_or_else(|p| p.into_inner());
            if g.busy {
                return;
            }
            g.busy = true;
            g.error.clear();
            pin_render(&win, &g);
        }
        let (f, w) = (f.clone(), w.clone());
        std::thread::spawn(move || {
            let r = crate::pinlock::confirm_owner(window);
            let _ = slint::invoke_from_event_loop(move || {
                let Some(win) = w.upgrade() else { return };
                let mut g = f.lock().unwrap_or_else(|p| p.into_inner());
                g.busy = false;
                match r {
                    Ok(()) => {
                        g.step = PinStep::AfterForgot;
                        g.attempt += 1;
                    }
                    Err(e) => g.error = e,
                }
                pin_render(&win, &g);
            });
        });
    });
    let f = flow.clone();
    let w = win.as_weak();
    win.on_submit(move |a, b| {
        let Some(win) = w.upgrade() else { return };
        let (step, path, strong, hide, router) = {
            let mut g = f.lock().unwrap_or_else(|p| p.into_inner());
            if g.busy {
                return;
            }
            if g.step == PinStep::Refused {
                let _ = slint::quit_event_loop();
                return;
            }
            g.busy = true;
            g.error.clear();
            pin_render(&win, &g);
            (g.step, g.path.clone(), g.strong, g.hide, g.router.clone())
        };
        let (a, b) = (a.to_string(), b.to_string());
        let (f, w) = (f.clone(), w.clone());
        std::thread::spawn(move || {
            // Ok(None): finished, close; Ok(Some(step)): go on; Err: say why, stay
            let r: Result<Option<PinStep>, (String, bool)> = (|| {
                let mut router = router.lock().unwrap_or_else(|p| p.into_inner());
                match step {
                    PinStep::NewPin => {
                        crate::pinlock::set_pin(&a, &b).map_err(|e| (e, true))?;
                        crate::pinlock::lock(&mut router, &path, strong, hide).map_err(|e| (e, false))?;
                        Ok(None)
                    }
                    PinStep::AfterForgot => {
                        crate::pinlock::set_pin(&a, &b).map_err(|e| (e, true))?;
                        Ok(Some(PinStep::Open))
                    }
                    PinStep::Confirm => {
                        crate::pinlock::lock(&mut router, &path, strong, hide).map_err(|e| (e, false))?;
                        Ok(None)
                    }
                    PinStep::Open => match crate::pinlock::check_pin(&a) {
                        PinCheck::Right => {
                            crate::pinlock::open(&mut router, &path.to_string_lossy()).map_err(|e| (e, false))?;
                            Ok(None)
                        }
                        other => Err((crate::pinlock::pin_error(&other), true)),
                    },
                    PinStep::Refused => Ok(None),
                }
            })();
            let _ = slint::invoke_from_event_loop(move || {
                let Some(win) = w.upgrade() else { return };
                let mut g = f.lock().unwrap_or_else(|p| p.into_inner());
                g.busy = false;
                match r {
                    Ok(None) => {
                        let _ = slint::quit_event_loop();
                        return;
                    }
                    Ok(Some(next)) => {
                        g.step = next;
                        g.attempt += 1;
                    }
                    Err((e, clear)) => {
                        g.error = e;
                        if clear {
                            g.attempt += 1;
                        }
                    }
                }
                pin_render(&win, &g);
            });
        });
    });
    let _ = win.show();
    let _ = slint::run_event_loop_until_quit();
    let _ = win.hide();
    ExitCode::SUCCESS
}

pub fn run() -> ExitCode {
    crate::update::tidy();
    crate::install::refresh();
    let Some(ui) = build() else {
        return ExitCode::FAILURE;
    };
    fit_to_screen(&ui);
    if ui.show().is_err() {
        return ExitCode::FAILURE;
    }
    if with(|m| m.updates.settings.due(crate::update::now())) {
        check_update(&ui, false);
    }
    // read-only: the Home card shows the result
    probe_checkup(&ui);
    follow_contrast(&ui);
    style_title_bar(&ui, ui.global::<Theme>().get_dark());
    let r = slint::run_event_loop();
    let _ = ui.hide();
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(_) => ExitCode::FAILURE,
    }
}

/// Developer tool: render the main screens to PNG files without opening a window
/// or touching the mouse and keyboard (`cargo run -p rwm-app --features shots -- --shots <dir>`).
/// It only reads settings; nothing is applied.
#[cfg(feature = "shots")]
pub fn shots(dir: &std::path::Path, english: bool) -> ExitCode {
    use slint::platform::software_renderer::{
        MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType,
    };
    use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
    use slint::{LogicalPosition, PhysicalSize};
    use std::rc::Rc;

    struct Offscreen(Rc<MinimalSoftwareWindow>);
    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }

    // RWM_SHOTS_SIZE=1280x672 and RWM_SHOTS_SCALE=1.5 check other screens (sizes are logical)
    let size: Option<(f32, f32)> = std::env::var("RWM_SHOTS_SIZE")
        .ok()
        .and_then(|v| v.split_once('x').and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))));
    let (win_w, win_h) = size.unwrap_or((1180.0, 780.0));
    let scale: f32 = std::env::var("RWM_SHOTS_SCALE").ok().and_then(|v| v.parse().ok()).unwrap_or(1.25);
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    if slint::platform::set_platform(Box::new(Offscreen(window.clone()))).is_err() {
        return ExitCode::FAILURE;
    }
    crate::lang::use_for_now(english);
    let Some(ui) = build() else {
        return ExitCode::FAILURE;
    };
    window.dispatch_event(WindowEvent::ScaleFactorChanged {
        scale_factor: scale,
    });
    let (pw, ph) = ((win_w * scale) as u32, (win_h * scale) as u32);
    ui.window().set_size(PhysicalSize::new(pw, ph));
    if ui.show().is_err() {
        return ExitCode::FAILURE;
    }
    let _ = std::fs::create_dir_all(dir);

    let settle = || {
        for _ in 0..8 {
            std::thread::sleep(std::time::Duration::from_millis(50));
            slint::platform::update_timers_and_animations();
        }
    };
    let shot = |name: &str| {
        settle();
        window.request_redraw();
        let mut buf = vec![PremultipliedRgbaColor::default(); (pw * ph) as usize];
        window.draw_if_needed(|r| {
            r.render(&mut buf, pw as usize);
        });
        let rgba: Vec<u8> = buf
            .iter()
            .flat_map(|p| [p.red, p.green, p.blue, 255])
            .collect();
        let file = std::fs::File::create(dir.join(format!("{name}.png"))).expect("create png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), pw, ph);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header()
            .and_then(|mut w| w.write_image_data(&rgba))
            .expect("write png");
    };
    // Coordinates below are for the Arabic layout; English is its mirror image.
    let click = |x: f32, y: f32| {
        let x = if english { win_w - x } else { x };
        let position = LogicalPosition::new(x, y);
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed {
            position,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerReleased {
            position,
            button: PointerEventButton::Left,
        });
        window.dispatch_event(WindowEvent::PointerExited);
        settle();
    };
    let key = |text: SharedString| {
        window.dispatch_event(WindowEvent::KeyPressed { text: text.clone() });
        window.dispatch_event(WindowEvent::KeyReleased { text });
        settle();
    };

    // Rail rows (logical px): home 113, speed 148, explorer 183, taskbar 218, appearance 253, privacy 288,
    // security 323, updates 358, system 403, processes 438, startup 473, services 508, tasks 543, events 578,
    // repair 613 (the list may be scrolled by then, so later pages are opened by name); pinned at the bottom:
    // history 677, about 713, theme 749;
    // the language switch sits in the rail header.
    // The off-screen platform has no event loop for the background loaders, so read those lists now.
    with(|m| {
        // a crash report of this PC stays out of the pictures; a sample shows on Home below
        m.crash = None;
        // the welcome screen of a first run, as this PC would get it (nothing is saved or applied)
        m.welcome = Some(Welcome::new());
        m.tools.services = Tools::load_services(&mut Reader).ok();
        m.tools.tasks = rwm_win::tasks::list().ok();
        m.tools.events = rwm_win::events::problems("System", crate::tools::EVENT_DAYS, 20_000).ok();
        for k in rwm_core::junk::Junk::ALL {
            m.cleaner.sizes.insert(k, rwm_win::clean::measure(k));
        }
        // read-only walk of one folder, standing in for a drive
        let folder = std::env::var("RWM_SHOTS_DISK").unwrap_or_else(|_| r"C:\Program Files".into());
        m.cleaner.tree =
            rwm_win::diskscan::scan(std::path::Path::new(&folder), &Default::default()).ok();
        // read-only: duplicates in your folders, installed programs and Store apps
        let roots = m.cleaner.dup_roots();
        if let Ok(g) = rwm_win::dupes::find(&roots, 1 << 20, &Default::default()) {
            m.cleaner.set_dups(g);
        }
        m.programs.apps = Some(rwm_win::apps::list());
        m.programs.store = rwm_win::appx::list().ok();
        m.menus.entries = Some(rwm_win::shellmenu::list());
        m.custom.items = Some(crate::custom::load());
        // read-only: adapters, HOSTS, saved Wi-Fi (no password is ever revealed here), traffic over one second
        m.network.snap = Some(crate::network::load());
        m.network.tick();
        std::thread::sleep(std::time::Duration::from_secs(1));
        m.network.tick();
        m.network.read_connections();
        // drives, blocks and Settings pages as they are; activity traces are samples, not the user's own
        let mut snap = crate::protect::load();
        snap.traces = crate::protect::sample_traces();
        m.protect.snap = Some(snap);
    });
    let rail = 1030.0;
    render(&ui);
    shot("00-welcome-light");
    with(|m| m.welcome = None);
    render(&ui);
    shot("01-home-light");
    click(rail, 148.0);
    shot("02-speed-light");
    click(420.0, 196.0);
    click(420.0, 288.0);
    shot("03-speed-staged-light");
    click(rail, 748.0);
    shot("04-speed-staged-dark");
    // a contrast theme: Windows' own colours replace the app's
    apply_contrast(&ui.global::<Theme>(), Some(sample_contrast()));
    shot("04c-speed-staged-contrast");
    click(rail, 113.0);
    shot("04d-home-contrast");
    click(rail, 148.0);
    apply_contrast(&ui.global::<Theme>(), None);
    let script: Vec<(f32, f32)> = std::env::var("RWM_SHOTS_CLICKS")
        .ok()
        .map(|v| {
            v.split(';')
                .filter_map(|p| {
                    p.split_once(',')
                        .and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)))
                })
                .collect()
        })
        .unwrap_or_default();
    for (i, (x, y)) in script.iter().enumerate() {
        click(*x, *y);
        shot(&format!("10-script-{i}"));
    }
    click(176.0, 724.0);
    shot("05-review-dark");
    key(Key::Escape.into());
    click(rail, 113.0);
    shot("06-home-dark");
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 500.0),
        delta_x: 0.0,
        delta_y: -700.0,
    });
    shot("06b-home-tools-dark");
    click(rail, 288.0);
    shot("07-privacy-dark");
    click(rail, 677.0);
    shot("08-history-dark");
    click(rail, 218.0);
    shot("11-taskbar-dark");
    click(rail, 253.0);
    shot("12-appearance-dark");
    click(rail, 323.0);
    shot("13-security-dark");
    click(rail, 358.0);
    shot("14-updates-dark");
    click(rail, 403.0);
    shot("15-system-dark");
    click(rail, 438.0);
    std::thread::sleep(std::time::Duration::from_millis(1600));
    click(304.0, 173.0); // sort by processor
    click(560.0, 210.0); // select the first row
    shot("16-processes-dark");
    click(rail, 473.0);
    shot("17-startup-dark");
    click(rail, 508.0);
    shot("18-services-dark");
    click(rail, 748.0);
    shot("19-services-light");
    click(rail, 543.0);
    shot("20-tasks-light");
    click(rail, 748.0);
    click(rail, 578.0);
    shot("21-events-dark");
    click(640.0, 420.0); // open the third group (its message is cut off when closed)
    shot("22-events-open-dark");
    ui.invoke_select_page("cleaner".into());
    shot("23-cleaner-dark");
    // a sample DISM report, to see the analysed state of the WinSxS card
    with(|m| {
        m.cleaner.sxs = Some(rwm_core::junk::StoreReport {
            reported: 9_100_000_000,
            actual: 7_400_000_000,
            shared_with_windows: 5_900_000_000,
            backups_and_disabled: 1_200_000_000,
            cache_and_temporary: 160_000_000,
            last_cleanup: String::new(),
            reclaimable_packages: 3,
            cleanup_recommended: true,
        })
    });
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 500.0),
        delta_x: 0.0,
        delta_y: -900.0,
    });
    ui.invoke_select_page("cleaner".into());
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 500.0),
        delta_x: 0.0,
        delta_y: -900.0,
    });
    shot("23b-cleaner-sxs-dark");
    // the weekly cleanup, on: a sample status, not this PC's (nothing is registered here)
    with(|m| {
        let now = crate::update::now();
        m.cleaner.maint = Some(crate::maintenance::Status {
            user: Some(rwm_win::tasks::RunInfo {
                enabled: true,
                last_run: None,
                last_result: 0,
                next_run: Some(crate::tools::now_unix() + 3 * 86_400 + 3_600),
            }),
            system: true,
            last: Some(crate::maintenance::LastRun {
                at: now - 4 * 86_400,
                bytes: 640 << 20,
                files: 2_314,
                skipped: 12,
            }),
        });
    });
    render(&ui);
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 500.0),
        delta_x: 0.0,
        delta_y: -900.0,
    });
    shot("75-cleaner-weekly-dark");
    click(rail, 748.0);
    shot("76-cleaner-weekly-light");
    click(rail, 748.0);
    with(|m| m.cleaner.maint = Some(crate::maintenance::Status::default()));
    ui.invoke_select_page("disk".into());
    shot("24-disk-dark");
    click(rail, 748.0);
    shot("25-disk-light");
    // the rail scrolls to reach the last rows
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(rail, 400.0),
        delta_x: 0.0,
        delta_y: -300.0,
    });
    ui.invoke_select_page("duplicates".into());
    shot("26-duplicates-light");
    click(rail, 748.0);
    shot("27-duplicates-dark");
    ui.invoke_select_page("apps".into());
    shot("28-apps-dark");
    ui.invoke_select_page("apps".into());
    ui.invoke_set_apps_tab(1);
    shot("29-store-dark");
    // Updates tab: a sample list, not this PC's programs (nothing is asked of winget here)
    with(|m| {
        use rwm_win::winget::Upgrade;
        let up = |name: &str, id: &str, v: &str, a: &str| Upgrade { name: name.into(), id: id.into(), version: v.into(), available: a.into() };
        let u = &mut m.upgrades;
        u.list = Some(Ok(vec![
            up("Sample Photo Editor", "Sample.PhotoEditor", "3.7.9", "4.0.2"),
            up("Sample Code Editor", "Sample.CodeEditor", "1.95.2", "1.96.0"),
            up("Sample Archiver (64-bit)", "Sample.Archiver", "7.23.0", "7.30.0"),
            up("Sample Browser", "Sample.Browser", "< 131.0", "131.0.2"),
            up("Sample Chat", "Sample.Chat", "2.98.0", "2.108.0"),
        ]));
        u.missing = false;
        u.running = Some("Sample.CodeEditor".into());
        u.queue = vec!["Sample.Archiver".into()];
        u.done.insert("Sample.PhotoEditor".into(), Ok(()));
        u.done.insert("Sample.Chat".into(), Err(l!("أغلق البرنامج ثم أعد المحاولة (0x8A150101)", "Close the program, then try again (0x8A150101)").into()));
    });
    ui.invoke_set_apps_tab(2);
    shot("80-updates-dark");
    with(|m| {
        let u = &mut m.upgrades;
        u.running = None;
        u.queue.clear();
        u.done.clear();
    });
    render(&ui);
    click(rail, 748.0);
    shot("81-updates-light");
    click(rail, 748.0);
    with(|m| m.upgrades = crate::upgrades::Upgrades::default());
    with(|m| {
        m.programs.tab = 0;
        if let Some(app) = m.programs.apps.iter().flatten().next().cloned() {
            let base = std::env::var("LOCALAPPDATA").unwrap_or_default();
            let left = vec![
                (
                    rwm_win::apps::Leftover {
                        path: format!(r"{base}\{}", app.name).into(),
                        bytes: 48_000_000,
                        user: true,
                    },
                    true,
                ),
                (
                    rwm_win::apps::Leftover {
                        path: format!(r"C:\ProgramData\{}", app.name).into(),
                        bytes: 2_300_000,
                        user: false,
                    },
                    true,
                ),
            ];
            m.programs.removing = Some(crate::programs::Removing {
                app: app.clone(),
                stop: Default::default(),
            });
            m.programs.leftovers = Some((app.name, left));
        }
    });
    ui.invoke_select_page("apps".into());
    shot("30-leftovers-dark");
    with(|m| {
        m.programs.leftovers = None;
        m.programs.removing = None;
    });
    ui.invoke_select_page("menus".into());
    shot("31-menus-dark");
    // stage the first entry that can be turned off
    let first = with(|m| {
        m.menus
            .entries
            .iter()
            .flatten()
            .find(|e| !e.microsoft && !e.protected)
            .map(|e| e.id.clone())
    });
    if let Some(id) = first {
        ui.invoke_toggle_menu(id.into());
    }
    shot("32-menus-staged-dark");
    ui.invoke_discard();
    ui.invoke_filter_menus(1);
    shot("33-menus-windows-dark");
    ui.invoke_select_page("explorer".into());
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 500.0),
        delta_x: 0.0,
        delta_y: -1200.0,
    });
    shot("34-explorer-menus-dark");
    ui.invoke_select_page("custom".into());
    shot("35-winx-dark");
    let first = with(|m| {
        m.custom
            .items
            .iter()
            .flatten()
            .find(|t| t.tab == crate::custom::TAB_WINX && !t.locked)
            .map(|t| t.id.clone())
    });
    if let Some(id) = first {
        ui.invoke_toggle_custom(id.into());
    }
    shot("36-winx-staged-dark");
    ui.invoke_discard();
    ui.invoke_pick_custom_tab(crate::custom::TAB_NEW);
    shot("37-new-menu-dark");
    ui.invoke_pick_custom_tab(crate::custom::TAB_SENDTO);
    shot("38-sendto-dark");
    ui.invoke_pick_custom_tab(crate::custom::TAB_START);
    shot("39-start-dark");
    ui.invoke_pick_custom_tab(crate::custom::TAB_RUN);
    with(|m| {
        m.custom.alias = "np".into();
        let _ = m
            .custom
            .add_run_command(std::path::Path::new(r"C:\Windows\notepad.exe"));
    });
    ui.invoke_pick_custom_tab(crate::custom::TAB_RUN);
    shot("40-run-dark");
    ui.invoke_discard();
    ui.invoke_select_page("menus".into());
    ui.invoke_filter_menus(2);
    ui.invoke_page_query("o".into());
    with(|m| m.tools.query = "Copilot".into());
    ui.invoke_page_query("Copilot".into());
    shot("41-menus-packaged-dark");
    ui.invoke_page_query("".into());
    ui.invoke_select_page("network".into());
    shot("42-network-dark");
    let card = with(|m| {
        m.network.snap.as_ref().and_then(|s| {
            s.adapters
                .iter()
                .find(|a| !a.a.virtual_ && a.a.up)
                .map(|a| a.a.guid.clone())
        })
    });
    if let Some(guid) = card {
        ui.invoke_pick_dns(guid.into(), 1);
    }
    shot("43-network-dns-staged-dark");
    ui.invoke_discard();
    ui.invoke_pick_net_tab(crate::network::TAB_HOSTS);
    with(|m| m.network.input = "ads.example.com".into());
    ui.invoke_add_host();
    shot("44-hosts-dark");
    ui.invoke_discard();
    ui.invoke_pick_net_tab(crate::network::TAB_WIFI);
    shot("45-wifi-dark");
    ui.invoke_pick_net_tab(crate::network::TAB_CONNS);
    shot("46-connections-dark");
    ui.invoke_pick_net_tab(crate::network::TAB_ADAPTERS);
    ui.invoke_select_page("protect".into());
    ui.invoke_toggle_prot("t:userassist".into());
    shot("47-protect-traces-dark");
    ui.invoke_toggle_prot("t:userassist".into());
    ui.invoke_pick_prot_tab(crate::protect::TAB_BLOCK);
    with(|m| m.protect.input = "game.exe".into());
    ui.invoke_prot_submit();
    with(|m| m.protect.input = "explorer".into());
    ui.invoke_prot_submit();
    shot("48-protect-block-dark");
    ui.invoke_pick_prot_tab(crate::protect::TAB_DRIVES);
    ui.invoke_toggle_prot("d:D".into());
    shot("49-protect-drives-dark");
    ui.invoke_pick_prot_tab(crate::protect::TAB_SETTINGS);
    ui.invoke_toggle_prot("s:windowsupdate".into());
    shot("50-protect-settings-dark");
    ui.invoke_pick_prot_tab(crate::protect::TAB_UNLOCK);
    with(|m| {
        m.protect.input = r"D:\Reports\2026.docx".into();
        m.protect.unlock = Some(crate::protect::sample_unlock());
    });
    render(&ui);
    shot("51-protect-unlock-dark");
    with(|m| m.protect.clear_staged());
    ui.invoke_pick_prot_tab(crate::protect::TAB_TRACES);
    // home: a sample of tweaks changed back (the real journal is left alone), then the profiles
    ui.invoke_select_page("home".into());
    with(|m| {
        m.reverted = [
            "taskbar.hide_widgets",
            "privacy.copilot_off",
            "explorer.show_extensions",
            "updates.no_auto_restart",
        ]
        .iter()
        .map(|t| rwm_tweaks::engine::Chosen {
            tweak: (*t).into(),
            on: true,
            session: "sample".into(),
            when: 0,
        })
        .collect();
        m.crash = Some(crate::crash::sample());
    });
    render(&ui);
    shot("52-home-changed-dark");
    with(|m| m.crash = None);
    render(&ui);
    ui.invoke_profile_action("quiet".into());
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 500.0),
        delta_x: 0.0,
        delta_y: -560.0,
    });
    shot("53-home-profiles-dark");
    // updates: a sample release (nothing is fetched or installed)
    with(|m| {
        m.reverted.clear();
        m.staged.clear();
        m.updates.offer = Some(crate::update::sample_offer());
        m.updates.phase = crate::update::Phase::Available;
    });
    ui.invoke_select_page("home".into());
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 500.0),
        delta_x: 0.0,
        delta_y: 2000.0,
    });
    shot("54-home-update-dark");
    ui.invoke_select_page("about".into());
    shot("55-about-available-dark");
    with(|m| m.updates.phase = crate::update::Phase::Downloading(6_400_000, 14_500_000));
    render(&ui);
    shot("56-about-downloading-dark");
    with(|m| m.updates.phase = crate::update::Phase::Installed);
    render(&ui);
    shot("57-about-installed-dark");
    with(|m| {
        m.updates.phase = crate::update::Phase::Failed(
            "the release is not signed with Rust Windows Manager's key".into(),
        );
        m.updates.settings.last_check = crate::update::now() - 3 * 3600;
    });
    render(&ui);
    shot("58-about-refused-dark");
    with(|m| {
        m.updates.offer = None;
        m.updates.phase = crate::update::Phase::Current;
    });
    render(&ui);
    shot("59-about-current-dark");
    // Repair: sample results only. Nothing on this page is clicked here, so no tool runs,
    // and nothing is saved (the samples are set directly, not through finish()).
    with(|m| {
        m.repairs = crate::repair::Repairs {
            elevated: false,
            ..Default::default()
        }
    });
    ui.invoke_select_page("repair".into());
    shot("61-repair-dark");
    with(|m| {
        use crate::repair::{Last, LastRestore};
        use rwm_core::repair::{Repair, RestorePoint, Verdict};
        let now = crate::update::now();
        let r = &mut m.repairs;
        r.saved.restore = Some(LastRestore {
            at: now - 2 * 86400,
            result: Some(RestorePoint::Made),
            error: String::new(),
        });
        r.saved.restore_before_apply = true;
        let mut last = |key: &str, ago: u64, verdict: Verdict, detail: &str| {
            r.saved.last.insert(
                key.into(),
                Last {
                    at: now - ago,
                    verdict: Some(verdict),
                    detail: detail.into(),
                    error: String::new(),
                },
            );
        };
        last("dism", 3 * 3600, Verdict::Healthy, "");
        last("chkdsk", 26 * 3600, Verdict::Unfixed, "");
        last("network", 600, Verdict::AfterRestart, "");
        last("icons", 4 * 86400, Verdict::Done, "6");
        r.running = Some(Repair::SystemFiles);
        r.percent = Some(42);
    });
    render(&ui);
    shot("62-repair-running-dark");
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 500.0),
        delta_x: 0.0,
        delta_y: -900.0,
    });
    shot("63-repair-network-dark");
    with(|m| {
        let r = &mut m.repairs;
        r.running = None;
        r.percent = None;
        r.saved.last.insert(
            "sfc".into(),
            crate::repair::Last {
                at: crate::update::now() - 120,
                verdict: Some(rwm_core::repair::Verdict::Fixed),
                detail: "3/0".into(),
                error: String::new(),
            },
        );
        r.saved.restore = Some(crate::repair::LastRestore {
            at: crate::update::now() - 60,
            result: Some(rwm_core::repair::RestorePoint::ProtectionOff),
            error: String::new(),
        });
    });
    click(rail, 748.0);
    render(&ui);
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 500.0),
        delta_x: 0.0,
        delta_y: 2000.0,
    });
    shot("64-repair-light");
    click(rail, 748.0);
    // Security check: a sample reading, not this machine's. Marking it as probing first keeps
    // the page from reading the real state when it opens.
    with(|m| {
        use rwm_win::posture::{Health, Probe, Product};
        m.checkup.probing = true;
        m.checkup.probe = Some(Probe {
            antivirus: Some(Health::NotMonitored),
            antivirus_products: vec![Product {
                name: "Example Antivirus".into(),
                on: false,
                up_to_date: true,
            }],
            firewall: Some(Health::Good),
            auto_update: Some(Health::Good),
            uac: Some(Health::Good),
            smartscreen_apps: None,
            secure_boot: Some(false),
            memory_integrity: true,
            guest_enabled: Some(false),
            smb1_installed: false,
            wdigest_plaintext: true,
        });
        m.states.insert("checkup.rdp_on".into(), State::On);
        m.staged.clear();
    });
    ui.invoke_select_page("checkup".into());
    with(|m| m.checkup.probing = false);
    render(&ui);
    shot("65-checkup-dark");
    ui.invoke_check_fix_all();
    shot("66-checkup-staged-dark");
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(500.0, 500.0),
        delta_x: 0.0,
        delta_y: -900.0,
    });
    shot("67-checkup-remote-dark");
    with(|m| {
        use rwm_win::posture::{Health, Product};
        m.staged.clear();
        m.checkup.probing = true;
        m.states.insert("checkup.rdp_on".into(), State::Off);
        if let Some(p) = &mut m.checkup.probe {
            p.antivirus = Some(Health::Good);
            p.antivirus_products = vec![Product {
                name: "Microsoft Defender Antivirus".into(),
                on: true,
                up_to_date: true,
            }];
            p.secure_boot = Some(true);
            p.wdigest_plaintext = false;
        }
    });
    click(rail, 748.0);
    ui.invoke_select_page("checkup".into());
    with(|m| m.checkup.probing = false);
    render(&ui);
    shot("68-checkup-good-light");
    click(rail, 748.0);
    // Full scan on Home: sample readings, not this machine's.
    with(|m| {
        use crate::scan::Found;
        m.staged.clear();
        m.scan.at = Some(crate::update::now() - 90);
        m.scan.sample = Some(Found {
            security: None,
            junk: None,
            startup: Some((7, 1)),
            disk: Some((61 << 30, 476 << 30)),
            health: None,
            devices: None,
            reverted: 0,
        });
    });
    ui.invoke_select_page("home".into());
    shot("69-home-scanning-dark");
    with(|m| {
        use crate::scan::Tone;
        if let Some(f) = &mut m.scan.sample {
            f.security = Some((
                Tone::Risk,
                vec![
                    l!("مكافحة الفيروسات", "Antivirus").into(),
                    l!("الإقلاع الآمن", "Secure Boot").into(),
                ],
            ));
            f.junk = Some(2_700 << 20);
            f.health = Some((rwm_core::health::Health::Warning, 3));
            f.devices = Some(1);
            f.reverted = 2;
        }
    });
    render(&ui);
    shot("70-home-scan-dark");
    click(rail, 748.0);
    with(|m| {
        use crate::scan::{Found, Tone};
        m.scan.sample = Some(Found {
            security: Some((Tone::Good, vec![])),
            junk: Some(40 << 20),
            startup: Some((6, 0)),
            disk: Some((210 << 30, 476 << 30)),
            health: Some((rwm_core::health::Health::Healthy, 3)),
            devices: Some(0),
            reverted: 0,
        });
    });
    render(&ui);
    shot("71-home-scan-good-light");
    click(rail, 748.0);
    with(|m| {
        m.scan.at = None;
        m.scan.sample = None;
    });
    // Game and work modes: sample plans and services, not this machine's; nothing is saved or switched.
    let real_services = with(|m| {
        use crate::tools::SvcRow;
        use rwm_core::policy::StartMode;
        use rwm_win::power;
        use rwm_win::services::{Service, Status};
        m.modes.saved = crate::modes::Saved::default();
        m.modes.plans = [
            (power::BALANCED, l!("متوازن", "Balanced")),
            (power::HIGH_PERFORMANCE, l!("أداء عالٍ", "High performance")),
            (power::ULTIMATE, l!("أداء فائق", "Ultimate Performance")),
            (power::POWER_SAVER, l!("موفر الطاقة", "Power saver")),
        ]
        .into_iter()
        .map(|(g, n)| power::Plan {
            guid: g.into(),
            name: n.into(),
        })
        .collect();
        m.modes.saved.game = Some(crate::modes::Setup {
            scheme: Some(power::ULTIMATE.into()),
            services: vec!["DiagTrack".into(), "Spooler".into(), "WSearch".into()],
        });
        m.modes.picking = Some(crate::modes::Kind::Game);
        let row = |name: &str, display: &str, third_party: bool| SvcRow {
            s: Service {
                name: name.into(),
                display: display.into(),
                description: String::new(),
                status: Status::Running,
                pid: 0,
                image: String::new(),
                per_user: false,
            },
            mode: StartMode::Auto,
            third_party,
        };
        let sample = vec![
            row(
                "DiagTrack",
                "Connected User Experiences and Telemetry",
                false,
            ),
            row("Spooler", "Print Spooler", false),
            row("WSearch", "Windows Search", false),
            row("SysMain", "SysMain", false),
            row(
                "TabletInputService",
                "Touch Keyboard and Handwriting Panel Service",
                false,
            ),
            row("SampleUpdate", "Sample App Update Service", true),
            row("RpcSs", "Remote Procedure Call (RPC)", false),
        ];
        m.tools.services.replace(sample)
    });
    ui.invoke_select_page("modes".into());
    shot("72-modes-pick-dark");
    click(rail, 748.0);
    with(|m| {
        m.modes.picking = None;
        m.modes.saved.active = Some(crate::modes::Active {
            kind: crate::modes::Kind::Game,
            session: String::new(),
            at: crate::update::now() - 1500,
        });
    });
    render(&ui);
    shot("73-modes-on-light");
    click(rail, 748.0);
    with(|m| m.modes.carried = true);
    ui.invoke_select_page("home".into());
    shot("74-home-mode-left-on-dark");
    with(|m| {
        m.modes.saved = crate::modes::Saved::default();
        m.modes.carried = false;
        m.tools.services = real_services;
    });
    // Disk health and boot time: sample disks and readings, not this PC's.
    with(|m| {
        use rwm_core::health::{Disk, Health, Media};
        let disk = |id: &str, name: &str, media, bus: &str, size: u64| Disk {
            id: id.into(),
            name: name.into(),
            media,
            bus: bus.into(),
            size,
            health: Health::Healthy,
        };
        m.health.disks = Some(Ok(vec![
            disk("0", "Sample NVMe SSD 2TB", Media::Ssd, "NVMe", 2_000_398_934_016),
            disk("1", "Sample Hard Disk 4TB", Media::Hdd, "SATA", 4_000_787_030_016),
            disk("2", "Sample USB Drive", Media::Ssd, "USB", 1_000_204_886_016),
        ]));
        m.health.details = None;
        m.health.at = None;
    });
    ui.invoke_select_page("health".into());
    shot("77-health-dark");
    with(|m| {
        use rwm_core::health::{Boot, Counters, Details, Slow, SlowKind};
        let now = crate::update::now() as i64;
        let boot = |ago: i64, total: u32, main: u32| Boot { at: now - ago, total_ms: total, main_ms: main, post_ms: total - main };
        let slow = |kind, name: &str, ms| Slow { kind, name: name.into(), extra_ms: ms, at: now - 3_600 };
        m.health.details = Some(Details {
            counters: vec![
                ("0".into(), Counters { temperature: Some(41), temperature_max: Some(82), wear: Some(3), power_on_hours: Some(3_120), read_errors: Some(0), write_errors: Some(0), uncorrected_errors: Some(0) }),
                ("1".into(), Counters { temperature: Some(63), power_on_hours: Some(41_380), read_errors: Some(0), write_errors: Some(0), ..Default::default() }),
                ("2".into(), Counters::default()),
            ],
            boots: vec![boot(7_200, 31_400, 17_900), boot(93_000, 29_800, 17_100), boot(180_000, 46_200, 19_300), boot(270_000, 30_500, 17_600), boot(360_000, 33_100, 18_200)],
            slow: vec![
                slow(SlowKind::App, "Sample Sync App", 4_200),
                slow(SlowKind::Service, "Sample Updater Service", 1_800),
                slow(SlowKind::Driver, "Sample Audio Driver", 2_100),
            ],
        });
        m.health.at = Some(crate::update::now() - 40);
    });
    render(&ui);
    click(rail, 748.0);
    shot("78-health-details-light");
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(700.0, 500.0),
        delta_x: 0.0,
        delta_y: -900.0,
    });
    shot("79-health-boot-light");
    click(rail, 748.0);
    with(|m| m.health = crate::health::HealthPage::default());
    // Devices and drivers: sample devices, not this PC's.
    with(|m| m.devices = crate::devices::DevicesPage { list: Some(Ok(crate::devices::DevicesPage::sample())), ..Default::default() });
    ui.invoke_select_page("devices".into());
    shot("86-devices-dark");
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(700.0, 500.0),
        delta_x: 0.0,
        delta_y: -900.0,
    });
    shot("87-devices-all-dark");
    click(rail, 748.0);
    with(|m| {
        let today = rwm_core::devices::today();
        let working = crate::devices::DevicesPage::sample().into_iter().filter(|d| d.problem == 0 && !rwm_core::devices::is_old(d, today)).collect();
        m.devices.list = Some(Ok(working));
    });
    ui.invoke_select_page("home".into());
    ui.invoke_select_page("devices".into());
    shot("88-devices-good-light");
    click(rail, 748.0);
    with(|m| m.devices = crate::devices::DevicesPage::default());
    // Folder lock: a sample list, not this PC's (loading stays set so the real list isn't read).
    with(|m| {
        use rwm_core::lock::{Item, Kind, Pin, State};
        let now = crate::update::now();
        let item = |path: &str, kind, locked, strong, hidden, ago: u64| Item {
            path: path.into(),
            kind,
            strong,
            hidden,
            locked,
            attributes: 0x10,
            owner: None,
            volume: 1,
            file_id: 1,
            at: now - ago,
        };
        m.lock = crate::pinlock::LockPage::default();
        m.lock.loading = true;
        m.lock.state = Some(State {
            pin: Some(Pin { salt: String::new(), hash: String::new(), rounds: 1 }),
            failed: 0,
            wait_until: 0,
            items: vec![
                item(r"D:\Family\Tax returns", Kind::Folder, true, true, true, 86_400 * 3),
                item(r"C:\Users\Sample\Documents\Private", Kind::Folder, true, false, false, 7_200),
                item(r"C:\Users\Sample\Documents\passport-scan.pdf", Kind::File, false, false, false, 600),
                item(r"E:\Backup\Old photos", Kind::Folder, true, false, false, 86_400 * 40),
            ],
            drives: vec![rwm_core::lock::DriveLock { letter: 'E', label: "Backup".into(), was_hidden: false, was_blocked: false, at: now - 3_600 }],
        });
        m.lock.missing = vec![r"E:\Backup\Old photos".into()];
        use crate::pinlock::DriveInfo;
        use rwm_win::bitlocker::Protection;
        let drive = |letter, label: &str, removable, bitlocker, refusal| DriveInfo { letter, label: label.into(), removable, connected: true, bitlocker, refusal };
        m.lock.drives = vec![
            drive('C', "", false, Protection::Off, Some(l!("يعمل منه Windows.", "Windows runs from it."))),
            drive('D', "Data", false, Protection::On, None),
            drive('E', "Backup", false, Protection::Off, None),
            drive('F', "Work USB", true, Protection::Locked, None),
        ];
        m.lock.masks = (rwm_core::lock::drive_bit('E'), rwm_core::lock::drive_bit('E'));
    });
    ui.invoke_select_page("lock".into());
    shot("82-lock-dark");
    window.dispatch_event(WindowEvent::PointerScrolled {
        position: LogicalPosition::new(700.0, 500.0),
        delta_x: 0.0,
        delta_y: -1400.0,
    });
    shot("85-lock-drives-dark");
    with(|m| {
        m.lock.ask = Some(crate::pinlock::Ask::Open(r"D:\Family\Tax returns".into()));
        m.lock.error = crate::pinlock::pin_error(&crate::pinlock::PinCheck::Wrong(3));
    });
    render(&ui);
    shot("83-lock-pin-dark");
    with(|m| {
        m.lock.ask = None;
        m.lock.error.clear();
        if let Some(st) = &mut m.lock.state {
            st.pin = None;
            st.items.clear();
        }
        m.lock.ask = Some(crate::pinlock::Ask::NewPin);
    });
    render(&ui);
    shot("84-lock-new-dark");
    with(|m| m.lock = crate::pinlock::LockPage::default());
    ui.invoke_select_page("home".into());
    with(|m| {
        m.reverted.clear();
        m.staged.clear();
    });
    click(1000.0, 71.0);
    let typed: &[&str] = if english {
        &["s", "h", "o", "w"]
    } else {
        &["إ", "ظ", "ه", "ا", "ر"]
    };
    for c in typed {
        key((*c).into());
    }
    shot("09-search-dark");
    // the language switch in the rail header, live (not saved: the renderer's choice is transient)
    for _ in 0..5 {
        key(Key::Backspace.into());
    }
    click(941.0, 26.0);
    shot("60-language-switched-dark");
    ExitCode::SUCCESS
}
