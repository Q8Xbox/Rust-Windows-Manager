//! State and wording of the Repair page: Windows' own repair tools, run one at a time, and
//! restore points. The work runs on worker threads in `ui.rs`; this is the UI-thread side.

use crate::ui::RepairItem;
use rwm_core::repair::{Repair, RepairOutcome, RestorePoint, Verdict};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// How the last run of one repair ended.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Last {
    pub at: u64,
    /// None when it could not run; `error` then says why.
    #[serde(default)]
    pub verdict: Option<Verdict>,
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub error: String,
}

/// The last restore point request.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LastRestore {
    pub at: u64,
    pub result: Option<RestorePoint>,
    #[serde(default)]
    pub error: String,
}

/// Kept between runs beside the journal.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Saved {
    /// Ask Windows for a restore point before applying changes that need administrator rights.
    #[serde(default)]
    pub restore_before_apply: bool,
    /// repair key → its last run
    #[serde(default)]
    pub last: BTreeMap<String, Last>,
    #[serde(default)]
    pub restore: Option<LastRestore>,
}

fn path() -> std::path::PathBuf {
    crate::journal_dir().with_file_name("repairs.json")
}

impl Saved {
    pub fn load() -> Self {
        std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let p = path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(p, b);
        }
    }
}

#[derive(Default)]
pub struct Repairs {
    pub saved: Saved,
    /// The repair running now; one at a time.
    pub running: Option<Repair>,
    /// Its progress, when the tool reports one.
    pub percent: Option<u8>,
    /// A restore point is being made.
    pub restoring: bool,
    /// Whether this process has administrator rights (no permission request needed).
    pub elevated: bool,
}

/// What the confirmation dialog says before a repair, for those that need one.
pub fn confirm_text(r: Repair) -> Option<(String, String, &'static str)> {
    let (title, body, action) = match r {
        Repair::NetworkReset => (
            l!("إعادة ضبط الشبكة؟", "Reset the network?"),
            l!(
                "تعود إعدادات الشبكة في Windows إلى حالتها الأولى: Winsock وبروتوكول TCP/IP. تبقى شبكات Wi-Fi المحفوظة وكلمات مرورها، لكن قد تحتاج إلى إعادة ضبط شبكة VPN أو عنوان IP ثابت إن كنت تستعمل أحدهما. يسري ذلك بعد إعادة تشغيل الجهاز.",
                "Windows networking goes back to its defaults: Winsock and TCP/IP. Saved Wi-Fi networks and their passwords stay, but you may need to set up a VPN or a fixed IP address again if you use one. It takes effect after you restart your PC."
            ),
            l!("أعد الضبط", "Reset"),
        ),
        Repair::RestartExplorer => (
            l!("إعادة تشغيل المستكشف؟", "Restart File Explorer?"),
            l!(
                "يختفي شريط المهام وسطح المكتب لحظات ثم يعودان، وتُغلق نوافذ المستكشف المفتوحة. لا تتأثر البرامج الأخرى.",
                "The taskbar and desktop disappear for a moment and come back, and open File Explorer windows close. Other apps aren't affected."
            ),
            l!("أعد التشغيل", "Restart"),
        ),
        Repair::IconCache => (
            l!("إعادة بناء ذاكرة الأيقونات؟", "Rebuild the icon cache?"),
            l!(
                "يُغلق المستكشف لحظات وتُحذف ذاكرة الأيقونات، فيرسمها Windows من جديد. قد تظهر بعض الأيقونات فارغة ثوانٍ قبل أن تعود. تُغلق نوافذ المستكشف المفتوحة.",
                "File Explorer closes for a moment and the icon cache is deleted, so Windows draws the icons again. Some icons may look blank for a few seconds. Open File Explorer windows close."
            ),
            l!("أعد البناء", "Rebuild"),
        ),
        Repair::DiskAtRestart => (
            l!("فحص القرص عند إعادة التشغيل؟", "Check the disk when you restart?"),
            l!(
                "يفحص Windows قرص النظام ويصلحه قبل أن يبدأ في المرة القادمة. قد يستغرق ذلك من دقائق إلى ساعة حسب حجم القرص، فلا تُطفئ الجهاز أثناءه.",
                "Windows checks and fixes the system drive before it starts next time. That can take from a few minutes to an hour depending on the drive, so don't turn off your PC while it runs."
            ),
            l!("افحص عند إعادة التشغيل", "Check at restart"),
        ),
        Repair::SystemFiles | Repair::WindowsImage | Repair::DiskScan | Repair::FlushDns => return None,
    };
    Some((title.into(), body.into(), action))
}

