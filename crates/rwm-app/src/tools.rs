//! State and view models of the tool pages: System, Processes, Startup and Services.
//! Startup and service changes are staged like tweaks and applied through the same tray.

use crate::lang::{comma, count};
use crate::manage::{self, mode_ar, size_ar};
use crate::ui::{
    CategoryItem, EventItem, InfoLine, ProcItem, ServiceItem, StartupItem, SysCard, SysRow,
    TaskItem, ltr,
};
use rwm_core::journal::Change;
use rwm_core::policy::{StartMode, is_protected_service, service_targets};
use rwm_tweaks::Executor;
use rwm_win::events::{Group, Level};
use rwm_win::hardware::{self as hw, CpuSampler};
use rwm_win::procs::Proc;
use rwm_win::services::{Service, Status};
use rwm_win::startup::Entry;
use rwm_win::tasks::{Task, TaskState};
use slint::{ModelRc, VecModel};
use std::collections::{BTreeMap, HashMap};
use std::time::Instant;

pub struct SvcRow {
    pub s: Service,
    pub mode: StartMode,
    pub third_party: bool,
}

struct ProcRow {
    p: Proc,
    /// Share of the whole machine's processor time since the previous sample, 0–1.
    cpu: f32,
}

struct Static {
    cpu: hw::Cpu,
    gpus: Vec<hw::Gpu>,
    firmware: hw::Firmware,
    installed: Option<u64>,
    os: rwm_win::system::OsInfo,
}

pub struct Tools {
    pub startup: Vec<Entry>,
    pub services: Option<Vec<SvcRow>>,
    pub services_loading: bool,
    procs: Vec<ProcRow>,
    proc_prev: HashMap<u32, u64>,
    proc_at: Option<Instant>,
    cpu: CpuSampler,
    cpu_load: Option<f32>,
    memory: hw::Memory,
    disks: Vec<hw::Disk>,
    fixed: Static,
    pub proc_sort: i32,
    pub svc_filter: i32,
    /// Filter typed on the Processes or Services page.
    pub query: String,
    /// Process waiting for the user to confirm "End".
    pub confirm: Option<(u32, String)>,
    pub staged_startup: BTreeMap<String, bool>,
    pub staged_services: BTreeMap<String, StartMode>,
    pub tasks: Option<Vec<Task>>,
    pub tasks_loading: bool,
    /// 0 other publishers, 1 Microsoft, 2 all
    pub task_filter: i32,
    pub staged_tasks: BTreeMap<String, bool>,
    pub events: Option<Vec<Group>>,
    pub events_loading: bool,
    /// 0 System, 1 Application
    pub event_log: i32,
    pub errors_only: bool,
}

pub const EVENT_DAYS: u32 = 7;

pub fn log_name(i: i32) -> &'static str {
    if i == 1 { "Application" } else { "System" }
}

pub(crate) fn now_unix() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map(|d| d.as_secs() as i64)
        .unwrap_or(0)
}

/// "قبل 3 ساعات" / "بعد يومين" ("3 hours ago" / "in 2 days")
pub fn relative_ar(t: i64) -> String {
    let d = t - now_unix();
    let (s, future) = (d.unsigned_abs(), d > 0);
    let span = match s {
        0..60 => {
            return if future {
                l!("بعد لحظات", "in a moment")
            } else {
                l!("الآن", "just now")
            }
            .into();
        }
        60..3600 => count(
            (s / 60) as usize,
            ["دقيقة", "دقيقتين", "دقائق", "دقيقة"],
            ["minute", "minutes"],
        ),
        3600..86400 => count(
            (s / 3600) as usize,
            ["ساعة", "ساعتين", "ساعات", "ساعة"],
            ["hour", "hours"],
        ),
        _ => count(
            (s / 86400) as usize,
            ["يوم", "يومين", "أيام", "يومًا"],
            ["day", "days"],
        ),
    };
    if future {
        lf!("بعد {span}", "in {span}")
    } else {
        lf!("قبل {span}", "{span} ago")
    }
}

fn is_microsoft(t: &Task) -> bool {
    t.path.to_ascii_lowercase().starts_with("\\microsoft\\")
}

fn task_path(id: &str) -> &str {
    id.strip_prefix("task:").unwrap_or(id)
}

fn task_name(path: &str) -> &str {
    path.rsplit('\\').next().unwrap_or(path)
}

/// Name of a service's journal tag without the prefix.
fn svc_name(id: &str) -> &str {
    id.strip_prefix("service:").unwrap_or(id)
}

fn pct(v: f32) -> String {
    format!("{:.0}%", v * 100.0)
}

fn uptime_ar(secs: u64) -> String {
    let (d, h, m) = (secs / 86400, secs % 86400 / 3600, secs % 3600 / 60);
    let mut parts = Vec::new();
    if d > 0 {
        parts.push(count(
            d as usize,
            ["يوم", "يومان", "أيام", "يومًا"],
            ["day", "days"],
        ));
    }
    if h > 0 {
        parts.push(count(
            h as usize,
            ["ساعة", "ساعتان", "ساعات", "ساعة"],
            ["hour", "hours"],
        ));
    }
    if d == 0 && (m > 0 || h == 0) {
        parts.push(count(
            m.max(1) as usize,
            ["دقيقة", "دقيقتان", "دقائق", "دقيقة"],
            ["minute", "minutes"],
        ));
    }
    parts.join(l!(" و", ", "))
}

