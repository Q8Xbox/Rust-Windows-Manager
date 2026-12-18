//! The full scan on Home: one press reads security, junk, startup programs, free space on the
//! system drive and tweaks that changed back, then shows one row per area. Every part reads
//! only; fixes go through the same review, confirmation and History as everywhere else.

use crate::ui::ScanRow;

/// What one area found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    /// Still being read.
    Pending,
    Good,
    Advice,
    Risk,
}

/// What the scan has read so far; None while an area is still being read.
#[derive(Debug, Clone, Default)]
pub struct Found {
    /// (tone, titles of the checks that are not fine)
    pub security: Option<(Tone, Vec<String>)>,
    /// Bytes the cleaner would delete.
    pub junk: Option<u64>,
    /// (enabled entries, enabled entries whose program is gone)
    pub startup: Option<(usize, usize)>,
    /// System drive (free, total).
    pub disk: Option<(u64, u64)>,
    /// (the worst disk's health, how many disks)
    pub health: Option<(rwm_core::health::Health, usize)>,
    /// Devices that aren't working or wait for a restart.
    pub devices: Option<usize>,
    /// Tweaks something changed back.
    pub reverted: usize,
}

/// Junk below this is not worth a row of its own attention.
pub const JUNK_WORTH: u64 = 200 * 1024 * 1024;
const GB: u64 = 1024 * 1024 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    pub key: &'static str,
    pub title: &'static str,
    pub detail: String,
    pub tone: Tone,
    /// Button label; empty for none.
    pub action: &'static str,
}