pub fn title(r: Repair) -> &'static str {
    match r {
        Repair::SystemFiles => l!("فحص ملفات النظام", "Check system files"),
        Repair::WindowsImage => l!("إصلاح صورة Windows", "Repair the Windows image"),
        Repair::DiskScan => l!("فحص القرص", "Check the disk"),
        Repair::DiskAtRestart => l!("فحص القرص عند إعادة التشغيل", "Check the disk at restart"),
        Repair::NetworkReset => l!("إعادة ضبط الشبكة", "Reset the network"),
        Repair::FlushDns => l!("مسح ذاكرة DNS", "Clear the DNS cache"),
        Repair::RestartExplorer => l!("إعادة تشغيل المستكشف", "Restart File Explorer"),
        Repair::IconCache => l!("إعادة بناء ذاكرة الأيقونات", "Rebuild the icon cache"),
    }
}

fn description(r: Repair) -> &'static str {
    match r {
        Repair::SystemFiles => l!(
            "يتحقق من ملفات Windows المحمية ويستبدل التالف منها بنسخ سليمة (SFC). جرّبه حين تتعطل أجزاء من Windows أو تظهر أخطاء غريبة.",
            "Checks Windows' protected files and replaces damaged ones with good copies (SFC). Try it when parts of Windows break or show odd errors."
        ),
        Repair::WindowsImage => l!(
            "يفحص مخزن مكونات Windows الذي يأخذ منه فحص الملفات نسخه السليمة، ويصلحه من Windows Update إن وجده تالفًا (DISM). شغّله قبل فحص الملفات إن لم يُصلح ذاك كل شيء.",
            "Checks the Windows component store that the file check takes its good copies from, and repairs it from Windows Update if it's damaged (DISM). Run it before the file check if that didn't fix everything."
        ),
        Repair::DiskScan => l!(
            "يفحص نظام الملفات على قرص النظام وأنت تعمل، دون أن يقفل شيئًا (CHKDSK). إن وجد ما لا يُصلح الآن يمكنك جدولة فحص كامل عند إعادة التشغيل.",
            "Checks the file system on the system drive while you work, without locking anything (CHKDSK). If it finds something it can't fix now, you can schedule a full check for your next restart."
        ),
        Repair::DiskAtRestart => "",
        Repair::NetworkReset => l!(
            "يعيد Winsock وTCP/IP إلى حالتهما الأولى. جرّبه حين يتصل الجهاز بالشبكة ولا يصل إلى الإنترنت ولم ينفع غيره.",
            "Returns Winsock and TCP/IP to their defaults. Try it when your PC connects to the network but can't reach the internet and nothing else has helped."
        ),
        Repair::FlushDns => l!(
            "يمسح عناوين المواقع التي حفظها Windows، فيسأل عنها من جديد. يفيد حين لا يفتح موقع انتقل إلى خادم آخر.",
            "Clears the website addresses Windows has saved, so it looks them up again. Helps when a site that moved to another server won't open."
        ),
        Repair::RestartExplorer => l!(
            "يغلق شريط المهام وسطح المكتب والمستكشف ويشغّلها من جديد. يفيد حين يتجمد شريط المهام أو لا تظهر تغييراتك.",
            "Closes the taskbar, desktop and File Explorer and starts them again. Helps when the taskbar freezes or your changes don't show."
        ),
        Repair::IconCache => l!(
            "يحذف الأيقونات التي حفظها Windows فيرسمها من جديد. يفيد حين تظهر أيقونات فارغة أو خاطئة.",
            "Deletes the icons Windows has saved so it draws them again. Helps when icons look blank or wrong."
        ),
    }
}

fn glyph(r: Repair) -> &'static str {
    match r {
        Repair::SystemFiles => "\u{E9D9}",
        Repair::WindowsImage => "\u{E7B8}",
        Repair::DiskScan | Repair::DiskAtRestart => "\u{EDA2}",
        Repair::NetworkReset => "\u{E968}",
        Repair::FlushDns => "\u{E774}",
        Repair::RestartExplorer => "\u{EC50}",
        Repair::IconCache => "\u{E8B9}",
    }
}

