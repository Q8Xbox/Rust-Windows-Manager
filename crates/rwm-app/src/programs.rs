//! State and wording of the Programs page: desktop programs and Store apps.

use crate::manage::size_ar;
use crate::lang::count;
use crate::ui::{AppItem, LeftoverItem, ltr};
use rwm_win::apps::{App, Leftover};
use rwm_win::appx::StoreApp;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

pub struct Removing {
    pub app: App,
    /// Set to stop waiting for the uninstaller.
    pub stop: Arc<AtomicBool>,
}

pub struct Programs {
    pub apps: Option<Vec<App>>,
    pub store: Option<Vec<StoreApp>>,
    pub loading: bool,
    /// 0 desktop programs, 1 Store apps
    pub tab: i32,
    pub removing: Option<Removing>,
    /// Folders left by the last uninstall, with "selected".
    pub leftovers: Option<(String, Vec<(Leftover, bool)>)>,
}

fn date_of(yyyymmdd: &str) -> String {
    if yyyymmdd.len() == 8 && yyyymmdd.chars().all(|c| c.is_ascii_digit()) {
        format!("{}/{}/{}", &yyyymmdd[6..8], &yyyymmdd[4..6], &yyyymmdd[0..4])
    } else {
        String::new()
    }
}

fn date_of_unix(t: i64) -> String {
    // days → civil date (Howard Hinnant's algorithm)
    let z = t.div_euclid(86_400) + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{d:02}/{m:02}/{y}")
}

impl Programs {
    pub fn new() -> Self {
        Self { apps: None, store: None, loading: false, tab: 0, removing: None, leftovers: None }
    }

    pub fn items(&self, query: &str) -> Vec<AppItem> {
        let q = query.trim().to_lowercase();
        let hit = |a: &str, b: &str| q.is_empty() || a.to_lowercase().contains(&q) || b.to_lowercase().contains(&q);
        let mut out: Vec<AppItem> = Vec::new();
        if self.tab == 0 {
            for a in self.apps.iter().flatten().filter(|a| hit(&a.name, &a.publisher)) {
                let mut detail: Vec<String> = Vec::new();
                if !a.publisher.is_empty() {
                    detail.push(a.publisher.clone());
                }
                if !a.version.is_empty() {
                    detail.push(lf!("الإصدار {}", "Version {}", ltr(&a.version)));
                }
                let date = date_of(&a.install_date);
                if !date.is_empty() {
                    detail.push(lf!("ثُبّت في {}", "Installed on {}", ltr(&date)));
                }
                out.push(AppItem {
                    kind: 1,
                    id: a.id().into(),
                    name: a.name.clone().into(),
                    detail: detail.join(crate::lang::comma()).into(),
                    size: if a.size > 0 { size_ar(a.size).into() } else { "".into() },
                    tag: if a.for_all_users() { "".into() } else { l!("لحسابك فقط", "Only for you").into() },
                    removable: self.removing.is_none(),
                    lock_text: "".into(),
                });
            }
        } else {
            // what can be removed first; parts of Windows after it
            let mut list: Vec<&StoreApp> = self.store.iter().flatten().filter(|a| hit(&a.display, &a.publisher)).collect();
            list.sort_by_key(|a| !a.removable);
            for a in list {
                let mut detail: Vec<String> = Vec::new();
                if !a.publisher.is_empty() {
                    detail.push(a.publisher.clone());
                }
                if let Some(t) = a.installed {
                    detail.push(lf!("ثُبّت في {}", "Installed on {}", ltr(&date_of_unix(t))));
                }
                out.push(AppItem {
                    kind: 2,
                    id: a.full_name.clone().into(),
                    name: a.display.clone().into(),
                    detail: detail.join(crate::lang::comma()).into(),
                    size: "".into(),
                    tag: if a.microsoft && a.removable { l!("من Microsoft", "Microsoft").into() } else { "".into() },
                    removable: a.removable,
                    lock_text: if a.removable { "".into() } else { l!("جزء من Windows", "Part of Windows").into() },
                });
            }
        }
        if !out.is_empty() {
            out.push(AppItem { kind: 3, ..Default::default() });
        }
        out
    }

    pub fn summary(&self) -> String {
        if self.tab == 0 {
            let Some(l) = &self.apps else { return String::new() };
            let total: u64 = l.iter().map(|a| a.size).sum();
            let n = count(l.len(), ["برنامج واحد", "برنامجان", "برامج", "برنامجًا"], ["app", "apps"]);
            lf!("{}، تشغل نحو {} بحسب ما سجّلته", "{}, using about {} as the apps report it", n, size_ar(total))
        } else {
            let Some(l) = &self.store else { return String::new() };
            let removable = l.iter().filter(|a| a.removable).count();
            lf!(
                "{}، يمكن إزالة {} منها، وتُثبَّت من جديد من Microsoft Store متى شئت",
                "{}, {} of them removable; you can reinstall them from Microsoft Store anytime",
                count(l.len(), ["تطبيق واحد", "تطبيقان", "تطبيقات", "تطبيقًا"], ["app", "apps"]),
                removable
            )
        }
    }

    pub fn leftover_items(&self) -> Vec<LeftoverItem> {
        let elevated = rwm_win::process::is_elevated();
        self.leftovers
            .iter()
            .flat_map(|(_, l)| l.iter().enumerate())
            .map(|(i, (x, on))| LeftoverItem {
                index: i as i32,
                path: ltr(&x.path.to_string_lossy()).into(),
                size: size_ar(x.bytes).into(),
                checked: *on,
                note: if x.user || elevated { "".into() } else { l!("يحتاج إذن المسؤول: احذفه من المستكشف", "Needs administrator permission: delete it in File Explorer").into() },
            })
            .collect()
    }

    pub fn tool_card_status(&self) -> String {
        match &self.apps {
            Some(l) => count(l.len(), ["برنامج واحد مثبّت", "برنامجان مثبّتان", "برامج مثبّتة", "برنامجًا مثبّتًا"], ["installed app", "installed apps"]),
            None => l!("إزالة البرامج وما تتركه خلفها", "Uninstall apps and what they leave behind").into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates() {
        assert_eq!(date_of("20261216"), "16/12/2026");
        assert_eq!(date_of("2026"), "");
        assert_eq!(date_of_unix(1_577_836_800), "01/01/2020");
    }
}
