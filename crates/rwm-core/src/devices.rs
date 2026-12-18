//! Devices: the ones Device Manager would mark with a problem (its error codes, in plain words)
//! and the drivers that are years old. Read only: nothing here changes a device.

use serde::{Deserialize, Serialize};

/// A device Windows knows about and that is plugged in.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Device {
    /// The device instance path ("PCI\VEN_…").
    pub id: String,
    pub name: String,
    /// The class name as setup files give it ("Display", "Net", "MEDIA").
    pub class: String,
    /// The class as Device Manager shows it, in the language of Windows ("Display adapters").
    pub class_title: String,
    /// Device Manager's error code; 0 when the device works.
    pub problem: u32,
    pub driver: Option<Driver>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Driver {
    pub version: String,
    pub provider: String,
    /// The date in the driver's setup file (year, month, day).
    pub date: Option<(i32, u32, u32)>,
}

/// How a problem looks on the page.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    /// The device is set aside on purpose (turned off, ready to unplug).
    Off,
    /// Works again after a restart.
    Restart,
    /// It doesn't work.
    Broken,
}

pub const DISABLED: u32 = 22;

pub fn severity(code: u32) -> Severity {
    match code {
        DISABLED | 29 | 47 => Severity::Off,
        14 | 21 | 38 | 46 => Severity::Restart,
        _ => Severity::Broken,
    }
}

/// (what it means, what to try): Arabic, then English.
pub fn explain(code: u32) -> ((&'static str, &'static str), (&'static str, &'static str)) {
    let driver = ("حدّث تعريفه من «التحديثات الاختيارية» في Windows Update أو من موقع الشركة المصنّعة.", "Update its driver from optional updates in Windows Update or from the maker's website.");
    let reinstall = ("أزله من «إدارة الأجهزة» ثم أعد تشغيل الجهاز ليثبّته Windows من جديد.", "Uninstall it in Device Manager, then restart so Windows installs it again.");
    let restart = ("أعد تشغيل الجهاز.", "Restart your PC.");
    let replug = ("افصله ثم أعد توصيله، أو جرّب منفذًا آخر.", "Unplug it and plug it back in, or try another port.");
    match code {
        1 => (("لم يُضبط هذا الجهاز كما يجب.", "This device isn't set up correctly."), driver),
        3 => (("قد يكون تعريف هذا الجهاز تالفًا، أو أن الذاكرة لم تكفِ لتشغيله.", "Its driver might be damaged, or there wasn't enough memory to start it."), reinstall),
        10 => (("لا يستطيع Windows تشغيل هذا الجهاز.", "Windows can't start this device."), driver),
        12 => (("لا توجد موارد كافية لهذا الجهاز لأن جهازًا آخر يستعملها.", "There aren't enough free resources for it: another device is using them."), ("أوقف جهازًا لا تستعمله، أو حدّث BIOS الجهاز.", "Turn off a device you don't use, or update your PC's BIOS.")),
        14 => (("يحتاج هذا الجهاز إلى إعادة تشغيل الكمبيوتر ليعمل.", "This device needs a restart to work."), restart),
        18 | 19 => (("إعدادات هذا الجهاز ناقصة أو تالفة.", "Its settings are incomplete or damaged."), reinstall),
        21 => (("يزيل Windows هذا الجهاز.", "Windows is removing this device."), restart),
        DISABLED => (("هذا الجهاز موقوف.", "This device is turned off."), ("إن كنت تحتاجه فشغّله بالزر، أو من «إدارة الأجهزة».", "If you need it, use Turn on, or turn it on in Device Manager.")),
        24 => (("هذا الجهاز غير موجود، أو لا يعمل، أو لم تُثبَّت كل تعريفاته.", "This device isn't there, isn't working, or doesn't have all its drivers."), replug),
        28 => (("لم يُثبَّت تعريف هذا الجهاز.", "No driver is installed for this device."), driver),
        29 => (("هذا الجهاز موقوف من إعدادات BIOS أو UEFI.", "The PC's firmware (BIOS or UEFI) has turned this device off."), ("شغّله من إعدادات BIOS إن كنت تحتاجه.", "Turn it on in the BIOS settings if you need it.")),
        31 | 37 | 39 | 40 | 41 => (("لا يستطيع Windows تحميل تعريف هذا الجهاز.", "Windows can't load the driver for this device."), driver),
        32 => (("خدمة تعريف هذا الجهاز موقوفة.", "The service behind this device's driver is turned off."), reinstall),
        33..=36 => (("لا يستطيع Windows معرفة الموارد التي يحتاجها هذا الجهاز.", "Windows can't tell which resources this device needs."), ("حدّث BIOS الجهاز من موقع الشركة المصنّعة.", "Update your PC's BIOS from the maker's website.")),
        38 | 46 => (("ما زالت نسخة سابقة من التعريف في الذاكرة.", "An earlier copy of its driver is still in memory."), restart),
        42 => (("يوجد جهاز مكرر بالاسم نفسه.", "A duplicate of this device is already running."), restart),
        43 => (("أوقف Windows هذا الجهاز لأنه أبلغ عن مشكلة.", "Windows stopped this device because it reported a problem."), replug),
        44 => (("أوقف برنامج أو خدمة هذا الجهاز.", "An app or service turned this device off."), restart),
        47 => (("هذا الجهاز جاهز للفصل الآمن.", "This device is ready to be unplugged safely."), replug),
        48 => (("منع Windows تعريف هذا الجهاز لأنه معروف بمشاكله.", "Windows blocked this device's driver because it's known to cause problems."), driver),
        52 => (("لا يستطيع Windows التحقق من توقيع تعريف هذا الجهاز.", "Windows can't verify the signature of this device's driver."), driver),
        _ => (("لا يعمل هذا الجهاز كما يجب.", "This device isn't working properly."), driver),
    }
}