/// How long it usually takes, shown before the first run.
fn duration(r: Repair) -> &'static str {
    match r {
        Repair::SystemFiles => l!("يستغرق عادةً من 5 إلى 20 دقيقة.", "Usually takes 5 to 20 minutes."),
        Repair::WindowsImage => l!("يستغرق عادةً من 5 إلى 30 دقيقة، أطول إن احتاج إلى الإصلاح.", "Usually takes 5 to 30 minutes, longer if it needs to repair."),
        Repair::DiskScan => l!("يستغرق عادةً دقيقة إلى بضع دقائق.", "Usually takes a minute to a few minutes."),
        _ => l!("ينتهي في ثوانٍ.", "Done in seconds."),
    }
}

/// Status tone: 0 plain, 1 good, 2 needs attention, 3 failed.
const PLAIN: i32 = 0;
const GOOD: i32 = 1;
const ATTENTION: i32 = 2;
const FAILED: i32 = 3;

impl Repairs {
    pub fn load(elevated: bool) -> Self {
        Repairs { saved: Saved::load(), elevated, ..Default::default() }
    }

    pub fn busy(&self) -> bool {
        self.running.is_some() || self.restoring
    }

    /// Holds the helper (the router) for a long time: changes wait until it is done.
    pub fn holds_router(&self) -> bool {
        self.restoring || self.running.is_some_and(|r| r.needs_admin())
    }

    pub fn start(&mut self, r: Repair) {
        self.running = Some(r);
        self.percent = None;
    }

    pub fn finish(&mut self, r: Repair, result: &Result<RepairOutcome, String>, now: u64) {
        self.running = None;
        self.percent = None;
        let last = match result {
            Ok(o) => Last { at: now, verdict: Some(o.verdict), detail: o.detail.clone(), error: String::new() },
            Err(e) => Last { at: now, verdict: None, detail: String::new(), error: e.clone() },
        };
        self.saved.last.insert(r.key().into(), last);
        self.saved.save();
    }

    pub fn finish_restore(&mut self, result: &Result<RestorePoint, String>, now: u64) {
        self.restoring = false;
        self.saved.restore = Some(match result {
            Ok(r) => LastRestore { at: now, result: Some(*r), error: String::new() },
            Err(e) => LastRestore { at: now, result: None, error: e.clone() },
        });
        self.saved.save();
    }

    pub fn set_restore_before_apply(&mut self, on: bool) {
        self.saved.restore_before_apply = on;
        self.saved.save();
    }

    fn last(&self, r: Repair) -> Option<&Last> {
        self.saved.last.get(r.key())
    }

    /// The disk was marked for a check at the next restart after its last scan.
    fn disk_marked(&self) -> bool {
        match (self.last(Repair::DiskAtRestart), self.last(Repair::DiskScan)) {
            (Some(b), scan) => b.verdict.is_some() && scan.is_none_or(|s| b.at >= s.at),
            _ => false,
        }
    }