const MONTHS: [&str; 12] = [
    "يناير",
    "فبراير",
    "مارس",
    "أبريل",
    "مايو",
    "يونيو",
    "يوليو",
    "أغسطس",
    "سبتمبر",
    "أكتوبر",
    "نوفمبر",
    "ديسمبر",
];
const MONTHS_EN: [&str; 12] = [
    "January",
    "February",
    "March",
    "April",
    "May",
    "June",
    "July",
    "August",
    "September",
    "October",
    "November",
    "December",
];

/// "مارس", "March": the month (1–12) in the interface language.
pub(crate) fn month_name(m: u32) -> &'static str {
    l!(MONTHS, MONTHS_EN)[(m.clamp(1, 12) - 1) as usize]
}

fn date_ar(unix: u64) -> String {
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = (unix / 86400) as i64 + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    let month = month_name(m as u32);
    lf!("{d} {} {y}", "{} {d}, {y}", month)
}

fn line(label: &str, value: impl Into<String>) -> InfoLine {
    InfoLine {
        label: label.into(),
        value: value.into().into(),
    }
}

fn lines(v: Vec<InfoLine>) -> ModelRc<InfoLine> {
    ModelRc::new(VecModel::from(v))
}

/// Pad to `n` per row with invisible cards so widths stay equal.
fn rows(cards: Vec<SysCard>, n: usize) -> Vec<SysRow> {
    cards
        .chunks(n)
        .map(|c| {
            let mut items = c.to_vec();
            items.resize(
                n,
                SysCard {
                    meter: -1.0,
                    ..Default::default()
                },
            );
            SysRow {
                items: ModelRc::new(VecModel::from(items)),
            }
        })
        .collect()
}

impl Tools {
    pub fn new() -> Self {
        let mut t = Tools {
            startup: rwm_win::startup::list(),
            services: None,
            services_loading: false,
            procs: Vec::new(),
            proc_prev: HashMap::new(),
            proc_at: None,
            cpu: CpuSampler::default(),
            cpu_load: None,
            memory: hw::memory(),
            disks: Vec::new(),
            fixed: Static {
                cpu: hw::cpu(),
                gpus: Vec::new(),
                firmware: hw::firmware(),
                installed: hw::install_date(),
                os: rwm_win::system::os_info(),
            },
            proc_sort: 0,
            svc_filter: 0,
            query: String::new(),
            confirm: None,
            staged_startup: BTreeMap::new(),
            staged_services: BTreeMap::new(),
            tasks: None,
            tasks_loading: false,
            task_filter: 0,
            staged_tasks: BTreeMap::new(),
            events: None,
            events_loading: false,
            event_log: 0,
            errors_only: false,
        };
        t.cpu.sample();
        t.sample_procs();
        t
    }

    /// Facts that are slow to read (graphics) or change rarely (disks): read when the System page opens.
    pub fn load_system(&mut self) {
        if self.fixed.gpus.is_empty() {
            self.fixed.gpus = hw::gpus();
        }
        self.disks = hw::disks();
    }

    /// Live figures: processor load, memory and the process list.
    pub fn tick(&mut self) {
        if let Some(v) = self.cpu.sample() {
            self.cpu_load = Some(v);
        }
        self.memory = hw::memory();
        self.sample_procs();
    }

    fn sample_procs(&mut self) {
        let Ok(list) = rwm_win::procs::list() else {
            return;
        };
        let now = Instant::now();
        // Processor time available since the last sample, across all logical processors, in 100 ns.
        let budget = self.proc_at.map(|t| {
            now.duration_since(t).as_nanos() as f64 / 100.0 * self.fixed.cpu.threads.max(1) as f64
        });
        let mut prev = HashMap::with_capacity(list.len());
        self.procs = list
            .into_iter()
            .map(|p| {
                let cpu = match (budget, self.proc_prev.get(&p.pid)) {
                    (Some(b), Some(&before)) if b > 0.0 => {
                        (p.cpu_time.saturating_sub(before) as f64 / b).clamp(0.0, 1.0) as f32
                    }
                    _ => 0.0,
                };
                prev.insert(p.pid, p.cpu_time);
                ProcRow { p, cpu }
            })
            .collect();
        self.proc_prev = prev;
        self.proc_at = Some(now);
    }

    // -------------------------------------------------------------- System page