/// Classes whose drivers are worth keeping current: graphics, network, sound, Bluetooth,
/// cameras, scanners, storage controllers and fingerprint readers.
const KEEP_CURRENT: &[&str] = &["display", "net", "media", "bluetooth", "camera", "image", "scsiadapter", "hdc", "biometric"];

/// A driver is old after this many years.
pub const OLD_YEARS: i32 = 3;

/// Is this driver from someone other than Microsoft, for hardware that benefits from updates,
/// and more than three years old? Dates before 2007 are placeholders, not real dates.
pub fn is_old(d: &Device, today: (i32, u32, u32)) -> bool {
    let Some(drv) = &d.driver else { return false };
    let Some(date) = drv.date else { return false };
    let provider = drv.provider.trim().to_ascii_lowercase();
    if provider.is_empty() || provider.starts_with("microsoft") {
        return false;
    }
    if !KEEP_CURRENT.contains(&d.class.to_ascii_lowercase().as_str()) || date.0 < 2007 {
        return false;
    }
    date < (today.0 - OLD_YEARS, today.1, today.2)
}

/// Unix seconds → (year, month, day), in UTC.
pub fn date_of(secs: i64) -> (i32, u32, u32) {
    let z = secs.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    ((yoe + era * 400 + i64::from(m <= 2)) as i32, m, d)
}

/// Today's date (UTC).
pub fn today() -> (i32, u32, u32) {
    let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0);
    date_of(secs)
}

/// Whole years between a date and today.
pub fn years_old(date: (i32, u32, u32), today: (i32, u32, u32)) -> i32 {
    let mut y = today.0 - date.0;
    if (today.1, today.2) < (date.1, date.2) {
        y -= 1;
    }
    y.max(0)
}

/// The devices with a problem, the worst first, then by name.
pub fn problems(all: &[Device]) -> Vec<&Device> {
    let mut v: Vec<&Device> = all.iter().filter(|d| d.problem != 0).collect();
    v.sort_by(|a, b| severity(b.problem).cmp(&severity(a.problem)).then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase())));
    v
}

/// The old drivers, oldest first.
pub fn old_drivers(all: &[Device], today: (i32, u32, u32)) -> Vec<&Device> {
    let mut v: Vec<&Device> = all.iter().filter(|d| is_old(d, today)).collect();
    v.sort_by_key(|d| d.driver.as_ref().and_then(|x| x.date));
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dev(name: &str, class: &str, problem: u32, provider: &str, date: Option<(i32, u32, u32)>) -> Device {
        Device {
            id: format!("X\\{name}"),
            name: name.into(),
            class: class.into(),
            class_title: class.into(),
            problem,
            driver: Some(Driver { version: "1.0".into(), provider: provider.into(), date }),
        }
    }

    const TODAY: (i32, u32, u32) = (2026, 12, 18);

    #[test]
    fn old_means_third_party_current_class_and_three_years() {
        assert!(is_old(&dev("GPU", "Display", 0, "Contoso", Some((2020, 1, 2))), TODAY));
        assert!(!is_old(&dev("GPU", "Display", 0, "Contoso", Some((2024, 1, 2))), TODAY));
        // Exactly three years is not yet old.
        assert!(!is_old(&dev("GPU", "Display", 0, "Contoso", Some((2023, 12, 18))), TODAY));
        assert!(is_old(&dev("GPU", "Display", 0, "Contoso", Some((2023, 12, 17))), TODAY));
        assert!(!is_old(&dev("GPU", "Display", 0, "Microsoft", Some((2015, 1, 2))), TODAY));
        assert!(!is_old(&dev("Chip", "System", 0, "Contoso", Some((2015, 1, 2))), TODAY));
        assert!(!is_old(&dev("GPU", "Display", 0, "Contoso", Some((2006, 6, 21))), TODAY));
        assert!(!is_old(&dev("GPU", "Display", 0, "Contoso", None), TODAY));
        assert!(!is_old(&Device { driver: None, ..dev("GPU", "Display", 0, "", None) }, TODAY));
    }

    #[test]
    fn problems_put_broken_devices_first() {
        let all = vec![
            dev("b off", "Net", DISABLED, "x", None),
            dev("fine", "Net", 0, "x", None),
            dev("z broken", "Net", 43, "x", None),
            dev("a broken", "Net", 28, "x", None),
            dev("restart", "Net", 14, "x", None),
        ];
        let names: Vec<&str> = problems(&all).iter().map(|d| d.name.as_str()).collect();
        assert_eq!(names, ["a broken", "z broken", "restart", "b off"]);
    }

    #[test]
    fn years_and_codes() {
        assert_eq!(years_old((2019, 12, 19), TODAY), 6);
        assert_eq!(years_old((2019, 12, 18), TODAY), 7);
        assert_eq!(date_of(0), (1970, 1, 1));
        assert_eq!(date_of(1_798_329_600), (2026, 12, 27));
        assert_eq!(date_of(951_782_400), (2000, 2, 29));
        assert_eq!(severity(10), Severity::Broken);
        assert_eq!(severity(DISABLED), Severity::Off);
        for code in 0..60 {
            let ((ar, en), (tar, ten)) = explain(code);
            assert!(!ar.is_empty() && !en.is_empty() && !tar.is_empty() && !ten.is_empty());
        }
    }
}
