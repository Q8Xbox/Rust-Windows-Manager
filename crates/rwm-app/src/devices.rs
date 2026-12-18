//! The Devices page: devices that aren't working, as Device Manager would mark them, with what
//! the error code means and what to try, and drivers more than three years old. Read only.

use crate::lang::count;
use crate::ui::{DeviceKind, DeviceRow, ltr};
use rwm_core::devices::{Device, OLD_YEARS, Severity, explain, old_drivers, problems, severity, today, years_old};

const DEVICES: ([&str; 4], [&str; 2]) = (["جهاز واحد", "جهازان", "أجهزة", "جهازًا"], ["device", "devices"]);

#[derive(Default)]
pub struct DevicesPage {
    pub list: Option<Result<Vec<Device>, String>>,
    pub loading: bool,
    /// The device being turned on.
    pub turning_on: Option<String>,
}

/// (not working, waiting for a restart, turned off)
pub fn tally(all: &[Device]) -> (usize, usize, usize) {
    let mut t = (0, 0, 0);
    for d in all.iter().filter(|d| d.problem != 0) {
        match severity(d.problem) {
            Severity::Broken => t.0 += 1,
            Severity::Restart => t.1 += 1,
            Severity::Off => t.2 += 1,
        }
    }
    t
}

fn tone(s: Severity) -> i32 {
    match s {
        Severity::Broken => 3,
        Severity::Restart => 2,
        Severity::Off => 0,
    }
}

/// "Display adapters" or the class name when Windows has no title for it.
fn kind(d: &Device) -> String {
    if !d.class_title.is_empty() {
        d.class_title.clone()
    } else if !d.class.is_empty() {
        d.class.clone()
    } else {
        l!("أجهزة أخرى", "Other devices").into()
    }
}

/// The device's name, or "Unknown device" when Windows has none (as Device Manager says).
fn name(d: &Device) -> String {
    if d.name.is_empty() { l!("جهاز غير معروف", "Unknown device").into() } else { d.name.clone() }
}

/// "December 2022"
fn month_year(date: (i32, u32, u32)) -> String {
    format!("{} {}", crate::tools::month_name(date.1), date.0)
}

fn not_working(n: usize) -> String {
    if crate::lang::en() {
        return if n == 1 { "1 device isn't working".into() } else { format!("{n} devices aren't working") };
    }
    match n {
        1 => "جهاز واحد لا يعمل".into(),
        2 => "جهازان لا يعملان".into(),
        3..=10 => format!("{n} أجهزة لا تعمل"),
        _ => format!("{n} جهازًا لا يعمل"),
    }
}

impl DevicesPage {
    fn all(&self) -> &[Device] {
        match &self.list {
            Some(Ok(v)) => v,
            _ => &[],
        }
    }

    /// (head, sub, tone) of the summary card.
    pub fn summary(&self) -> (String, String, i32) {
        let all = match &self.list {
            None => return (l!("جارٍ قراءة الأجهزة…", "Reading your devices…").into(), String::new(), 0),
            Some(Err(e)) => return (l!("تعذّرت قراءة الأجهزة", "Couldn't read your devices").into(), e.clone(), 3),
            Some(Ok(v)) => v,
        };
        let (broken, restart, off) = tally(all);
        let old = old_drivers(all, today()).len();
        let mut sub = vec![lf!("{} في هذا الكمبيوتر.", "{} on this PC.", count(all.len(), DEVICES.0, DEVICES.1))];
        if off > 0 {
            sub.push(lf!("الموقوف منها عن قصد: {}.", "Turned off on purpose: {}.", off));
        }
        sub.push(if old == 0 {
            lf!("لا تعريف عمره أكثر من {} سنوات.", "No driver is more than {} years old.", OLD_YEARS)
        } else {
            lf!("تعريفات عمرها أكثر من {} سنوات: {}.", "Drivers more than {} years old: {}.", OLD_YEARS, old)
        });
        let sub = sub.join(" ");
        if broken > 0 {
            (not_working(broken), sub, 3)
        } else if restart > 0 {
            (l!("أعد تشغيل الكمبيوتر ليكمل Windows إعداد جهاز", "Restart your PC so Windows can finish setting up a device").into(), sub, 2)
        } else {
            (l!("الأجهزة كلها تعمل", "All your devices are working").into(), sub, 1)
        }
    }