    pub fn sys_rows(&self) -> Vec<SysRow> {
        let f = &self.fixed;
        let mut cards = Vec::new();

        let mut cpu_lines = vec![line(
            l!("الأنوية", "Cores"),
            lf!(
                "{} نواة، {} مسارًا",
                "{} cores, {} threads",
                f.cpu.cores,
                f.cpu.threads
            ),
        )];
        if f.cpu.mhz > 0 {
            cpu_lines.push(line(
                l!("السرعة الأساسية", "Base speed"),
                ltr(&format!("{:.2} GHz", f.cpu.mhz as f64 / 1000.0)),
            ));
        }
        cards.push(SysCard {
            id: "cpu".into(),
            icon: "\u{E950}".into(),
            title: l!("المعالج", "Processor").into(),
            headline: ltr(if f.cpu.name.is_empty() {
                "—"
            } else {
                &f.cpu.name
            })
            .into(),
            lines: lines(cpu_lines),
            meter: self.cpu_load.unwrap_or(0.0),
            meter_text: match self.cpu_load {
                Some(v) => lf!("الحِمل الآن {}", "Current load {}", ltr(&pct(v))),
                None => l!("يُقاس الحِمل…", "Measuring load…").into(),
            }
            .into(),
            warn: self.cpu_load.is_some_and(|v| v > 0.9),
        });

        let m = self.memory;
        let used = m.total.saturating_sub(m.available);
        let share = if m.total > 0 {
            used as f32 / m.total as f32
        } else {
            0.0
        };
        cards.push(SysCard {
            id: "memory".into(),
            icon: "\u{E9D2}".into(),
            title: l!("الذاكرة", "Memory").into(),
            headline: size_ar(m.total).into(),
            lines: lines(vec![line(l!("المتاح", "Available"), size_ar(m.available))]),
            meter: share,
            meter_text: lf!(
                "مستخدَم {} ({})",
                "{} in use ({})",
                size_ar(used),
                ltr(&pct(share))
            )
            .into(),
            warn: share > 0.9,
        });

        let gpu_headline = f
            .gpus
            .first()
            .map(|g| ltr(&g.name))
            .unwrap_or_else(|| l!("غير معروفة", "Unknown").into());
        let mut gpu_lines: Vec<InfoLine> = f
            .gpus
            .iter()
            .skip(1)
            .map(|g| line(l!("أيضًا", "Also"), ltr(&g.name)))
            .collect();
        if let Some(g) = f.gpus.first().filter(|g| g.memory > 0) {
            gpu_lines.insert(
                0,
                line(l!("ذاكرة الرسوميات", "Graphics memory"), size_ar(g.memory)),
            );
        }
        cards.push(SysCard {
            id: "gpu".into(),
            icon: "\u{E7F4}".into(),
            title: l!("الرسوميات", "Graphics").into(),
            headline: gpu_headline.into(),
            lines: lines(gpu_lines),
            meter: -1.0,
            ..Default::default()
        });

        let fw = &f.firmware;
        let device = format!("{} {}", fw.maker, fw.model).trim().to_string();
        let mut fw_lines = Vec::new();
        if !fw.board.is_empty() {
            fw_lines.push(line(l!("اللوحة الأم", "Motherboard"), ltr(&fw.board)));
        }
        if !fw.bios.is_empty() {
            let bios = if fw.bios_date.is_empty() {
                fw.bios.clone()
            } else {
                format!("{} ({})", fw.bios, fw.bios_date)
            };
            fw_lines.push(line("BIOS", ltr(&bios)));
        }
        cards.push(SysCard {
            id: "device".into(),
            icon: "\u{E977}".into(),
            title: l!("الجهاز", "Device").into(),
            headline: if device.is_empty() {
                f.os.computer.clone().into()
            } else {
                ltr(&device).into()
            },
            lines: lines(fw_lines),
            meter: -1.0,
            ..Default::default()
        });

        let mut win_lines = Vec::new();
        if !f.os.version.is_empty() {
            win_lines.push(line(l!("الإصدار", "Version"), ltr(&f.os.version)));
        }
        win_lines.push(line(l!("البناء", "Build"), f.os.build.to_string()));
        if let Some(d) = f.installed {
            win_lines.push(line(l!("ثُبِّت في", "Installed on"), date_ar(d)));
        }
        win_lines.push(line(
            l!("يعمل منذ", "Up time"),
            uptime_ar(hw::uptime_secs()),
        ));
        if !f.os.computer.is_empty() {
            win_lines.push(line(l!("اسم الجهاز", "Device name"), ltr(&f.os.computer)));
        }
        cards.push(SysCard {
            id: "windows".into(),
            icon: "\u{E770}".into(),
            title: l!("نظام التشغيل", "Operating system").into(),
            headline: format!("{}{}", crate::lang::rlm(), ltr(&f.os.product)).into(),
            lines: lines(win_lines),
            meter: -1.0,
            ..Default::default()
        });

        for d in &self.disks {
            let used = d.total.saturating_sub(d.free);
            let share = if d.total > 0 {
                used as f32 / d.total as f32
            } else {
                0.0
            };
            let low = d.total > 0 && (d.free as f64) < d.total as f64 * 0.1;
            cards.push(SysCard {
                id: d.letter.clone().into(),
                icon: "\u{EDA2}".into(),
                title: lf!("القرص {}", "Drive {}", ltr(&d.letter)).into(),
                headline: if d.label.is_empty() {
                    l!("القرص المحلي", "Local Disk").into()
                } else {
                    ltr(&d.label).into()
                },
                lines: lines(vec![line(l!("نظام الملفات", "File system"), ltr(&d.fs))]),
                meter: share,
                meter_text: lf!(
                    "{} فارغة من {}{}",
                    "{} free of {}{}",
                    size_ar(d.free),
                    size_ar(d.total),
                    if low {
                        l!("، المساحة توشك أن تنفد", ", almost full")
                    } else {
                        ""
                    }
                )
                .into(),
                warn: low,
            });
        }
        rows(cards, 2)
    }