    /// The line under a repair and its tone.
    fn status(&self, r: Repair) -> (String, i32) {
        if self.running == Some(r) {
            let doing = match r {
                Repair::SystemFiles | Repair::DiskScan => l!("جارٍ الفحص…", "Checking…"),
                Repair::WindowsImage if self.percent.is_some_and(|p| p >= 50) => l!("جارٍ الإصلاح…", "Repairing…"),
                Repair::WindowsImage => l!("جارٍ الفحص…", "Checking…"),
                _ => l!("لحظة…", "One moment…"),
            };
            return match self.percent {
                Some(p) => (format!("{doing} {p}%"), PLAIN),
                None => (doing.into(), PLAIN),
            };
        }
        if r == Repair::DiskScan && self.disk_marked() {
            return (
                l!("سيُفحص القرص كاملًا عند إعادة التشغيل التالية.", "The drive will get a full check at your next restart.").into(),
                ATTENTION,
            );
        }
        let Some(last) = self.last(r) else {
            return (duration(r).into(), PLAIN);
        };
        let when = crate::ui::ago_ar(last.at);
        let Some(verdict) = last.verdict else {
            return (lf!("تعذّر التشغيل {}: {}", "Couldn't run {}: {}", when, friendly_error(&last.error)), FAILED);
        };
        let (what, tone) = match (r, verdict) {
            (Repair::SystemFiles, Verdict::Fixed) => {
                let n = last.detail.split('/').next().and_then(|n| n.parse::<usize>().ok()).unwrap_or(0);
                (
                    if n > 0 {
                        lf!("أصلح {}", "repaired {}", crate::lang::count(n, ["ملفًا واحدًا", "ملفين", "ملفات", "ملفًا"], ["file", "files"]))
                    } else {
                        l!("أصلح ما وجده", "repaired what it found").into()
                    },
                    GOOD,
                )
            }
            (Repair::SystemFiles, Verdict::Unfixed) => (
                l!("بقيت ملفات لم يستطع إصلاحها. شغّل «إصلاح صورة Windows» ثم أعد الفحص", "some files couldn't be repaired. Run “Repair the Windows image”, then check again").into(),
                ATTENTION,
            ),
            (Repair::WindowsImage, Verdict::Unfixed) => (
                l!("لم يكتمل الإصلاح. تأكد من اتصالك بالإنترنت وأعد المحاولة", "the repair didn't finish. Check your internet connection and try again").into(),
                ATTENTION,
            ),
            (Repair::DiskScan, Verdict::Unfixed) => (
                l!("وجد أخطاء لا تُصلح والقرص قيد الاستعمال. افحصه عند إعادة التشغيل", "found errors it can't fix while the drive is in use. Check it at restart").into(),
                ATTENTION,
            ),
            (Repair::IconCache, Verdict::Done) => (l!("أُعيد بناء الذاكرة", "the cache was rebuilt").into(), GOOD),
            (Repair::NetworkReset, Verdict::AfterRestart) => (
                if last.detail == "partial" {
                    l!("أُعيد ضبط Winsock وبعض إعدادات IP. أعد تشغيل الجهاز", "Winsock and some IP settings were reset. Restart your PC").into()
                } else {
                    l!("أُعيد الضبط. أعد تشغيل الجهاز ليسري", "reset. Restart your PC for it to take effect").into()
                },
                ATTENTION,
            ),
            (_, Verdict::Healthy) => (l!("لا مشكلات", "no problems").into(), GOOD),
            (_, Verdict::Fixed) => (l!("وجد مشكلات وأصلحها", "found problems and fixed them").into(), GOOD),
            (_, Verdict::Unfixed) => (l!("بقيت مشكلات لم يُصلحها", "some problems weren't fixed").into(), ATTENTION),
            (_, Verdict::Done) => (l!("تم", "done").into(), GOOD),
            (_, Verdict::AfterRestart) => (l!("يسري بعد إعادة التشغيل", "takes effect after a restart").into(), ATTENTION),
        };
        (lf!("آخر مرة {}: {}.", "Last run {}: {}.", when, what), tone)
    }

