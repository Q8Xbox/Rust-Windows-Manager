//! The Updates tab of the Apps page: programs winget can update, one at a time or all.
//! Updates run each program's own installer; they are not journaled and cannot be undone
//! from History, which the tab says plainly.

use crate::ui::UpdRow;
use rwm_win::winget::Upgrade;
use std::collections::HashMap;

#[derive(Default)]
pub struct Upgrades {
    /// None until read; Err when winget could not list them.
    pub list: Option<Result<Vec<Upgrade>, String>>,
    pub loading: bool,
    /// winget is not installed.
    pub missing: bool,
    /// The program being updated now.
    pub running: Option<String>,
    /// Still to run, in order (Update all).
    pub queue: Vec<String>,
    /// Finished this session: Ok, or why it failed.
    pub done: HashMap<String, Result<(), String>>,
}

impl Upgrades {
    pub fn busy(&self) -> bool {
        self.running.is_some() || !self.queue.is_empty()
    }

    fn pending(&self) -> Vec<&Upgrade> {
        match &self.list {
            Some(Ok(l)) => l.iter().filter(|u| !matches!(self.done.get(&u.id), Some(Ok(())))).collect(),
            _ => Vec::new(),
        }
    }

    /// What "Update all" runs: every program not updated yet.
    pub fn all_ids(&self) -> Vec<String> {
        self.pending().iter().map(|u| u.id.clone()).collect()
    }

    pub fn rows(&self, query: &str) -> Vec<UpdRow> {
        let q = query.trim().to_lowercase();
        let Some(Ok(l)) = &self.list else { return Vec::new() };
        l.iter()
            .filter(|u| q.is_empty() || u.name.to_lowercase().contains(&q) || u.id.to_lowercase().contains(&q))
            .map(|u| {
                let running = self.running.as_deref() == Some(u.id.as_str());
                let queued = self.queue.contains(&u.id);
                let (status, tone) = match (running, queued, self.done.get(&u.id)) {
                    (true, _, _) => (l!("جارٍ التحديث…", "Updating…").to_string(), 4),
                    (_, true, _) => (l!("في الانتظار", "Waiting").to_string(), 5),
                    (_, _, Some(Ok(()))) => (l!("حُدِّث", "Updated").to_string(), 1),
                    (_, _, Some(Err(e))) => (lf!("لم يُحدَّث: {}", "Not updated: {}", e), 3),
                    _ => (String::new(), 0),
                };
                UpdRow {
                    id: u.id.clone().into(),
                    name: u.name.clone().into(),
                    versions: format!("{} → {}", u.version, u.available).into(),
                    status: status.into(),
                    tone,
                    can: !self.busy() && !matches!(self.done.get(&u.id), Some(Ok(()))),
                }
            })
            .collect()
    }

    /// (head, sub)
    pub fn head(&self) -> (String, String) {
        let sub = l!(
            "من winget، مدير الحزم في Windows. كل تحديث يشغّل مثبّت البرنامج نفسه، وقد يطلب إذن المسؤول، ويقبل ترخيص البرنامج كما يطلب winget. أغلق البرنامج قبل تحديثه. التحديثات لا تُسجَّل في السجل ولا يمكن التراجع عنها منه.",
            "From winget, Windows' package manager. Each update runs the program's own installer, which may ask for administrator permission, and accepts the program's license as winget asks. Close a program before you update it. Updates aren't saved in History and can't be undone there."
        );
        if self.missing {
            return (
                l!("winget غير مثبّت", "winget isn't installed").into(),
                l!("يأتي winget مع «مثبّت التطبيقات» من Microsoft Store.", "winget comes with App Installer from the Microsoft Store.").into(),
            );
        }
        match &self.list {
            None => (l!("جارٍ البحث عن تحديثات…", "Looking for updates…").into(), sub.into()),
            Some(Err(e)) => (l!("تعذّر البحث عن تحديثات", "Couldn't look for updates").into(), e.clone()),
            Some(Ok(_)) => {
                let n = self.pending().len();
                let head = match n {
                    0 => l!("برامجك محدّثة", "Your programs are up to date").to_string(),
                    1 => l!("لبرنامج واحد إصدار أحدث", "1 program has a newer version").to_string(),
                    2 => l!("لبرنامجين إصدار أحدث", "2 programs have a newer version").to_string(),
                    n => lf!(
                        "{} لها إصدار أحدث",
                        "{} have a newer version",
                        crate::lang::count(n, ["برنامج واحد", "برنامجان", "برامج", "برنامجًا"], ["program", "programs"])
                    ),
                };
                (head, sub.into())
            }
        }
    }

    /// The tray line once a run ends: (title, detail, any failed).
    pub fn finished(&self, ran: &[String]) -> (String, String, bool) {
        let ok = ran.iter().filter(|i| matches!(self.done.get(*i), Some(Ok(())))).count();
        let failed: Vec<&String> = ran.iter().filter(|i| matches!(self.done.get(*i), Some(Err(_)))).collect();
        let title = lf!(
            "حُدِّث {}",
            "Updated {}",
            crate::lang::count(ok, ["برنامج واحد", "برنامجان", "برامج", "برنامجًا"], ["program", "programs"])
        );
        let detail = if failed.is_empty() {
            l!("لا تظهر في السجل، فالمثبّت هو الذي غيّرها.", "They don't appear in History: each program's installer made the change.").to_string()
        } else {
            lf!(
                "لم يُحدَّث {}. السبب مكتوب بجوار كل برنامج.",
                "{} not updated. The reason is shown next to each one.",
                crate::lang::count(failed.len(), ["برنامج واحد", "برنامجان", "برامج", "برنامجًا"], ["program", "programs"])
            )
        };
        (title, detail, !failed.is_empty())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn up(id: &str) -> Upgrade {
        Upgrade { name: format!("App {id}"), id: id.into(), version: "1.0".into(), available: "2.0".into() }
    }

    #[test]
    fn rows_follow_the_run() {
        let mut u = Upgrades { list: Some(Ok(vec![up("A.a"), up("B.b"), up("C.c")])), ..Default::default() };
        assert_eq!(u.all_ids(), ["A.a", "B.b", "C.c"]);
        assert!(u.rows("").iter().all(|r| r.can));
        u.running = Some("A.a".into());
        u.queue = vec!["B.b".into()];
        let r = u.rows("");
        assert_eq!((r[0].tone, r[1].tone, r[2].tone), (4, 5, 0));
        assert!(r.iter().all(|r| !r.can));
        u.running = None;
        u.queue.clear();
        u.done.insert("A.a".into(), Ok(()));
        u.done.insert("B.b".into(), Err("installer failed".into()));
        assert_eq!(u.all_ids(), ["B.b", "C.c"]);
        let r = u.rows("");
        assert_eq!((r[0].tone, r[1].tone, r[0].can, r[1].can), (1, 3, false, true));
        assert_eq!(u.rows("app b").len(), 1);
        let (_, _, failed) = u.finished(&["A.a".into(), "B.b".into()]);
        assert!(failed);
    }
}