pub fn rows(f: &Found) -> Vec<Row> {
    let pending = || l!("جارٍ الفحص…", "Checking…").to_string();
    let mut out = Vec::new();

    out.push(match &f.security {
        None => Row {
            key: "security",
            title: l!("الأمان", "Security"),
            detail: pending(),
            tone: Tone::Pending,
            action: "",
        },
        Some((tone, names)) if names.is_empty() => Row {
            key: "security",
            title: l!("الأمان", "Security"),
            detail: l!(
                "مكافحة الفيروسات والجدار والتحديثات وبقية الفحوص سليمة.",
                "Antivirus, the firewall, updates and the other checks are fine."
            )
            .into(),
            tone: *tone,
            action: "",
        },
        Some((tone, names)) => Row {
            key: "security",
            title: l!("الأمان", "Security"),
            detail: lf!(
                "يحتاج انتباهك: {}.",
                "Needs attention: {}.",
                names.join(crate::lang::comma())
            ),
            tone: *tone,
            action: l!("اعرض", "View"),
        },
    });

    out.push(match f.junk {
        None => Row {
            key: "junk",
            title: l!("الملفات غير اللازمة", "Unneeded files"),
            detail: pending(),
            tone: Tone::Pending,
            action: "",
        },
        Some(b) if b >= JUNK_WORTH => Row {
            key: "junk",
            title: l!("الملفات غير اللازمة", "Unneeded files"),
            detail: lf!(
                "يمكن تحرير {} من الملفات المؤقتة وذاكرات التخزين.",
                "{} of temporary files and caches can be freed.",
                crate::manage::size_ar(b)
            ),
            tone: Tone::Advice,
            action: l!("نظّف", "Clean up"),
        },
        Some(b) => Row {
            key: "junk",
            title: l!("الملفات غير اللازمة", "Unneeded files"),
            detail: if b == 0 {
                l!("لا شيء يستحق التنظيف.", "Nothing worth cleaning.").into()
            } else {
                lf!(
                    "{} فقط، لا يستحق التنظيف الآن.",
                    "Only {}, not worth cleaning yet.",
                    crate::manage::size_ar(b)
                )
            },
            tone: Tone::Good,
            action: "",
        },
    });

    out.push(match f.startup {
        None => Row {
            key: "startup",
            title: l!("بدء التشغيل", "Startup"),
            detail: pending(),
            tone: Tone::Pending,
            action: "",
        },
        Some((_, broken)) if broken > 0 => Row {
            key: "startup",
            title: l!("بدء التشغيل", "Startup"),
            detail: lf!(
                "{} يشير إلى برنامج لم يعد موجودًا.",
                "{} pointing to a program that is no longer there.",
                crate::lang::count(
                    broken,
                    ["إدخال واحد", "إدخالان", "إدخالات", "إدخالًا"],
                    ["entry", "entries"]
                )
            ),
            tone: Tone::Advice,
            action: l!("اعرض", "View"),
        },
        Some((on, _)) => Row {
            key: "startup",
            title: l!("بدء التشغيل", "Startup"),
            detail: if on == 0 {
                l!(
                    "لا يبدأ أي برنامج مع Windows.",
                    "No programs start with Windows."
                )
                .into()
            } else {
                lf!(
                    "{} مع Windows.",
                    "{} with Windows.",
                    crate::lang::count(
                        on,
                        [
                            "يبدأ برنامج واحد",
                            "يبدأ برنامجان",
                            "برامج تبدأ",
                            "برنامجًا يبدأ"
                        ],
                        ["program starts", "programs start"]
                    )
                )
            },
            // many programs at sign-in slow it down; none of them is a fault
            tone: if on > 10 { Tone::Advice } else { Tone::Good },
            action: if on > 10 {
                l!("راجعها", "Review")
            } else {
                ""
            },
        },
    });

    out.push(match f.disk {
        None => Row {
            key: "disk",
            title: l!("مساحة قرص النظام", "System drive space"),
            detail: pending(),
            tone: Tone::Pending,
            action: "",
        },
        Some((free, total)) => {
            let tone = if free < 5 * GB || free * 100 < total * 5 {
                Tone::Risk
            } else if free < 15 * GB || free * 100 < total * 10 {
                Tone::Advice
            } else {
                Tone::Good
            };
            Row {
                key: "disk",
                title: l!("مساحة قرص النظام", "System drive space"),
                detail: lf!(
                    "متاح {} من {}.",
                    "{} free of {}.",
                    crate::manage::size_ar(free),
                    crate::manage::size_ar(total)
                ),
                tone,
                action: if tone == Tone::Good {
                    ""
                } else {
                    l!("اعرض ما يشغلها", "See what fills it")
                },
            }
        }
    });

    out.push({
        use rwm_core::health::Health;
        let title = l!("صحة الأقراص", "Disk health");
        match f.health {
            None => Row { key: "health", title, detail: pending(), tone: Tone::Pending, action: "" },
            Some((_, 0)) => Row {
                key: "health",
                title,
                detail: l!("لا يذكر Windows أقراصًا يمكن قراءة حالتها.", "Windows lists no disks whose health it can read.").into(),
                tone: Tone::Good,
                action: "",
            },
            Some((Health::Healthy | Health::Unknown, n)) => Row {
                key: "health",
                title,
                detail: if n == 1 {
                    l!("القرص سليم.", "The disk is healthy.").to_string()
                } else {
                    lf!("الأقراص كلها سليمة ({}).", "All {} disks are healthy.", n)
                },
                tone: Tone::Good,
                action: "",
            },
            Some((Health::Warning, _)) => Row {
                key: "health",
                title,
                detail: l!("قرص يحتاج انتباهًا. انسخ ما يهمّك احتياطيًا.", "A disk needs attention. Back up what matters.").into(),
                tone: Tone::Advice,
                action: l!("اعرض الأقراص", "See disks"),
            },
            Some((Health::Unhealthy, _)) => Row {
                key: "health",
                title,
                detail: l!("قرص في خطر. انسخ ملفاتك احتياطيًا الآن.", "A disk is at risk. Back up your files now.").into(),
                tone: Tone::Risk,
                action: l!("اعرض الأقراص", "See disks"),
            },
        }
    });

    out.push({
        let title = l!("الأجهزة", "Devices");
        match f.devices {
            None => Row { key: "devices", title, detail: pending(), tone: Tone::Pending, action: "" },
            Some(0) => Row {
                key: "devices",
                title,
                detail: l!("كلها تعمل.", "All working.").into(),
                tone: Tone::Good,
                action: "",
            },
            Some(n) => Row {
                key: "devices",
                title,
                detail: if n == 1 {
                    l!("جهاز واحد لا يعمل كما يجب.", "A device isn't working properly.").to_string()
                } else {
                    lf!("أجهزة لا تعمل كما يجب: {}.", "{} devices aren't working properly.", n)
                },
                tone: Tone::Advice,
                action: l!("اعرض الأجهزة", "See devices"),
            },
        }
    });

    out.push(if f.reverted == 0 {
        Row {
            key: "reverted",
            title: l!("تعديلاتك", "Your tweaks"),
            detail: l!("كلها كما طبّقتها.", "All as you applied them.").into(),
            tone: Tone::Good,
            action: "",
        }
    } else {
        Row {
            key: "reverted",
            title: l!("تعديلاتك", "Your tweaks"),
            detail: lf!(
                "{} بعد التطبيق، ربما بتحديث لـ Windows.",
                "{} changed back after being applied, maybe by a Windows update.",
                crate::lang::count(
                    f.reverted,
                    [
                        "تغيّر تعديل واحد",
                        "تغيّر تعديلان",
                        "تعديلات تغيّرت",
                        "تعديلًا تغيّر"
                    ],
                    ["tweak", "tweaks"]
                )
            ),
            tone: Tone::Advice,
            action: l!("أعد تطبيقها", "Apply again"),
        }
    });
    out
}