    fn action(r: Repair) -> &'static str {
        match r {
            Repair::SystemFiles | Repair::DiskScan => l!("افحص", "Check"),
            Repair::WindowsImage => l!("افحص وأصلح", "Check and repair"),
            Repair::DiskAtRestart => l!("افحص عند إعادة التشغيل", "Check at restart"),
            Repair::NetworkReset => l!("أعد الضبط", "Reset"),
            Repair::FlushDns => l!("امسح", "Clear"),
            Repair::RestartExplorer => l!("أعد التشغيل", "Restart"),
            Repair::IconCache => l!("أعد البناء", "Rebuild"),
        }
    }

    /// The page's rows, in order, with a heading before each group.
    pub fn items(&self, app_busy: bool) -> Vec<RepairItem> {
        Repair::ALL
            .into_iter()
            .filter(|r| *r != Repair::DiskAtRestart)
            .map(|r| {
                let (status, tone) = self.status(r);
                let heading = match r {
                    Repair::SystemFiles => l!("فحص Windows وإصلاحه", "Check and repair Windows"),
                    Repair::NetworkReset => l!("الشبكة والمستكشف", "Network and File Explorer"),
                    _ => "",
                };
                // the full check at restart is offered on the disk row once a scan asked for it
                let extra = r == Repair::DiskScan
                    && !self.disk_marked()
                    && self.last(r).is_some_and(|l| l.verdict == Some(Verdict::Unfixed));
                RepairItem {
                    key: r.key().into(),
                    title: title(r).into(),
                    desc: description(r).into(),
                    glyph: glyph(r).into(),
                    admin: r.needs_admin() && !self.elevated,
                    running: self.running == Some(r),
                    percent: if self.running == Some(r) { self.percent.map_or(-1.0, |p| p as f32 / 100.0) } else { -1.0 },
                    status: status.into(),
                    tone,
                    action: Self::action(r).into(),
                    enabled: !self.busy() && !(app_busy && r.needs_admin()),
                    extra: if extra { Self::action(Repair::DiskAtRestart).into() } else { Default::default() },
                    heading: heading.into(),
                }
            })
            .collect()
    }

    /// The restore point card: its status line, tone, and whether System Protection is off.
    pub fn restore_status(&self) -> (String, i32, bool) {
        if self.restoring {
            return (
                l!("جارٍ إنشاء نقطة استعادة… قد يستغرق ذلك دقيقة.", "Creating a restore point… This can take a minute.").into(),
                PLAIN,
                false,
            );
        }
        match &self.saved.restore {
            None => (
                l!(
                    "نقطة الاستعادة تحفظ إعدادات Windows وملفات النظام، فتعيد الجهاز إليها من «استعادة النظام» إن ساء شيء.",
                    "A restore point saves Windows settings and system files, so you can take your PC back to it from System Restore if something goes wrong."
                )
                .into(),
                PLAIN,
                false,
            ),
            Some(last) => {
                let when = crate::ui::ago_ar(last.at);
                match last.result {
                    Some(RestorePoint::Made) => (
                        lf!(
                            "أُنشئت آخر نقطة استعادة {}. يحفظ Windows نقطة واحدة في اليوم من البرامج، فإن وُجدت نقطة حديثة لم يُنشئ أخرى.",
                            "The last restore point was created {}. Windows keeps one point a day from apps, so if a recent one exists it doesn't make another.",
                            when
                        ),
                        GOOD,
                        false,
                    ),
                    Some(RestorePoint::ProtectionOff) => (
                        l!(
                            "حماية النظام متوقفة على قرص النظام، فلا يمكن إنشاء نقطة استعادة. شغّلها من إعدادات حماية النظام ثم أعد المحاولة.",
                            "System Protection is off for the system drive, so no restore point can be created. Turn it on in the System Protection settings, then try again."
                        )
                        .into(),
                        ATTENTION,
                        true,
                    ),
                    Some(RestorePoint::Failed(code)) => (
                        lf!("تعذّر إنشاء نقطة الاستعادة {} (الرمز {}).", "Couldn't create a restore point {} (code {}).", when, code),
                        FAILED,
                        false,
                    ),
                    None => (lf!("تعذّر إنشاء نقطة الاستعادة {}: {}", "Couldn't create a restore point {}: {}", when, friendly_error(&last.error)), FAILED, false),
                }
            }
        }
    }

    /// The Home tool card line.
    pub fn tool_card_status(&self) -> String {
        if let Some(r) = self.running {
            return lf!("يعمل الآن: {}", "Running: {}", title(r));
        }
        let attention = Repair::ALL.into_iter().find(|r| self.last(*r).is_some_and(|l| matches!(l.verdict, Some(Verdict::Unfixed))));
        match attention {
            Some(r) => lf!("يحتاج انتباهك: {}", "Needs attention: {}", title(r)),
            None => l!("فحص ملفات النظام والقرص والشبكة", "Check system files, the disk and the network").into(),
        }
    }

    /// The tray line when a repair ends.
    pub fn tray(r: Repair, result: &Result<RepairOutcome, String>) -> (bool, String, String) {
        match result {
            Ok(o) => {
                let head = match (r, o.verdict) {
                    (Repair::FlushDns, _) => l!("مُسحت ذاكرة DNS", "DNS cache cleared").into(),
                    (Repair::RestartExplorer, _) => l!("أُعيد تشغيل المستكشف", "File Explorer restarted").into(),
                    (Repair::IconCache, _) => l!("أُعيد بناء ذاكرة الأيقونات", "Icon cache rebuilt").into(),
                    (Repair::NetworkReset, _) => l!("أُعيد ضبط الشبكة", "Network reset").into(),
                    (Repair::DiskAtRestart, _) => l!("سيُفحص القرص عند إعادة التشغيل", "The disk will be checked at restart").into(),
                    (_, Verdict::Healthy) => lf!("{}: لا مشكلات", "{}: no problems", title(r)),
                    (_, Verdict::Fixed) => lf!("{}: أُصلحت المشكلات", "{}: problems fixed", title(r)),
                    (_, Verdict::Unfixed) => lf!("{}: بقيت مشكلات", "{}: problems remain", title(r)),
                    (_, _) => lf!("انتهى «{}»", "“{}” finished", title(r)),
                };
                let detail = match o.verdict {
                    Verdict::AfterRestart => l!("أعد تشغيل الجهاز ليسري.", "Restart your PC for it to take effect.").into(),
                    Verdict::Unfixed => l!("التفاصيل في صفحة «إصلاح».", "Details are on the Repair page.").into(),
                    _ => String::new(),
                };
                (true, head, detail)
            }
            Err(e) => (false, lf!("تعذّر تشغيل «{}»", "Couldn't run “{}”", title(r)), friendly_error(e)),
        }
    }
}