    // -------------------------------------------------------------- Processes page

    pub fn proc_items(&self) -> Vec<ProcItem> {
        let q = self.query.trim().to_lowercase();
        let mut v: Vec<&ProcRow> = self
            .procs
            .iter()
            .filter(|r| {
                q.is_empty() || r.p.name.to_lowercase().contains(&q) || r.p.pid.to_string() == q
            })
            .collect();
        match self.proc_sort {
            1 => v.sort_by(|a, b| b.cpu.total_cmp(&a.cpu).then(b.p.memory.cmp(&a.p.memory))),
            2 => v.sort_by_key(|r| r.p.name.to_lowercase()),
            3 => v.sort_by_key(|r| r.p.pid),
            _ => v.sort_by_key(|r| std::cmp::Reverse(r.p.memory)),
        }
        v.into_iter()
            .map(|r| ProcItem {
                pid: r.p.pid as i32,
                name: r.p.name.clone().into(),
                pid_text: r.p.pid.to_string().into(),
                cpu: if r.cpu < 0.0005 {
                    "0%".into()
                } else {
                    format!("{:.1}%", r.cpu * 100.0).into()
                },
                mem: size_ar(r.p.memory).into(),
                critical: rwm_win::procs::is_critical(&r.p.name, r.p.pid),
            })
            .collect()
    }

    pub fn proc_summary(&self) -> String {
        let m = self.memory;
        let mut parts = vec![count(
            self.procs.len(),
            ["عملية واحدة", "عمليتان", "عمليات", "عملية"],
            ["process", "processes"],
        )];
        if let Some(v) = self.cpu_load {
            parts.push(lf!("المعالج {}", "Processor {}", ltr(&pct(v))));
        }
        parts.push(lf!(
            "الذاكرة {} من {}",
            "Memory {} of {}",
            size_ar(m.total.saturating_sub(m.available)),
            size_ar(m.total)
        ));
        parts.join(comma())
    }

    // -------------------------------------------------------------- Startup page

    pub fn startup_on(&self, e: &Entry) -> bool {
        self.staged_startup
            .get(&e.id())
            .copied()
            .unwrap_or(e.enabled)
    }

    pub fn toggle_startup(&mut self, id: &str) {
        let Some(e) = self.startup.iter().find(|e| e.id() == id) else {
            return;
        };
        let wanted = !self.startup_on(e);
        if wanted == e.enabled {
            self.staged_startup.remove(id);
        } else {
            self.staged_startup.insert(id.to_string(), wanted);
        }
    }

    pub fn startup_items(&self) -> Vec<StartupItem> {
        let mut out = Vec::new();
        for (enabled, heading) in [
            (true, l!("تبدأ مع Windows", "Start with Windows")),
            (false, l!("متوقفة", "Off")),
        ] {
            let mut group: Vec<&Entry> = self
                .startup
                .iter()
                .filter(|e| e.enabled == enabled)
                .collect();
            if group.is_empty() {
                continue;
            }
            group.sort_by_key(|e| e.name.to_lowercase());
            out.push(StartupItem {
                kind: 0,
                name: heading.into(),
                ..Default::default()
            });
            for e in group {
                let staged = self.staged_startup.get(&e.id()).copied();
                let folder = matches!(
                    e.source,
                    rwm_core::policy::StartupSource::UserFolder
                        | rwm_core::policy::StartupSource::CommonFolder
                );
                out.push(StartupItem {
                    kind: 1,
                    id: e.id().into(),
                    icon: if folder {
                        "\u{E71B}".into()
                    } else {
                        "\u{ECAA}".into()
                    },
                    name: e.name.clone().into(),
                    command: ltr(&e.command).into(),
                    scope: if e.source.for_all_users() {
                        l!("لكل المستخدمين", "All users").into()
                    } else {
                        "".into()
                    },
                    note: match staged {
                        Some(true) => l!(
                            "سيبدأ مع Windows من تسجيل الدخول التالي",
                            "Starts with Windows from your next sign-in"
                        )
                        .into(),
                        Some(false) => l!(
                            "لن يبدأ مع Windows بعد التطبيق، ويبقى البرنامج مثبّتًا",
                            "Won't start with Windows after you apply. The app stays installed."
                        )
                        .into(),
                        None => "".into(),
                    },
                    on: staged.unwrap_or(e.enabled),
                    staged: staged.is_some(),
                    missing: e.missing,
                });
            }
        }
        if !out.is_empty() {
            out.push(StartupItem {
                kind: 2,
                ..Default::default()
            });
        }
        out
    }

    pub fn startup_status(&self) -> String {
        let on = self.startup.iter().filter(|e| e.enabled).count();
        lf!(
            "{on} من {} تبدأ مع Windows",
            "{on} of {} start with Windows",
            self.startup.len()
        )
    }

    // -------------------------------------------------------------- Services page