/// (headline, tone for the card: 0 checking, 1 good, 2 advice, 3 risk)
pub fn headline(list: &[Row]) -> (String, i32) {
    if list.iter().any(|r| r.tone == Tone::Pending) {
        return (l!("جارٍ فحص جهازك…", "Scanning your PC…").into(), 0);
    }
    let issues = list
        .iter()
        .filter(|r| matches!(r.tone, Tone::Advice | Tone::Risk))
        .count();
    let risk = list.iter().any(|r| r.tone == Tone::Risk);
    if issues == 0 {
        (l!("جهازك بحالة جيدة", "Your PC is in good shape").into(), 1)
    } else {
        (
            lf!(
                "وجد الفحص {}",
                "The scan found {}",
                crate::lang::count(
                    issues,
                    ["أمرًا واحدًا", "أمرين", "أمور", "أمرًا"],
                    ["thing to look at", "things to look at"]
                )
            ),
            if risk { 3 } else { 2 },
        )
    }
}

/// The scan's own state; the areas it reads live in the other page models.
#[derive(Default)]
pub struct Scan {
    /// When the last scan started.
    pub at: Option<u64>,
    /// Set by the off-screen renderer: shown instead of this machine's readings.
    pub sample: Option<Found>,
}

pub fn ui_rows(list: &[Row], busy: bool) -> Vec<ScanRow> {
    list.iter()
        .map(|r| {
            let (glyph, tone) = match r.tone {
                Tone::Pending => ("", 0),
                Tone::Good => ("\u{E73E}", 1),
                Tone::Advice => ("\u{E7BA}", 2),
                Tone::Risk => ("\u{EA39}", 3),
            };
            ScanRow {
                key: r.key.into(),
                title: r.title.into(),
                detail: r.detail.clone().into(),
                glyph: glyph.into(),
                tone,
                pending: r.tone == Tone::Pending,
                action: r.action.into(),
                enabled: !busy,
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn all_good() -> Found {
        Found {
            security: Some((Tone::Good, vec![])),
            junk: Some(10 << 20),
            startup: Some((4, 0)),
            disk: Some((200 * GB, 500 * GB)),
            health: Some((rwm_core::health::Health::Healthy, 2)),
            devices: Some(0),
            reverted: 0,
        }
    }

    #[test]
    fn waits_for_every_area() {
        let mut f = all_good();
        f.junk = None;
        assert_eq!(headline(&rows(&f)).1, 0);
        assert_eq!(headline(&rows(&all_good())).1, 1);
    }

    #[test]
    fn counts_what_needs_a_look() {
        let mut f = all_good();
        f.junk = Some(3 * GB);
        f.startup = Some((5, 2));
        f.reverted = 1;
        let list = rows(&f);
        assert_eq!(list.iter().filter(|r| r.tone == Tone::Advice).count(), 3);
        assert_eq!(headline(&list).1, 2);
        // a nearly full system drive is a risk, whatever its size
        f.disk = Some((3 * GB, 1000 * GB));
        assert_eq!(headline(&rows(&f)).1, 3);
        f.disk = Some((80 * GB, 1000 * GB));
        assert_eq!(
            rows(&f).iter().find(|r| r.key == "disk").unwrap().tone,
            Tone::Advice
        );
    }

    #[test]
    fn every_problem_row_has_an_action() {
        let f = Found {
            security: Some((Tone::Risk, vec!["Antivirus".into()])),
            junk: Some(2 * GB),
            startup: Some((20, 0)),
            disk: Some((GB, 100 * GB)),
            health: Some((rwm_core::health::Health::Unhealthy, 1)),
            devices: Some(2),
            reverted: 3,
        };
        for r in rows(&f) {
            assert!(r.tone == Tone::Good || !r.action.is_empty(), "{r:?}");
        }
    }
}
