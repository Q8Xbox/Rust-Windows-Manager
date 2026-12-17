//! The Security check: reads how well Windows is protected and turns each finding into one row
//! with a plain fix. Reading changes nothing. A fix is either a hidden catalog tweak staged back
//! to the Windows default (so it goes through review, the journal and History like any other
//! change), or a Windows page opened for the user, where Windows itself makes the change.

use crate::ui::CheckItem;
use rwm_tweaks::engine::State;
use rwm_win::posture::{Health, Probe};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Good,
    /// Worth changing; not an open door.
    Advice,
    /// Leaves the PC exposed.
    Risk,
    /// A fact, or an optional extra; never counted as a problem.
    Info,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Fix {
    /// Stage these tweaks (id, wanted on).
    Stage(Vec<(&'static str, bool)>),
    /// Open a Settings or Windows Security page.
    Page(&'static str),
    /// Start a program from System32.
    Program(&'static str),
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Protection,
    Safeguards,
    Remote,
    Hardening,
}

#[derive(Debug, Clone)]
pub struct Check {
    pub key: &'static str,
    pub group: Group,
    pub status: Status,
    pub title: &'static str,
    pub detail: String,
    pub fix: Fix,
}

impl Check {
    /// "Fix all" stages only problems that the app itself can fix.
    pub fn in_fix_all(&self) -> bool {
        matches!(self.status, Status::Risk | Status::Advice) && matches!(self.fix, Fix::Stage(_))
    }
}

fn health_line(h: Option<Health>) -> (Status, &'static str) {
    match h {
        Some(Health::Good) => (Status::Good, l!("يعمل", "On")),
        Some(Health::Snoozed) => (Status::Advice, l!("متوقف مؤقتًا", "Paused")),
        Some(Health::Poor) => (Status::Risk, l!("متوقف", "Off")),
        Some(Health::NotMonitored) => (Status::Risk, l!("لا يوجد", "None")),
        None => (
            Status::Info,
            l!(
                "تعذّر سؤال مركز الأمان في Windows",
                "Windows Security Center could not be asked"
            ),
        ),
    }
}

/// Every check, in page order. `state` gives a catalog tweak's current state.
pub fn checks(p: &Probe, state: &dyn Fn(&str) -> Option<State>) -> Vec<Check> {
    let on = |id: &str| state(id) == Some(State::On);
    let mut out = Vec::new();

    // ---- core protection
    let (mut status, line) = health_line(p.antivirus);
    let running: Vec<_> = p.antivirus_products.iter().filter(|a| a.on).collect();
    let detail = if let Some(a) = running.iter().find(|a| !a.up_to_date) {
        status = Status::Advice;
        lf!(
            "تعريفات الفيروسات في {} قديمة. حدّثه من نافذته.",
            "{}'s virus definitions are out of date. Update it from its window.",
            a.name
        )
    } else if !running.is_empty() {
        lf!(
            "يعمل: {}",
            "Running: {}",
            running
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(crate::lang::comma())
        )
    } else if !p.antivirus_products.is_empty() && status != Status::Info {
        lf!(
            "لا يعمل أي برنامج. مسجّلة ومتوقفة: {}. شغّل أحدها، أو أزل بقايا ما حذفته بأداة الإزالة من صانعه ليعود Microsoft Defender.",
            "None is running. Registered but off: {}. Turn one on, or clear what is left of a removed one with its maker's removal tool so Microsoft Defender comes back.",
            p.antivirus_products
                .iter()
                .map(|a| a.name.as_str())
                .collect::<Vec<_>>()
                .join(crate::lang::comma())
        )
    } else if status == Status::Risk {
        l!(
            "لا يعمل أي برنامج لمكافحة الفيروسات.",
            "No antivirus is running."
        )
        .into()
    } else {
        line.into()
    };
    out.push(Check {
        key: "antivirus",
        group: Group::Protection,
        status,
        title: l!("مكافحة الفيروسات", "Antivirus"),
        detail,
        fix: Fix::Page("windowsdefender://threat/"),
    });

    let (status, line) = health_line(p.firewall);
    out.push(Check {
        key: "firewall",
        group: Group::Protection,
        status,
        title: l!("جدار الحماية", "Firewall"),
        detail: match status {
            Status::Good => l!("يمنع الاتصالات غير المطلوبة من الوصول إلى جهازك.", "Blocks connections you didn't ask for.").into(),
            Status::Info => line.into(),
            _ => l!("جدار الحماية متوقف، فيمكن لأي جهاز على الشبكة الوصول إلى البرامج المفتوحة على جهازك.", "The firewall is off, so any device on the network can reach programs listening on your PC.").into(),
        },
        fix: Fix::Page("windowsdefender://network/"),
    });

    let blocked: Vec<_> = ["checkup.updates_policy_off", "checkup.updates_service_off"]
        .into_iter()
        .filter(|id| on(id))
        .collect();
    out.push(if !blocked.is_empty() {
        Check {
            key: "updates",
            group: Group::Protection,
            status: Status::Risk,
            title: l!("تحديثات الأمان", "Security updates"),
            detail: if blocked.contains(&"checkup.updates_service_off") {
                l!(
                    "خدمة Windows Update معطّلة، فلا تصل إصلاحات الثغرات.",
                    "The Windows Update service is disabled, so security fixes don't arrive."
                )
                .into()
            } else {
                l!(
                    "سياسة توقف التحديث التلقائي، فلا تصل إصلاحات الثغرات وحدها.",
                    "A policy stops automatic updates, so security fixes don't arrive on their own."
                )
                .into()
            },
            fix: Fix::Stage(blocked.iter().map(|id| (*id, false)).collect()),
        }
    } else {
        let (status, line) = health_line(p.auto_update);
        Check {
            key: "updates",
            group: Group::Protection,
            // Windows still updates when a user only paused it, so this is advice, not a risk
            status: if status == Status::Risk {
                Status::Advice
            } else {
                status
            },
            title: l!("تحديثات الأمان", "Security updates"),
            detail: match status {
                Status::Good => l!(
                    "ينزّل Windows التحديثات ويثبّتها تلقائيًا.",
                    "Windows downloads and installs updates automatically."
                )
                .into(),
                Status::Info => line.into(),
                _ => l!(
                    "التحديث التلقائي متوقف أو مؤجل. افتح Windows Update لتعرف السبب.",
                    "Automatic updates are off or paused. Open Windows Update to see why."
                )
                .into(),
            },
            fix: Fix::Page("ms-settings:windowsupdate"),
        }
    });

    out.push(if on("checkup.uac_off") {
        Check {
            key: "uac",
            group: Group::Protection,
            status: Status::Risk,
            title: l!("التحكم في حساب المستخدم", "User Account Control"),
            detail: l!("متوقف: كل برنامج يعمل بصلاحيات المسؤول دون أن يسأل.", "Off: every program runs with administrator rights without asking.").into(),
            fix: Fix::Stage(vec![("checkup.uac_off", false)]),
        }
    } else {
        let (status, line) = health_line(p.uac);
        Check {
            key: "uac",
            group: Group::Protection,
            status: if status == Status::Risk { Status::Advice } else { status },
            title: l!("التحكم في حساب المستخدم", "User Account Control"),
            detail: match status {
                Status::Good => l!("يسألك Windows قبل أن يغيّر أي برنامج إعدادات الجهاز.", "Windows asks you before a program changes your PC's settings.").into(),
                Status::Info => line.into(),
                _ => l!("مضبوط على «عدم الإعلام أبدًا»، فتتغير إعدادات الجهاز دون علمك.", "Set to “Never notify”, so programs change your PC's settings without you knowing.").into(),
            },
            fix: Fix::Program("UserAccountControlSettings.exe"),
        }
    });

    out.push(if on("checkup.smartscreen_policy_off") {
        Check {
            key: "smartscreen",
            group: Group::Protection,
            status: Status::Risk,
            title: l!("فحص التطبيقات والملفات", "App and file checking"),
            detail: l!("سياسة توقف SmartScreen، فلا يحذّرك Windows من البرامج المنزّلة الضارة.", "A policy turns SmartScreen off, so Windows doesn't warn you about harmful downloads.").into(),
            fix: Fix::Stage(vec![("checkup.smartscreen_policy_off", false)]),
        }
    } else if p.smartscreen_apps.as_deref().is_some_and(|s| s.eq_ignore_ascii_case("off")) {
        Check {
            key: "smartscreen",
            group: Group::Protection,
            status: Status::Advice,
            title: l!("فحص التطبيقات والملفات", "App and file checking"),
            detail: l!("SmartScreen متوقف، فلا يحذّرك Windows من البرامج المنزّلة غير المعروفة.", "SmartScreen is off, so Windows doesn't warn you about unknown downloads.").into(),
            fix: Fix::Page("windowsdefender://appbrowser/"),
        }
    } else {
        Check {
            key: "smartscreen",
            group: Group::Protection,
            status: Status::Good,
            title: l!("فحص التطبيقات والملفات", "App and file checking"),
            detail: l!("يحذّرك SmartScreen قبل تشغيل برنامج منزّل غير معروف.", "SmartScreen warns you before an unknown download runs.").into(),
            fix: Fix::None,
        }
    });

    // ---- built-in safeguards
    out.push(Check {
        key: "memory_integrity",
        group: Group::Safeguards,
        status: if p.memory_integrity { Status::Good } else { Status::Advice },
        title: l!("تكامل الذاكرة", "Memory integrity"),
        detail: if p.memory_integrity {
            l!("يمنع البرامج الضارة من التسلل إلى نواة Windows.", "Keeps malicious code out of the Windows kernel.").into()
        } else {
            l!("متوقف. تشغيله يمنع البرامج الضارة من التسلل إلى نواة Windows، وقد يرفضه تعريف قديم.", "Off. Turning it on keeps malicious code out of the Windows kernel; an old driver can stop it.").into()
        },
        fix: if p.memory_integrity { Fix::None } else { Fix::Page("windowsdefender://coreisolation/") },
    });

    out.push(Check {
        key: "secure_boot",
        group: Group::Safeguards,
        status: match p.secure_boot {
            Some(true) => Status::Good,
            Some(false) => Status::Advice,
            None => Status::Info,
        },
        title: l!("الإقلاع الآمن", "Secure Boot"),
        detail: match p.secure_boot {
            Some(true) => l!(
                "لا يبدأ الجهاز إلا ببرامج إقلاع موقّعة.",
                "Your PC starts only signed startup software."
            )
            .into(),
            Some(false) => l!(
                "متوقف. يُشغَّل من إعدادات UEFI عند بدء الجهاز، لا من Windows.",
                "Off. It is turned on in the UEFI settings when the PC starts, not from Windows."
            )
            .into(),
            None => l!(
                "الجهاز يبدأ بنمط BIOS القديم الذي لا يدعمه.",
                "Your PC starts in legacy BIOS mode, which doesn't have it."
            )
            .into(),
        },
        fix: Fix::None,
    });

    out.push(Check {
        key: "smb1",
        group: Group::Safeguards,
        status: if p.smb1_installed { Status::Advice } else { Status::Good },
        title: l!("بروتوكول SMB1 القديم", "Old SMB1 protocol"),
        detail: if p.smb1_installed {
            l!("مثبّت. لا تحتاجه إلا الأجهزة القديمة جدًا، وقد استغلّه فيروس WannaCry. أزله من «ميزات Windows».", "Installed. Only very old devices need it, and WannaCry spread through it. Remove it in Windows Features.").into()
        } else {
            l!("غير مثبّت.", "Not installed.").into()
        },
        fix: if p.smb1_installed { Fix::Program("optionalfeatures.exe") } else { Fix::None },
    });

    let mut pw = Vec::new();
    for id in ["checkup.lm_hash_on", "checkup.anonymous_sam_on"] {
        if on(id) {
            pw.push((id, false));
        }
    }
    if p.wdigest_plaintext {
        pw.push(("security.wdigest_off", true));
    }
    out.push(Check {
        key: "passwords",
        group: Group::Safeguards,
        status: if pw.is_empty() { Status::Good } else { Status::Risk },
        title: l!("حماية كلمات المرور", "Password protection"),
        detail: if pw.is_empty() {
            l!("لا تُحفظ كلمات المرور بصيغ قديمة، ولا تُكشف أسماء الحسابات على الشبكة.", "Passwords aren't kept in old formats, and account names aren't shown to the network.").into()
        } else {
            let mut parts = Vec::new();
            if on("checkup.lm_hash_on") {
                parts.push(l!("تُحفظ بتجزئة LAN Manager القديمة", "stored as old LAN Manager hashes"));
            }
            if on("checkup.anonymous_sam_on") {
                parts.push(l!("يرى أي جهاز على الشبكة أسماء الحسابات", "any device on the network can list account names"));
            }
            if p.wdigest_plaintext {
                parts.push(l!("تبقى مقروءة في الذاكرة", "kept readable in memory"));
            }
            lf!("ضعيفة: {}.", "Weak: {}.", parts.join(crate::lang::comma()))
        },
        fix: if pw.is_empty() { Fix::None } else { Fix::Stage(pw) },
    });

    out.push(Check {
        key: "guest",
        group: Group::Safeguards,
        status: match p.guest_enabled {
            Some(false) => Status::Good,
            Some(true) => Status::Advice,
            None => Status::Info,
        },
        title: l!("حساب الضيف", "Guest account"),
        detail: match p.guest_enabled {
            Some(false) => l!("متوقف.", "Off.").into(),
            Some(true) => l!("مفعّل، فيمكن لأي أحد تسجيل الدخول دون كلمة مرور. أوقفه من «إدارة الكمبيوتر» ← المستخدمون والمجموعات المحلية.", "On, so anyone can sign in without a password. Turn it off in Computer Management → Local Users and Groups.").into(),
            None => l!("تعذّرت قراءة قائمة الحسابات.", "The account list could not be read.").into(),
        },
        fix: Fix::None,
    });

    // ---- remote access
    out.push(Check {
        key: "rdp",
        group: Group::Remote,
        status: if on("checkup.rdp_on") { Status::Advice } else { Status::Good },
        title: l!("سطح المكتب البعيد", "Remote Desktop"),
        detail: if on("checkup.rdp_on") {
            l!("مسموح: يمكن الدخول إلى جهازك من جهاز آخر بكلمة مرور حسابك. أوقفه إن لم تكن تستعمله.", "Allowed: another device can sign in to your PC with your account password. Turn it off if you don't use it.").into()
        } else {
            l!("مغلق.", "Off.").into()
        },
        fix: if on("checkup.rdp_on") { Fix::Stage(vec![("checkup.rdp_on", false)]) } else { Fix::None },
    });

    out.push(Check {
        key: "remote_registry",
        group: Group::Remote,
        status: if on("checkup.remote_registry_on") { Status::Advice } else { Status::Good },
        title: l!("السجل البعيد", "Remote Registry"),
        detail: if on("checkup.remote_registry_on") {
            l!("تبدأ الخدمة تلقائيًا، فيمكن قراءة سجل جهازك وتعديله من الشبكة بحساب مسؤول.", "The service starts automatically, so your registry can be read and changed over the network with an administrator account.").into()
        } else {
            l!("لا تبدأ الخدمة تلقائيًا.", "The service doesn't start automatically.").into()
        },
        fix: if on("checkup.remote_registry_on") { Fix::Stage(vec![("checkup.remote_registry_on", false)]) } else { Fix::None },
    });

    let ra_off = on("security.remote_assistance_off");
    out.push(Check {
        key: "remote_assistance",
        group: Group::Remote,
        status: if ra_off { Status::Good } else { Status::Info },
        title: l!("المساعدة عن بُعد", "Remote Assistance"),
        detail: if ra_off {
            l!("متوقفة.", "Off.").into()
        } else {
            l!(
                "مسموحة، ولكن لا يتصل أحد إلا بدعوة منك.",
                "Allowed, but nobody connects unless you invite them."
            )
            .into()
        },
        fix: if ra_off {
            Fix::None
        } else {
            Fix::Stage(vec![("security.remote_assistance_off", true)])
        },
    });

    // ---- optional hardening: never counted as problems
    for (key, id, title, off_detail) in [
        (
            "autorun",
            "security.autorun_off",
            l!("التشغيل التلقائي من الأقراص", "AutoRun from drives"),
            l!(
                "قد يشغّل Windows برنامجًا من قرص موصول.",
                "Windows may start a program from a plugged-in drive."
            ),
        ),
        (
            "llmnr",
            "security.llmnr_off",
            l!("تحليل الأسماء LLMNR", "LLMNR name lookup"),
            l!(
                "طريقة قديمة لمعرفة أسماء الأجهزة يستغلها المهاجمون في الشبكات العامة.",
                "An old name-lookup method attackers abuse on shared networks."
            ),
        ),
        (
            "smb1_server",
            "security.smb1_server_off",
            l!("مشاركة الملفات بـ SMB1", "SMB1 file sharing"),
            l!(
                "قد يقبل جهازك اتصالات SMB1 القديمة.",
                "Your PC may accept old SMB1 connections."
            ),
        ),
    ] {
        let done = on(id);
        out.push(Check {
            key,
            group: Group::Hardening,
            status: if done { Status::Good } else { Status::Info },
            title,
            detail: if done {
                l!("مُغلق.", "Blocked.").into()
            } else {
                off_detail.into()
            },
            fix: if done {
                Fix::None
            } else {
                Fix::Stage(vec![(id, true)])
            },
        });
    }
    out
}

/// The page's state between probes.
#[derive(Default)]
pub struct Checkup {
    pub probe: Option<Probe>,
    pub probing: bool,
    pub at: Option<u64>,
}

fn group_title(g: Group) -> &'static str {
    match g {
        Group::Protection => l!("الحماية الأساسية", "Core protection"),
        Group::Safeguards => l!("حماية النظام", "System safeguards"),
        Group::Remote => l!("الوصول عن بُعد", "Remote access"),
        Group::Hardening => l!("تقوية اختيارية", "Optional hardening"),
    }
}

/// Is everything this fix stages already staged?
fn fix_staged(fix: &Fix, staged: &dyn Fn(&str) -> Option<bool>) -> bool {
    match fix {
        Fix::Stage(list) => !list.is_empty() && list.iter().all(|(id, on)| staged(id) == Some(*on)),
        _ => false,
    }
}

impl Checkup {
    pub fn checks(&self, state: &dyn Fn(&str) -> Option<State>) -> Vec<Check> {
        self.probe
            .as_ref()
            .map(|p| checks(p, state))
            .unwrap_or_default()
    }

    pub fn find(&self, key: &str, state: &dyn Fn(&str) -> Option<State>) -> Option<Check> {
        self.checks(state).into_iter().find(|c| c.key == key)
    }

    pub fn items(
        &self,
        state: &dyn Fn(&str) -> Option<State>,
        staged: &dyn Fn(&str) -> Option<bool>,
        busy: bool,
    ) -> Vec<CheckItem> {
        let mut last = None;
        self.checks(state)
            .into_iter()
            .map(|c| {
                let heading = if last != Some(c.group) {
                    group_title(c.group)
                } else {
                    ""
                };
                last = Some(c.group);
                let is_staged = fix_staged(&c.fix, staged);
                let (glyph, tone) = match c.status {
                    Status::Good => ("\u{E73E}", 1),
                    Status::Advice => ("\u{E7BA}", 2),
                    Status::Risk => ("\u{EA39}", 3),
                    Status::Info => ("\u{E946}", 0),
                };
                let action = match (&c.fix, is_staged) {
                    (Fix::Stage(_), true) => l!("إلغاء", "Cancel"),
                    (Fix::Stage(_), false)
                        if c.group == Group::Hardening || c.key == "remote_assistance" =>
                    {
                        l!("أغلقه", "Block it")
                    }
                    (Fix::Stage(_), false) => l!("أصلح", "Fix"),
                    (Fix::Page(_) | Fix::Program(_), _) if c.status == Status::Good => "",
                    (Fix::Page(_) | Fix::Program(_), _) => l!("افتح", "Open"),
                    (Fix::None, _) => "",
                };
                CheckItem {
                    key: c.key.into(),
                    heading: heading.into(),
                    title: c.title.into(),
                    detail: c.detail.into(),
                    glyph: glyph.into(),
                    tone,
                    action: action.into(),
                    // the shield says Windows will ask for administrator permission when applied
                    admin: matches!(c.fix, Fix::Stage(_)) && !is_staged,
                    staged: is_staged,
                    note: if is_staged {
                        l!("سيُصلح عند تطبيق التغييرات", "Fixed when you apply changes").into()
                    } else {
                        "".into()
                    },
                    enabled: !busy,
                }
            })
            .collect()
    }

    /// (headline, sub line, tone 1 good / 2 advice / 3 risk, fixes for "Fix all" not yet staged)
    pub fn summary(
        &self,
        state: &dyn Fn(&str) -> Option<State>,
        staged: &dyn Fn(&str) -> Option<bool>,
    ) -> (String, String, i32, usize) {
        if self.probe.is_none() {
            return (
                l!("جارٍ الفحص…", "Checking…").into(),
                l!(
                    "يقرأ الإعدادات فقط ولا يغيّر شيئًا.",
                    "It only reads settings and changes nothing."
                )
                .into(),
                0,
                0,
            );
        }
        let list = self.checks(state);
        let counted: Vec<_> = list.iter().filter(|c| c.status != Status::Info).collect();
        let good = counted.iter().filter(|c| c.status == Status::Good).count();
        let risks = counted.iter().filter(|c| c.status == Status::Risk).count();
        let issues = counted.len() - good;
        let fixable = list
            .iter()
            .filter(|c| c.in_fix_all() && !fix_staged(&c.fix, staged))
            .count();
        let head = if issues == 0 {
            l!("جهازك محمي جيدًا", "Your PC is well protected").to_string()
        } else {
            lf!(
                "وجد الفحص {}",
                "The check found {}",
                crate::lang::count(
                    issues,
                    ["ملاحظة واحدة", "ملاحظتين", "ملاحظات", "ملاحظة"],
                    ["thing to look at", "things to look at"]
                )
            )
        };
        let sub = lf!(
            "{} من {} سليمة",
            "{} of {} checks pass",
            good,
            counted.len()
        );
        (
            head,
            sub,
            if risks > 0 {
                3
            } else if issues > 0 {
                2
            } else {
                1
            },
            fixable,
        )
    }

    /// What "Fix all" stages: (tweak id, wanted on).
    pub fn fix_all(&self, state: &dyn Fn(&str) -> Option<State>) -> Vec<(&'static str, bool)> {
        self.checks(state)
            .into_iter()
            .filter(|c| c.in_fix_all())
            .flat_map(|c| match c.fix {
                Fix::Stage(list) => list,
                _ => Vec::new(),
            })
            .collect()
    }

    pub fn tool_card_status(&self, state: &dyn Fn(&str) -> Option<State>) -> String {
        if self.probe.is_none() {
            return l!(
                "مكافحة الفيروسات والجدار والتحديثات وغيرها",
                "Antivirus, firewall, updates and more"
            )
            .into();
        }
        let list = self.checks(state);
        let risks = list.iter().filter(|c| c.status == Status::Risk).count();
        let advice = list.iter().filter(|c| c.status == Status::Advice).count();
        match (risks, advice) {
            (0, 0) => l!("كل الفحوص سليمة", "All checks pass").into(),
            (0, n) => lf!("ملاحظات: {}", "To look at: {}", n),
            (r, _) => lf!("خطر: {}", "At risk: {}", r),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use rwm_win::posture::Product;

    fn healthy() -> Probe {
        Probe {
            antivirus: Some(Health::Good),
            antivirus_products: vec![Product {
                name: "Microsoft Defender Antivirus".into(),
                on: true,
                up_to_date: true,
            }],
            firewall: Some(Health::Good),
            auto_update: Some(Health::Good),
            uac: Some(Health::Good),
            smartscreen_apps: None,
            secure_boot: Some(true),
            memory_integrity: true,
            guest_enabled: Some(false),
            smb1_installed: false,
            wdigest_plaintext: false,
        }
    }

    fn status(list: &[Check], key: &str) -> Status {
        list.iter().find(|c| c.key == key).unwrap().status
    }

    #[test]
    fn a_healthy_pc_has_nothing_to_fix() {
        let list = checks(&healthy(), &|_| Some(State::Off));
        assert!(
            list.iter()
                .all(|c| matches!(c.status, Status::Good | Status::Info)),
            "{list:#?}"
        );
        assert!(list.iter().all(|c| !c.in_fix_all()));
        let c = Checkup {
            probe: Some(healthy()),
            ..Default::default()
        };
        let (_, _, tone, fixable) = c.summary(&|_| Some(State::Off), &|_| None);
        assert_eq!((tone, fixable), (1, 0));
    }

    #[test]
    fn off_antivirus_names_the_registered_products() {
        let mut p = healthy();
        p.antivirus = Some(Health::NotMonitored);
        p.antivirus_products = vec![Product {
            name: "Example AV".into(),
            on: false,
            up_to_date: true,
        }];
        let list = checks(&p, &|_| Some(State::Off));
        let av = list.iter().find(|c| c.key == "antivirus").unwrap();
        assert_eq!(av.status, Status::Risk);
        assert!(av.detail.contains("Example AV"));
        // the user turns antivirus on in Windows Security; the app never does it
        assert_eq!(av.fix, Fix::Page("windowsdefender://threat/"));
    }

    #[test]
    fn risky_settings_are_fixed_back_to_the_default() {
        let risky = [
            "checkup.uac_off",
            "checkup.updates_service_off",
            "checkup.lm_hash_on",
            "checkup.rdp_on",
        ];
        let mut p = healthy();
        p.wdigest_plaintext = true;
        let state = |id: &str| {
            Some(if risky.contains(&id) {
                State::On
            } else {
                State::Off
            })
        };
        let list = checks(&p, &state);
        assert_eq!(status(&list, "uac"), Status::Risk);
        assert_eq!(status(&list, "updates"), Status::Risk);
        assert_eq!(status(&list, "passwords"), Status::Risk);
        assert_eq!(status(&list, "rdp"), Status::Advice);
        let c = Checkup {
            probe: Some(p),
            ..Default::default()
        };
        let all = c.fix_all(&state);
        for id in risky {
            assert!(all.contains(&(id, false)), "{id} in {all:?}");
        }
        assert!(all.contains(&("security.wdigest_off", true)));
        // optional hardening is offered row by row, never by "Fix all"
        assert!(!all.iter().any(
            |(id, _)| *id == "security.autorun_off" || *id == "security.remote_assistance_off"
        ));
        // once staged, nothing is left for "Fix all"
        let staged = |id: &str| all.iter().find(|(t, _)| *t == id).map(|(_, on)| *on);
        assert_eq!(c.summary(&state, &staged).3, 0);
    }

    #[test]
    fn every_staged_tweak_is_in_the_catalog() {
        let cat = rwm_tweaks::catalog::Catalog::builtin();
        let mut p = healthy();
        p.wdigest_plaintext = true;
        let list = checks(&p, &|_| Some(State::On));
        let list = list
            .into_iter()
            .chain(checks(&healthy(), &|_| Some(State::Off)));
        for c in list {
            if let Fix::Stage(ids) = c.fix {
                for (id, _) in ids {
                    assert!(cat.get(id).is_some(), "{id}");
                }
            }
        }
    }
}