/// Why a restore point wasn't made, in a few words; None when it was.
pub fn restore_failure(result: &Result<RestorePoint, String>) -> Option<String> {
    match result {
        Ok(RestorePoint::Made) => None,
        Ok(RestorePoint::ProtectionOff) => Some(l!("حماية النظام متوقفة على قرص النظام.", "System Protection is off for the system drive.").into()),
        Ok(RestorePoint::Failed(code)) => Some(lf!("رفض Windows الطلب (الرمز {}).", "Windows refused the request (code {}).", code)),
        Err(e) => Some(friendly_error(e)),
    }
}

/// Errors from the helper and the tools are in English; the common ones get a plain sentence.
pub fn friendly_error(e: &str) -> String {
    let lower = e.to_ascii_lowercase();
    if lower.contains("cancel") || lower.contains("declined") {
        l!("لم تُمنح موافقة المسؤول.", "Administrator permission wasn't given.").into()
    } else if lower.contains("needs administrator") || lower.contains("access is denied") || lower.contains("denied") {
        l!("يحتاج إذن المسؤول.", "Needs administrator permission.").into()
    } else {
        e.to_string()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn outcome(repair: Repair, verdict: Verdict, detail: &str) -> Result<RepairOutcome, String> {
        Ok(RepairOutcome { repair, verdict, detail: detail.into() })
    }

    #[test]
    fn disk_check_at_restart_is_offered_after_an_unfixed_scan() {
        let mut r = Repairs::default();
        let disk = |r: &Repairs| r.items(false).into_iter().find(|i| i.key == "chkdsk").unwrap();
        assert!(disk(&r).extra.is_empty());
        r.saved.last.insert("chkdsk".into(), Last { at: 10, verdict: Some(Verdict::Unfixed), ..Default::default() });
        assert!(!disk(&r).extra.is_empty());
        r.saved.last.insert("chkdsk-boot".into(), Last { at: 11, verdict: Some(Verdict::AfterRestart), ..Default::default() });
        assert!(disk(&r).extra.is_empty());
        assert_eq!(disk(&r).tone, ATTENTION);
        // a newer scan replaces the mark
        r.saved.last.insert("chkdsk".into(), Last { at: 12, verdict: Some(Verdict::Healthy), ..Default::default() });
        assert_eq!(disk(&r).tone, GOOD);
    }

    #[test]
    fn one_at_a_time_and_admin_ones_wait_for_changes() {
        let mut r = Repairs { running: Some(Repair::FlushDns), ..Default::default() };
        assert!(r.items(false).iter().all(|i| !i.enabled));
        assert!(!r.holds_router());
        r.running = None;
        let items = r.items(true);
        assert!(!items.iter().find(|i| i.key == "sfc").unwrap().enabled);
        assert!(items.iter().find(|i| i.key == "dns").unwrap().enabled);
        r.running = Some(Repair::SystemFiles);
        assert!(r.holds_router());
    }

    #[test]
    fn statuses_and_trays_read_the_outcome() {
        let mut r = Repairs::default();
        let res = outcome(Repair::SystemFiles, Verdict::Fixed, "3/0");
        r.running = Some(Repair::SystemFiles);
        r.saved.last.insert("sfc".into(), Last { at: 0, verdict: Some(Verdict::Fixed), detail: "3/0".into(), error: String::new() });
        r.running = None;
        let (line, tone) = r.status(Repair::SystemFiles);
        assert!(line.contains("3 ملفات"), "{line}");
        assert_eq!(tone, GOOD);
        assert!(Repairs::tray(Repair::SystemFiles, &res).0);
        let failed: Result<RepairOutcome, String> = Err("the helper was cancelled".into());
        let (ok, _, detail) = Repairs::tray(Repair::SystemFiles, &failed);
        assert!(!ok);
        assert_eq!(detail, "لم تُمنح موافقة المسؤول.");
        assert_eq!(r.items(false).len(), 7);
    }
}