    pub fn problem_rows(&self) -> Vec<DeviceRow> {
        problems(self.all())
            .into_iter()
            .map(|d| {
                let s = severity(d.problem);
                let ((mar, men), (tar, ten)) = explain(d.problem);
                DeviceRow {
                    id: d.id.clone().into(),
                    can_on: d.problem == rwm_core::devices::DISABLED && rwm_core::policy::valid_device_id(&d.id),
                    name: name(d).into(),
                    detail: lf!("{}، الرمز {}", "{}, code {}", kind(d), d.problem).into(),
                    meaning: l!(mar, men).into(),
                    advice: l!(tar, ten).into(),
                    tag: match s {
                        Severity::Broken => l!("لا يعمل", "Not working"),
                        Severity::Restart => l!("يحتاج إعادة تشغيل", "Needs a restart"),
                        Severity::Off => l!("موقوف", "Turned off"),
                    }
                    .into(),
                    tone: tone(s),
                }
            })
            .collect()
    }

    pub fn old_rows(&self) -> Vec<DeviceRow> {
        let now = today();
        old_drivers(self.all(), now)
            .into_iter()
            .filter_map(|d| {
                let drv = d.driver.as_ref()?;
                let date = drv.date?;
                let mut parts = vec![kind(d), ltr(&drv.provider)];
                if !drv.version.is_empty() {
                    parts.push(lf!("الإصدار {}", "version {}", ltr(&drv.version)));
                }
                parts.push(month_year(date));
                Some(DeviceRow {
                    id: d.id.clone().into(),
                    can_on: false,
                    name: name(d).into(),
                    detail: parts.join(crate::lang::comma()).into(),
                    meaning: "".into(),
                    advice: "".into(),
                    tag: count(years_old(date, now) as usize, ["سنة واحدة", "سنتان", "سنوات", "سنة"], ["year", "years"]).into(),
                    tone: 2,
                })
            })
            .collect()
    }

    /// One row per kind of device, the most numerous first.
    pub fn kind_rows(&self) -> Vec<DeviceKind> {
        let mut kinds: Vec<(String, usize, bool)> = Vec::new();
        for d in self.all() {
            let k = kind(d);
            let bad = d.problem != 0 && severity(d.problem) != Severity::Off;
            match kinds.iter_mut().find(|x| x.0 == k) {
                Some(x) => {
                    x.1 += 1;
                    x.2 |= bad;
                }
                None => kinds.push((k, 1, bad)),
            }
        }
        kinds.sort_by(|a, b| b.1.cmp(&a.1).then_with(|| a.0.to_lowercase().cmp(&b.0.to_lowercase())));
        kinds
            .into_iter()
            .map(|(name, n, bad)| DeviceKind { name: name.into(), count: n.to_string().into(), tone: if bad { 3 } else { 0 } })
            .collect()
    }

    /// The devices with a problem and the old drivers, as text to paste into a message.
    pub fn report(&self) -> String {
        let all = self.all();
        let mut out = Vec::new();
        let (head, sub, _) = self.summary();
        out.push(head);
        out.push(sub);
        for d in problems(all) {
            let ((_, men), _) = explain(d.problem);
            out.push(format!("\n{} [{}]\n  Code {}: {men}\n  {}", name(d), kind(d), d.problem, d.id));
        }
        for d in old_drivers(all, today()) {
            if let Some(v) = &d.driver {
                let date = v.date.map(|t| format!("{}-{:02}-{:02}", t.0, t.1, t.2)).unwrap_or_default();
                out.push(format!("\n{} [{}]\n  Driver {} {} ({date})\n  {}", name(d), kind(d), v.provider, v.version, d.id));
            }
        }
        out.join("\n")
    }

    /// The name of a device on the page, for messages.
    pub fn name_of(&self, id: &str) -> String {
        self.all().iter().find(|d| d.id == id).map(name).unwrap_or_else(|| id.to_string())
    }

    /// Devices that need fixing (not working or waiting for a restart), for the full scan.
    pub fn needing_attention(&self) -> Option<usize> {
        match &self.list {
            Some(Ok(v)) => {
                let (b, r, _) = tally(v);
                Some(b + r)
            }
            Some(Err(_)) => Some(0),
            None => None,
        }
    }

