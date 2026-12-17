//! Window glue: keeps the staged changes, builds view models and runs
//! apply / undo on a worker thread so the window never freezes (the UAC prompt can take a while).

use crate::cleaner::{Cleaner, Pending};
use crate::custom::Custom;
use crate::network::Network;
use crate::protect::Protect;
use crate::menus::Menus;
use crate::programs::{Programs, Removing};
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

/// (id, label, subtitle, icon glyph)
const PAGES: &[(&str, &str, &str, &str)] = &[
    ("home", "الرئيسية", "", "\u{E80F}"),
    ("speed", "السرعة", "الإقلاع والاستجابة والخدمات التي تعمل في الخلفية.", "\u{EC4A}"),
    ("explorer", "مستكشف الملفات", "كيف يعرض Windows ملفاتك ومجلداتك.", "\u{EC50}"),
    ("taskbar", "شريط المهام وابدأ", "ما يظهر في شريط المهام وقائمة ابدأ.", "\u{E71D}"),
    ("appearance", "المظهر", "الألوان والوضع الداكن وتفاصيل سطح المكتب.", "\u{E790}"),
    ("privacy", "الخصوصية", "ما يسجّله Windows عن استخدامك وما يقترحه عليك.", "\u{E72E}"),
    ("security", "الأمان", "إعدادات تصعّب الوصول غير المصرّح به إلى جهازك.", "\u{EA18}"),
    ("updates", "التحديثات", "متى ينزّل Windows التحديثات وكيف يثبّتها.", "\u{E895}"),
    ("system", "النظام", "مواصفات جهازك وحالته الآن.", "\u{E7F8}"),
    ("processes", "العمليات", "البرامج التي تعمل الآن، وما تستهلكه من المعالج والذاكرة.", "\u{E9D9}"),
    ("startup", "بدء التشغيل", "البرامج التي تبدأ عند تسجيل الدخول. إيقافها يسرّع بدء Windows ولا يحذفها.", "\u{E768}"),
    ("services", "الخدمات", "اختر متى تبدأ كل خدمة. الخدمات الأساسية للنظام مقفلة لحمايتك.", "\u{E912}"),
    ("tasks", "المهام المجدولة", "ما يشغّله Windows والبرامج بجدول زمني. تعطيل المهمة يوقفها ولا يحذفها.", "\u{E787}"),
    ("events", "الأحداث", "الأخطاء والتحذيرات التي سجّلها Windows في آخر 7 أيام، مجمّعة حسب مصدرها.", "\u{E7BA}"),
    ("cleaner", "التنظيف", "ملفات مؤقتة وذاكرات تخزين تعيد البرامج إنشاءها. لا يُلمس أي ملف شخصي.", "\u{E74D}"),
    ("disk", "مساحة القرص", "ما يشغل أقراصك، مجلدًا مجلدًا. الفحص قراءة فقط، والحذف إلى سلة المحذوفات.", "\u{EDA2}"),
    ("duplicates", "الملفات المكررة", "نسخ متطابقة المحتوى تمامًا، لا بالاسم فقط. تبقى نسخة من كل ملف، والباقي إلى سلة المحذوفات.", "\u{E8C8}"),
    ("apps", "البرامج", "إزالة البرامج وتطبيقات Store، ثم البحث عما تتركه خلفها من مجلدات.", "\u{ECAA}"),
    ("menus", "قائمة الزر الأيمن", "ما تضيفه البرامج وWindows إلى القائمة عند النقر بالزر الأيمن. الإخفاء لا يحذف شيئًا، ويمكن التراجع عنه.", "\u{E8FD}"),
    ("custom", "القوائم والاختصارات", "قائمة Win+X و«جديد» و«إرسال إلى» واختصارات قائمة ابدأ وأوامر التشغيل. كل إخفاء أو حذف يمكن التراجع عنه من السجل.", "\u{E80A}"),
    ("network", "الشبكة", "بطاقات الشبكة وحركة بياناتها، وخوادم DNS، وملف HOSTS، وشبكات Wi-Fi المحفوظة، والبرامج المتصلة الآن.", "\u{E968}"),
    ("protect", "الحماية", "آثار نشاطك على الجهاز، والبرامج الممنوعة، والأقراص المخفية، وصفحات الإعدادات، والملفات التي يستعملها برنامج آخر.", "\u{E8D7}"),
    ("history", "السجل", "كل تغيير طبّقته، مع إمكانية التراجع عنه.", "\u{E81C}"),
    ("about", "عن البرنامج", "الإصدار والتحديثات، وأين يحفظ البرنامج بياناته.", "\u{E946}"),
];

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

const TOOL_PAGES: [&str; 14] = ["system", "processes", "startup", "services", "tasks", "events", "cleaner", "disk", "duplicates", "apps", "menus", "custom", "network", "protect"];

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
    updates: crate::update::Updates,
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
    count_ar(n, "تغيير واحد", "تغييران", "تغييرات", "تغييرًا")
}

pub(crate) fn ago_ar(unix: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(unix);
    let s = now.saturating_sub(unix);
    match s {
        0..60 => "الآن".into(),
        60..3600 => format!("قبل {}", count_ar((s / 60) as usize, "دقيقة", "دقيقتين", "دقائق", "دقيقة")),
        3600..86400 => format!("قبل {}", count_ar((s / 3600) as usize, "ساعة", "ساعتين", "ساعات", "ساعة")),
        86400..172800 => "أمس".into(),
        _ => format!("قبل {}", count_ar((s / 86400) as usize, "يوم", "يومين", "أيام", "يومًا")),
    }
}

