//! A settings file beyond tweaks: export reads what the other pages changed on this PC; import
//! stages it on those pages, through each page's own checks, for review in the tray like any
//! other change. Nothing in a file is applied without that review.

use crate::modes::{Kind, Modes, Setup};
use crate::network::Network;
use crate::protect::Protect;
use crate::tools::{SvcRow, Tools};
use rwm_core::policy::{StartMode, is_protected_service};
use rwm_core::{RegData, RegTarget};
use rwm_tweaks::profile::{ModeFile, ProfileFile, SERVICE_MODES};
use std::collections::BTreeSet;

/// Reads the registry and services only.
struct ReadOnly;

impl rwm_tweaks::Executor for ReadOnly {
    fn read(&mut self, t: &RegTarget) -> Result<Option<RegData>, String> {
        rwm_win::setting::read(t).map_err(|e| e.to_string())
    }

    fn write(&mut self, _: &RegTarget, _: Option<&RegData>) -> Result<Option<RegData>, String> {
        Err("read only".into())
    }
}

fn mode_file(s: &Setup) -> ModeFile {
    ModeFile { plan: s.scheme.clone(), services: s.services.clone() }
}

/// Fills a file's other sections from this PC (on a worker thread):
/// - services changed with this app and not undone (a mode that is on doesn't count), at their
///   start mode now;
/// - startup apps that are off now;
/// - programs this app blocks, this account's hidden drives and hidden Settings pages;
/// - the named DNS a connected adapter uses;
/// - the modes' choices when they were changed, and weekly cleanup when it is on.
pub fn gather(f: &mut ProfileFile, saved: &crate::modes::Saved) {
    let active = saved.active.as_ref().map(|a| a.session.as_str());
    let mut names = BTreeSet::new();
    if let Ok(list) = rwm_core::journal::Journal::open(crate::journal_dir()).and_then(|j| j.list()) {
        for s in list.iter().filter(|s| s.undone_by.is_none() && s.undoes.is_none() && Some(s.id.as_str()) != active) {
            names.extend(s.changes.iter().filter_map(|c| c.tweak.strip_prefix("service:")).map(str::to_string));
        }
    }
    for n in names {
        if let Ok((m, _, _)) = crate::manage::service_mode(&mut ReadOnly, &n)
            && m != StartMode::Other
        {
            f.services.insert(n, crate::manage::mode_en(m).into());
        }
    }
    let mut off: Vec<String> = rwm_win::startup::list().into_iter().filter(|e| !e.enabled).map(|e| e.name).collect();
    off.sort_by_key(|n| n.to_lowercase());
    off.dedup_by(|a, b| a.eq_ignore_ascii_case(b));
    f.startup_off = off;
    let (blocked, drives, pages) = crate::protect::exported(&crate::protect::load());
    f.blocked = blocked;
    f.drives = drives;
    f.settings_pages = pages;
    f.dns = crate::network::exported_dns(&crate::network::load());
    f.game = saved.game.as_ref().map(mode_file);
    f.work = saved.work.as_ref().map(mode_file);
    f.weekly_cleanup = crate::maintenance::status().user.is_some().then_some(true);
}

/// What staging a file needs from pages that weren't opened yet, read on a worker thread.
pub struct Loaded {
    pub services: Option<Result<Vec<SvcRow>, String>>,
    pub startup: Vec<rwm_win::startup::Entry>,
    pub protect: Option<crate::protect::Snapshot>,
    pub network: Option<crate::network::Snapshot>,
    pub plans: Vec<rwm_win::power::Plan>,
    pub weekly_on: bool,
}

/// Reads what isn't loaded yet (`have_*` = the page has its data already).
pub fn load(f: &ProfileFile, have_services: bool, have_protect: bool, have_network: bool) -> Loaded {
    let modes = [&f.game, &f.work].into_iter().flatten().count() > 0;
    let need_services = !f.services.is_empty() || modes;
    let need_protect = !f.blocked.is_empty() || !f.drives.is_empty() || !f.settings_pages.is_empty();
    Loaded {
        services: (need_services && !have_services).then(|| Tools::load_services(&mut ReadOnly)),
        startup: if f.startup_off.is_empty() { Vec::new() } else { rwm_win::startup::list() },
        protect: (need_protect && !have_protect).then(crate::protect::load),
        network: (f.dns.is_some() && !have_network).then(crate::network::load),
        plans: if modes { rwm_win::power::plans().unwrap_or_default() } else { Vec::new() },
        weekly_on: f.weekly_cleanup == Some(true) && crate::maintenance::status().user.is_some(),
    }
}