    /// Sample devices for the screenshots: two with a problem and two old drivers.
    #[cfg(any(test, feature = "shots"))]
    pub fn sample() -> Vec<Device> {
        use rwm_core::devices::Driver;
        let (y, m, d) = today();
        let dev = |name: &str, class: &str, title: &str, problem: u32, provider: &str, version: &str, date: Option<(i32, u32, u32)>| Device {
            id: format!("SAMPLE\\{}", name.replace(' ', "_")),
            name: name.into(),
            class: class.into(),
            class_title: title.into(),
            problem,
            driver: Some(Driver { version: version.into(), provider: provider.into(), date }),
        };
        let mut v = vec![
            dev("Sample Fingerprint Reader", "Biometric", l!("الأجهزة الحيوية", "Biometric devices"), 43, "Contoso", "2.1.0.4", Some((y - 2, m, 1))),
            dev("Sample Card Reader", "SCSIAdapter", l!("وحدات تحكم التخزين", "Storage controllers"), 28, "", "", None),
            dev("Sample Bluetooth Adapter", "Bluetooth", "Bluetooth", rwm_core::devices::DISABLED, "Contoso", "10.0.4.12", Some((y - 1, 3, 9))),
            dev("Sample Wi-Fi Adapter", "Net", l!("محولات الشبكة", "Network adapters"), 0, "Contoso", "22.110.1.1", Some((y - 6, 4, 18))),
            dev("Sample Webcam", "Camera", l!("الكاميرات", "Cameras"), 0, "Fabrikam", "6.3.9600.1", Some((y - 4, 11, d.min(28)))),
        ];
        for i in 0..8 {
            v.push(dev(&format!("Sample Processor {i}"), "Processor", l!("المعالجات", "Processors"), 0, "Microsoft", "10.0.1", Some((2006, 6, 21))));
        }
        for i in 0..3 {
            v.push(dev(&format!("Sample USB Hub {i}"), "USB", l!("وحدات تحكم USB", "USB controllers"), 0, "Microsoft", "10.0.1", Some((2006, 6, 21))));
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sample_page_reads_right() {
        // Tests run in Arabic, the language the interface starts in when nothing is saved.
        let p = DevicesPage { list: Some(Ok(DevicesPage::sample())), ..Default::default() };
        let (head, sub, tone) = p.summary();
        assert_eq!((head.as_str(), tone), ("جهازان لا يعملان", 3));
        assert!(sub.contains("16 جهازًا في هذا الكمبيوتر.") && sub.contains("الموقوف منها عن قصد: 1.") && sub.contains("أكثر من 3 سنوات: 2."), "{sub}");
        let rows = p.problem_rows();
        assert_eq!(rows.iter().map(|r| r.tag.as_str()).collect::<Vec<_>>(), ["لا يعمل", "لا يعمل", "موقوف"]);
        // only the device turned off in Device Manager offers "Turn on"
        assert_eq!(rows.iter().map(|r| r.can_on).collect::<Vec<_>>(), [false, false, true]);
        assert_eq!(p.name_of("SAMPLE\\Sample_Bluetooth_Adapter"), "Sample Bluetooth Adapter");
        assert_eq!(rows[0].name.as_str(), "Sample Card Reader");
        let old = p.old_rows();
        assert_eq!(old.len(), 2);
        assert_eq!(old[0].name.as_str(), "Sample Wi-Fi Adapter");
        assert!(old[0].tag.as_str().ends_with("سنوات"), "{}", old[0].tag);
        let kinds = p.kind_rows();
        assert_eq!(kinds[0].name.as_str(), "المعالجات");
        assert!(kinds.iter().any(|k| k.tone == 3));
        assert_eq!(p.needing_attention(), Some(2));
        // A device Windows has no name or class for still reads as one.
        let mut odd = DevicesPage::sample();
        odd.push(Device { id: "VMBUS\\X".into(), name: String::new(), class: String::new(), class_title: String::new(), problem: 28, driver: None });
        let p2 = DevicesPage { list: Some(Ok(odd)), ..Default::default() };
        let row = p2.problem_rows().into_iter().find(|r| r.name.as_str() == "جهاز غير معروف").unwrap();
        assert!(row.detail.as_str().starts_with("أجهزة أخرى"), "{}", row.detail);
        let report = p.report();
        assert!(report.contains("Code 28") && report.contains("SAMPLE\\Sample_Webcam"), "{report}");
    }
}