fn effect_note(e: Effect) -> &'static str {
    match e {
        Effect::Immediate => "",
        Effect::Explorer => "ويظهر أثره بعد إعادة فتح نوافذ المستكشف",
        Effect::Signout => "ويسري بعد تسجيل الخروج",
        Effect::NextBoot => "ويسري بعد إعادة تشغيل الجهاز",
    }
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
        self.profiles.iter().find(|p| p.id == id).map(|p| rwm_tweaks::ProfileFile::from(p).resolve(&self.engine.catalog).0).unwrap_or_default()
    }

    /// Stage a ready-made profile, or take it back out when all of it is staged already.
    fn toggle_profile(&mut self, id: &str) {
        let wanted = self.profile_wanted(id);
        let missing: Vec<&(String, bool)> = wanted.iter().filter(|(t, on)| !self.is_as_wanted(t, *on)).collect();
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
                let done = wanted.iter().filter(|(t, on)| self.is_as_wanted(t, *on)).count();
                let missing: Vec<&(String, bool)> = wanted.iter().filter(|(t, on)| !self.is_as_wanted(t, *on)).collect();
                let staged = missing.iter().filter(|(t, on)| self.staged.get(t) == Some(on)).count();
                let n = wanted.len();
                ProfileItem {
                    id: p.id.clone().into(),
                    icon: glyph(&p.icon).into(),
                    title: p.title.ar.clone().into(),
                    desc: p.desc.ar.clone().into(),
                    status: if done == n { "مطبّق كله على هذا الجهاز".to_string() } else { format!("{done} من {n} مطبّقة") }.into(),
                    progress: if n == 0 { 0.0 } else { done as f32 / n as f32 },
                    // highlighted only when the whole profile waits to be applied,
                    // not when another profile staged some of the same tweaks
                    staged: if !missing.is_empty() && staged == missing.len() { staged as i32 } else { 0 },
                    action: if missing.is_empty() {
                        "".into()
                    } else if staged == missing.len() {
                        "أزل من التغييرات".into()
                    } else {
                        format!("أضف {}", count_ar(missing.len() - staged, "تعديلًا واحدًا", "تعديلين", "تعديلات", "تعديلًا")).into()
                    },
                }
            })
            .collect()
    }

    /// Your own profile: every tweak that is on now.
    fn own_profile(&self) -> rwm_tweaks::ProfileFile {
        let on: Vec<String> = self.engine.catalog.tweaks.iter().filter(|t| self.actual_on(&t.id)).map(|t| t.id.clone()).collect();
        rwm_tweaks::ProfileFile { format: rwm_tweaks::profile::FORMAT, title: format!("إعداداتي من {}", rwm_win::system::os_info().computer), on, default: Vec::new() }
    }

    fn reverted_shown(&self) -> Vec<&rwm_tweaks::engine::Chosen> {
        self.reverted.iter().filter(|c| !self.ignored.contains(&format!("{}@{}", c.tweak, c.session))).collect()
    }

    fn actual_on(&self, id: &str) -> bool {
        self.states.get(id) == Some(&State::On)
    }

    fn toggle(&mut self, id: &str) {
        let current = self.staged.get(id).copied().unwrap_or_else(|| self.actual_on(id));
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
                    t.page == self.page
                } else {
                    [&t.title.ar, &t.title.en, &t.desc.ar, &t.desc.en].iter().any(|s| s.to_lowercase().contains(&q))
                }
            })
            .collect();
        let mut out = Vec::new();
        let mut last_heading = String::new();
        for t in tweaks {
            let heading = if q.is_empty() {
                t.section.ar.clone()
            } else {
                PAGES.iter().find(|p| p.0 == t.page).map(|p| p.1.to_string()).unwrap_or_default()
            };
            if heading != last_heading {
                out.push(TweakItem { kind: 0, title: heading.clone().into(), ..Default::default() });
                last_heading = heading;
            }
            let staged = self.staged.get(&t.id).copied();
            let state = self.states.get(&t.id).copied().unwrap_or(State::Off);
            let note = match staged {
                Some(true) => format!("سيُفعَّل عند التطبيق {}", effect_note(t.effect)),
                Some(false) => format!("سيعود إلى إعداد Windows الافتراضي عند التطبيق {}", effect_note(t.effect)),
                None if state == State::Custom => "مضبوط حاليًا على قيمة تختلف عن الإعداد الافتراضي".into(),
                None => String::new(),
            };
            out.push(TweakItem {
                kind: 1,
                id: t.id.clone().into(),
                icon: glyph(&t.icon).into(),
                title: t.title.ar.clone().into(),
                desc: t.desc.ar.clone().into(),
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
            out.push(TweakItem { kind: 2, ..Default::default() });
        }
        out
    }

    fn categories(&self) -> Vec<CategoryItem> {
        PAGES
            .iter()
            .filter(|p| is_category(p.0))
            .map(|(id, label, desc, icon)| {
                let tweaks: Vec<_> = self.engine.catalog.tweaks.iter().filter(|t| t.page == *id).collect();
                let on = tweaks.iter().filter(|t| self.actual_on(&t.id)).count();
                let staged = tweaks.iter().filter(|t| self.staged.contains_key(&t.id)).count();
                CategoryItem {
                    id: (*id).into(),
                    label: (*label).into(),
                    desc: (*desc).into(),
                    icon: (*icon).into(),
                    status: format!("{on} من {} مفعّلة", tweaks.len()).into(),
                    progress: if tweaks.is_empty() { 0.0 } else { on as f32 / tweaks.len() as f32 },
                    staged: staged as i32,
                }
            })
            .collect()
    }

    fn nav(&self) -> Vec<NavItem> {
        PAGES
            .iter()
            .map(|(id, label, _, icon)| NavItem {
                id: (*id).into(),
                label: (*label).into(),
                icon: (*icon).into(),
                staged: match *id {
                    "startup" => self.tools.staged_startup.len() as i32,
                    "services" => self.tools.staged_services.len() as i32,
                    "tasks" => self.tools.staged_tasks.len() as i32,
                    "menus" => self.menus.staged.len() as i32,
                    "custom" => self.custom.staged.len() as i32,
                    "network" => self.network.staged_count() as i32,
                    "protect" => self.protect.staged_count() as i32,
                    _ => self.staged.keys().filter(|k| self.engine.catalog.get(k).is_some_and(|t| t.page == *id)).count() as i32,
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
                label: s.label.clone().into(),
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
            out.extend(self.engine.plan(&mut r, id, *on).map_err(|e| e.to_string())?.changes);
        }
        out.extend(self.tools.changes(&mut r)?);
        out.extend(self.menus.changes(&mut |t| rwm_win::setting::read(t).map_err(|e| e.to_string()))?);
        out.extend(self.custom.changes(&mut |t| rwm_win::setting::read(t).map_err(|e| e.to_string()))?);
        out.extend(self.network.changes(&mut |t| rwm_win::setting::read(t).map_err(|e| e.to_string()))?);
        out.extend(self.protect.changes(&mut |t| rwm_win::setting::read(t).map_err(|e| e.to_string()))?);
        Ok(out)
    }

    fn staged_label(&self) -> String {
        let name = |id: &String| self.engine.catalog.get(id).map(|t| t.title.ar.clone()).unwrap_or_else(|| id.clone());
        let on: Vec<_> = self.staged.iter().filter(|(_, v)| **v).map(|(k, _)| name(k)).collect();
        let off: Vec<_> = self.staged.iter().filter(|(_, v)| !**v).map(|(k, _)| name(k)).collect();
        let mut parts = Vec::new();
        if !on.is_empty() {
            parts.push(on.join("، "));
        }
        if !off.is_empty() {
            parts.push(format!("إعادة إلى الافتراضي: {}", off.join("، ")));
        }
        parts.extend(self.tools.label_parts());
        parts.extend(self.menus.label_parts());
        parts.extend(self.custom.label_parts());
        parts.extend(self.network.label_parts());
        parts.extend(self.protect.label_parts());
        parts.join("؛ ")
    }

    fn staged_needs_admin(&self) -> bool {
        self.staged.keys().any(|id| self.engine.catalog.get(id).is_some_and(|t| t.needs_admin())) || self.tools.needs_admin() || self.menus.needs_admin() || self.custom.needs_admin() || self.network.needs_admin() || self.protect.needs_admin()
    }

    fn staged_total(&self) -> usize {
        self.staged.len() + self.tools.staged_count() + self.menus.staged.len() + self.custom.staged.len() + self.network.staged_count() + self.protect.staged_count()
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
            let text = match n {
                1 => "تغيير واحد جاهز للتطبيق".to_string(),
                2 => "تغييران جاهزان للتطبيق".to_string(),
                3..=10 => format!("{n} تغييرات جاهزة للتطبيق"),
                _ => format!("{n} تغييرًا جاهزًا للتطبيق"),
            };
            let detail = if self.staged_needs_admin() {
                "سيطلب Windows إذن المسؤول مرة واحدة عند التطبيق."
            } else {
                "لن يتغيّر شيء قبل أن تضغط تطبيق."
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
        let page = PAGES.iter().find(|p| p.0 == m.page).copied().unwrap_or(PAGES[0]);
        let searching = !m.query.trim().is_empty();
        let home = page.0 == "home" && !searching;
        ui.set_view(view_of(page.0, searching));
        ui.set_page(if searching { "search".into() } else { page.0.into() });
        ui.set_page_title(if searching {
            "نتائج البحث".into()
        } else if home {
            greeting().into()
        } else {
            page.1.into()
        });
        ui.set_page_subtitle(if searching {
            format!("الإعدادات التي تطابق «{}»", m.query.trim()).into()
        } else if home {
            "اضبط Windows على طريقتك. لا يتغيّر شيء قبل أن تراجع وتطبّق، وكل تغيير يمكن التراجع عنه.".into()
        } else {
            page.2.into()
        });
        if home {
            let total = m.engine.catalog.tweaks.len();
            let on = m.engine.catalog.tweaks.iter().filter(|t| m.actual_on(&t.id)).count();
            ui.set_summary(format!("{on} من {total} إعدادات مفعّلة على هذا الجهاز").into());
            // Rows of three; the last row is padded with invisible cards so widths stay equal.
            let rows: Vec<CategoryRow> = m
                .categories()
                .chunks(3)
                .map(|c| {
                    let mut items = c.to_vec();
                    items.resize(3, CategoryItem::default());
                    CategoryRow { items: ModelRc::new(VecModel::from(items)) }
                })
                .collect();
            ui.set_category_rows(ModelRc::new(VecModel::from(rows)));
            ui.set_profile_items(ModelRc::new(VecModel::from(m.profile_items())));
            let reverted = m.reverted_shown();
            let names: Vec<String> = reverted.iter().take(3).filter_map(|c| m.engine.catalog.get(&c.tweak)).map(|t| format!("«{}»", t.title.ar)).collect();
            let more = reverted.len().saturating_sub(3);
            ui.set_reverted_title(
                match reverted.len() {
                    0 => String::new(),
                    1 => "تغيّر أحد تعديلاتك بعد أن طبّقته".into(),
                    2 => "تغيّر اثنان من تعديلاتك بعد أن طبّقتهما".into(),
                    n => format!("تغيّرت {n} من تعديلاتك بعد أن طبّقتها"),
                }
                .into(),
            );
            ui.set_reverted_detail(
                format!(
                    "{}{}. ربما أعادها تحديث Windows، أو غيّرتها أنت من الإعدادات.",
                    names.join("، "),
                    if more > 0 { format!(" و{}", count_ar(more, "تعديل آخر", "تعديلان آخران", "تعديلات أخرى", "تعديلًا آخر")) } else { String::new() }
                )
                .into(),
            );
            let tools: Vec<CategoryRow> = m
                .tools
                .tool_cards()
                .into_iter()
                .chain(m.cleaner.tool_cards())
                .chain(std::iter::once(CategoryItem {
                    id: "apps".into(),
                    label: "البرامج".into(),
                    icon: "\u{ECAA}".into(),
                    status: m.programs.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .chain(std::iter::once(CategoryItem {
                    id: "menus".into(),
                    label: "قائمة الزر الأيمن".into(),
                    icon: "\u{E8FD}".into(),
                    status: m.menus.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .chain(std::iter::once(CategoryItem {
                    id: "custom".into(),
                    label: "القوائم والاختصارات".into(),
                    icon: "\u{E80A}".into(),
                    status: m.custom.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .chain(std::iter::once(CategoryItem {
                    id: "network".into(),
                    label: "الشبكة".into(),
                    icon: "\u{E968}".into(),
                    status: m.network.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .chain(std::iter::once(CategoryItem {
                    id: "protect".into(),
                    label: "الحماية".into(),
                    icon: "\u{E8D7}".into(),
                    status: m.protect.tool_card_status().into(),
                    progress: -1.0,
                    ..Default::default()
                }))
                .collect::<Vec<_>>()
                .chunks(3)
                .map(|c| {
                    let mut items = c.to_vec();
                    items.resize(3, CategoryItem::default());
                    CategoryRow { items: ModelRc::new(VecModel::from(items)) }
                })
                .collect();
            ui.set_tool_rows(ModelRc::new(VecModel::from(tools)));
            let last = m.sessions().into_iter().next();
            ui.set_has_last(last.is_some());
            ui.set_last(last.unwrap_or_default());
        }
        ui.set_nav(ModelRc::new(VecModel::from(m.nav())));
        ui.set_items(ModelRc::new(VecModel::from(m.items())));
        ui.set_empty_text(
            if searching {
                format!("لا توجد إعدادات تطابق «{}». جرّب كلمة أخرى أو امسح البحث.", m.query.trim())
            } else {
                "لا توجد إعدادات في هذه الصفحة بعد.".to_string()
            }
            .into(),
        );
        if page.0 == "history" && !searching {
            let mut sessions = m.sessions();
            if !sessions.is_empty() {
                // room for the floating tray below the last card
                sessions.push(SessionItem { status: 3, ..Default::default() });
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
            ui.set_junk_can_clean(!c.cleaning && c.measuring.is_empty() && !c.to_clean().is_empty() && !m.busy);
            let (head, detail, can) = c.sxs_text();
            ui.set_sxs_head(head.into());
            ui.set_sxs_detail(detail.into());
            ui.set_sxs_busy(c.sxs_busy.is_some());
            ui.set_sxs_can_clean(can);
        }
        if page.0 == "disk" {
            let c = &m.cleaner;
            ui.set_drives(ModelRc::new(VecModel::from(c.drive_chips())));
            ui.set_drive(c.drive.clone().into());
            ui.set_disk_state(if c.scanning.is_some() { 1 } else if c.tree.is_some() { 2 } else { 0 });
            ui.set_crumbs(ModelRc::new(VecModel::from(c.crumbs())));
            ui.set_disk_mode(c.mode);
            ui.set_list_summary(c.disk_summary().into());
            DISK.with(|d| d.set_vec(c.disk_items()));
        }
        if page.0 == "duplicates" {
            let c = &m.cleaner;
            ui.set_dup_places(ModelRc::new(VecModel::from(c.dup_places())));
            ui.set_dup_where(c.dup_where.clone().into());
            ui.set_dup_state(if c.dup_scan.is_some() { 1 } else if c.dups.is_some() { 2 } else { 0 });
            ui.set_scan_text(c.dup_text().into());
            ui.set_dup_can_move(c.dup_scan.is_none() && !c.extra_copies().is_empty() && !m.busy);
            DUPS.with(|d| d.set_vec(c.dup_items()));
        }
        if page.0 == "apps" {
            let p = &m.programs;
            ui.set_apps_tab(p.tab);
            ui.set_apps_loading(p.apps.is_none() || p.store.is_none());
            ui.set_list_summary(p.summary().into());
            ui.set_removing_name(p.removing.as_ref().map(|r| r.app.name.clone()).unwrap_or_default().into());
            APPS.with(|a| a.set_vec(p.items(&m.tools.query)));
        }
        ui.set_show_leftovers(m.programs.leftovers.is_some());
        if let Some((name, _)) = &m.programs.leftovers {
            ui.set_leftover_title(format!("بقيت مجلدات بعد إزالة «{name}»").into());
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
            ui.set_net_loading(n.snap.is_none() || (n.tab == crate::network::TAB_CONNS && n.conns.is_none()));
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
                        .map(|t| (t.id.clone(), t.title.ar.clone(), m.staged.get(&t.id).copied().unwrap_or_else(|| m.actual_on(&t.id)), m.staged.contains_key(&t.id)))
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
            "services" if t.services.is_none() && !t.services_loading => {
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
            "apps" if (m.programs.apps.is_none() || m.programs.store.is_none()) && !m.programs.loading => {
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
                            m.tray = (TRAY_ERROR, "تعذّرت قراءة الخدمات.".into(), e);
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
                            m.tray = (TRAY_ERROR, "تعذّرت قراءة المهام المجدولة.".into(), e.to_string());
                        }
                    }
                })
            }
            Load::Menus => {
                let list = rwm_win::shellmenu::list();
                Box::new(move |m| {
                    m.menus.loading = false;
                    // ids that no longer exist (e.g. after an uninstall) drop out of the staging
                    m.menus.staged.retain(|id, _| list.iter().any(|e| e.id == *id));
                    m.menus.entries = Some(list);
                })
            }
            Load::Custom => {
                let list = crate::custom::load();
                Box::new(move |m| {
                    m.custom.loading = false;
                    m.custom.staged.retain(|id, _| list.iter().any(|t| t.id == *id) || m.custom.added.iter().any(|t| t.id == *id));
                    m.custom.items = Some(list);
                })
            }
            Load::Network => {
                let snap = crate::network::load();
                Box::new(move |m| {
                    m.network.loading = false;
                    m.network.snap = Some(snap);
                    // a staged entry that is gone (a profile deleted elsewhere) drops out
                    let ids: Vec<String> = m.network.forget.iter().filter(|id| m.network.wifi_of(id).is_none()).cloned().collect();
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
                            m.tray = (TRAY_ERROR, "تعذّرت قراءة تطبيقات Store.".into(), e.to_string());
                        }
                    }
                })
            }
            Load::Events(log) => {
                let r = rwm_win::events::problems(crate::tools::log_name(log), crate::tools::EVENT_DAYS, 20_000);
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
                            m.tray = (TRAY_ERROR, "تعذّرت قراءة سجل الأحداث.".into(), e.to_string());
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
    let machine: Vec<Junk> = Junk::ALL.into_iter().filter(|k| k.for_all_users()).collect();
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // Through the helper only if it already runs: measuring never asks for permission.
        let sizes = router.lock().ok().and_then(|mut r| r.measure_machine(&machine));
        deliver(weak, sizes.unwrap_or_else(|| machine.iter().map(|&k| (k, rwm_win::clean::measure(k))).collect()));
    });
    render(ui);
}

fn clean_junk(ui: &AppWindow, kinds: Vec<rwm_core::junk::Junk>) {
    let router = with(|m| {
        m.busy = true;
        m.cleaner.cleaning = true;
        let admin = kinds.iter().any(|k| k.for_all_users()) && !rwm_win::process::is_elevated();
        m.tray = (TRAY_BUSY, "جارٍ التنظيف…".into(), if admin { "وافق على طلب إذن المسؤول إن ظهر.".into() } else { String::new() });
        m.router.clone()
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result = router.lock().unwrap_or_else(|p| p.into_inner()).clean(&kinds);
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.busy = false;
                m.cleaner.cleaning = false;
                m.cleaner.sizes.clear();
                m.tray = match result {
                    Ok(r) => (
                        TRAY_DONE,
                        if r.bytes > 0 { format!("تم تحرير {}", crate::manage::size_ar(r.bytes)) } else { "لم يكن هناك ما يُحذف".into() },
                        if r.skipped > 0 {
                            format!("بقي {} لأنها مفتوحة في برامج تعمل الآن.", count_ar(r.skipped as usize, "ملف واحد", "ملفان", "ملفات", "ملفًا"))
                        } else {
                            String::new()
                        },
                    ),
                    Err(e) => (TRAY_ERROR, "لم يكتمل التنظيف.".into(), e),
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
        Some((std::path::PathBuf::from(format!("{}\\", m.cleaner.drive)), p))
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
                if !m.cleaner.scanning.as_ref().is_some_and(|p| Arc::ptr_eq(p, &progress)) || progress.cancel.load(Ordering::Relaxed) {
                    return;
                }
                m.cleaner.scanning = None;
                match result {
                    Ok(t) => m.cleaner.tree = Some(t),
                    Err(e) => m.tray = (TRAY_ERROR, format!("تعذّر فحص {}", ltr(&m.cleaner.drive)), e.to_string()),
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
        m.tray = (TRAY_BUSY, format!("جارٍ نقل «{name}» إلى سلة المحذوفات…"), String::new());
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
                        (TRAY_DONE, format!("نُقل «{name}» إلى سلة المحذوفات"), "تتحرّر المساحة حين تُفرغ سلة المحذوفات.".into())
                    }
                    Err(e) => (TRAY_ERROR, format!("لم يُنقل «{name}»"), e.to_string()),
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
                if !m.cleaner.dup_scan.as_ref().is_some_and(|p| Arc::ptr_eq(p, &progress)) || progress.cancel.load(Ordering::Relaxed) {
                    return;
                }
                m.cleaner.dup_scan = None;
                match result {
                    Ok(groups) => m.cleaner.set_dups(groups),
                    Err(e) => m.tray = (TRAY_ERROR, "تعذّر البحث عن الملفات المكررة".into(), e.to_string()),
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
        m.tray = (TRAY_BUSY, "جارٍ نقل النسخ الزائدة إلى سلة المحذوفات…".into(), String::new());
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
                let n = count_ar(gone.len(), "نسخة واحدة", "نسختان", "نسخ", "نسخة");
                m.tray = match result {
                    Ok(()) => (TRAY_DONE, format!("نُقلت {n} إلى سلة المحذوفات"), "تتحرّر المساحة حين تُفرغ سلة المحذوفات.".into()),
                    Err(e) => (TRAY_ERROR, format!("نُقلت {n} فقط"), e.to_string()),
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
        let result = router.lock().unwrap_or_else(|p| p.into_inner()).component_store(cleanup);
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
                                "انتهى تنظيف مخزن المكونات".into(),
                                if freed > 0 { format!("زادت المساحة الفارغة {}.", crate::manage::size_ar(freed)) } else { String::new() },
                            );
                        }
                    }
                    Err(e) => m.tray = (TRAY_ERROR, "لم يكتمل عمل DISM.".into(), e),
                }
            });
            if let Some(ui) = weak.upgrade() {
                render(&ui);
            }
        });
    });
}

/// Free bytes on the system drive.
fn system_free_space() -> u64 {
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    rwm_win::hardware::disks().into_iter().find(|d| d.letter.eq_ignore_ascii_case(&system)).map(|d| d.free).unwrap_or(0)
}

/// Run a program's own uninstaller, wait for it, then look for the folders it left.
fn uninstall(ui: &AppWindow, id: &str) {
    use std::sync::atomic::{AtomicBool, Ordering};
    let Some(app) = with(|m| m.programs.apps.iter().flatten().find(|a| a.id() == id).cloned()) else { return };
    let handle = match rwm_win::apps::run_uninstaller(&app) {
        Ok(h) => h,
        Err(rwm_win::process::LaunchError::Cancelled) => {
            with(|m| m.tray = (TRAY_INFO, format!("لم تُزل «{}»", app.name), "رُفض إذن المسؤول، فلم يتغيّر شيء.".into()));
            render(ui);
            return;
        }
        Err(e) => {
            with(|m| m.tray = (TRAY_ERROR, format!("تعذّر تشغيل برنامج إزالة «{}»", app.name), e.to_string()));
            render(ui);
            return;
        }
    };
    let stop = Arc::new(AtomicBool::new(false));
    with(|m| m.programs.removing = Some(Removing { app: app.clone(), stop: stop.clone() }));
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        // Many uninstallers hand over to a copy of themselves and exit at once, so after
        // the process ends, wait for the registration to go (or for "Done").
        while handle.wait_exit(500).is_none() && !stop.load(Ordering::Relaxed) {}
        let start = std::time::Instant::now();
        while app.still_installed() && !stop.load(Ordering::Relaxed) && start.elapsed().as_secs() < 30 * 60 {
            std::thread::sleep(std::time::Duration::from_millis(1000));
        }
        let gone = !app.still_installed();
        let list = rwm_win::apps::list();
        let leftovers = if gone { rwm_win::apps::leftovers(&app, &list) } else { Vec::new() };
        let _ = slint::invoke_from_event_loop(move || {
            with(|m| {
                m.programs.removing = None;
                m.programs.apps = Some(list);
                let elevated = rwm_win::process::is_elevated();
                if !gone {
                    m.tray = (TRAY_INFO, format!("لم تكتمل إزالة «{}»", app.name), "ما زال البرنامج مثبّتًا. إن أغلقت برنامج الإزالة قبل نهايته فلم يتغيّر شيء.".into());
                } else if leftovers.is_empty() {
                    m.tray = (TRAY_DONE, format!("أُزيل «{}»", app.name), "ولم يترك خلفه مجلدات.".into());
                } else {
                    m.tray = (TRAY_DONE, format!("أُزيل «{}»", app.name), String::new());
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
        Some(l.into_iter().filter(|x| x.1).map(|x| x.0.path).collect::<Vec<_>>())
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
                    (TRAY_DONE, format!("نُقل {} إلى سلة المحذوفات", count_ar(moved, "مجلد واحد", "مجلدان", "مجلدات", "مجلدًا")), String::new())
                } else {
                    (TRAY_ERROR, format!("بقي {} في مكانه", count_ar(failed.len(), "مجلد واحد", "مجلدان", "مجلدات", "مجلدًا")), failed.join("، "))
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
        m.tray = (TRAY_BUSY, format!("جارٍ إزالة «{name}»…"), String::new());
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
                    Ok(()) => (TRAY_DONE, format!("أُزيل «{name}»"), "يمكنك تثبيته من جديد من Microsoft Store.".into()),
                    Err(e) => (TRAY_ERROR, format!("لم يُزل «{name}»"), e.to_string()),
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
    ui.set_app_version(format!("الإصدار {}", ltr(crate::update::CURRENT)).into());
    ui.set_developer(format!("تطوير {}", crate::update::DEVELOPER).into());
    ui.set_instagram(format!("@{}", crate::update::INSTAGRAM).into());
    ui.set_up_phase(u.phase_code());
    let (title, detail) = u.texts();
    ui.set_up_title(title.into());
    ui.set_up_detail(detail.into());
    ui.set_up_progress(match u.phase {
        crate::update::Phase::Downloading(done, total) if total > 0 => done as f32 / total as f32,
        _ => 0.0,
    });
    let notes: Vec<slint::SharedString> = u.offer.as_ref().map(|o| o.manifest.notes.iter().map(|n| n.into()).collect()).unwrap_or_default();
    ui.set_up_notes(ModelRc::new(VecModel::from(notes)));
    ui.set_up_auto(u.settings.auto_check);
    let (banner, banner_detail) = u.banner();
    ui.set_update_banner(banner.into());
    ui.set_update_banner_detail(banner_detail.into());
    if m.page == "about" {
        let data = crate::journal_dir().parent().map(|p| p.to_path_buf()).unwrap_or_default();
        let exe = std::env::current_exe().unwrap_or_default();
        let lines = [
            (
                "هذه النسخة",
                if crate::portable_dir().is_some() {
                    "محمولة: بياناتها في مجلد بجانب البرنامج".to_string()
                } else if crate::install::is_installed_copy() {
                    "مثبّتة لحسابك. تُزال من الإعدادات، ثم «التطبيقات المثبّتة»".to_string()
                } else {
                    "غير مثبّتة: تعمل من مكانها، وبياناتها في مجلد حسابك".to_string()
                },
            ),
            ("مكان البرنامج", format!("\u{2068}{}\u{2069}", exe.display())),
            ("مكان البيانات", format!("\u{2068}{}\u{2069}", data.display())),
            ("التوقيع", format!("شهادة Rust Windows Manager، بصمتها {}", ltr("E64D1D20 … 7E42EB4F"))),
            ("موقع التحديثات", ltr("https://apps.fsworx.com/rwm/")),
        ];
        let lines: Vec<InfoLine> = lines.into_iter().map(|(l, v)| InfoLine { label: l.into(), value: v.into() }).collect();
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
                    Err(e) => u.phase = if manual { Phase::Failed(e) } else { Phase::Idle },
                }
            });
            let go_on = with(|m| std::mem::take(&mut m.updates.then_install) && m.updates.phase == Phase::Available);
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
        set(&weak, match r {
            Ok(()) => Phase::Installed,
            Err(e) => Phase::Failed(e),
        });
    });
}

/// Where the changes the user chose to leave as they are are remembered.
fn ignored_path() -> std::path::PathBuf {
    crate::journal_dir().with_file_name("ignored-changes.json")
}

fn load_ignored() -> std::collections::BTreeSet<String> {
    std::fs::read(ignored_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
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
            (TRAY_ERROR, "لم يُمسح كل شيء.".into(), failed.join("؛ "))
        } else if left > 0 && list.len() > 1 {
            (TRAY_DONE, format!("مُسح {}", count_ar(removed, "أثر واحد", "أثران", "آثار", "أثرًا")), "بقيت ملفات يستعملها برنامج مفتوح الآن، وتُمسح بعد إغلاقه.".into())
        } else {
            (TRAY_DONE, if list.len() == 1 { format!("مُسح «{}»", crate::protect::trace_words(list[0]).0) } else { "مُسحت آثار النشاط".into() }, String::new())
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
    Apply { label: String, changes: Vec<Change>, effects: Vec<Effect> },
    Undo { session: String },
}

fn run_job(ui: &AppWindow, job: Job) {
    let (engine, router) = with(|m| {
        m.busy = true;
        m.tray = (
            TRAY_BUSY,
            "جارٍ التطبيق…".into(),
            if m.staged_needs_admin() { "وافق على طلب إذن المسؤول إن ظهر.".into() } else { String::new() },
        );
        (m.engine.clone(), m.router.clone())
    });
    render(ui);
    let weak = ui.as_weak();
    std::thread::spawn(move || {
        let result: Result<(Session, Option<Vec<Effect>>), String> = {
            let mut r = router.lock().unwrap_or_else(|p| p.into_inner());
            match job {
                Job::Apply { label, changes, effects } => {
                    engine.apply(&mut *r, &label, changes).map(|s| (s, Some(effects))).map_err(|e| e.to_string())
                }
                Job::Undo { session } => engine.undo(&mut *r, &session).map(|s| (s, None)).map_err(|e| e.to_string()),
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
            && s.changes.iter().any(|c| c.target.key.eq_ignore_ascii_case(rwm_core::policy::EXPLORER_POLICIES))
        {
            rwm_win::protect::notify_policy_change();
        }
        let _ = slint::invoke_from_event_loop(move || {
            let Some(ui) = weak.upgrade() else { return };
            with(|m| {
                m.busy = false;
                match result {
                    Ok((session, Some(effects))) => {
                        m.clear_staged();
                        m.last_session = Some(session.id.clone());
                        let detail = if Custom::touches_winx(&session.changes) {
                            "تظهر قائمة Win+X الجديدة بعد إعادة تشغيل المستكشف أو تسجيل الخروج."
                        } else if effects.contains(&Effect::NextBoot) {
                            "بعض التغييرات تسري بعد إعادة تشغيل الجهاز."
                        } else if effects.contains(&Effect::Signout) {
                            "بعض التغييرات تسري بعد تسجيل الخروج."
                        } else if effects.contains(&Effect::Explorer) {
                            "أعد فتح نوافذ المستكشف لرؤية التغيير."
                        } else {
                            "يمكنك التراجع عنها في أي وقت من السجل."
                        };
                        m.tray = (TRAY_APPLIED, format!("تم تطبيق {}", changes_ar(session.changes.len())), detail.into());
                    }
                    Ok((session, None)) => {
                        m.last_session = None;
                        m.tray = (
                            TRAY_INFO,
                            format!("تم التراجع عن {}", changes_ar(session.changes.len())),
                            "عادت القيم كما كانت قبل التطبيق.".into(),
                        );
                    }
                    Err(e) => {
                        m.tray = (TRAY_ERROR, "لم يُطبَّق أي تغيير.".into(), e);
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
        5..=11 => "صباح الخير",
        _ => "مساء الخير",
    }
}

/// Left-to-right run inside Arabic text (Unicode isolate), so "24H2" cannot be reordered.
pub(crate) fn ltr(s: &str) -> String {
    format!("\u{2066}{s}\u{2069}")
}

fn os_line(os: &rwm_win::system::OsInfo) -> String {
    // RLM first: the line starts with a Latin word but must read right to left.
    let mut parts = vec![format!("\u{200F}{}", ltr(&os.product))];
    if !os.version.is_empty() {
        parts.push(format!("الإصدار {}", ltr(&os.version)));
    }
    if os.build > 0 {
        parts.push(format!("البناء {}", os.build));
    }
    parts.join("، ")
}

fn rgb(c: u32) -> slint::Color {
    slint::Color::from_rgb_u8((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// Follow the user's Windows accent, unless it is amber/yellow: that hue means "waiting" here.
fn apply_accent(ui: &AppWindow) {
    let Some(p) = rwm_win::system::accent_palette() else { return };
    let base = rgb(p[3]);
    let (r, g, b) = (base.red() as f32 / 255.0, base.green() as f32 / 255.0, base.blue() as f32 / 255.0);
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
        return;
    }
    let theme = ui.global::<Theme>();
    theme.set_accent_light(rgb(p[4])); // Dark1 on light backgrounds
    theme.set_accent_dark(rgb(p[1])); // Light2 on dark backgrounds
}

/// The native window handle, for dialogs owned by the window.
fn window_handle(ui: &AppWindow) -> Option<isize> {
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

/// Create the window, its model and every callback. Shared by the real window and the off-screen renderer.
fn build() -> Option<AppWindow> {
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
        updates: crate::update::Updates::new(),
    };
    model.refresh_states();
    MODEL.with(|m| *m.borrow_mut() = Some(model));

    let ui = AppWindow::new().ok()?;
    install_shortcut_layout_fix(&ui);
    ui.global::<Theme>().set_icon_font(rwm_win::system::icon_font().into());
    apply_accent(&ui);
    let os = rwm_win::system::os_info();
    ui.set_device_name(if os.computer.is_empty() { "هذا الجهاز".into() } else { os.computer.clone().into() });
    ui.set_os_line(os_line(&os).into());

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
    ui.on_cancel_update(|| with(|m| m.updates.cancel.store(true, std::sync::atomic::Ordering::Relaxed)));
    let w = ui.as_weak();
    ui.on_restart_app(move || {
        match crate::update::restart() {
            Ok(()) => {
                let _ = slint::quit_event_loop();
            }
            Err(e) => {
                with(|m| m.updates.phase = crate::update::Phase::Failed(e));
                if let Some(ui) = w.upgrade() {
                    render(&ui);
                }
            }
        }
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
        if id == "cleaner" && with(|m| m.cleaner.sizes.is_empty() && m.cleaner.measuring.is_empty()) {
            measure_junk(&ui);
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
            let picked = rwm_win::files::pick_program(owner, "اختر البرنامج الذي يفتحه الأمر");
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
        let copy = with(|m| m.network.revealed.as_ref().filter(|r| *r.0 == *id.as_str()).and_then(|r| r.1.clone()));
        if let Some(pw) = copy {
            let ok = rwm_win::files::copy_text(&pw).is_ok();
            edit(&w, |m| m.network.copied = ok);
            return;
        }
        let Some((interface, name, router)) = with(|m| m.network.wifi_of(&id).map(|(i, n)| (i, n, m.router.clone()))) else { return };
        let weak = w.clone();
        std::thread::spawn(move || {
            let r = router.lock().unwrap_or_else(|p| p.into_inner()).wifi_password(&interface, &name);
            let _ = slint::invoke_from_event_loop(move || {
                edit(&weak, |m| match r {
                    Ok(pw) => {
                        m.network.revealed = Some((id.to_string(), pw, std::time::Instant::now()));
                        m.network.copied = false;
                    }
                    Err(e) => m.tray = (TRAY_ERROR, "تعذّر عرض كلمة المرور.".into(), e),
                });
            });
        });
    });
    let w = ui.as_weak();
    ui.on_profile_action(move |id| edit(&w, |m| m.toggle_profile(&id)));
    let w = ui.as_weak();
    ui.on_reapply_reverted(move || {
        edit(&w, |m| {
            let wanted: Vec<(String, bool)> = m.reverted_shown().iter().map(|c| (c.tweak.clone(), true)).collect();
            m.stage_wanted(&wanted);
        })
    });
    let w = ui.as_weak();
    ui.on_dismiss_reverted(move || {
        edit(&w, |m| {
            let keys: Vec<String> = m.reverted_shown().iter().map(|c| format!("{}@{}", c.tweak, c.session)).collect();
            m.ignored.extend(keys);
            let saved = serde_json::to_vec_pretty(&m.ignored).map_err(|e| e.to_string()).and_then(|b| std::fs::write(ignored_path(), b).map_err(|e| e.to_string()));
            if let Err(e) = saved {
                m.tray = (TRAY_ERROR, "تعذّر حفظ اختيارك.".into(), e);
            }
        })
    });
    let w = ui.as_weak();
    ui.on_import_profile(move || {
        let Some(ui) = w.upgrade() else { return };
        let owner = window_handle(&ui).unwrap_or(0);
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            let picked = rwm_win::files::pick_file(owner, "اختر ملف التعريف", ("ملفات تعريف Rust Windows Manager", "*.toml"));
            let _ = slint::invoke_from_event_loop(move || {
                let Some(path) = picked else { return };
                let read = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| rwm_tweaks::ProfileFile::parse(&t));
                edit(&weak, |m| match read {
                    Err(e) => m.tray = (TRAY_ERROR, "لم يُستورد الملف.".into(), e),
                    Ok(f) => {
                        let (wanted, unknown) = f.resolve(&m.engine.catalog);
                        let n = m.stage_wanted(&wanted);
                        let name = if f.title.trim().is_empty() { path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default() } else { f.title.clone() };
                        let mut detail = if n == 0 { "كل ما فيه مطبّق على هذا الجهاز بالفعل.".to_string() } else { "راجع التغييرات ثم طبّقها.".to_string() };
                        if !unknown.is_empty() {
                            detail.push_str(&format!(" تُخطّي {} لا يعرفها هذا الإصدار.", count_ar(unknown.len(), "تعديل واحد", "تعديلان", "تعديلات", "تعديلًا")));
                        }
                        m.tray = (TRAY_INFO, format!("استُورد «{name}»"), detail);
                    }
                });
            });
        });
    });
    let w = ui.as_weak();
    ui.on_export_profile(move || {
        let Some(ui) = w.upgrade() else { return };
        let owner = window_handle(&ui).unwrap_or(0);
        let file = with(|m| m.own_profile());
        if file.on.is_empty() {
            edit(&w, |m| m.tray = (TRAY_INFO, "لا تعديلات مفعّلة لتصديرها.".into(), String::new()));
            return;
        }
        let weak = ui.as_weak();
        std::thread::spawn(move || {
            let picked = rwm_win::files::pick_save(owner, "احفظ إعداداتك", ("ملفات تعريف Rust Windows Manager", "*.toml"), "إعداداتي.toml");
            let _ = slint::invoke_from_event_loop(move || {
                let Some(path) = picked else { return };
                let n = file.on.len();
                let saved = std::fs::write(&path, file.to_toml());
                edit(&weak, |m| {
                    m.tray = match saved {
                        Ok(()) => (
                            TRAY_DONE,
                            format!("حُفظ {} في ملف", count_ar(n, "تعديل واحد", "تعديلان", "تعديلات", "تعديلًا")),
                            "استورده على أي جهاز بعد تثبيت Windows من جديد، من «ملفات تعريف جاهزة» في الرئيسية.".into(),
                        ),
                        Err(e) => (TRAY_ERROR, "لم يُحفظ الملف.".into(), e.to_string()),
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
                let Some(t) = rwm_win::traces::Trace::from_id(rest) else { return };
                let (title, body) = with(|m| m.protect.clear_prompt(&[t]));
                ask(&ui, Pending::ClearTraces(vec![t]), title, body, "امسح");
            }
            "d" => {
                if let Some(l) = rest.chars().next() {
                    edit(&w, |m| m.protect.toggle_drive(l, true));
                }
            }
            "l" => {
                if let Some((pid, name)) = rest.parse::<u32>().ok().and_then(|p| with(|m| m.protect.locker(p))) {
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
        ask(&ui, Pending::ClearTraces(list), title, body, "امسح الكل");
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
                rwm_win::files::pick_path(owner, if folder { "اختر المجلد" } else { "اختر الملف" }, folder)
            } else {
                rwm_win::files::pick_program(owner, "اختر البرنامج الذي تريد منعه")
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
            format!("نقل {} إلى سلة المحذوفات؟", count_ar(n, "نسخة واحدة", "نسختين", "نسخ", "نسخة")),
            format!(
                "تبقى من كل ملف النسخة التي اخترتها، وتُنقل الأخرى. حجمها {}، وتتحرّر المساحة حين تُفرغ سلة المحذوفات. ويمكنك استرجاع أي نسخة منها.",
                crate::manage::size_ar(bytes)
            ),
            "نقل إلى سلة المحذوفات",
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
            "تنظيف مخزن مكونات Windows؟".into(),
            "يحذف DISM النسخ القديمة من مكونات Windows التي حلّت محلها تحديثات أحدث. تبقى التحديثات المثبّتة قابلة للإزالة. قد يستغرق ذلك من دقائق إلى نصف ساعة، فلا تُطفئ الجهاز أثناءه.".into(),
            "نظّف",
        );
    });
    let w = ui.as_weak();
    ui.on_set_apps_tab(move |t| edit(&w, |m| m.programs.tab = t));
    let w = ui.as_weak();
    ui.on_uninstall_app(move |id| {
        let Some(ui) = w.upgrade() else { return };
        let Some(app) = with(|m| m.programs.apps.iter().flatten().find(|a| a.id() == id.as_str()).cloned()) else { return };
        ask(
            &ui,
            Pending::Uninstall(id.to_string()),
            format!("إزالة «{}»؟", app.name),
            "سيفتح برنامج الإزالة الخاص به، وقد يطلب Windows إذن المسؤول. أكمل خطواته، وبعدها نبحث عن المجلدات التي تركها خلفه.".into(),
            "إزالة",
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
            format!("إزالة «{}»؟", app.display),
            "يُزال لهذا المستخدم مع بياناته. يمكنك تثبيته من جديد من Microsoft Store متى شئت.".into(),
            "إزالة",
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
        let Some(ui) = w.upgrade() else { return };
        let prompt = with(|m| {
            let kinds = m.cleaner.to_clean();
            if kinds.is_empty() || m.busy || m.cleaner.cleaning {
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
            ui.set_confirm_action("احذف".into());
            ui.set_show_confirm(true);
        }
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
            edit(&w, |m| m.tray = (TRAY_ERROR, format!("تعذّر فتح موقع «{name}»"), String::new()));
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
            ui.set_confirm_title(format!("نقل «{name}» إلى سلة المحذوفات؟").into());
            ui.set_confirm_body(
                format!(
                    "الحجم {}. يمكنك استرجاعه من سلة المحذوفات ما لم تفرغها. وإن كان أكبر من سعة السلة فسيسألك Windows قبل حذفه نهائيًا.",
                    crate::manage::size_ar(size)
                )
                .into(),
            );
            ui.set_confirm_action("نقل إلى سلة المحذوفات".into());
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
        ui.set_confirm_title(format!("إنهاء «{name}»؟").into());
        ui.set_confirm_body(
            format!("ستُغلق العملية فورًا (المعرّف {pid}). يضيع أي عمل غير محفوظ فيها، ولا يمكن التراجع عن ذلك.").into(),
        );
        ui.set_confirm_action("إنهاء العملية".into());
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
            }
            return;
        }
        with(|m| {
            let Some((pid, name)) = m.tools.confirm.take() else { return };
            m.tray = match rwm_win::procs::terminate(pid) {
                Ok(()) => (TRAY_DONE, format!("تم إنهاء «{name}»"), String::new()),
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => (
                    TRAY_ERROR,
                    format!("تعذّر إنهاء «{name}»"),
                    "تعمل هذه العملية بصلاحيات أعلى. شغّل البرنامج كمسؤول لإنهائها.".into(),
                ),
                Err(e) if e.raw_os_error() == Some(87) => (TRAY_INFO, format!("«{name}» انتهت بالفعل"), String::new()),
                Err(e) => (TRAY_ERROR, format!("تعذّر إنهاء «{name}»"), e.to_string()),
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
    TICKER.with(|t| {
        t.start(slint::TimerMode::Repeated, std::time::Duration::from_millis(1500), move || {
            let Some(ui) = w.upgrade() else { return };
            with(|m| {
                let view = view_of(&m.page, !m.query.trim().is_empty());
                if view == 15 {
                    m.network.tick();
                    render_live(&ui, m);
                    return;
                }
                if matches!(view, 3 | 4) || (view == 10 && m.cleaner.scanning.is_some()) || (view == 11 && m.cleaner.dup_scan.is_some()) {
                    m.tools.tick();
                    render_live(&ui, m);
                }
            });
        });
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
                    title: m.engine.catalog.get(&c.tweak).map(|t| t.title.ar.clone()).unwrap_or_default().into(),
                    target: c.target.to_string().into(),
                    before: if c.before.is_none() { "غير موجودة".into() } else { show(&c.before).into() },
                    after: if c.after.is_none() { "حذف القيمة".into() } else { show(&c.after).into() },
                })
                .chain(m.tools.preview().into_iter().chain(m.menus.preview()).chain(m.custom.preview()).chain(m.network.preview()).chain(m.protect.preview()).map(|(title, target, before, after)| PreviewItem {
                    title: title.into(),
                    target: target.into(),
                    before: before.into(),
                    after: after.into(),
                }))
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
                    Some(Job::Apply { label: m.staged_label(), changes, effects })
                }
                Err(e) => {
                    m.tray = (TRAY_ERROR, "تعذّرت قراءة الإعدادات الحالية.".into(), e);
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
            run_job(&ui, Job::Undo { session: id.to_string() });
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

pub fn run() -> ExitCode {
    crate::update::tidy();
    crate::install::refresh();
    let Some(ui) = build() else { return ExitCode::FAILURE };
    if ui.show().is_err() {
        return ExitCode::FAILURE;
    }
    if with(|m| m.updates.settings.due(crate::update::now())) {
        check_update(&ui, false);
    }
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
pub fn shots(dir: &std::path::Path) -> ExitCode {
    use slint::platform::software_renderer::{MinimalSoftwareWindow, PremultipliedRgbaColor, RepaintBufferType};
    use slint::platform::{Key, Platform, PointerEventButton, WindowAdapter, WindowEvent};
    use slint::{LogicalPosition, PhysicalSize};
    use std::rc::Rc;

    struct Offscreen(Rc<MinimalSoftwareWindow>);
    impl Platform for Offscreen {
        fn create_window_adapter(&self) -> Result<Rc<dyn WindowAdapter>, slint::PlatformError> {
            Ok(self.0.clone())
        }
    }

    const W: f32 = 1180.0;
    const H: f32 = 780.0;
    const SCALE: f32 = 1.25;
    let window = MinimalSoftwareWindow::new(RepaintBufferType::NewBuffer);
    if slint::platform::set_platform(Box::new(Offscreen(window.clone()))).is_err() {
        return ExitCode::FAILURE;
    }
    let Some(ui) = build() else { return ExitCode::FAILURE };
    window.dispatch_event(WindowEvent::ScaleFactorChanged { scale_factor: SCALE });
    let (pw, ph) = ((W * SCALE) as u32, (H * SCALE) as u32);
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
        let rgba: Vec<u8> = buf.iter().flat_map(|p| [p.red, p.green, p.blue, 255]).collect();
        let file = std::fs::File::create(dir.join(format!("{name}.png"))).expect("create png");
        let mut enc = png::Encoder::new(std::io::BufWriter::new(file), pw, ph);
        enc.set_color(png::ColorType::Rgba);
        enc.set_depth(png::BitDepth::Eight);
        enc.write_header().and_then(|mut w| w.write_image_data(&rgba)).expect("write png");
    };
    let click = |x: f32, y: f32| {
        let position = LogicalPosition::new(x, y);
        window.dispatch_event(WindowEvent::PointerMoved { position });
        window.dispatch_event(WindowEvent::PointerPressed { position, button: PointerEventButton::Left });
        window.dispatch_event(WindowEvent::PointerReleased { position, button: PointerEventButton::Left });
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
    // cleaner 623, disk 658; pinned at the bottom: history 713, theme 749.
    // The off-screen platform has no event loop for the background loaders, so read those lists now.
    with(|m| {
        m.tools.services = Tools::load_services(&mut Reader).ok();
        m.tools.tasks = rwm_win::tasks::list().ok();
        m.tools.events = rwm_win::events::problems("System", crate::tools::EVENT_DAYS, 20_000).ok();
        for k in rwm_core::junk::Junk::ALL {
            m.cleaner.sizes.insert(k, rwm_win::clean::measure(k));
        }
        // read-only walk of one folder, standing in for a drive
        let folder = std::env::var("RWM_SHOTS_DISK").unwrap_or_else(|_| r"C:\Program Files".into());
        m.cleaner.tree = rwm_win::diskscan::scan(std::path::Path::new(&folder), &Default::default()).ok();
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
    shot("01-home-light");
    click(rail, 148.0);
    shot("02-speed-light");
    click(420.0, 196.0);
    click(420.0, 288.0);
    shot("03-speed-staged-light");
    click(rail, 748.0);
    shot("04-speed-staged-dark");
    let script: Vec<(f32, f32)> = std::env::var("RWM_SHOTS_CLICKS")
        .ok()
        .map(|v| {
            v.split(';')
                .filter_map(|p| p.split_once(',').and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?))))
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
    window.dispatch_event(WindowEvent::PointerScrolled { position: LogicalPosition::new(500.0, 500.0), delta_x: 0.0, delta_y: -700.0 });
    shot("06b-home-tools-dark");
    click(rail, 288.0);
    shot("07-privacy-dark");
    click(rail, 713.0);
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
    click(rail, 623.0);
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
    window.dispatch_event(WindowEvent::PointerScrolled { position: LogicalPosition::new(500.0, 500.0), delta_x: 0.0, delta_y: -900.0 });
    ui.invoke_select_page("cleaner".into());
    window.dispatch_event(WindowEvent::PointerScrolled { position: LogicalPosition::new(500.0, 500.0), delta_x: 0.0, delta_y: -900.0 });
    shot("23b-cleaner-sxs-dark");
    click(rail, 658.0);
    shot("24-disk-dark");
    click(rail, 748.0);
    shot("25-disk-light");
    // the rail scrolls to reach the last rows
    window.dispatch_event(WindowEvent::PointerScrolled { position: LogicalPosition::new(rail, 400.0), delta_x: 0.0, delta_y: -300.0 });
    ui.invoke_select_page("duplicates".into());
    shot("26-duplicates-light");
    click(rail, 748.0);
    shot("27-duplicates-dark");
    ui.invoke_select_page("apps".into());
    shot("28-apps-dark");
    ui.invoke_select_page("apps".into());
    ui.invoke_set_apps_tab(1);
    shot("29-store-dark");
    with(|m| {
        m.programs.tab = 0;
        if let Some(app) = m.programs.apps.iter().flatten().next().cloned() {
            let base = std::env::var("LOCALAPPDATA").unwrap_or_default();
            let left = vec![
                (rwm_win::apps::Leftover { path: format!(r"{base}\{}", app.name).into(), bytes: 48_000_000, user: true }, true),
                (rwm_win::apps::Leftover { path: format!(r"C:\ProgramData\{}", app.name).into(), bytes: 2_300_000, user: false }, true),
            ];
            m.programs.removing = Some(crate::programs::Removing { app: app.clone(), stop: Default::default() });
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
    let first = with(|m| m.menus.entries.iter().flatten().find(|e| !e.microsoft && !e.protected).map(|e| e.id.clone()));
    if let Some(id) = first {
        ui.invoke_toggle_menu(id.into());
    }
    shot("32-menus-staged-dark");
    ui.invoke_discard();
    ui.invoke_filter_menus(1);
    shot("33-menus-windows-dark");
    ui.invoke_select_page("explorer".into());
    window.dispatch_event(WindowEvent::PointerScrolled { position: LogicalPosition::new(500.0, 500.0), delta_x: 0.0, delta_y: -1200.0 });
    shot("34-explorer-menus-dark");
    ui.invoke_select_page("custom".into());
    shot("35-winx-dark");
    let first = with(|m| m.custom.items.iter().flatten().find(|t| t.tab == crate::custom::TAB_WINX && !t.locked).map(|t| t.id.clone()));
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
        let _ = m.custom.add_run_command(std::path::Path::new(r"C:\Windows\notepad.exe"));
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
    let card = with(|m| m.network.snap.as_ref().and_then(|s| s.adapters.iter().find(|a| !a.a.virtual_ && a.a.up).map(|a| a.a.guid.clone())));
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
        m.reverted = ["taskbar.hide_widgets", "privacy.copilot_off", "explorer.show_extensions", "updates.no_auto_restart"]
            .iter()
            .map(|t| rwm_tweaks::engine::Chosen { tweak: (*t).into(), on: true, session: "sample".into(), when: 0 })
            .collect();
    });
    render(&ui);
    shot("52-home-changed-dark");
    ui.invoke_profile_action("quiet".into());
    window.dispatch_event(WindowEvent::PointerScrolled { position: LogicalPosition::new(500.0, 500.0), delta_x: 0.0, delta_y: -560.0 });
    shot("53-home-profiles-dark");
    // updates: a sample release (nothing is fetched or installed)
    with(|m| {
        m.reverted.clear();
        m.staged.clear();
        m.updates.offer = Some(crate::update::sample_offer());
        m.updates.phase = crate::update::Phase::Available;
    });
    ui.invoke_select_page("home".into());
    window.dispatch_event(WindowEvent::PointerScrolled { position: LogicalPosition::new(500.0, 500.0), delta_x: 0.0, delta_y: 2000.0 });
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
        m.updates.phase = crate::update::Phase::Failed("the release is not signed with Rust Windows Manager's key".into());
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
    ui.invoke_select_page("home".into());
    with(|m| {
        m.reverted.clear();
        m.staged.clear();
    });
    click(1000.0, 71.0);
    for c in ["إ", "ظ", "ه", "ا", "ر"] {
        key(c.into());
    }
    shot("09-search-dark");
    ExitCode::SUCCESS
}