    pub fn load_services(ex: &mut dyn Executor) -> Result<Vec<SvcRow>, String> {
        let windir = std::env::var("SystemRoot")
            .unwrap_or_else(|_| r"C:\Windows".into())
            .to_lowercase();
        let list = rwm_win::services::list().map_err(|e| e.to_string())?;
        Ok(list
            .into_iter()
            .filter(|s| !s.per_user)
            .map(|s| {
                let mode = manage::service_mode(ex, &s.name)
                    .map(|m| m.0)
                    .unwrap_or(StartMode::Other);
                let image = rwm_win::startup::expand(&s.image).to_lowercase();
                let third_party = !image.trim_start_matches('"').starts_with(&windir);
                SvcRow {
                    s,
                    mode,
                    third_party,
                }
            })
            .collect())
    }

    /// Re-read start types after a change (status and names stay).
    pub fn refresh_service_modes(&mut self, ex: &mut dyn Executor) {
        if let Some(list) = &mut self.services {
            for r in list.iter_mut() {
                if let Ok((m, _, _)) = manage::service_mode(ex, &r.s.name) {
                    r.mode = m;
                }
            }
        }
    }

    /// Stages a service's start mode from a settings file. False when this PC has no such
    /// service, it is protected, or it is set so already.
    pub fn stage_service_named(&mut self, name: &str, want: StartMode) -> bool {
        let Some(row) = self.services.as_ref().and_then(|l| l.iter().find(|r| r.s.name.eq_ignore_ascii_case(name))) else { return false };
        let id = manage::service_id(&row.s.name);
        self.pick_service(&id, want.index());
        self.staged_services.contains_key(&id)
    }

    /// Stages turning off the startup apps with this name. Returns how many.
    pub fn stage_startup_off_named(&mut self, name: &str) -> usize {
        let ids: Vec<String> = self.startup.iter().filter(|e| e.enabled && e.name.eq_ignore_ascii_case(name) && !self.staged_startup.contains_key(&e.id())).map(|e| e.id()).collect();
        for id in &ids {
            self.staged_startup.insert(id.clone(), false);
        }
        ids.len()
    }

    pub fn pick_service(&mut self, id: &str, mode: i32) {
        let Some(want) = StartMode::from_index(mode) else {
            return;
        };
        let Some(row) = self
            .services
            .as_ref()
            .and_then(|l| l.iter().find(|r| manage::service_id(&r.s.name) == id))
        else {
            return;
        };
        if is_protected_service(&row.s.name) || row.mode == StartMode::Other {
            return;
        }
        if want == row.mode {
            self.staged_services.remove(id);
        } else {
            self.staged_services.insert(id.to_string(), want);
        }
    }

    fn visible_services(&self) -> Vec<&SvcRow> {
        let q = self.query.trim().to_lowercase();
        self.services
            .iter()
            .flatten()
            .filter(|r| match self.svc_filter {
                1 => r.s.status == Status::Running,
                2 => r.third_party,
                _ => true,
            })
            .filter(|r| {
                q.is_empty()
                    || r.s.display.to_lowercase().contains(&q)
                    || r.s.name.to_lowercase().contains(&q)
                    || r.s.description.to_lowercase().contains(&q)
            })
            .collect()
    }

    pub fn service_items(&self) -> Vec<ServiceItem> {
        let mut out: Vec<ServiceItem> = self
            .visible_services()
            .into_iter()
            .map(|r| {
                let id = manage::service_id(&r.s.name);
                let staged = self.staged_services.get(&id).copied();
                let protected = is_protected_service(&r.s.name);
                let locked = protected || r.mode == StartMode::Other;
                ServiceItem {
                    kind: 1,
                    id: id.into(),
                    display: r.s.display.clone().into(),
                    desc: r
                        .s
                        .description
                        .lines()
                        .next()
                        .unwrap_or_default()
                        .to_string()
                        .into(),
                    status: match r.s.status {
                        Status::Stopped => 0,
                        Status::Running => 1,
                        Status::Changing => 2,
                    },
                    mode: staged.unwrap_or(r.mode).index(),
                    staged: staged.is_some(),
                    locked,
                    lock_text: if protected {
                        lf!(
                            "{}، أساسية للنظام",
                            "{}, essential to Windows",
                            mode_ar(r.mode)
                        )
                        .into()
                    } else {
                        mode_ar(r.mode).into()
                    },
                    note: match staged {
                        Some(m) => lf!(
                            "سيصبح «{}» عند التطبيق، وهو الآن «{}»",
                            "Changes from “{1}” to “{0}” when you apply",
                            mode_ar(m),
                            mode_ar(r.mode)
                        )
                        .into(),
                        None => "".into(),
                    },
                }
            })
            .collect();
        if !out.is_empty() {
            out.push(ServiceItem {
                kind: 2,
                ..Default::default()
            });
        }
        out
    }

    pub fn services_summary(&self) -> String {
        let v = self.visible_services();
        if self.services.is_none() {
            return String::new();
        }
        let running = v.iter().filter(|r| r.s.status == Status::Running).count();
        lf!(
            "{}، تعمل منها {running}",
            "{}, {running} running",
            count(
                v.len(),
                ["خدمة واحدة", "خدمتان", "خدمات", "خدمة"],
                ["service", "services"]
            )
        )
    }

    // -------------------------------------------------------------- staging

    pub fn staged_count(&self) -> usize {
        self.staged_startup.len() + self.staged_services.len() + self.staged_tasks.len()
    }

    pub fn clear_staged(&mut self) {
        self.staged_startup.clear();
        self.staged_services.clear();
        self.staged_tasks.clear();
    }

