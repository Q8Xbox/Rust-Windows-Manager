//! The Disk health and boot time page: what Windows reports about each disk (no permission
//! needed), and, after one administrator prompt, the disks' own counters and the boot history.

use crate::manage::size_ar;
use crate::ui::{BootRow, HealthDisk, SlowRow, ago_ar};
use rwm_core::health::{Counters, Details, Disk, HOT, Health, Media, SlowKind, WEAR_ADVICE, assess, slowest, typical_ms};

#[derive(Default)]
pub struct HealthPage {
    pub disks: Option<Result<Vec<Disk>, String>>,
    pub loading: bool,
    pub details: Option<Details>,
    pub reading: bool,
    /// When the details were read (Unix seconds).
    pub at: Option<u64>,
}

fn tone(h: Health) -> i32 {
    match h {
        Health::Healthy => 1,
        Health::Warning => 2,
        Health::Unhealthy => 3,
        Health::Unknown => 0,
    }
}

/// "31 s", "4.2 s"
pub fn secs(ms: u32) -> String {
    let s = ms as f64 / 1000.0;
    let n = if s < 10.0 { format!("{s:.1}") } else { format!("{s:.0}") };
    lf!("{} ث", "{} s", n)
}

impl HealthPage {
    fn counters(&self, id: &str) -> Option<&Counters> {
        self.details.as_ref()?.counters.iter().find(|(d, _)| d == id).map(|(_, c)| c)
    }

    /// The worst disk, as the full scan shows it; `None` until the disks are read.
    pub fn worst(&self) -> Option<Health> {
        let disks = self.disks.as_ref()?.as_ref().ok()?;
        Some(disks.iter().map(|d| assess(d, self.counters(&d.id))).max().unwrap_or(Health::Healthy))
    }

    pub fn disk_rows(&self) -> Vec<HealthDisk> {
        let Some(Ok(disks)) = &self.disks else { return Vec::new() };
        disks
            .iter()
            .map(|d| {
                let c = self.counters(&d.id);
                let h = assess(d, c);
                let kind = match d.media {
                    Media::Ssd => "SSD",
                    Media::Hdd => l!("قرص صلب", "Hard disk"),
                    Media::Unknown => l!("قرص", "Disk"),
                };
                let detail = [d.bus.as_str(), kind].iter().filter(|s| !s.is_empty()).copied().collect::<Vec<_>>().join(" ");
                HealthDisk {
                    name: d.name.clone().into(),
                    detail: format!("{detail}{}{}", crate::lang::comma(), size_ar(d.size)).into(),
                    counters: match c {
                        Some(c) if c.is_empty() => l!("لا يُبلغ هذا القرص عن عدّاداته.", "This disk doesn't report its counters.").into(),
                        Some(c) => counters_text(c).into(),
                        None => "".into(),
                    },
                    tone: tone(h),
                    status: match h {
                        Health::Healthy => l!("سليم", "Healthy"),
                        Health::Warning => l!("يحتاج انتباهًا", "Needs attention"),
                        Health::Unhealthy => l!("في خطر", "At risk"),
                        Health::Unknown => l!("غير معروف", "Unknown"),
                    }
                    .into(),
                    advice: advice(h, c).into(),
                }
            })
            .collect()
    }