/// What staging a file did.
#[derive(Debug, Default)]
pub struct Report {
    /// Changes staged for review.
    pub staged: usize,
    /// Names this PC doesn't have or that were refused.
    pub skipped: Vec<String>,
    /// Sentences for the tray.
    pub notes: Vec<String>,
}

/// The pages a file is staged on.
pub struct Pages<'a> {
    pub tools: &'a mut Tools,
    pub protect: &'a mut Protect,
    pub network: &'a mut Network,
    pub modes: &'a mut Modes,
}

/// Puts freshly read data in place where a page had none.
pub fn take(l: Loaded, p: &mut Pages) -> (Vec<rwm_win::power::Plan>, bool, Option<String>) {
    let mut error = None;
    match l.services {
        Some(Ok(list)) if p.tools.services.is_none() => p.tools.services = Some(list),
        Some(Err(e)) => error = Some(e),
        _ => {}
    }
    if !l.startup.is_empty() {
        p.tools.startup = l.startup;
    }
    if p.protect.snap.is_none() {
        p.protect.snap = l.protect;
    }
    if p.network.snap.is_none() {
        p.network.snap = l.network;
    }
    (l.plans, l.weekly_on, error)
}

/// Stages everything in a file besides tweaks. `plans` are this PC's power plans;
/// `weekly_on`: weekly cleanup runs here already. The modes' choices aren't changes to Windows,
/// so they are saved straight away, unless `save_modes` is false (a dry run).
pub fn stage(f: &ProfileFile, p: &mut Pages, plans: &[rwm_win::power::Plan], weekly_on: bool, save_modes: bool) -> Report {
    let mut r = Report::default();
    for (name, mode) in &f.services {
        let want = SERVICE_MODES.iter().position(|m| m == mode).and_then(|i| StartMode::from_index(i as i32));
        let known = p.tools.services.iter().flatten().any(|s| s.s.name.eq_ignore_ascii_case(name));
        match want {
            Some(w) if p.tools.stage_service_named(name, w) => r.staged += 1,
            _ if !known || is_protected_service(name) => r.skipped.push(name.clone()),
            _ => {}
        }
    }
    for name in &f.startup_off {
        r.staged += p.tools.stage_startup_off_named(name);
    }
    for name in &f.blocked {
        match p.protect.stage_block_named(name) {
            Ok(true) => r.staged += 1,
            Ok(false) => {}
            Err(_) => r.skipped.push(name.clone()),
        }
    }
    for (letter, state) in &f.drives {
        let (hide, deny) = (state.contains("hidden"), state.contains("blocked"));
        if let Some(c) = letter.chars().next()
            && p.protect.stage_drive(c, hide, deny)
        {
            r.staged += 1;
        }
    }
    for name in &f.settings_pages {
        if p.protect.stage_page_hidden(name) {
            r.staged += 1;
        }
    }
    if let Some(dns) = &f.dns {
        r.staged += p.network.stage_dns_named(dns);
    }
    let modes: Vec<(Kind, &ModeFile)> = [(Kind::Game, &f.game), (Kind::Work, &f.work)].into_iter().filter_map(|(k, m)| m.as_ref().map(|m| (k, m))).collect();
    if !modes.is_empty() {
        if !save_modes {
            r.notes.push(l!("ستُحفظ اختيارات أوضاع الألعاب والعمل.", "The game and work modes' choices would be saved.").into());
        } else if p.modes.saved.active.is_some() {
            r.notes.push(l!("وضع يعمل الآن، فلم تتغيّر اختيارات الأوضاع.", "A mode is on now, so the modes' choices weren't changed.").into());
        } else {
            for (k, m) in modes {
                let plan = m.plan.clone().filter(|g| plans.iter().any(|p| p.guid.eq_ignore_ascii_case(g)));
                let services = m
                    .services
                    .iter()
                    .filter(|n| !is_protected_service(n) && p.tools.services.iter().flatten().any(|s| s.s.name.eq_ignore_ascii_case(n)))
                    .cloned()
                    .collect();
                p.modes.set_setup(k, Setup { scheme: plan, services });
            }
            r.notes.push(l!("حُفظت اختيارات أوضاع الألعاب والعمل.", "The game and work modes' choices were saved.").into());
        }
    }
    if f.weekly_cleanup == Some(true) && !weekly_on {
        r.notes.push(l!("التنظيف الأسبوعي مفعّل في الملف: شغّله من صفحة التنظيف.", "Weekly cleanup is on in the file: turn it on from the Cleanup page.").into());
    }
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_pc_exports_a_file_that_reads_back() {
        let mut f = ProfileFile { format: rwm_tweaks::profile::FORMAT, ..Default::default() };
        gather(&mut f, &crate::modes::Saved::default());
        let back = ProfileFile::parse(&f.to_toml()).unwrap();
        assert_eq!(back, f);
    }
}