    pub fn needs_admin(&self) -> bool {
        !self.staged_services.is_empty()
            || !self.staged_tasks.is_empty()
            || self.staged_startup.keys().any(|id| {
                self.startup
                    .iter()
                    .any(|e| e.id() == *id && e.approval.needs_admin())
            })
    }

    pub fn changes(&self, ex: &mut dyn Executor) -> Result<Vec<Change>, String> {
        let mut out = Vec::new();
        for (id, on) in &self.staged_startup {
            if let Some(e) = self.startup.iter().find(|e| e.id() == *id) {
                out.extend(manage::startup_change(e, *on));
            }
        }
        for (id, want) in &self.staged_services {
            out.extend(manage::service_plan(ex, svc_name(id), *want)?);
        }
        for (id, on) in &self.staged_tasks {
            out.extend(manage::task_change(ex, task_path(id), *on)?);
        }
        Ok(out)
    }

    fn service_display(&self, id: &str) -> String {
        self.services
            .iter()
            .flatten()
            .find(|r| manage::service_id(&r.s.name) == id)
            .map(|r| r.s.display.clone())
            .unwrap_or_else(|| svc_name(id).to_string())
    }

    /// Parts of the journal label for the staged tool changes.
    pub fn label_parts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        let name = |id: &String| {
            self.startup
                .iter()
                .find(|e| e.id() == *id)
                .map(|e| e.name.clone())
                .unwrap_or_default()
        };
        let off: Vec<_> = self
            .staged_startup
            .iter()
            .filter(|(_, on)| !**on)
            .map(|(id, _)| name(id))
            .collect();
        let on: Vec<_> = self
            .staged_startup
            .iter()
            .filter(|(_, on)| **on)
            .map(|(id, _)| name(id))
            .collect();
        if !off.is_empty() {
            parts.push(lf!(
                "إيقاف البدء التلقائي: {}",
                "Turn off startup: {}",
                off.join(comma())
            ));
        }
        if !on.is_empty() {
            parts.push(lf!(
                "البدء مع Windows: {}",
                "Start with Windows: {}",
                on.join(comma())
            ));
        }
        for (id, m) in &self.staged_services {
            parts.push(lf!(
                "الخدمة «{}»: {}",
                "Service “{}”: {}",
                self.service_display(id),
                mode_ar(*m)
            ));
        }
        let task = |on: bool| -> Vec<String> {
            self.staged_tasks
                .iter()
                .filter(|(_, v)| **v == on)
                .map(|(id, _)| task_name(task_path(id)).to_string())
                .collect()
        };
        let (off, on) = (task(false), task(true));
        if !off.is_empty() {
            parts.push(lf!(
                "تعطيل المهام: {}",
                "Turn off tasks: {}",
                off.join(comma())
            ));
        }
        if !on.is_empty() {
            parts.push(lf!(
                "تفعيل المهام: {}",
                "Turn on tasks: {}",
                on.join(comma())
            ));
        }
        parts
    }

    /// Review rows: one per staged entry, in words rather than raw registry data.
    pub fn preview(&self) -> Vec<(String, String, String, String)> {
        let mut out = Vec::new();
        for (id, on) in &self.staged_startup {
            if let Some(e) = self.startup.iter().find(|e| e.id() == *id) {
                let word = |b: bool| {
                    if b {
                        l!("يبدأ مع Windows", "Starts with Windows")
                    } else {
                        l!("متوقف", "Off")
                    }
                };
                out.push((
                    e.name.clone(),
                    e.approval.to_string(),
                    word(e.enabled).to_string(),
                    word(*on).to_string(),
                ));
            }
        }
        for (id, want) in &self.staged_services {
            let now = self
                .services
                .iter()
                .flatten()
                .find(|r| manage::service_id(&r.s.name) == *id)
                .map(|r| r.mode)
                .unwrap_or(StartMode::Other);
            let (st, _) = service_targets(svc_name(id));
            out.push((
                self.service_display(id),
                st.to_string(),
                mode_ar(now).into(),
                mode_ar(*want).into(),
            ));
        }
        for (id, on) in &self.staged_tasks {
            let path = task_path(id);
            let word = |b: bool| {
                if b {
                    l!("مفعّلة", "On")
                } else {
                    l!("معطّلة", "Off")
                }
            };
            out.push((
                task_name(path).to_string(),
                ltr(path),
                word(!*on).into(),
                word(*on).into(),
            ));
        }
        out
    }

    // -------------------------------------------------------------- Tasks page

    pub fn toggle_task(&mut self, id: &str) {
        let path = task_path(id);
        if rwm_core::policy::is_protected_task(path) {
            return;
        }
        let Some(t) = self.tasks.iter().flatten().find(|t| t.path == path) else {
            return;
        };
        let wanted = !self.staged_tasks.get(id).copied().unwrap_or(t.enabled);
        if wanted == t.enabled {
            self.staged_tasks.remove(id);
        } else {
            self.staged_tasks.insert(id.to_string(), wanted);
        }
    }

    fn visible_tasks(&self) -> Vec<&Task> {
        let q = self.query.trim().to_lowercase();
        self.tasks
            .iter()
            .flatten()
            .filter(|t| match self.task_filter {
                0 => !is_microsoft(t),
                1 => is_microsoft(t),
                _ => true,
            })
            .filter(|t| {
                q.is_empty()
                    || t.path.to_lowercase().contains(&q)
                    || t.description.to_lowercase().contains(&q)
                    || t.command.to_lowercase().contains(&q)
            })
            .collect()
    }

    pub fn task_items(&self) -> Vec<TaskItem> {
        let mut out: Vec<TaskItem> = self
            .visible_tasks()
            .into_iter()
            .map(|t| {
                let id = manage::task_id(&t.path);
                let staged = self.staged_tasks.get(&id).copied();
                let mut when = Vec::new();
                match t.last_run {
                    Some(l) => when.push(lf!("آخر تشغيل {}", "Last run {}", relative_ar(l))),
                    None => when.push(l!("لم تعمل بعد", "Hasn't run yet").to_string()),
                }
                if let Some(n) = t.next_run.filter(|_| t.enabled) {
                    when.push(lf!("التالي {}", "Next run {}", relative_ar(n)));
                }
                let detail = if !t.command.is_empty() {
                    &t.command
                } else {
                    &t.description
                };
                TaskItem {
                    kind: 1,
                    id: id.into(),
                    name: t.name.clone().into(),
                    folder: if t.folder == "\\" {
                        "".into()
                    } else {
                        ltr(&t.folder).into()
                    },
                    detail: ltr(detail.lines().next().unwrap_or_default()).into(),
                    when: when.join(comma()).into(),
                    on: staged.unwrap_or(t.enabled),
                    staged: staged.is_some(),
                    locked: rwm_core::policy::is_protected_task(&t.path),
                    running: t.state == TaskState::Running,
                    failed: t.last_run.is_some()
                        && rwm_win::tasks::result_is_failure(t.last_result),
                    note: match staged {
                        Some(true) => l!("ستُفعَّل عند التطبيق", "Turns on when you apply").into(),
                        Some(false) => l!(
                            "ستُعطَّل عند التطبيق، ولن تعمل حتى تفعّلها من جديد",
                            "Turns off when you apply and won't run until you turn it back on"
                        )
                        .into(),
                        None => "".into(),
                    },
                }
            })
            .collect();
        if !out.is_empty() {
            out.push(TaskItem {
                kind: 2,
                ..Default::default()
            });
        }
        out
    }

    pub fn tasks_summary(&self) -> String {
        if self.tasks.is_none() {
            return String::new();
        }
        let v = self.visible_tasks();
        let off = v.iter().filter(|t| !t.enabled).count();
        let failed = v
            .iter()
            .filter(|t| t.last_run.is_some() && rwm_win::tasks::result_is_failure(t.last_result))
            .count();
        if v.is_empty() {
            return String::new();
        }
        let mut s = count(
            v.len(),
            ["مهمة واحدة", "مهمتان", "مهام", "مهمة"],
            ["task", "tasks"],
        );
        s.push_str(&match off {
            0 => l!("، كلها مفعّلة", ", all on").to_string(),
            n if n == v.len() => l!("، كلها معطّلة", ", all off").to_string(),
            n => lf!("، المعطّل منها {n}", ", {n} off"),
        });
        match failed {
            0 => {}
            1 => s.push_str(l!("، وفشل آخر تشغيل لإحداها", ", and 1 failed its last run")),
            n => s.push_str(&lf!(
                "، وفشل آخر تشغيل لـ{n} منها",
                ", and {n} failed their last run"
            )),
        }
        s
    }

    // -------------------------------------------------------------- Events page

    fn visible_events(&self) -> Vec<&Group> {
        let q = self.query.trim().to_lowercase();
        self.events
            .iter()
            .flatten()
            .filter(|g| !self.errors_only || g.level != Level::Warning)
            .filter(|g| {
                q.is_empty()
                    || g.provider.to_lowercase().contains(&q)
                    || g.message.to_lowercase().contains(&q)
                    || g.id.to_string() == q
            })
            .collect()
    }

    pub fn event_items(&self) -> Vec<EventItem> {
        let mut out: Vec<EventItem> = self
            .visible_events()
            .into_iter()
            .map(|g| EventItem {
                kind: 1,
                id: format!("{}/{}/{:?}", g.provider, g.id, g.level).into(),
                level: match g.level {
                    Level::Critical => 0,
                    Level::Error => 1,
                    Level::Warning => 2,
                },
                title: lf!(
                    "\u{200F}{}، الحدث {}",
                    "{}, event {}",
                    ltr(&g.provider),
                    g.id
                )
                .into(),
                message: if g.message.is_empty() {
                    l!(
                        "لم يترك مصدر هذا الحدث وصفًا مقروءًا.",
                        "The source of this event left no readable description."
                    )
                    .into()
                } else {
                    g.message
                        .split_whitespace()
                        .collect::<Vec<_>>()
                        .join(" ")
                        .into()
                },
                when: if g.count > 1 {
                    lf!(
                        "آخر مرة {}، وأول مرة {}",
                        "Last {}, first {}",
                        relative_ar(g.last),
                        relative_ar(g.first)
                    )
                } else {
                    relative_ar(g.last)
                }
                .into(),
                count: if g.count > 1 {
                    lf!(
                        "تكرر {}",
                        "Repeated {}",
                        count(g.count, ["مرة", "مرتين", "مرات", "مرة"], ["time", "times"])
                    )
                    .into()
                } else {
                    "".into()
                },
            })
            .collect();
        if !out.is_empty() {
            out.push(EventItem {
                kind: 2,
                ..Default::default()
            });
        }
        out
    }

    pub fn events_summary(&self) -> String {
        let Some(all) = &self.events else {
            return String::new();
        };
        let errors: usize = all
            .iter()
            .filter(|g| g.level != Level::Warning)
            .map(|g| g.count)
            .sum();
        let warnings: usize = all
            .iter()
            .filter(|g| g.level == Level::Warning)
            .map(|g| g.count)
            .sum();
        let part = |n: usize, none: &str, forms: [&str; 4], en: [&str; 2]| {
            if n == 0 {
                none.to_string()
            } else {
                count(n, forms, en)
            }
        };
        lf!(
            "آخر {EVENT_DAYS} أيام: {}، و{}",
            "Last {EVENT_DAYS} days: {}, {}",
            part(
                errors,
                l!("لا أخطاء", "no errors"),
                ["خطأ واحد", "خطآن", "أخطاء", "خطأً"],
                ["error", "errors"]
            ),
            part(
                warnings,
                l!("لا تحذيرات", "no warnings"),
                ["تحذير واحد", "تحذيران", "تحذيرات", "تحذيرًا"],
                ["warning", "warnings"]
            ),
        )
    }

    // -------------------------------------------------------------- home

    pub fn tool_cards(&self) -> Vec<CategoryItem> {
        let m = self.memory;
        let svc = match &self.services {
            Some(l) => lf!(
                "{} تعمل الآن",
                "{} running now",
                count(
                    l.iter().filter(|r| r.s.status == Status::Running).count(),
                    ["خدمة واحدة", "خدمتان", "خدمات", "خدمة"],
                    ["service", "services"]
                )
            ),
            None => l!("اختر طريقة بدء كل خدمة", "Choose how each service starts").into(),
        };
        [
            (
                "system",
                l!("النظام", "System"),
                "\u{E7F8}",
                lf!(
                    "{} نواة، {} ذاكرة",
                    "{} cores, {} memory",
                    self.fixed.cpu.cores,
                    size_ar(m.total)
                ),
            ),
            (
                "processes",
                l!("العمليات", "Processes"),
                "\u{E9D9}",
                count(
                    self.procs.len(),
                    ["عملية واحدة", "عمليتان", "عمليات تعمل", "عملية تعمل"],
                    ["process running", "processes running"],
                ),
            ),
            (
                "startup",
                l!("بدء التشغيل", "Startup apps"),
                "\u{E768}",
                self.startup_status(),
            ),
            ("services", l!("الخدمات", "Services"), "\u{E912}", svc),
            (
                "tasks",
                l!("المهام المجدولة", "Scheduled tasks"),
                "\u{E787}",
                match &self.tasks {
                    Some(l) => count(
                        l.iter().filter(|t| !is_microsoft(t)).count(),
                        [
                            "مهمة واحدة من جهات أخرى",
                            "مهمتان من جهات أخرى",
                            "مهام من جهات أخرى",
                            "مهمة من جهات أخرى",
                        ],
                        ["task from other publishers", "tasks from other publishers"],
                    ),
                    None => l!(
                        "ما يعمل في الخلفية بجدول زمني",
                        "What runs in the background on a schedule"
                    )
                    .into(),
                },
            ),
            (
                "events",
                l!("الأحداث", "Events"),
                "\u{E7BA}",
                match &self.events {
                    Some(l) => {
                        let n: usize = l
                            .iter()
                            .filter(|g| g.level != Level::Warning)
                            .map(|g| g.count)
                            .sum();
                        if n == 0 {
                            l!("لا أخطاء في آخر 7 أيام", "No errors in the last 7 days").into()
                        } else {
                            lf!(
                                "{} في آخر 7 أيام",
                                "{} in the last 7 days",
                                count(n, ["خطأ واحد", "خطآن", "أخطاء", "خطأً"], ["error", "errors"])
                            )
                        }
                    }
                    None => l!(
                        "أخطاء Windows وتحذيراته الأخيرة",
                        "Recent Windows errors and warnings"
                    )
                    .into(),
                },
            ),
        ]
        .into_iter()
        .map(|(id, label, icon, status)| CategoryItem {
            id: id.into(),
            label: label.into(),
            desc: "".into(),
            icon: icon.into(),
            status: status.into(),
            progress: -1.0,
            staged: match id {
                "startup" => self.staged_startup.len() as i32,
                "services" => self.staged_services.len() as i32,
                "tasks" => self.staged_tasks.len() as i32,
                _ => 0,
            },
        })
        .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arabic_dates_and_durations() {
        assert_eq!(date_ar(0), "1 يناير 1970");
        assert_eq!(date_ar(1_766_448_000), "23 ديسمبر 2025");
        assert_eq!(uptime_ar(59), "دقيقة");
        assert_eq!(uptime_ar(2 * 86400 + 3 * 3600), "يومان و3 ساعات");
        assert_eq!(uptime_ar(3600 + 120), "ساعة ودقيقتان");
    }
}