    /// (head, sub, tone) of the summary card.
    pub fn summary(&self) -> (String, String, i32) {
        let sub_before = l!(
            "الحالة كما يسجّلها Windows. الحرارة والاستهلاك وساعات التشغيل ومدة الإقلاع تحتاج إذن المسؤول.",
            "Health as Windows reports it. Temperature, wear, hours on and boot times need administrator permission."
        );
        match &self.disks {
            None => (l!("جارٍ قراءة الأقراص…", "Reading your disks…").into(), sub_before.into(), 0),
            Some(Err(e)) => (l!("تعذّرت قراءة الأقراص", "Couldn't read your disks").into(), e.clone(), 3),
            Some(Ok(disks)) if disks.is_empty() => (
                l!("لا توجد أقراص لقراءة حالتها", "No disks to read").into(),
                l!(
                    "لا يذكر Windows أي قرص هنا. يحدث هذا في الأجهزة الافتراضية وبعض وحدات التخزين.",
                    "Windows lists no disks here. This happens in virtual machines and with some storage controllers."
                )
                .into(),
                0,
            ),
            Some(Ok(disks)) => {
                let bad = disks.iter().filter(|d| assess(d, self.counters(&d.id)) > Health::Healthy).count();
                let head = if bad == 0 {
                    l!("أقراصك سليمة", "Your disks are healthy").to_string()
                } else {
                    match bad {
                        1 => l!("قرص واحد يحتاج انتباهًا", "1 disk needs attention").to_string(),
                        2 => l!("قرصان يحتاجان انتباهًا", "2 disks need attention").to_string(),
                        n => lf!("{} تحتاج انتباهًا", "{} need attention", crate::lang::count(n, ["قرص واحد", "قرصان", "أقراص", "قرصًا"], ["disk", "disks"])),
                    }
                };
                let sub = match self.at {
                    Some(at) => lf!(
                        "قُرئت التفاصيل {}. العدّادات من كل قرص نفسه، وبعض الأقراص لا تُبلغ عنها كلها.",
                        "Details read {}. The counters come from each disk itself, and some disks don't report them all.",
                        ago_ar(at)
                    ),
                    None => sub_before.into(),
                };
                (head, sub, tone(self.worst().unwrap_or(Health::Unknown)))
            }
        }
    }

    /// (head, sub, recent boots, what slowed them).
    pub fn boot_text(&self) -> (String, String, Vec<BootRow>, Vec<SlowRow>) {
        let Some(d) = &self.details else { return Default::default() };
        let Some(typical) = typical_ms(&d.boots) else {
            return (
                l!("لم يُسجَّل وقت إقلاع بعد", "No boot time recorded yet").into(),
                l!(
                    "يسجّل Windows مدة التشغيل الكامل فقط. بعد «بدء التشغيل السريع» أو السكون لا يسجّل شيئًا، فأعد تشغيل الجهاز ليظهر الوقت.",
                    "Windows records how long a full start takes. After Fast Startup or sleep it records nothing, so restart the PC to see one."
                )
                .into(),
                Vec::new(),
                Vec::new(),
            );
        };
        let last = &d.boots[0];
        let head = lf!("الإقلاع المعتاد يستغرق {}", "A typical boot takes {}", secs(typical));
        let sub = lf!(
            "آخر إقلاع {}: {}، منها {} حتى ظهر سطح المكتب.",
            "Last boot {}: {}, of which {} until the desktop showed.",
            ago_ar(last.at.max(0) as u64),
            secs(last.total_ms),
            secs(last.main_ms)
        );
        let boots = d
            .boots
            .iter()
            .take(5)
            .map(|b| BootRow {
                when: ago_ar(b.at.max(0) as u64).into(),
                total: secs(b.total_ms).into(),
                detail: lf!("سطح المكتب بعد {}", "desktop after {}", secs(b.main_ms)).into(),
            })
            .collect();
        let slow = slowest(&d.slow, 8)
            .into_iter()
            .map(|s| SlowRow {
                kind: match s.kind {
                    SlowKind::App => l!("برنامج", "Program"),
                    SlowKind::Driver => l!("تعريف", "Driver"),
                    SlowKind::Service => l!("خدمة", "Service"),
                    SlowKind::Device => l!("جهاز", "Device"),
                    SlowKind::Other => "Windows",
                }
                .into(),
                name: s.name.into(),
                extra: lf!("{} إضافية", "+{}", secs(s.extra_ms)).into(),
            })
            .collect();
        (head, sub, boots, slow)
    }
}

