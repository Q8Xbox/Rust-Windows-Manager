//! Planning changes to startup programs and services. They are journaled like tweaks,
//! so the History page can undo them; the journal's `tweak` field holds a tagged id:
//! `startup:<Source>:<name>` or `service:<name>`.

use rwm_core::RegData;
use rwm_core::journal::Change;
use rwm_core::policy::{StartMode, service_changes, service_targets, startup_flag};
use rwm_tweaks::Executor;
use rwm_win::startup::Entry;

pub fn now_filetime() -> u64 {
    // FILETIME counts 100 ns intervals since 1601-01-01.
    let unix = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    unix.as_nanos() as u64 / 100 + 116_444_736_000_000_000
}

/// The change that turns a startup entry on or off; `None` when it is already so.
pub fn startup_change(e: &Entry, enable: bool) -> Option<Change> {
    (e.enabled != enable).then(|| Change {
        tweak: e.id(),
        target: e.approval.clone(),
        before: e.approval_data.clone(),
        after: Some(startup_flag(enable, now_filetime())),
    })
}

pub fn service_id(name: &str) -> String {
    format!("service:{name}")
}

/// Current start type as stored in the registry.
pub fn service_mode(ex: &mut dyn Executor, name: &str) -> Result<(StartMode, Option<RegData>, Option<RegData>), String> {
    let (st, dt) = service_targets(name);
    let start = ex.read(&st)?;
    let delayed = ex.read(&dt)?;
    Ok((StartMode::from_values(start.as_ref(), delayed.as_ref()), start, delayed))
}

pub fn service_plan(ex: &mut dyn Executor, name: &str, want: StartMode) -> Result<Vec<Change>, String> {
    let (_, start, delayed) = service_mode(ex, name)?;
    Ok(service_changes(name, &service_id(name), start, delayed, want))
}

pub fn task_id(path: &str) -> String {
    format!("task:{path}")
}

/// The change that enables or disables a scheduled task; `None` when it already is so.
pub fn task_change(ex: &mut dyn Executor, path: &str, on: bool) -> Result<Option<Change>, String> {
    let target = rwm_core::policy::task_target(path);
    let before = ex.read(&target)?.ok_or_else(|| format!("no task {path}"))?;
    let want = RegData::Dword(on as u32);
    Ok((before != want).then(|| Change { tweak: task_id(path), target, before: Some(before), after: Some(want) }))
}

pub fn mode_ar(m: StartMode) -> &'static str {
    match m {
        StartMode::Auto => l!("تلقائي", "Automatic"),
        StartMode::Delayed => l!("تلقائي مؤجَّل", "Automatic (delayed start)"),
        StartMode::Manual => l!("يدوي", "Manual"),
        StartMode::Disabled => l!("معطَّل", "Disabled"),
        StartMode::Other => l!("يبدأ مع النظام", "Starts with Windows"),
    }
}

pub fn mode_en(m: StartMode) -> &'static str {
    match m {
        StartMode::Auto => "auto",
        StartMode::Delayed => "delayed",
        StartMode::Manual => "manual",
        StartMode::Disabled => "disabled",
        StartMode::Other => "boot/system",
    }
}

pub fn parse_mode(s: &str) -> Option<StartMode> {
    Some(match s.to_ascii_lowercase().as_str() {
        "auto" | "automatic" => StartMode::Auto,
        "delayed" => StartMode::Delayed,
        "manual" | "demand" => StartMode::Manual,
        "disabled" | "off" => StartMode::Disabled,
        _ => return None,
    })
}

/// "1.5 غيغابايت" style sizes, base 1024 ("1.5 GB" in English).
pub fn size_ar(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["بايت", "كيلوبايت", "ميغابايت", "غيغابايت", "تيرابايت"];
    const UNITS_EN: [&str; 5] = ["bytes", "KB", "MB", "GB", "TB"];
    let units = if crate::lang::en() { UNITS_EN } else { UNITS };
    let mut v = bytes as f64;
    let mut i = 0;
    while v >= 1024.0 && i < units.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    if i == 0 || v >= 100.0 { format!("{v:.0} {}", units[i]) } else { format!("{v:.1} {}", units[i]) }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sizes_and_modes() {
        assert_eq!(size_ar(512), "512 بايت");
        assert_eq!(size_ar(1536 * 1024), "1.5 ميغابايت");
        assert_eq!(size_ar(500 * 1024 * 1024 * 1024), "500 غيغابايت");
        assert_eq!(parse_mode("Disabled"), Some(StartMode::Disabled));
        assert_eq!(parse_mode("x"), None);
        // 2026-01-01 is after 2025 in FILETIME terms
        assert!(now_filetime() > 133_800_000_000_000_000);
    }
}