fn counters_text(c: &Counters) -> String {
    let mut parts = Vec::new();
    if let Some(t) = c.temperature {
        parts.push(match c.temperature_max {
            Some(m) => lf!("{} °م (الحد {} °م)", "{} °C (limit {} °C)", t, m),
            None => lf!("{} °م", "{} °C", t),
        });
    }
    if let Some(h) = c.power_on_hours {
        parts.push(lf!("{} ساعة تشغيل", "{} hours on", h));
    }
    if let Some(w) = c.wear {
        parts.push(lf!("استُهلك {}٪ من عمره", "{}% of its life used", w));
    }
    let errors = c.read_errors.unwrap_or(0) + c.write_errors.unwrap_or(0);
    if c.read_errors.is_some() || c.write_errors.is_some() {
        parts.push(if errors == 0 {
            l!("لا أخطاء قراءة أو كتابة", "no read or write errors").to_string()
        } else {
            lf!("{} خطأ قراءة أو كتابة", "{} read or write errors", errors)
        });
    }
    parts.join(crate::lang::comma())
}

fn advice(h: Health, c: Option<&Counters>) -> String {
    match h {
        Health::Unhealthy => l!(
            "انسخ ملفات هذا القرص احتياطيًا الآن، وخطّط لاستبداله.",
            "Back up the files on this disk now, and plan to replace it."
        )
        .into(),
        Health::Warning if c.is_some_and(|c| c.temperature.is_some_and(|t| t > HOT) && c.wear.is_none_or(|w| w < WEAR_ADVICE)) => l!(
            "القرص ساخن. تأكّد أن الهواء يصل إليه وأن مراوح الجهاز نظيفة.",
            "This disk runs hot. Make sure air reaches it and the PC's fans are clean."
        )
        .into(),
        Health::Warning => l!(
            "انسخ ما يهمّك من هذا القرص احتياطيًا، وافحصه مرة أخرى قريبًا.",
            "Back up what matters on this disk, and check it again soon."
        )
        .into(),
        _ => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwm_core::health::Boot;

    fn page(disks: Vec<Disk>, details: Option<Details>) -> HealthPage {
        HealthPage { disks: Some(Ok(disks)), loading: false, details, reading: false, at: Some(0) }
    }

    fn disk(id: &str, h: Health) -> Disk {
        Disk { id: id.into(), name: format!("Disk {id}"), media: Media::Ssd, bus: "NVMe".into(), size: 1 << 40, health: h }
    }

    #[test]
    fn worst_disk_and_rows() {
        let worn = Counters { wear: Some(85), temperature: Some(40), power_on_hours: Some(1200), read_errors: Some(0), write_errors: Some(0), ..Default::default() };
        let p = page(vec![disk("0", Health::Healthy), disk("1", Health::Healthy)], Some(Details { counters: vec![("1".into(), worn)], ..Default::default() }));
        assert_eq!(p.worst(), Some(Health::Warning));
        let rows = p.disk_rows();
        assert_eq!((rows[0].tone, rows[1].tone), (1, 2));
        assert!(rows[0].counters.is_empty() && !rows[1].counters.is_empty() && !rows[1].advice.is_empty());
        assert_eq!(p.summary().2, 2);
        assert_eq!(HealthPage::default().worst(), None);
    }

    #[test]
    fn boots_and_seconds() {
        assert!(secs(4_210).contains("4.2"));
        assert!(secs(31_400).contains("31"));
        let b = |ms| Boot { at: 1, total_ms: ms, main_ms: ms / 2, post_ms: ms / 2 };
        let p = page(vec![], Some(Details { boots: vec![b(30_000), b(40_000), b(35_000)], ..Default::default() }));
        let (head, _, rows, slow) = p.boot_text();
        assert!(head.contains("35"));
        assert_eq!((rows.len(), slow.len()), (3, 0));
        let none = page(vec![], Some(Details::default()));
        assert!(none.boot_text().2.is_empty());
    }
}
