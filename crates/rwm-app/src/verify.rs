//! `rwm verify`: run every tweak through a full cycle on a disposable Windows (Windows Sandbox):
//!
//!   snapshot → turn on → check → back to default → check → undo → check → undo → compare with snapshot
//!
//! It also records the state each tweak starts in. On a clean Windows that must be
//! "default"; anything else means the catalog's idea of the Windows default is wrong.
//! The run changes real settings (and restores them), so it refuses to run outside
//! the sandbox unless `--allow-real-machine` is given.
//!
//! It then checks the tool pages: hardware, processes and services can be read, a startup
//! program can be turned off, on and back (Run keys and the Startup folder), and a service's
//! start type goes through every mode and back, with the Service Control Manager agreeing.

use crate::router::Router;
use rwm_core::journal::{Change, Journal};
use rwm_core::reg::show;
use rwm_core::{RegData, RegTarget};
use rwm_tweaks::{Catalog, Engine, Executor, State};
use serde::Serialize;

#[derive(Serialize)]
struct Outcome {
    id: String,
    needs_admin: bool,
    /// State found before the test: "default", "on" or "custom".
    initial: &'static str,
    /// Values found before the test, for fixing a wrong default.
    initial_values: Vec<String>,
    passed: bool,
    failures: Vec<String>,
}

#[derive(Serialize)]
struct Report {
    windows: String,
    build: u32,
    user: String,
    elevated: bool,
    tweaks: usize,
    passed: usize,
    skipped: usize,
    failed: usize,
    defaults_differ: usize,
    results: Vec<Outcome>,
}

fn name(s: State) -> &'static str {
    match s {
        State::On => "on",
        State::Off => "default",
        State::Custom => "custom",
    }
}

/// Windows Sandbox always logs on as WDAGUtilityAccount. A headless sandbox has no
/// logged-on user, so commands run there as SYSTEM: its profile folder still exists.
fn in_sandbox() -> bool {
    std::env::var("USERNAME").is_ok_and(|u| u.eq_ignore_ascii_case("WDAGUtilityAccount"))
        || std::path::Path::new(r"C:\Users\WDAGUtilityAccount").is_dir()
}

fn snapshot(ex: &mut dyn Executor, e: &Engine, id: &str) -> Result<Vec<Option<RegData>>, String> {
    let t = e.catalog.get(id).ok_or("unknown tweak")?;
    t.settings.iter().map(|s| ex.read(&s.target)).collect()
}

fn check_state(
    e: &Engine,
    ex: &mut dyn Executor,
    id: &str,
    want: State,
    step: &str,
    failures: &mut Vec<String>,
) {
    match e.state(ex, id) {
        Ok(s) if s == want => {}
        Ok(s) => failures.push(format!(
            "{step}: expected {}, found {}",
            name(want),
            name(s)
        )),
        Err(err) => failures.push(format!("{step}: {err}")),
    }
}

fn cycle(e: &Engine, ex: &mut Router, id: &str) -> Outcome {
    let t = e.catalog.get(id).expect("id from catalog");
    let mut failures = Vec::new();
    let before = snapshot(ex, e, id).unwrap_or_default();
    let initial = e.state(ex, id).map(name).unwrap_or("error");
    let initial_values = t
        .settings
        .iter()
        .zip(&before)
        .map(|(s, v)| format!("{} = {}", s.target, show(v)))
        .collect();

    let run = |ex: &mut Router,
               enable: bool,
               label: &str,
               failures: &mut Vec<String>|
     -> Option<String> {
        match e.plan(ex, id, enable) {
            Ok(p) if p.changes.is_empty() => None,
            Ok(p) => match e.apply(ex, label, p.changes) {
                Ok(s) => Some(s.id),
                Err(err) => {
                    failures.push(format!("{label}: {err}"));
                    None
                }
            },
            Err(err) => {
                failures.push(format!("{label}: {err}"));
                None
            }
        }
    };

    let on = run(ex, true, "turn on", &mut failures);
    if failures.is_empty() {
        check_state(e, ex, id, State::On, "after turn on", &mut failures);
    }
    let off = if failures.is_empty() {
        run(ex, false, "back to default", &mut failures)
    } else {
        None
    };
    if failures.is_empty() {
        check_state(
            e,
            ex,
            id,
            State::Off,
            "after back to default",
            &mut failures,
        );
    }
    for (session, step) in [(off, "undo back to default"), (on, "undo turn on")] {
        if let Some(s) = session
            && let Err(err) = e.undo(ex, &s)
        {
            failures.push(format!("{step}: {err}"));
        }
    }
    match snapshot(ex, e, id) {
        Ok(after) if after == before => {}
        Ok(after) => {
            for ((s, b), a) in t.settings.iter().zip(&before).zip(&after) {
                if b != a {
                    failures.push(format!(
                        "not restored: {} was {} now {}",
                        s.target,
                        show(b),
                        show(a)
                    ));
                }
            }
        }
        Err(err) => failures.push(format!("final read: {err}")),
    }
    Outcome {
        id: id.into(),
        needs_admin: t.needs_admin(),
        initial,
        initial_values,
        passed: failures.is_empty(),
        failures,
    }
}

fn outcome(
    id: &str,
    needs_admin: bool,
    initial_values: Vec<String>,
    failures: Vec<String>,
) -> Outcome {
    Outcome {
        id: id.into(),
        needs_admin,
        initial: "default",
        initial_values,
        passed: failures.is_empty(),
        failures,
    }
}

fn apply_or_fail(
    e: &Engine,
    ex: &mut Router,
    label: &str,
    changes: Vec<rwm_core::journal::Change>,
    failures: &mut Vec<String>,
) -> Option<String> {
    if changes.is_empty() {
        failures.push(format!("{label}: nothing to change"));
        return None;
    }
    match e.apply(ex, label, changes) {
        Ok(s) => Some(s.id),
        Err(err) => {
            failures.push(format!("{label}: {err}"));
            None
        }
    }
}

fn undo_all(
    e: &Engine,
    ex: &mut Router,
    sessions: Vec<Option<String>>,
    failures: &mut Vec<String>,
) {
    for s in sessions.into_iter().rev().flatten() {
        if let Err(err) = e.undo(ex, &s) {
            failures.push(format!("undo {s}: {err}"));
        }
    }
}

fn read_only_checks() -> Vec<Outcome> {
    let mut out = Vec::new();
    let mut f = Vec::new();
    let c = rwm_win::hardware::cpu();
    if c.name.is_empty() || c.threads == 0 {
        f.push(format!("processor not read: {c:?}"));
    }
    let m = rwm_win::hardware::memory();
    if m.total == 0 || m.available > m.total {
        f.push(format!("memory not read: {m:?}"));
    }
    if !rwm_win::hardware::disks().iter().any(|d| d.total > 0) {
        f.push("no fixed disk found".into());
    }
    let mut sampler = rwm_win::hardware::CpuSampler::default();
    sampler.sample();
    std::thread::sleep(std::time::Duration::from_millis(200));
    if sampler.sample().is_none() {
        f.push("processor load not sampled".into());
    }
    out.push(outcome(
        "tools.hardware",
        false,
        vec![format!(
            "{} ({} threads), {} MB",
            c.name,
            c.threads,
            m.total >> 20
        )],
        f,
    ));

    let mut f = Vec::new();
    match rwm_win::procs::list() {
        Ok(ps) => {
            if !ps
                .iter()
                .any(|p| p.pid == std::process::id() && p.memory > 0)
            {
                f.push("own process missing or without memory".into());
            }
            if !ps.iter().any(|p| p.pid == 4) {
                f.push("System process missing".into());
            }
        }
        Err(e) => f.push(e.to_string()),
    }
    out.push(outcome("tools.processes", false, Vec::new(), f));

    let mut f = Vec::new();
    match rwm_win::services::list() {
        Ok(list) if list.len() > 50 => {
            if !list.iter().any(|s| {
                s.name.eq_ignore_ascii_case("RpcSs")
                    && s.status == rwm_win::services::Status::Running
            }) {
                f.push("RpcSs not listed as running".into());
            }
        }
        Ok(list) => f.push(format!("only {} services listed", list.len())),
        Err(e) => f.push(e.to_string()),
    }
    out.push(outcome("tools.services", false, Vec::new(), f));
    out
}

/// Turn a startup entry off, on, then undo both; the approval value must end as it began.
fn startup_cycle(e: &Engine, ex: &mut Router, source: rwm_core::policy::StartupSource) -> Outcome {
    use rwm_core::policy::StartupSource as S;
    let id = format!("startup.{source:?}");
    let name = "RwmVerify";
    let mut f = Vec::new();
    let cmd = format!(
        r"{}\System32\notepad.exe",
        std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into())
    );
    // Register a harmless entry, the way an installer would.
    let (entry_name, cleanup): (String, Box<dyn Fn()>) = match source {
        S::UserFolder | S::CommonFolder => {
            let Some(dir) = rwm_win::startup::folder_path(source) else {
                return outcome(
                    &id,
                    source.for_all_users(),
                    Vec::new(),
                    vec!["no Startup folder".into()],
                );
            };
            let file = dir.join(format!("{name}.txt"));
            if let Err(err) =
                std::fs::create_dir_all(&dir).and_then(|_| std::fs::write(&file, b"rwm verify"))
            {
                return outcome(
                    &id,
                    source.for_all_users(),
                    Vec::new(),
                    vec![format!("could not create {}: {err}", file.display())],
                );
            }
            (
                format!("{name}.txt"),
                Box::new(move || {
                    let _ = std::fs::remove_file(&file);
                }),
            )
        }
        _ => {
            let key = match source {
                S::UserRun => r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run",
                S::MachineRun => r"HKLM\Software\Microsoft\Windows\CurrentVersion\Run",
                _ => r"HKLM\SOFTWARE\WOW6432Node\Microsoft\Windows\CurrentVersion\Run",
            };
            let run = RegTarget::parse(key, name).expect("valid key");
            if let Err(err) = rwm_win::registry::write(&run, Some(&RegData::Sz(cmd.clone()))) {
                return outcome(
                    &id,
                    source.for_all_users(),
                    Vec::new(),
                    vec![format!("could not register: {err}")],
                );
            }
            (
                name.to_string(),
                Box::new(move || {
                    let _ = rwm_win::registry::write(&run, None);
                }),
            )
        }
    };
    let find = || {
        rwm_win::startup::list()
            .into_iter()
            .find(|x| x.source == source && x.name == entry_name)
    };
    let approval = source.approval(&entry_name);
    let before = rwm_win::registry::read(&approval).ok().flatten();
    let mut sessions = Vec::new();
    match find() {
        None => f.push("entry not listed".into()),
        Some(x) if !x.enabled => f.push("new entry listed as off".into()),
        Some(x) => {
            sessions.push(apply_or_fail(
                e,
                ex,
                "startup off",
                crate::manage::startup_change(&x, false)
                    .into_iter()
                    .collect(),
                &mut f,
            ));
            match find() {
                Some(x) if !x.enabled => {
                    sessions.push(apply_or_fail(
                        e,
                        ex,
                        "startup on",
                        crate::manage::startup_change(&x, true)
                            .into_iter()
                            .collect(),
                        &mut f,
                    ));
                    if !find().is_some_and(|x| x.enabled) {
                        f.push("still off after turning on".into());
                    }
                }
                _ => f.push("still on after turning off".into()),
            }
        }
    }
    undo_all(e, ex, sessions, &mut f);
    let after = rwm_win::registry::read(&approval).ok().flatten();
    if after != before {
        f.push(format!(
            "approval not restored: was {} now {}",
            show(&before),
            show(&after)
        ));
    }
    cleanup();
    let _ = rwm_win::registry::write(&approval, None);
    outcome(
        &id,
        source.for_all_users(),
        vec![format!("{approval} = {}", show(&before))],
        f,
    )
}

/// Move a non-essential service through every start type, then undo all of it.
fn service_cycle(e: &Engine, ex: &mut Router) -> Outcome {
    use rwm_core::policy::StartMode;
    let candidates = [
        "SysMain",
        "MapsBroker",
        "WSearch",
        "Spooler",
        "DiagTrack",
        "lfsvc",
        "Fax",
    ];
    let list = rwm_win::services::list().unwrap_or_default();
    let Some(svc) = candidates.iter().find_map(|c| {
        list.iter()
            .find(|s| s.name.eq_ignore_ascii_case(c) && !s.per_user)
    }) else {
        return outcome(
            "service.cycle",
            true,
            Vec::new(),
            vec!["none of the test services exists".into()],
        );
    };
    let name = svc.name.clone();
    let id = format!("service.{name}");
    let mut f = Vec::new();
    let (st, dt) = rwm_core::policy::service_targets(&name);
    let snap = |ex: &mut Router| (ex.read(&st).ok().flatten(), ex.read(&dt).ok().flatten());
    let before = snap(ex);
    let initial = vec![
        format!("{st} = {}", show(&before.0)),
        format!("{dt} = {}", show(&before.1)),
    ];
    let mut sessions = Vec::new();
    for want in [
        StartMode::Disabled,
        StartMode::Delayed,
        StartMode::Manual,
        StartMode::Auto,
        StartMode::Disabled,
    ] {
        let current = crate::manage::service_mode(ex, &name)
            .map(|m| m.0)
            .unwrap_or(StartMode::Other);
        if current == want {
            continue;
        }
        match crate::manage::service_plan(ex, &name, want) {
            Ok(changes) => sessions.push(apply_or_fail(
                e,
                ex,
                &format!("set {want:?}"),
                changes,
                &mut f,
            )),
            Err(err) => f.push(format!("plan {want:?}: {err}")),
        }
        let now = crate::manage::service_mode(ex, &name)
            .map(|m| m.0)
            .unwrap_or(StartMode::Other);
        if now != want {
            f.push(format!("after {want:?}: registry says {now:?}"));
        }
        let scm = rwm_win::services::start_type(&name).unwrap_or(99);
        let expect = match want {
            StartMode::Auto | StartMode::Delayed => 2,
            StartMode::Manual => 3,
            _ => 4,
        };
        if scm != expect {
            f.push(format!(
                "after {want:?}: the Service Control Manager says {scm}"
            ));
        }
    }
    undo_all(e, ex, sessions, &mut f);
    let after = snap(ex);
    if after != before {
        f.push(format!("not restored: was {:?} now {:?}", before, after));
    }
    outcome(&id, true, initial, f)
}

/// Run a Windows command-line tool without a console window; true when it exits with 0.
fn run_tool(exe: &str, args: &[&str]) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let out = std::process::Command::new(exe)
        .args(args)
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("{exe}: {e}"))?;
    if out.status.success() {
        Ok(())
    } else {
        Err(format!(
            "{exe} {}: {}",
            out.status,
            String::from_utf8_lossy(&out.stderr).trim()
        ))
    }
}

/// Create a harmless task, disable it, enable it, undo both, then delete it.
fn task_cycle(e: &Engine, ex: &mut Router) -> Outcome {
    let path = r"\RwmVerify";
    let id = "task.cycle";
    if let Err(err) = run_tool(
        "schtasks.exe",
        &[
            "/Create",
            "/TN",
            "RwmVerify",
            "/TR",
            "notepad.exe",
            "/SC",
            "ONCE",
            "/ST",
            "23:59",
            "/RU",
            "SYSTEM",
            "/F",
        ],
    ) {
        return outcome(
            id,
            true,
            Vec::new(),
            vec![format!("could not create the test task: {err}")],
        );
    }
    let mut f = Vec::new();
    let listed = rwm_win::tasks::list().map(|l| l.into_iter().find(|t| t.path == path));
    match &listed {
        Ok(Some(t)) if t.enabled && t.command.to_ascii_lowercase().contains("notepad") => {}
        Ok(Some(t)) => f.push(format!(
            "listed wrong: enabled {} command {:?}",
            t.enabled, t.command
        )),
        Ok(None) => f.push("test task not listed".into()),
        Err(err) => f.push(format!("list: {err}")),
    }
    let target = rwm_core::policy::task_target(path);
    let before = ex.read(&target).ok().flatten();
    let mut sessions = Vec::new();
    for on in [false, true, false] {
        match crate::manage::task_change(ex, path, on) {
            Ok(change) => sessions.push(apply_or_fail(
                e,
                ex,
                if on { "task on" } else { "task off" },
                change.into_iter().collect(),
                &mut f,
            )),
            Err(err) => f.push(format!("plan {on}: {err}")),
        }
        if rwm_win::tasks::enabled(path).ok().flatten() != Some(on) {
            f.push(format!("Task Scheduler does not show enabled = {on}"));
        }
    }
    // a protected Windows task must be refused before anything is written
    let guarded = rwm_core::policy::task_target(
        r"\Microsoft\Windows\Windows Defender\Windows Defender Scheduled Scan",
    );
    if crate::broker::Policy::new(false)
        .check(&guarded, Some(&RegData::Dword(0)))
        .is_ok()
    {
        f.push("the broker would disable a Windows Defender task".into());
    }
    undo_all(e, ex, sessions, &mut f);
    let after = ex.read(&target).ok().flatten();
    if after != before {
        f.push(format!(
            "not restored: was {} now {}",
            show(&before),
            show(&after)
        ));
    }
    let _ = run_tool("schtasks.exe", &["/Delete", "/TN", "RwmVerify", "/F"]);
    outcome(id, true, vec![format!("{target} = {}", show(&before))], f)
}

/// Write an error to the Application log and find it, grouped and with its message.
fn events_check() -> Outcome {
    let id = "tools.events";
    let mut f = Vec::new();
    for _ in 0..2 {
        if let Err(err) = run_tool(
            "eventcreate.exe",
            &[
                "/T",
                "ERROR",
                "/ID",
                "999",
                "/L",
                "APPLICATION",
                "/SO",
                "RwmVerify",
                "/D",
                "rwm verify event",
            ],
        ) {
            return outcome(
                id,
                true,
                Vec::new(),
                vec![format!("could not write the test event: {err}")],
            );
        }
    }
    std::thread::sleep(std::time::Duration::from_millis(500));
    match rwm_win::events::problems("Application", 1, 20_000) {
        Ok(groups) => match groups
            .iter()
            .find(|g| g.provider == "RwmVerify" && g.id == 999)
        {
            None => f.push(format!(
                "test event not found among {} groups",
                groups.len()
            )),
            Some(g) => {
                if g.level != rwm_win::events::Level::Error {
                    f.push(format!("level {:?}", g.level));
                }
                if g.count < 2 {
                    f.push(format!("two events grouped as {}", g.count));
                }
                if !g.message.contains("rwm verify event") {
                    f.push(format!("message {:?}", g.message));
                }
            }
        },
        Err(err) => f.push(err.to_string()),
    }
    if let Err(err) = rwm_win::events::problems("System", 7, 20_000) {
        f.push(format!("System log: {err}"));
    }
    outcome(id, true, Vec::new(), f)
}

/// A file whose creation and change times are `days` old.
fn plant(path: &std::path::Path, bytes: usize, days: u64) -> std::io::Result<()> {
    use std::os::windows::fs::FileTimesExt;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, vec![7u8; bytes])?;
    let t = std::time::SystemTime::now() - std::time::Duration::from_secs(days * 86_400);
    std::fs::File::options()
        .write(true)
        .open(path)?
        .set_times(std::fs::FileTimes::new().set_modified(t).set_created(t))
}

/// The analyzer: scan, then move one file to the Recycle Bin; protected paths are refused.
fn disk_check() -> Outcome {
    use rwm_win::{clean, diskscan, files};
    let id = "tools.disk";
    let mut f = Vec::new();
    let windir = std::path::PathBuf::from(
        std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()),
    );
    match diskscan::scan(&windir.join("System32"), &Default::default()) {
        Ok(t) if t.dirs[0].files > 1000 && !t.largest.is_empty() => {}
        Ok(t) => f.push(format!(
            "System32 scan looks wrong: {} files",
            t.dirs[0].files
        )),
        Err(e) => f.push(format!("System32 scan: {e}")),
    }
    let base = std::path::PathBuf::from(r"C:\RwmVerify\disk");
    let big = base.join("big.bin");
    if let Err(e) = plant(&big, 3 << 20, 0) {
        return outcome(
            id,
            false,
            Vec::new(),
            vec![format!("could not create the test file: {e}")],
        );
    }
    let bin_before = clean::measure(rwm_core::junk::Junk::RecycleBin).files;
    match diskscan::scan(&base, &Default::default()) {
        Ok(t)
            if t.largest
                .first()
                .is_some_and(|l| &*l.1 == "big.bin" && t.path(l.0).join(&*l.1) == big) => {}
        Ok(t) => f.push(format!("largest files: {:?}", t.largest)),
        Err(e) => f.push(format!("scan: {e}")),
    }
    if files::is_protected(&big) {
        f.push("the test file counts as protected".into());
    }
    match files::to_recycle_bin(&big) {
        Ok(()) => {
            if big.exists() {
                f.push("file still there after moving it to the Recycle Bin".into());
            }
            let after = clean::measure(rwm_core::junk::Junk::RecycleBin).files;
            if after <= bin_before {
                f.push(format!(
                    "Recycle Bin did not grow: {bin_before} then {after}"
                ));
            }
        }
        Err(e) => f.push(format!("to Recycle Bin: {e}")),
    }
    let ini = windir.join("win.ini");
    if ini.exists() && (files::to_recycle_bin(&ini).is_ok() || !ini.exists()) {
        f.push("a file in the Windows folder was deleted".into());
    }
    let _ = std::fs::remove_dir_all(&base);
    outcome(id, false, Vec::new(), f)
}

/// The cleaning engine on a planted folder, then every real category.
fn clean_check(ex: &mut Router) -> Outcome {
    use rwm_core::junk::Junk;
    use rwm_win::clean::{self, Rule};
    use std::os::windows::fs::OpenOptionsExt;
    let id = "tools.clean";
    let mut f = Vec::new();
    let base = std::path::PathBuf::from(r"C:\RwmVerify\junk");
    let root = base.join("root");
    let canary = base.join("canary").join("precious.txt");
    let _ = std::fs::remove_dir_all(&base);
    let planted = [
        plant(&root.join("a.tmp"), 1000, 3),
        plant(&root.join("sub").join("b.tmp"), 1000, 3),
        plant(&root.join("readonly.tmp"), 1000, 3),
        plant(&root.join("locked.tmp"), 1000, 3),
        plant(&root.join("new.tmp"), 1000, 0),
        plant(&canary, 1000, 3),
    ];
    if let Some(Err(e)) = planted.into_iter().find(|r| r.is_err()) {
        return outcome(
            id,
            false,
            Vec::new(),
            vec![format!("could not plant files: {e}")],
        );
    }
    let mut perms = std::fs::metadata(root.join("readonly.tmp"))
        .map(|m| m.permissions())
        .ok();
    if let Some(p) = perms.as_mut() {
        p.set_readonly(true);
        let _ = std::fs::set_permissions(root.join("readonly.tmp"), p.clone());
    }
    let link = root.join("link");
    let _ = std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(&link)
        .arg(canary.parent().unwrap_or(&base))
        .output();
    if !link.exists() {
        f.push("could not create the junction".into());
    }
    // a file held open without sharing, as a running program would
    let lock = std::fs::File::options()
        .read(true)
        .share_mode(0)
        .open(root.join("locked.tmp"));
    let rule = Rule {
        root: root.clone(),
        only: None,
        recurse: true,
        keep_newer_than: std::time::Duration::from_secs(86_400),
    };
    match clean::clean_rule(&rule) {
        Ok(r) => {
            if r.files != 3 || r.skipped != 1 {
                f.push(format!("expected 3 deleted and 1 skipped, got {r:?}"));
            }
            // "sub" itself stays: it was created just now, and new folders are kept like new files
            for (name, keep) in [
                ("a.tmp", false),
                (r"sub\b.tmp", false),
                ("readonly.tmp", false),
                ("locked.tmp", true),
                ("new.tmp", true),
                ("link", true),
            ] {
                if root.join(name).exists() != keep {
                    f.push(format!(
                        "{name}: expected {}",
                        if keep { "kept" } else { "deleted" }
                    ));
                }
            }
            if !canary.exists() {
                f.push("the junction was followed: a file outside the folder was deleted".into());
            }
        }
        Err(e) => f.push(format!("clean: {e}")),
    }
    drop(lock);
    let shallow = Rule {
        root: std::path::PathBuf::from(r"C:\RwmVerify"),
        ..rule
    };
    if clean::clean_rule(&shallow).is_ok() {
        f.push("a folder directly under the drive was accepted".into());
    }
    let _ = std::fs::remove_dir(&link);
    let _ = std::fs::remove_dir_all(&base);

    // Every real category, the way the window does it.
    let windir = std::path::PathBuf::from(
        std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into()),
    );
    let old = windir.join(r"Temp\rwmverify-old.tmp");
    let new = windir.join(r"Temp\rwmverify-new.tmp");
    let _ = plant(&old, 4096, 3);
    let _ = plant(&new, 4096, 0);
    let before: Vec<_> = Junk::ALL.iter().map(|&k| clean::measure(k)).collect();
    match ex.clean(&Junk::ALL) {
        Ok(r) if r.files == 0 => f.push("nothing was cleaned".into()),
        Ok(_) => {}
        Err(e) => f.push(format!("clean all: {e}")),
    }
    for (k, b) in Junk::ALL.iter().zip(&before) {
        let a = clean::measure(*k);
        if a.bytes > b.bytes {
            f.push(format!("{} grew: {} then {}", k.id(), b.bytes, a.bytes));
        }
    }
    if old.exists() {
        f.push("an old file in Windows\\Temp survived".into());
    }
    if !new.exists() {
        f.push("a new file in Windows\\Temp was deleted".into());
    }
    let left = clean::measure(Junk::RecycleBin).files;
    if left != 0 {
        let why = clean::empty_recycle_bin()
            .err()
            .map(|e| e.to_string())
            .unwrap_or_default();
        f.push(format!("the Recycle Bin still holds {left} items {why}"));
    }
    let _ = std::fs::remove_file(&new);
    let freed: u64 = before.iter().map(|b| b.bytes).sum();
    outcome(
        id,
        true,
        vec![format!(
            "{} MB in the categories before cleaning",
            freed >> 20
        )],
        f,
    )
}

/// Duplicates: identical files are grouped, a hard link is not a copy, a near-copy is not
/// a duplicate, and the extra copy goes to the Recycle Bin.
fn dupes_check() -> Outcome {
    use rwm_win::{dupes, files};
    let id = "tools.duplicates";
    let mut f = Vec::new();
    let base = std::path::PathBuf::from(r"C:\RwmVerify\dupes");
    let _ = std::fs::remove_dir_all(&base);
    let body: Vec<u8> = (0..(3u32 << 20)).map(|i| (i % 251) as u8).collect();
    let mut near = body.clone();
    if let Some(last) = near.last_mut() {
        *last ^= 1;
    }
    let (a, b, c, link) = (
        base.join("a.bin"),
        base.join(r"sub\b.bin"),
        base.join("c.bin"),
        base.join("link.bin"),
    );
    let made = std::fs::create_dir_all(base.join("sub"))
        .and_then(|_| std::fs::write(&a, &body))
        .and_then(|_| std::fs::write(&b, &body))
        .and_then(|_| std::fs::write(&c, &near))
        .and_then(|_| std::fs::hard_link(&a, &link));
    if let Err(e) = made {
        return outcome(
            id,
            false,
            Vec::new(),
            vec![format!("could not create the test files: {e}")],
        );
    }
    match dupes::find(std::slice::from_ref(&base), 1 << 20, &Default::default()) {
        Ok(groups) => {
            if groups.len() != 1 {
                f.push(format!("expected 1 group, got {}", groups.len()));
            }
            if let Some(g) = groups.first() {
                let names: Vec<_> = g.files.iter().map(|x| x.path.clone()).collect();
                if g.files.len() != 2 || !names.contains(&b) || names.contains(&c) {
                    f.push(format!("wrong group: {names:?}"));
                }
                if g.wasted() != body.len() as u64 {
                    f.push(format!(
                        "wasted {} bytes, expected {}",
                        g.wasted(),
                        body.len()
                    ));
                }
            }
        }
        Err(e) => f.push(format!("find: {e}")),
    }
    match files::to_recycle_bin_many(std::slice::from_ref(&b)) {
        Ok(()) if b.exists() => f.push("the extra copy is still there".into()),
        Ok(()) if !a.exists() || !c.exists() => f.push("a kept file went with the copy".into()),
        Ok(()) => {}
        Err(e) => f.push(format!("to Recycle Bin: {e}")),
    }
    let _ = std::fs::remove_dir_all(&base);
    outcome(id, false, Vec::new(), f)
}

/// The uninstaller: a registered test program runs its uninstall command, its
/// registration goes, and the folders it left behind are found and recycled.
fn apps_check() -> Outcome {
    use rwm_win::apps;
    let id = "tools.uninstall";
    let mut f = Vec::new();
    let key = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall\RwmVerifyApp";
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let env = |n: &str| std::path::PathBuf::from(std::env::var(n).unwrap_or_default());
    let install = env("ProgramFiles").join("RwmVerifyApp");
    let data = env("APPDATA").join("RwmVerifyApp");
    let other = env("APPDATA").join("RwmVerifyOther");
    for (dir, file) in [
        (&install, "app.bin"),
        (&data, "settings.ini"),
        (&other, "keep.ini"),
    ] {
        if let Err(e) = plant(&dir.join(file), 4096, 0) {
            return outcome(
                id,
                false,
                Vec::new(),
                vec![format!("could not create {}: {e}", dir.display())],
            );
        }
    }
    let uninstall = format!(r#""{sys}\System32\reg.exe" delete "{key}" /f"#);
    let install_s = install.to_string_lossy().into_owned();
    let reg = |name: &str, value: &str| {
        run_tool(
            "reg",
            &["add", key, "/v", name, "/t", "REG_SZ", "/d", value, "/f"],
        )
    };
    let registered = reg("DisplayName", "RwmVerifyApp")
        .and_then(|_| reg("Publisher", "RwmVerify Labs"))
        .and_then(|_| reg("DisplayVersion", "1.0"))
        .and_then(|_| reg("InstallLocation", &install_s))
        .and_then(|_| reg("UninstallString", &uninstall));
    if let Err(e) = registered {
        return outcome(
            id,
            false,
            Vec::new(),
            vec![format!("could not register the test program: {e}")],
        );
    }
    let cleanup = || {
        let _ = run_tool("reg", &["delete", key, "/f"]);
        for d in [&install, &data, &other] {
            let _ = std::fs::remove_dir_all(d);
        }
    };
    let Some(app) = apps::list().into_iter().find(|a| a.name == "RwmVerifyApp") else {
        cleanup();
        return outcome(
            id,
            false,
            Vec::new(),
            vec!["the test program is not listed".into()],
        );
    };
    if app.location.as_deref() != Some(install.as_path()) || app.for_all_users() {
        f.push(format!("read wrong: {app:?}"));
    }
    match apps::run_uninstaller(&app) {
        Ok(h) => {
            if h.wait_exit(30_000).is_none() {
                f.push("the uninstaller did not finish in 30 s".into());
            }
        }
        Err(e) => f.push(format!("run uninstaller: {e}")),
    }
    if app.still_installed() {
        f.push("still registered after its uninstaller ran".into());
    }
    let list = apps::list();
    let found: Vec<_> = apps::leftovers(&app, &list)
        .into_iter()
        .map(|l| l.path)
        .collect();
    if !found.contains(&install)
        || !found.contains(&data)
        || found.contains(&other)
        || found.len() != 2
    {
        f.push(format!("leftovers: {found:?}"));
    }
    for p in &found {
        match apps::recycle_leftover(p) {
            Ok(()) if p.exists() => f.push(format!("{} is still there", p.display())),
            Ok(()) => {}
            Err(e) => f.push(format!("recycle {}: {e}", p.display())),
        }
    }
    for p in [
        env("ProgramFiles"),
        env("APPDATA"),
        std::path::PathBuf::from(&sys),
    ] {
        if apps::recycle_leftover(&p).is_ok() || !p.exists() {
            f.push(format!("{} was accepted as a leftover", p.display()));
        }
    }
    if !other.exists() {
        f.push("an unrelated folder was removed".into());
    }
    cleanup();
    outcome(id, false, Vec::new(), f)
}

/// Store apps: the list reads, and the packages Windows relies on are never removed.
fn store_check() -> Outcome {
    use rwm_win::appx;
    let id = "tools.store-apps";
    let mut f = Vec::new();
    let mut seen = Vec::new();
    match appx::list() {
        Ok(l) => {
            seen.push(format!("{} packages for this account", l.len()));
            for a in l
                .iter()
                .filter(|a| a.removable && appx::protected_name(&a.name))
            {
                f.push(format!("{} is offered for removal", a.name));
            }
        }
        Err(e) => f.push(format!("list: {e}")),
    }
    for name in [
        "Microsoft.WindowsStore_22401.1400.6.0_x64__8wekyb3d8bbwe",
        "Microsoft.VCLibs.140.00_14.0.33519.0_x64__8wekyb3d8bbwe",
    ] {
        if appx::remove(name).is_ok() {
            f.push(format!("{name} was not refused"));
        }
    }
    outcome(id, false, seen, f)
}

/// WinSxS: DISM's report is read through the same path the window uses.
fn winsxs_check(ex: &mut Router) -> Outcome {
    let id = "tools.winsxs";
    match ex.component_store(false) {
        Ok(r) if r.actual > 0 && r.reported >= r.actual => outcome(
            id,
            true,
            vec![format!(
                "{} MB actual, {} MB reclaimable",
                r.actual >> 20,
                (r.backups_and_disabled + r.cache_and_temporary) >> 20
            )],
            Vec::new(),
        ),
        Ok(r) => outcome(
            id,
            true,
            Vec::new(),
            vec![format!("report looks wrong: {r:?}")],
        ),
        // The Sandbox image is built on the host's files and has no component store of its
        // own: CBS fails with 0x80070002 there. Recorded as skipped, not passed.
        Err(e) if in_sandbox() && e.contains("Error: 2 ") => Outcome {
            initial: "skipped",
            ..outcome(
                id,
                true,
                vec![format!(
                    "skipped: DISM cannot analyze the Sandbox's shared image ({e})"
                )],
                Vec::new(),
            )
        },
        Err(e) => outcome(id, true, Vec::new(), vec![format!("analyze: {e}")]),
    }
}

/// Right-click menu: a test command (in two places, both hives) and a test extension are
/// hidden through the journal, then undone; the Explorer-critical entries are refused,
/// and the classic-menu tweak leaves no key behind after its cycle.
fn menu_check(e: &Engine, ex: &mut Router) -> Outcome {
    use rwm_core::Hive;
    use rwm_win::{registry, shellmenu};
    let id = "tools.context-menu";
    let mut f = Vec::new();
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let clsid = "{0badc0de-1111-4222-8333-000000000001}";
    let verb_m = r"Software\Classes\Directory\Background\shell\RwmVerifyVerb";
    let verb_u = r"Software\Classes\*\shell\RwmVerifyVerb";
    let handler = r"Software\Classes\Directory\shellex\ContextMenuHandlers\RwmVerify";
    let class = format!(r"Software\Classes\CLSID\{clsid}");
    let t = |hive, key: &str, value: &str| RegTarget {
        hive,
        key: key.into(),
        value: value.into(),
    };
    let plant = [
        (
            t(Hive::LocalMachine, verb_m, "MUIVerb"),
            RegData::Sz("RwmVerify command".into()),
        ),
        (
            t(Hive::LocalMachine, &format!(r"{verb_m}\command"), ""),
            RegData::Sz(format!(r"{sys}\System32\notepad.exe")),
        ),
        (
            t(Hive::CurrentUser, verb_u, "MUIVerb"),
            RegData::Sz("RwmVerify command".into()),
        ),
        (
            t(Hive::CurrentUser, &format!(r"{verb_u}\command"), ""),
            RegData::Sz(format!(r"{sys}\System32\notepad.exe")),
        ),
        (
            t(Hive::LocalMachine, handler, ""),
            RegData::Sz(clsid.into()),
        ),
        (
            t(Hive::LocalMachine, &class, ""),
            RegData::Sz("RwmVerify extension".into()),
        ),
        (
            t(Hive::LocalMachine, &format!(r"{class}\InprocServer32"), ""),
            RegData::Sz(format!(r"{sys}\System32\shell32.dll")),
        ),
    ];
    let cleanup = || {
        for k in [
            format!(r"HKLM\{verb_m}"),
            format!(r"HKCU\{verb_u}"),
            format!(r"HKLM\{handler}"),
            format!(r"HKLM\{class}"),
        ] {
            let _ = run_tool("reg", &["delete", &k, "/f"]);
        }
        let _ = registry::write(
            &rwm_core::policy::menu_block_target(Hive::LocalMachine, clsid),
            None,
        );
    };
    for (target, data) in &plant {
        if let Err(err) = registry::write(target, Some(data)) {
            cleanup();
            return outcome(
                id,
                true,
                Vec::new(),
                vec![format!("could not register {target}: {err}")],
            );
        }
    }
    let find = || {
        let l = shellmenu::list();
        let verb = l.iter().find(|x| x.caption == "RwmVerify command").cloned();
        let ext = l
            .iter()
            .find(|x| x.clsid.as_deref() == Some(clsid))
            .cloned();
        (verb, ext)
    };
    let (Some(verb), Some(ext)) = find() else {
        cleanup();
        return outcome(
            id,
            true,
            Vec::new(),
            vec!["the test command or extension is not listed".into()],
        );
    };
    if verb.targets.len() != 2 || verb.places.len() != 2 || !verb.enabled || verb.extension {
        f.push(format!("command read wrong: {verb:?}"));
    }
    if !ext.extension
        || !ext.enabled
        || ext
            .targets
            .first()
            .is_none_or(|x| x.hive != Hive::LocalMachine)
    {
        f.push(format!("extension read wrong: {ext:?}"));
    }
    let mut menus = crate::menus::Menus::new();
    menus.entries = Some(vec![verb.clone(), ext.clone()]);
    menus.toggle(&verb.id);
    menus.toggle(&ext.id);
    let mut read = |t: &RegTarget| rwm_win::setting::read(t).map_err(|e| e.to_string());
    let session = match menus.changes(&mut read) {
        Ok(c) if c.len() == 3 => apply_or_fail(e, ex, "hide menu entries", c, &mut f),
        Ok(c) => {
            f.push(format!("expected 3 changes, got {c:?}"));
            None
        }
        Err(err) => {
            f.push(err);
            None
        }
    };
    match find() {
        (Some(v), Some(x)) if !v.enabled && !x.enabled => {}
        other => f.push(format!("not hidden after applying: {other:?}")),
    }
    undo_all(e, ex, vec![session], &mut f);
    match find() {
        (Some(v), Some(x)) if v.enabled && x.enabled => {}
        other => f.push(format!("not shown again after undo: {other:?}")),
    }
    for target in verb.targets.iter().chain(&ext.targets) {
        if registry::read(target).ok().flatten().is_some() {
            f.push(format!("{target} left behind"));
        }
    }
    // what Explorer needs is refused, by the rules and by the helper
    let policy = crate::broker::Policy::new(false);
    let new_menu = rwm_core::policy::menu_block_target(
        Hive::LocalMachine,
        "{D969A300-E7FF-11d0-A93B-00A0C91E6BF6}",
    );
    let this_pc = rwm_core::policy::menu_block_target(
        Hive::LocalMachine,
        "{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
    );
    let open = rwm_core::policy::menu_verb_target(Hive::LocalMachine, "Folder", "open");
    for target in [&new_menu, &this_pc, &open] {
        if policy
            .check(target, Some(&RegData::Sz(String::new())))
            .is_ok()
        {
            f.push(format!("{target} was not refused"));
        }
    }
    // the classic-menu tweak was cycled above: its per-user class key must be gone
    if registry::subkeys(Hive::CurrentUser, r"Software\Classes\CLSID")
        .unwrap_or_default()
        .iter()
        .any(|k| k.eq_ignore_ascii_case("{86ca1aa0-34aa-4e8b-a509-50c905bae2a2}"))
    {
        f.push("the classic-menu key is still there after undo".into());
    }
    cleanup();
    outcome(
        id,
        true,
        vec![format!(
            "{} entries on this machine",
            shellmenu::list().len()
        )],
        f,
    )
}

/// Stage `ids` on a fresh load of the menus-and-shortcuts page and apply them.
fn custom_apply(
    e: &Engine,
    ex: &mut Router,
    label: &str,
    ids: &[(String, bool)],
    f: &mut Vec<String>,
) -> Option<String> {
    let mut c = crate::custom::Custom::new();
    c.items = Some(crate::custom::load());
    for (id, want) in ids {
        let now = c.items.iter().flatten().find(|t| t.id == *id).map(|t| t.on);
        match now {
            None => f.push(format!("{label}: {id} is not listed")),
            Some(on) if on == *want => f.push(format!(
                "{label}: {id} is already {}",
                if on { "on" } else { "off" }
            )),
            Some(_) => c.toggle(id),
        }
    }
    let mut read = |t: &RegTarget| rwm_win::setting::read(t).map_err(|e| e.to_string());
    match c.changes(&mut read) {
        Ok(ch) => apply_or_fail(e, ex, label, ch, f),
        Err(err) => {
            f.push(err);
            None
        }
    }
}

fn listed(id: &str) -> Option<crate::custom::Toggle> {
    crate::custom::load().into_iter().find(|t| t.id == id)
}

fn file_at(t: &RegTarget) -> Option<Vec<u8>> {
    std::fs::read(std::path::Path::new(&t.key).join(&t.value)).ok()
}

/// A Win+X and a Send to entry: hide (kept aside), show again, undo both; bytes unchanged.
fn menu_files_check(e: &Engine, ex: &mut Router) -> Outcome {
    use rwm_core::Hive;
    use rwm_core::policy::ShellFolder;
    let id = "shell.winx-sendto";
    let mut f = Vec::new();
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let bytes = match rwm_win::shortcuts::new_link(
        std::path::Path::new(&format!(r"{sys}\System32\notepad.exe")),
        "",
    ) {
        Ok(b) => b,
        Err(err) => {
            return outcome(
                id,
                true,
                Vec::new(),
                vec![format!("could not make a shortcut: {err}")],
            );
        }
    };
    let (Some(winx), Some(sendto)) = (ShellFolder::WinX.path(), ShellFolder::SendTo.path()) else {
        return outcome(id, true, Vec::new(), vec!["no profile folders".into()]);
    };
    let homes = [
        RegTarget {
            hive: Hive::File,
            key: format!(r"{winx}\Group1"),
            value: "9 - RwmVerify.lnk".into(),
        },
        RegTarget {
            hive: Hive::File,
            key: sendto,
            value: "RwmVerify.lnk".into(),
        },
    ];
    for h in &homes {
        if let Err(err) = rwm_win::setting::write(h, Some(&RegData::Binary(bytes.clone()))) {
            return outcome(
                id,
                true,
                Vec::new(),
                vec![format!("could not place {h}: {err}")],
            );
        }
    }
    let ids: Vec<String> = vec![format!("x:{}", homes[0]), format!("s:{}", homes[1])];
    let hide = custom_apply(
        e,
        ex,
        "hide Win+X and Send to entries",
        &ids.iter().map(|i| (i.clone(), false)).collect::<Vec<_>>(),
        &mut f,
    );
    for (i, h) in ids.iter().zip(&homes) {
        match listed(i) {
            Some(t) if !t.on && file_at(h).is_none() => {}
            other => f.push(format!(
                "{i} not hidden (kept aside) after applying: {:?}",
                other.map(|t| t.on)
            )),
        }
    }
    if listed(&ids[0]).is_some_and(|t| t.title != "RwmVerify") {
        f.push("the Win+X order prefix is not dropped from the name".into());
    }
    let show = custom_apply(
        e,
        ex,
        "show them again",
        &ids.iter().map(|i| (i.clone(), true)).collect::<Vec<_>>(),
        &mut f,
    );
    for h in &homes {
        if file_at(h).as_deref() != Some(&bytes[..]) {
            f.push(format!("{h} not back byte for byte"));
        }
    }
    undo_all(e, ex, vec![hide, show], &mut f);
    for h in &homes {
        if file_at(h).as_deref() != Some(&bytes[..]) {
            f.push(format!("{h} not in place after undo"));
        }
        let _ = rwm_win::setting::write(h, None);
    }
    if let Some(hidden) = ShellFolder::Hidden.path()
        && std::path::Path::new(&hidden)
            .join("sendto")
            .join("RwmVerify.lnk")
            .exists()
    {
        f.push("a hidden copy was left behind".into());
    }
    outcome(
        id,
        true,
        vec![format!(
            "{} Win+X entries",
            rwm_win::shortcuts::winx().len()
        )],
        f,
    )
}

/// A New-menu type: hidden through its twin value, refused by the helper without one, undone.
fn new_menu_check(e: &Engine, ex: &mut Router) -> Outcome {
    use rwm_core::Hive;
    use rwm_win::registry;
    let id = "shell.new-menu";
    let mut f = Vec::new();
    let t = |key: &str, value: &str| RegTarget {
        hive: Hive::LocalMachine,
        key: key.into(),
        value: value.into(),
    };
    let ext = r"Software\Classes\.rwmverify";
    let prog = r"Software\Classes\RwmVerify.File";
    let maker = t(&format!(r"{ext}\ShellNew"), "NullFile");
    let twin = t(&format!(r"{ext}\ShellNew"), "RwmHidden.NullFile");
    let plant = [
        (t(ext, ""), RegData::Sz("RwmVerify.File".into())),
        (t(prog, ""), RegData::Sz("RwmVerify document".into())),
        (maker.clone(), RegData::Sz(String::new())),
    ];
    let cleanup = || {
        for k in [format!(r"HKLM\{ext}"), format!(r"HKLM\{prog}")] {
            let _ = run_tool("reg", &["delete", &k, "/f"]);
        }
    };
    for (target, data) in &plant {
        if let Err(err) = registry::write(target, Some(data)) {
            cleanup();
            return outcome(
                id,
                true,
                Vec::new(),
                vec![format!("could not register {target}: {err}")],
            );
        }
    }
    let item = "n:.rwmverify";
    match listed(item) {
        Some(i) if i.on && i.title == "RwmVerify document" => {}
        other => f.push(format!(
            "the test type is not listed as shown: {:?}",
            other.map(|i| (i.on, i.title))
        )),
    }
    // the helper writes a New-menu value only as a copy of its twin
    let policy = crate::broker::Policy::new(false);
    if policy.check(&twin, Some(&RegData::Sz("x".into()))).is_ok() {
        f.push("a hidden twin unlike its value was accepted".into());
    }
    if policy
        .check(&twin, Some(&RegData::Sz(String::new())))
        .is_err()
    {
        f.push("moving the value to its twin was refused".into());
    }
    let hide = custom_apply(
        e,
        ex,
        "hide a New menu type",
        &[(item.into(), false)],
        &mut f,
    );
    if registry::read(&maker).ok().flatten().is_some()
        || registry::read(&twin).ok().flatten() != Some(RegData::Sz(String::new()))
    {
        f.push("not moved to the twin value".into());
    }
    if listed(item).is_none_or(|i| i.on) {
        f.push("not listed as hidden".into());
    }
    undo_all(e, ex, vec![hide], &mut f);
    if registry::read(&maker).ok().flatten() != Some(RegData::Sz(String::new()))
        || registry::read(&twin).ok().flatten().is_some()
    {
        f.push("not back after undo".into());
    }
    // New folder stays
    let mut c = crate::custom::Custom::new();
    c.items = Some(crate::custom::load());
    c.toggle("n:folder");
    if !c.staged.is_empty() {
        f.push("New folder could be staged".into());
    }
    cleanup();
    outcome(
        id,
        true,
        vec![format!("{} types in New", rwm_win::shellnew::list().len())],
        f,
    )
}

/// Start menu: a broken and a duplicate shortcut are found, removed and restored byte for byte.
fn start_menu_check(e: &Engine, ex: &mut Router) -> Outcome {
    use rwm_core::Hive;
    use rwm_core::policy::ShellFolder;
    let id = "shell.start-menu";
    let mut f = Vec::new();
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    // cmd.exe is in every Windows image (the Sandbox has no System32\notepad.exe)
    let program = std::path::PathBuf::from(format!(r"{sys}\System32\cmd.exe"));
    let (Some(user), Some(common)) = (
        ShellFolder::UserPrograms.path(),
        ShellFolder::CommonPrograms.path(),
    ) else {
        return outcome(id, true, Vec::new(), vec!["no Start menu folders".into()]);
    };
    let made = (
        rwm_win::shortcuts::new_link(std::path::Path::new(r"C:\RwmVerifyMissing\gone.exe"), ""),
        rwm_win::shortcuts::new_link(&program, "/rwmverify"),
    );
    let (Ok(broken_bytes), Ok(dup_bytes)) = made else {
        return outcome(
            id,
            true,
            Vec::new(),
            vec!["could not make shortcuts".into()],
        );
    };
    let files = [
        (
            RegTarget {
                hive: Hive::File,
                key: format!(r"{common}\RwmVerify"),
                value: "Broken.lnk".into(),
            },
            broken_bytes,
        ),
        (
            RegTarget {
                hive: Hive::File,
                key: common.clone(),
                value: "RwmVerify Copy.lnk".into(),
            },
            dup_bytes.clone(),
        ),
        (
            RegTarget {
                hive: Hive::File,
                key: user,
                value: "RwmVerify Copy.lnk".into(),
            },
            dup_bytes,
        ),
    ];
    for (t, b) in &files {
        if let Err(err) = rwm_win::setting::write(t, Some(&RegData::Binary(b.clone()))) {
            return outcome(
                id,
                true,
                Vec::new(),
                vec![format!("could not place {t}: {err}")],
            );
        }
    }
    let ids: Vec<String> = files.iter().map(|(t, _)| format!("t:{t}")).collect();
    match listed(&ids[0]) {
        Some(t) if t.warn && t.group.0 == 0 => {}
        other => f.push(format!(
            "the broken shortcut is not marked: {:?}",
            other.map(|t| (t.warn, t.group))
        )),
    }
    for i in &ids[1..] {
        if listed(i).is_none_or(|t| t.group.0 != 1) {
            f.push(format!("{i} is not marked as a duplicate"));
        }
    }
    let remove = custom_apply(
        e,
        ex,
        "remove Start menu shortcuts",
        &[(ids[0].clone(), false), (ids[1].clone(), false)],
        &mut f,
    );
    if file_at(&files[0].0).is_some() || file_at(&files[1].0).is_some() {
        f.push("not removed".into());
    }
    if std::path::Path::new(&files[0].0.key).exists() {
        f.push("the emptied folder was left behind".into());
    }
    if file_at(&files[2].0).is_none() {
        f.push("the other copy was removed too".into());
    }
    undo_all(e, ex, vec![remove], &mut f);
    for (t, b) in &files {
        if file_at(t).as_deref() != Some(&b[..]) {
            f.push(format!("{t} not restored byte for byte"));
        }
    }
    for (t, _) in &files {
        let _ = rwm_win::setting::write(t, None);
    }
    let n = rwm_win::shortcuts::start_menu().len();
    outcome(id, true, vec![format!("{n} Start menu shortcuts")], f)
}

/// Run commands: add one, remove a broken one (its key goes too), undo both.
fn run_commands_check(e: &Engine, ex: &mut Router) -> Outcome {
    use rwm_core::Hive;
    use rwm_core::policy::{APP_PATHS, app_path_target};
    use rwm_win::registry;
    let id = "shell.run-commands";
    let mut f = Vec::new();
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let broken = app_path_target(Hive::LocalMachine, "rwmverifybroken.exe", "");
    let cleanup = || {
        let _ = run_tool(
            "reg",
            &[
                "delete",
                &format!(r"HKLM\{APP_PATHS}\rwmverifybroken.exe"),
                "/f",
            ],
        );
        let _ = run_tool(
            "reg",
            &[
                "delete",
                &format!(r"HKCU\{APP_PATHS}\rwmverifynp.exe"),
                "/f",
            ],
        );
    };
    if let Err(err) = registry::write(
        &broken,
        Some(&RegData::Sz(r"C:\RwmVerifyMissing\gone.exe".into())),
    ) {
        return outcome(
            id,
            true,
            Vec::new(),
            vec![format!("could not register {broken}: {err}")],
        );
    }
    let broken_id = "r:m:rwmverifybroken.exe";
    if listed(broken_id).is_none_or(|t| !t.warn) {
        f.push("the broken command is not marked".into());
    }
    // add one
    let mut c = crate::custom::Custom::new();
    c.items = Some(crate::custom::load());
    c.alias = "rwmverifynp".into();
    if let Err(err) = c.add_run_command(std::path::Path::new(&format!(
        r"{sys}\System32\notepad.exe"
    ))) {
        f.push(err);
    }
    let mut read = |t: &RegTarget| rwm_win::setting::read(t).map_err(|e| e.to_string());
    let add = match c.changes(&mut read) {
        Ok(ch) => apply_or_fail(e, ex, "add a Run command", ch, &mut f),
        Err(err) => {
            f.push(err);
            None
        }
    };
    let added = app_path_target(Hive::CurrentUser, "rwmverifynp.exe", "");
    if registry::read(&added).ok().flatten()
        != Some(RegData::Sz(format!(r"{sys}\System32\notepad.exe")))
    {
        f.push("the new command was not written".into());
    }
    if listed("r:u:rwmverifynp.exe").is_none_or(|t| !t.on) {
        f.push("the new command is not listed".into());
    }
    let remove = custom_apply(
        e,
        ex,
        "remove a broken Run command",
        &[(broken_id.into(), false)],
        &mut f,
    );
    if registry::subkeys(Hive::LocalMachine, APP_PATHS)
        .unwrap_or_default()
        .iter()
        .any(|k| k.eq_ignore_ascii_case("rwmverifybroken.exe"))
    {
        f.push("the emptied command key was left behind".into());
    }
    undo_all(e, ex, vec![add, remove], &mut f);
    if registry::read(&broken).ok().flatten().is_none() {
        f.push("the broken command was not restored".into());
    }
    if registry::subkeys(Hive::CurrentUser, APP_PATHS)
        .unwrap_or_default()
        .iter()
        .any(|k| k.eq_ignore_ascii_case("rwmverifynp.exe"))
    {
        f.push("undoing the new command left its key".into());
    }
    cleanup();
    outcome(
        id,
        true,
        vec![format!("{} Run commands", rwm_win::apppaths::list().len())],
        f,
    )
}

/// Windows 11 menu commands from packages: listed, blockable through the helper, undone.
fn packaged_menu_check(e: &Engine, ex: &mut Router) -> Outcome {
    let id = "tools.packaged-menu";
    let mut f = Vec::new();
    let commands = match rwm_win::appx::menu_commands() {
        Ok(c) => c,
        Err(err) => {
            return outcome(
                id,
                true,
                Vec::new(),
                vec![format!("packages not read: {err}")],
            );
        }
    };
    let Some(cmd) = commands.first() else {
        return Outcome {
            initial: "skipped",
            ..outcome(
                id,
                true,
                vec!["no package adds a menu command in this Windows".into()],
                Vec::new(),
            )
        };
    };
    let entries = rwm_win::shellmenu::list();
    let Some(entry) = entries
        .iter()
        .find(|x| x.packaged && x.clsid.as_deref() == Some(cmd.clsid.as_str()))
        .cloned()
    else {
        return outcome(
            id,
            true,
            Vec::new(),
            vec![format!("{} ({}) is not listed", cmd.verb, cmd.display)],
        );
    };
    if !crate::broker::Policy::new(false)
        .check(&entry.targets[0], entry.change_data(false).as_ref())
        .is_ok()
    {
        f.push("the helper refuses to block a packaged command".into());
    }
    let mut menus = crate::menus::Menus::new();
    let was = entry.enabled;
    menus.entries = Some(vec![entry.clone()]);
    menus.toggle(&entry.id);
    let mut read = |t: &RegTarget| rwm_win::setting::read(t).map_err(|e| e.to_string());
    let s = match menus.changes(&mut read) {
        Ok(c) => apply_or_fail(e, ex, "hide a packaged command", c, &mut f),
        Err(err) => {
            f.push(err);
            None
        }
    };
    let now = rwm_win::shellmenu::list()
        .into_iter()
        .find(|x| x.id == entry.id)
        .map(|x| x.enabled);
    if now != Some(!was) {
        f.push(format!("not switched: {now:?}"));
    }
    undo_all(e, ex, vec![s], &mut f);
    if rwm_win::shellmenu::list()
        .into_iter()
        .find(|x| x.id == entry.id)
        .map(|x| x.enabled)
        != Some(was)
    {
        f.push("not back after undo".into());
    }
    outcome(
        id,
        true,
        vec![format!(
            "{} packaged commands, tried {} of {}",
            commands.len(),
            cmd.verb,
            cmd.display
        )],
        f,
    )
}

// ------------------------------------------------------------------ network

fn net_page() -> crate::network::Network {
    let mut n = crate::network::Network::new();
    n.snap = Some(crate::network::load());
    n
}

fn net_apply(
    e: &Engine,
    ex: &mut Router,
    n: &crate::network::Network,
    label: &str,
    f: &mut Vec<String>,
) -> Option<String> {
    let mut read = |t: &RegTarget| rwm_win::setting::read(t).map_err(|e| e.to_string());
    match n.changes(&mut read) {
        Ok(ch) => apply_or_fail(e, ex, label, ch, f),
        Err(err) => {
            f.push(err);
            None
        }
    }
}

/// An adapter's DNS servers: a preset through the engine (both families), seen by Windows, undone.
fn net_dns_check(e: &Engine, ex: &mut Router) -> Outcome {
    let id = "net.dns";
    let mut f = Vec::new();
    let n = net_page();
    let Some(info) = n.snap.as_ref().and_then(|s| {
        s.adapters
            .iter()
            .find(|a| !a.a.virtual_)
            .or(s.adapters.first())
    }) else {
        return Outcome {
            initial: "skipped",
            ..outcome(id, true, vec!["no network adapter".into()], Vec::new())
        };
    };
    let (guid, name, up) = (info.a.guid.clone(), info.a.name.clone(), info.a.up);
    let v4 = rwm_core::policy::dns_target(&guid, false);
    let v6 = rwm_core::policy::dns_target(&guid, true);
    let before = (
        rwm_win::setting::read(&v4).ok().flatten(),
        rwm_win::setting::read(&v6).ok().flatten(),
    );
    let policy = crate::broker::Policy::new(false);
    if policy
        .check(&v4, Some(&RegData::Sz("1.1.1.1;calc".into())))
        .is_ok()
        || policy.check(&v4, Some(&RegData::Sz("::1".into()))).is_ok()
    {
        f.push("the helper accepts DNS servers that are not addresses of the family".into());
    }
    let mut n = n;
    n.pick_dns(&guid, 1);
    let set = net_apply(e, ex, &n, "DNS: Cloudflare", &mut f);
    if rwm_win::setting::read(&v4)
        .ok()
        .flatten()
        .is_none_or(|d| !matches!(&d, RegData::Sz(s) if s.replace(' ', ",") == "1.1.1.1,1.0.0.1"))
    {
        f.push(format!(
            "NameServer not written: {:?}",
            rwm_win::setting::read(&v4)
        ));
    }
    if up {
        let used = rwm_win::net::adapters()
            .unwrap_or_default()
            .into_iter()
            .find(|a| a.guid == guid)
            .map(|a| a.dns)
            .unwrap_or_default();
        if !used.iter().any(|d| d == "1.1.1.1") {
            f.push(format!("Windows does not use the new servers: {used:?}"));
        }
    }
    // the preset is recognised once applied, and switching back to automatic clears it
    let mut n = net_page();
    if n.snap
        .as_ref()
        .and_then(|s| s.adapters.iter().find(|a| a.a.guid == guid))
        .and_then(|a| a.preset())
        != Some(1)
    {
        f.push("the applied preset is not recognised".into());
    }
    n.pick_dns(&guid, 0);
    let auto = net_apply(e, ex, &n, "DNS: automatic", &mut f);
    if rwm_win::setting::read(&v4).ok().flatten() != Some(RegData::Sz(String::new())) {
        f.push("automatic did not clear the typed servers".into());
    }
    undo_all(e, ex, vec![set, auto], &mut f);
    let after = (
        rwm_win::setting::read(&v4).ok().flatten(),
        rwm_win::setting::read(&v6).ok().flatten(),
    );
    if after != before {
        f.push(format!("not back after undo: {after:?} (was {before:?})"));
    }
    outcome(
        id,
        true,
        vec![format!(
            "{name} ({}), IPv6 {}",
            if up { "up" } else { "down" },
            info_ipv6(&guid)
        )],
        f,
    )
}

fn info_ipv6(guid: &str) -> &'static str {
    if rwm_win::net::has_ipv6(guid) {
        "bound"
    } else {
        "not bound"
    }
}

/// HOSTS: block a name (Windows resolves it to 0.0.0.0), switch it off, undo both: same bytes.
fn net_hosts_check(e: &Engine, ex: &mut Router) -> Outcome {
    use std::net::ToSocketAddrs;
    let id = "net.hosts";
    let mut f = Vec::new();
    let path = rwm_win::hosts::path();
    let original = std::fs::read(&path).ok();
    // not `.invalid`: Windows answers names under it with "not found" before reading HOSTS
    let host = "rwm-verify-hosts.test";
    let target = RegTarget {
        hive: rwm_core::Hive::Hosts,
        key: String::new(),
        value: host.into(),
    };
    let policy = crate::broker::Policy::new(false);
    let localhost = RegTarget {
        value: "localhost".into(),
        ..target.clone()
    };
    if policy
        .check(&localhost, Some(&RegData::Sz("10.0.0.1".into())))
        .is_ok()
    {
        f.push("the helper lets localhost be redirected".into());
    }
    if policy
        .check(&target, Some(&RegData::Sz("not-an-address".into())))
        .is_ok()
    {
        f.push("the helper accepts a HOSTS entry that is not an address".into());
    }
    let mapped = "rwm-verify-map.test";
    let mut n = net_page();
    for line in [host.to_string(), format!("10.11.12.13 {mapped}")] {
        n.input = line;
        if let Err(err) = n.add_host() {
            f.push(err);
        }
    }
    let add = net_apply(e, ex, &n, "HOSTS: block and map", &mut f);
    if rwm_win::setting::read(&target).ok().flatten() != Some(RegData::Sz("0.0.0.0".into())) {
        f.push("the name was not written".into());
    }
    // Windows answers from HOSTS (the DNS client re-reads the file when it changes): the
    // mapped name gets its address, and a name sent to 0.0.0.0 gets no address at all
    let resolve = |name: &str| match (name, 80).to_socket_addrs() {
        Ok(mut a) => a.next().map(|a| a.ip().to_string()).unwrap_or_default(),
        Err(err) => format!("error {}", err.raw_os_error().unwrap_or(0)),
    };
    let mut seen = (String::new(), String::new());
    for _ in 0..20 {
        seen = (resolve(mapped), resolve(host));
        if seen.0 == "10.11.12.13" {
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
    if seen.0 != "10.11.12.13" {
        f.push(format!(
            "Windows resolves {mapped} to {}, not 10.11.12.13",
            seen.0
        ));
    }
    // 11004 = valid name, no address; 11001 = not found
    if !matches!(seen.1.as_str(), "0.0.0.0" | "error 11004" | "error 11001") {
        f.push(format!("the blocked name still resolves: {}", seen.1));
    }
    let mut n = net_page();
    n.toggle_host(&format!("h:{host}"));
    let off = net_apply(e, ex, &n, "HOSTS: switch off", &mut f);
    if rwm_win::setting::read(&target).ok().flatten() != Some(RegData::Sz("#0.0.0.0".into())) {
        f.push("the line was not commented out".into());
    }
    undo_all(e, ex, vec![add, off], &mut f);
    if std::fs::read(&path).ok() != original {
        f.push("the HOSTS file is not byte for byte what it was".into());
    }
    let entries = original
        .as_deref()
        .map(rwm_win::hosts::entries)
        .unwrap_or_default();
    outcome(
        id,
        true,
        vec![format!("{} entries before", entries.len())],
        f,
    )
}

/// Saved Wi-Fi is read only here: deleting and restoring needs a real Wi-Fi adapter.
fn net_wifi_check() -> Outcome {
    let id = "net.wifi";
    match rwm_win::wifi::list() {
        Err(err) => outcome(id, false, Vec::new(), vec![format!("not read: {err}")]),
        Ok(l) if l.is_empty() => Outcome {
            initial: "skipped",
            ..outcome(
                id,
                false,
                vec!["no Wi-Fi adapter or saved network".into()],
                Vec::new(),
            )
        },
        Ok(l) => {
            let bad: Vec<String> = l
                .iter()
                .filter(|p| !p.xml.contains("<WLANProfile"))
                .map(|p| p.name.clone())
                .collect();
            outcome(
                id,
                false,
                vec![format!("{} saved networks", l.len())],
                bad.into_iter()
                    .map(|n| format!("{n}: no profile XML"))
                    .collect(),
            )
        }
    }
}

/// Connections: RPC listens on 135 in every Windows, and the page groups it under its program.
fn net_connections_check() -> Outcome {
    let id = "net.connections";
    let mut f = Vec::new();
    let conns = rwm_win::net::connections().unwrap_or_default();
    if !conns.iter().any(|c| {
        c.tcp && c.state == rwm_win::net::TCP_LISTEN && c.local.port() == 135 && c.pid != 0
    }) {
        f.push("nothing listens on 135".into());
    }
    let mut n = net_page();
    n.read_connections();
    if !n
        .conn_items("")
        .iter()
        .any(|i| i.kind == 1 && i.sub.contains("135"))
    {
        f.push("the program listening on 135 is not listed".into());
    }
    outcome(id, false, vec![format!("{} endpoints", conns.len())], f)
}

fn prot_page() -> crate::protect::Protect {
    let mut p = crate::protect::Protect::new();
    p.snap = Some(crate::protect::load());
    p
}

fn prot_apply(
    e: &Engine,
    ex: &mut Router,
    p: &crate::protect::Protect,
    label: &str,
    f: &mut Vec<String>,
) -> Option<String> {
    let mut read = |t: &RegTarget| rwm_win::setting::read(t).map_err(|e| e.to_string());
    match p.changes(&mut read) {
        Ok(ch) => apply_or_fail(e, ex, label, ch, f),
        Err(err) => {
            f.push(err);
            None
        }
    }
}

/// A blocked program: Windows starts this app's handler instead of it, until the block is undone.
fn prot_block_check(e: &Engine, ex: &mut Router) -> Outcome {
    let id = "protect.block";
    let mut f = Vec::new();
    let name = "rwm-verify-blocked.exe";
    let exe = std::env::temp_dir().join(name);
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    if let Err(err) = std::fs::copy(format!(r"{sys}\System32\whoami.exe"), &exe) {
        return outcome(
            id,
            true,
            Vec::new(),
            vec![format!("could not copy whoami.exe: {err}")],
        );
    }
    let run = || match std::process::Command::new(&exe)
        .env("RWM_BLOCKED_QUIET", "1")
        .output()
    {
        Ok(o) => (
            o.status.code().unwrap_or(-1),
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
        ),
        Err(err) => (-1, err.to_string()),
    };
    let (code, out) = run();
    if code != 0 || out.is_empty() {
        f.push(format!("before blocking it does not run: {code} {out}"));
    }
    let policy = crate::broker::Policy::new(false);
    let target = rwm_core::policy::block_target(name);
    let me = std::env::current_exe()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default();
    let handler = RegData::Sz(rwm_core::policy::blocker_command(&me));
    if policy
        .check(
            &rwm_core::policy::block_target("explorer.exe"),
            Some(&handler),
        )
        .is_ok()
    {
        f.push("the helper lets explorer.exe be blocked".into());
    }
    if policy
        .check(
            &target,
            Some(&RegData::Sz(rwm_core::policy::blocker_command(&format!(
                r"{sys}\System32\notepad.exe"
            )))),
        )
        .is_ok()
    {
        f.push("the helper sends a program to another executable".into());
    }
    let mut p = prot_page();
    p.input = name.into();
    if let Err(err) = p.add_block() {
        f.push(err);
    }
    let set = prot_apply(e, ex, &p, "Block a program", &mut f);
    if rwm_win::setting::read(&target).ok().flatten() != Some(handler) {
        f.push(format!(
            "Debugger not written: {:?}",
            rwm_win::setting::read(&target)
        ));
    }
    if !prot_page()
        .block_items("")
        .iter()
        .any(|i| i.id == format!("b:{name}").as_str() && i.on)
    {
        f.push("the page does not list it as blocked".into());
    }
    let (code, out) = run();
    if code != crate::protect::BLOCKED_EXIT as i32 || !out.is_empty() {
        f.push(format!(
            "while blocked it still runs, or not through the handler: exit {code}, output {out:?}"
        ));
    }
    undo_all(e, ex, vec![set], &mut f);
    if rwm_win::setting::read(&target).ok().flatten().is_some() {
        f.push("the Debugger is still there after undo".into());
    }
    let (code, out) = run();
    if code != 0 || out.is_empty() {
        f.push(format!("after undo it does not run: {code} {out}"));
    }
    let _ = std::fs::remove_file(&exe);
    outcome(
        id,
        true,
        vec![format!(
            "{} debuggers before",
            rwm_win::protect::blocked().len()
        )],
        f,
    )
}

/// Hidden Settings pages: added to the hide: list beside any already there, and undone.
fn prot_pages_check(e: &Engine, ex: &mut Router) -> Outcome {
    let id = "protect.settings-pages";
    let mut f = Vec::new();
    let target = rwm_core::policy::settings_pages_target();
    let before = rwm_win::setting::read(&target).ok().flatten();
    let policy = crate::broker::Policy::new(false);
    if policy
        .check(&target, Some(&RegData::Sz("showonly:about".into())))
        .is_ok()
        || policy.check(&target, Some(&RegData::Dword(1))).is_ok()
    {
        f.push("the helper accepts a value that is not a hide: list".into());
    }
    let mut p = prot_page();
    if p.pages_locked() {
        return Outcome {
            initial: "skipped",
            ..outcome(id, true, vec![format!("{before:?}")], Vec::new())
        };
    }
    p.toggle_page("about");
    p.toggle_page("windowsinsider");
    let set = prot_apply(e, ex, &p, "Hide Settings pages", &mut f);
    match rwm_win::setting::read(&target).ok().flatten() {
        Some(RegData::Sz(s))
            if rwm_core::policy::settings_hidden(&s).is_some_and(|l| {
                l.contains(&"about".to_string()) && l.contains(&"windowsinsider".to_string())
            }) => {}
        other => f.push(format!("not hidden: {other:?}")),
    }
    undo_all(e, ex, vec![set], &mut f);
    if rwm_win::setting::read(&target).ok().flatten() != before {
        f.push("the value is not what it was after undo".into());
    }
    outcome(id, true, vec![show(&before)], f)
}

/// Hidden drives (this user): the Windows drive can be hidden but always opens.
fn prot_drives_check(e: &Engine, ex: &mut Router) -> Outcome {
    let id = "protect.drives";
    let mut f = Vec::new();
    let before = rwm_win::protect::drive_policy(rwm_core::Hive::CurrentUser);
    let sys = rwm_win::protect::system_letter();
    let mut p = prot_page();
    p.toggle_drive(sys, true);
    if !p.drives.is_empty() {
        f.push("the Windows drive can be made not to open".into());
    }
    p.toggle_drive(sys, false);
    p.toggle_drive('Q', false);
    p.toggle_drive('Q', true);
    let set = prot_apply(e, ex, &p, "Hide drives", &mut f);
    let (b_sys, b_q) = (rwm_win::protect::bit(sys), rwm_win::protect::bit('Q'));
    let now = rwm_win::protect::drive_policy(rwm_core::Hive::CurrentUser);
    if now.0 != before.0 | b_sys | b_q || now.1 != before.1 | b_q {
        f.push(format!(
            "masks {now:?}, expected ({:#x}, {:#x})",
            before.0 | b_sys | b_q,
            before.1 | b_q
        ));
    }
    undo_all(e, ex, vec![set], &mut f);
    if rwm_win::protect::drive_policy(rwm_core::Hive::CurrentUser) != before {
        f.push("the masks are not what they were after undo".into());
    }
    outcome(id, false, vec![format!("{before:?}")], f)
}

/// Activity traces: what Explorer records is listed, then cleared.
fn prot_traces_check() -> Outcome {
    use rwm_win::traces::{Trace, clear, read};
    let id = "protect.traces";
    let mut f = Vec::new();
    let base = r"Software\Microsoft\Windows\CurrentVersion\Explorer";
    let write = || -> std::io::Result<()> {
        let put = |key: &str, value: &str, data: &str| {
            let t = RegTarget {
                hive: rwm_core::Hive::CurrentUser,
                key: format!(r"{base}\{key}"),
                value: value.into(),
            };
            rwm_win::registry::write(&t, Some(&RegData::Sz(data.into()))).map(|_| ())
        };
        put("TypedPaths", "url1", r"C:\rwm-verify")?;
        put("RunMRU", "a", "rwm-verify\\1")?;
        put("RunMRU", "MRUList", "a")
    };
    if let Err(err) = write() {
        return outcome(
            id,
            false,
            Vec::new(),
            vec![format!("could not write test traces: {err}")],
        );
    }
    for (t, want) in [
        (Trace::TypedPaths, r"C:\rwm-verify"),
        (Trace::RunHistory, "rwm-verify"),
    ] {
        if !read(t).entries.iter().any(|e| e.name == want) {
            f.push(format!("{} does not list {want}", t.id()));
        }
        match clear(t) {
            Ok(_) if read(t).total == 0 => {}
            other => f.push(format!(
                "{} not cleared: {other:?}, {} left",
                t.id(),
                read(t).total
            )),
        }
    }
    let counts: Vec<String> = Trace::ALL
        .iter()
        .map(|t| format!("{} {}", t.id(), read(*t).total))
        .collect();
    outcome(id, false, counts, f)
}

/// Files in use: a program writing to a file is found, and is gone once it ends.
fn prot_lockers_check() -> Outcome {
    let id = "protect.lockers";
    let mut f = Vec::new();
    let dir = std::env::temp_dir().join(format!("rwm-verify-lock-{}", std::process::id()));
    let _ = std::fs::create_dir_all(&dir);
    let file = dir.join("in-use.txt");
    let child = std::fs::File::create(&file).and_then(|out| {
        std::process::Command::new("ping")
            .args(["-n", "30", "127.0.0.1"])
            .stdout(out)
            .spawn()
    });
    let mut child = match child {
        Ok(c) => c,
        Err(err) => {
            return outcome(
                id,
                false,
                Vec::new(),
                vec![format!(
                    "could not start a program that holds a file: {err}"
                )],
            );
        }
    };
    std::thread::sleep(std::time::Duration::from_millis(300));
    let u = crate::protect::scan(dir.clone());
    if !u.found.iter().any(|(l, _)| l.pid == child.id()) {
        f.push(format!(
            "ping ({}) not found among {:?}",
            child.id(),
            u.found
                .iter()
                .map(|(l, e)| (l.pid, e.clone()))
                .collect::<Vec<_>>()
        ));
    }
    // only the process this check started is ended
    let _ = rwm_win::procs::terminate(child.id());
    let _ = child.wait();
    let u = crate::protect::scan(dir.clone());
    if u.found.iter().any(|(l, _)| l.pid == child.id()) {
        f.push("still listed after it ended".into());
    }
    let _ = std::fs::remove_dir_all(&dir);
    outcome(id, false, vec![format!("{} file checked", u.files)], f)
}

/// Install for this user, then the quiet uninstall Settings > Apps can run: the program, its
/// shortcuts and its entry go; the history stays.
fn install_check() -> Outcome {
    use rwm_win::install as os;
    let id = "install";
    let mut f = Vec::new();
    let exe = match crate::install::install(true) {
        Ok(e) => e,
        Err(e) => return outcome(id, false, Vec::new(), vec![format!("install: {e}")]),
    };
    let key = crate::install::KEY;
    if os::uninstall_value(key, "DisplayVersion").as_deref() != Some(crate::update::CURRENT) {
        f.push("no DisplayVersion in the Apps entry".into());
    }
    if !os::uninstall_value(key, "UninstallString")
        .is_some_and(|u| u.contains("--uninstall") && u.contains("rwm.exe"))
    {
        f.push("no UninstallString".into());
    }
    let links: Vec<_> = [os::start_menu_programs(), os::desktop()]
        .into_iter()
        .flatten()
        .map(|d| d.join("Rust Windows Manager.lnk"))
        .collect();
    for l in &links {
        let ok = std::fs::read(l)
            .ok()
            .and_then(|b| rwm_win::shortcuts::link(l, &b))
            .is_some_and(|k| os::same_path(std::path::Path::new(&k.target), &exe));
        if !ok {
            f.push(format!("shortcut missing or wrong: {}", l.display()));
        }
    }
    // The history to keep: verify itself writes to a scratch journal, so put a marker there.
    let marker = crate::journal_dir().join("verify-install-marker");
    let _ = std::fs::create_dir_all(crate::journal_dir());
    let _ = std::fs::write(&marker, b"keep");
    let status = std::process::Command::new(&exe)
        .args(["--uninstall", "--quiet"])
        .status();
    if !status.as_ref().is_ok_and(|s| s.success()) {
        f.push(format!("uninstall: {status:?}"));
    }
    std::thread::sleep(std::time::Duration::from_secs(8));
    if exe.parent().is_some_and(|d| d.exists()) {
        f.push("the program folder is still there".into());
    }
    if os::uninstall_value(key, "DisplayName").is_some() {
        f.push("the Apps entry is still there".into());
    }
    for l in &links {
        if l.exists() {
            f.push(format!("shortcut still there: {}", l.display()));
        }
    }
    if !marker.exists() {
        f.push("a quiet uninstall removed the history".into());
    }
    let _ = std::fs::remove_file(&marker);
    outcome(
        id,
        false,
        vec![format!("{} installed and removed", exe.display())],
        f,
    )
}

/// Self-update through the elevated helper, with a signed test release the sandbox script puts
/// in C:\rwm\update-test: a file that does not match the signed manifest is refused and leaves
/// the exe alone; the real one replaces the exe and keeps the old copy aside.
fn update_check(ex: &mut Router) -> Outcome {
    let id = "update";
    let dir = std::path::Path::new(r"C:\rwm\update-test");
    if !dir.is_dir() {
        return Outcome {
            initial: "skipped",
            ..outcome(
                id,
                true,
                vec!["skipped: no test release (verify.ps1 -UpdateTest)".into()],
                Vec::new(),
            )
        };
    }
    let mut f = Vec::new();
    let (offer, data) = match crate::update::read_local(dir) {
        Ok(r) => r,
        Err(e) => {
            return outcome(
                id,
                true,
                Vec::new(),
                vec![format!("the test release does not verify: {e}")],
            );
        }
    };
    if !rwm_core::update::is_newer(&offer.manifest.version, crate::update::CURRENT) {
        f.push(format!(
            "test release {} is not newer than {}",
            offer.manifest.version,
            crate::update::CURRENT
        ));
    }
    let exe = match std::env::current_exe() {
        Ok(p) => p,
        Err(e) => return outcome(id, true, Vec::new(), vec![e.to_string()]),
    };
    let before = std::fs::read(&exe).unwrap_or_default();
    let staged = crate::update::staging_path(&offer.manifest);
    let _ = std::fs::create_dir_all(staged.parent().unwrap());
    // A changed byte: the helper must refuse it.
    let mut bad = data.clone();
    bad[1000] ^= 0xFF;
    let _ = std::fs::write(&staged, &bad);
    match ex.install_update(&offer.raw, &offer.signature, &staged) {
        Ok(()) => f.push("a file that does not match the manifest was installed".into()),
        Err(e) if !e.contains("does not match") => {
            f.push(format!("refused for the wrong reason: {e}"))
        }
        Err(_) => {}
    }
    if std::fs::read(&exe).unwrap_or_default() != before {
        f.push("the exe changed after a refused update".into());
    }
    let _ = std::fs::write(&staged, &data);
    match ex.install_update(&offer.raw, &offer.signature, &staged) {
        Err(e) => f.push(format!("install: {e}")),
        Ok(()) => {
            if std::fs::read(&exe).unwrap_or_default() != data {
                f.push("the exe was not replaced".into());
            }
            let old = exe.with_file_name(format!(
                "{}.old",
                exe.file_name().unwrap().to_string_lossy()
            ));
            if std::fs::read(&old).unwrap_or_default() != before {
                f.push("the previous copy was not kept aside".into());
            }
        }
    }
    let _ = std::fs::remove_file(&staged);
    outcome(
        id,
        true,
        vec![format!(
            "{} -> {} via the helper",
            crate::update::CURRENT,
            offer.manifest.version
        )],
        f,
    )
}

/// Profiles: each ready-made one applies through the engine and is on afterwards; a tweak
/// changed back behind the app's back is noticed; a saved profile reads back the same.
fn profiles_check(e: &Engine, ex: &mut Router) -> Outcome {
    let id = "profiles";
    let mut f = Vec::new();
    let mut sessions = Vec::new();
    for p in rwm_tweaks::profile::builtin() {
        let (wanted, unknown) = rwm_tweaks::ProfileFile::from(&p).resolve(&e.catalog);
        if !unknown.is_empty() {
            f.push(format!("{}: unknown {unknown:?}", p.id));
        }
        let mut changes = Vec::new();
        for (t, on) in &wanted {
            match e.plan(ex, t, *on) {
                Ok(plan) => changes.extend(plan.changes),
                Err(err) => f.push(format!("{}: {err}", p.id)),
            }
        }
        if !changes.is_empty() {
            sessions.push(apply_or_fail(e, ex, &p.id, changes, &mut f));
        }
        for (t, _) in &wanted {
            if e.state(ex, t).ok() != Some(State::On) {
                f.push(format!("{}: {t} is not on after applying", p.id));
            }
        }
    }
    // something else turns one back: it is listed as changed back
    let probe = "taskbar.hide_widgets";
    match e.catalog.get(probe).map(|t| t.settings[0].clone()) {
        Some(st) => {
            let was = ex.read(&st.target).ok().flatten();
            let _ = ex.write(&st.target, st.off.as_ref());
            if !e
                .reverted(ex)
                .unwrap_or_default()
                .iter()
                .any(|c| c.tweak == probe)
            {
                f.push(format!("{probe} changed back but not noticed"));
            }
            let _ = ex.write(&st.target, was.as_ref());
            if e.reverted(ex)
                .unwrap_or_default()
                .iter()
                .any(|c| c.tweak == probe)
            {
                f.push(format!("{probe} still listed after it was put back"));
            }
        }
        None => f.push(format!("{probe} is not in the catalog")),
    }
    // export reads back as the same list
    let on: Vec<String> = e
        .catalog
        .tweaks
        .iter()
        .filter(|t| e.state(ex, &t.id).ok() == Some(State::On))
        .map(|t| t.id.clone())
        .collect();
    let mut file = rwm_tweaks::ProfileFile {
        format: rwm_tweaks::profile::FORMAT,
        title: "تحقق".into(),
        on: on.clone(),
        ..Default::default()
    };
    crate::setupfile::gather(&mut file, &crate::modes::Modes::load().saved);
    match rwm_tweaks::ProfileFile::parse(&file.to_toml()) {
        Ok(back) if back == file => {}
        other => f.push(format!("export does not read back: {other:?}")),
    }
    undo_all(e, ex, sessions, &mut f);
    if !e.reverted(ex).unwrap_or_default().is_empty() {
        f.push("tweaks listed as changed back after every session was undone".into());
    }
    outcome(
        id,
        true,
        vec![format!("{} on with every profile", on.len())],
        f,
    )
}

/// Full scan: the areas it reads directly (the system drive, startup entries) answer, and with
/// every area read no row is left waiting.
fn scan_check(e: &Engine, ex: &mut Router) -> Outcome {
    use crate::scan::{Found, Tone};
    let id = "tools.scan";
    let mut f = Vec::new();
    let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into());
    let disk = rwm_win::hardware::disks()
        .into_iter()
        .find(|d| d.letter.eq_ignore_ascii_case(&system))
        .map(|d| (d.free, d.total));
    if disk.is_none_or(|(free, total)| total == 0 || free > total) {
        f.push(format!("system drive {system}: {disk:?}"));
    }
    let startup = rwm_win::startup::list();
    let found = Found {
        security: Some((Tone::Good, Vec::new())),
        junk: Some(0),
        startup: Some((
            startup.iter().filter(|s| s.enabled).count(),
            startup.iter().filter(|s| s.enabled && s.missing).count(),
        )),
        disk,
        health: rwm_win::health::disks().ok().map(|d| (d.iter().map(|d| rwm_core::health::assess(d, None)).max().unwrap_or(rwm_core::health::Health::Healthy), d.len())),
        devices: rwm_win::devices::devices().ok().map(|d| {
            let (broken, restart, _) = crate::devices::tally(&d);
            broken + restart
        }),
        reverted: e.reverted(ex).map(|r| r.len()).unwrap_or(0),
    };
    let rows = crate::scan::rows(&found);
    if rows.iter().any(|r| r.tone == Tone::Pending) {
        f.push("a row is still waiting with every area read".into());
    }
    let seen = rows
        .iter()
        .map(|r| format!("{}: {:?}, {}", r.key, r.tone, r.detail))
        .collect();
    outcome(id, false, seen, f)
}

/// Game and work modes: turning a mode on switches the power plan and stops a service in one
/// session, and undoing that session puts both back. A service Windows needs is refused.
fn modes_check(e: &Engine, ex: &mut Router) -> Outcome {
    use crate::modes::{Kind, Setup};
    use rwm_win::services::running;
    let id = "tools.modes";
    let mut f = Vec::new();
    let before = rwm_win::power::active().ok();
    let plans = rwm_win::power::plans().unwrap_or_default();
    let other = plans
        .iter()
        .find(|p| Some(&p.guid) != before.as_ref())
        .map(|p| p.guid.clone());
    // a running service that is safe to stop for a moment
    let svc = [
        "Spooler",
        "WSearch",
        "SysMain",
        "DiagTrack",
        "TabletInputService",
    ]
    .into_iter()
    .find(|n| running(n).ok().flatten() == Some(true));
    let seen = vec![format!(
        "plan {before:?} -> {other:?}; {} plans; service {svc:?}",
        plans.len()
    )];
    if before.is_none() || plans.is_empty() {
        f.push("the power plans could not be read".into());
    }
    let setup = Setup {
        scheme: other.clone(),
        services: svc.map(|s| vec![s.to_string()]).unwrap_or_default(),
    };
    let changes = crate::modes::changes(Kind::Game, &setup);
    let want = other.is_some() as usize + svc.is_some() as usize;
    if changes.len() != want {
        f.push(format!("expected {want} changes, got {}", changes.len()));
    }
    if !changes.is_empty() {
        match e.apply(ex, "verify: game mode on", changes) {
            Ok(s) => {
                if let Some(g) = &other
                    && rwm_win::power::active().ok().as_ref() != Some(g)
                {
                    f.push("the power plan did not switch".into());
                }
                if let Some(n) = svc
                    && running(n).ok().flatten() != Some(false)
                {
                    f.push(format!("{n} still runs"));
                }
                match e.undo(ex, &s.id) {
                    Ok(_) => {
                        if rwm_win::power::active().ok() != before {
                            f.push("the power plan did not come back".into());
                        }
                        if let Some(n) = svc
                            && running(n).ok().flatten() != Some(true)
                        {
                            f.push(format!("{n} did not start again"));
                        }
                    }
                    Err(err) => f.push(format!("turn off: {err}")),
                }
            }
            Err(err) => f.push(format!("turn on: {err}")),
        }
    }
    let essential = Change {
        tweak: Kind::Game.id().into(),
        target: rwm_core::policy::service_running_target("RpcSs"),
        before: None,
        after: Some(RegData::Dword(0)),
    };
    if e.apply(ex, "verify: stop RpcSs", vec![essential]).is_ok() {
        f.push("stopping RpcSs was not refused".into());
    }
    if running("RpcSs").ok().flatten() != Some(true) {
        f.push("RpcSs is not running".into());
    }
    outcome(id, true, seen, f)
}

/// Weekly cleanup: the user task is created with the idle and weekly settings and removed
/// again; elevated, the System task runs its own copy in Program Files, and turning it off
/// removes both. The scheduled run cleans only the safe categories and records what it freed.
fn maintenance_check(elevated: bool) -> Outcome {
    use crate::maintenance as mt;
    let id = "tools.maintenance";
    let mut f = Vec::new();
    let mut seen = Vec::new();
    // The Sandbox runs this as Local System, which has no signed-in session for the user task;
    // the Windows 10 VM runs it as a real user and checks that part.
    let as_system = rwm_win::pipe::current_user_sid().is_ok_and(|s| s == "S-1-5-18");
    if as_system {
        seen.push("user task: skipped, running as Local System".into());
    } else {
        match mt::enable_user() {
            Ok(()) => match rwm_win::tasks::run_info(mt::USER_TASK) {
                Ok(Some(i)) => {
                    seen.push(format!("user task: {i:?}"));
                    if !i.enabled || i.next_run.is_none() {
                        f.push(format!("user task not scheduled: {i:?}"));
                    }
                }
                other => f.push(format!("user task not found after turning it on: {other:?}")),
            },
            Err(e) => f.push(format!("turn on: {e}")),
        }
    }
    let r = mt::run(false);
    seen.push(format!("scheduled run freed {} bytes in {} files", r.bytes, r.files));
    if mt::last_run().is_none_or(|l| l.bytes != r.bytes) {
        f.push("the scheduled run was not recorded".into());
    }
    if elevated {
        match mt::enable_system() {
            Ok(()) => {
                if !mt::system_exe().is_file() {
                    f.push("the System task's copy of the app is missing".into());
                }
                let exe = mt::system_exe().to_string_lossy().to_lowercase();
                match rwm_win::tasks::list() {
                    Ok(all) => match all.iter().find(|t| t.name == mt::SYSTEM_TASK) {
                        Some(t) if t.command.to_lowercase().contains(&exe) => seen.push(format!("system task runs {}", t.command)),
                        Some(t) => f.push(format!("the System task runs {}", t.command)),
                        None => f.push("the System task is not listed".into()),
                    },
                    Err(e) => f.push(format!("list tasks: {e}")),
                }
            }
            Err(e) => f.push(format!("turn on Windows files: {e}")),
        }
        if let Err(e) = mt::disable_system() {
            f.push(format!("turn off Windows files: {e}"));
        }
        if mt::system_dir().exists() || rwm_win::tasks::run_info(mt::SYSTEM_TASK).ok().flatten().is_some() {
            f.push("the System task or its copy is still there".into());
        }
    }
    if !as_system {
        if let Err(e) = mt::disable_user() {
            f.push(format!("turn off: {e}"));
        }
        if rwm_win::tasks::run_info(mt::USER_TASK).ok().flatten().is_some() {
            f.push("the user task is still there after turning it off".into());
        }
    }
    outcome(id, elevated, seen, f)
}

/// Disk health and boot time: every disk is read with a health status; elevated, the counters
/// and the boot log are read too (the Sandbox's virtual disk may report no counters, and a
/// fresh Sandbox has no boot timed yet, so those are recorded, not required).
fn health_check(elevated: bool) -> Outcome {
    let id = "tools.health";
    let mut f = Vec::new();
    let mut seen = Vec::new();
    match rwm_win::health::disks() {
        // The Sandbox's virtual disk is not a storage-subsystem disk: the list is empty there,
        // and the page says so. The counters and the boot log are still read below.
        Ok(d) if d.is_empty() && in_sandbox() => seen.push("no physical disks listed (Sandbox virtual disk)".into()),
        Ok(d) if d.is_empty() => f.push("no disks listed".into()),
        Ok(d) => {
            for disk in &d {
                seen.push(format!("disk {} {} {:?} {} {} bytes {:?}", disk.id, disk.name, disk.media, disk.bus, disk.size, disk.health));
                if disk.size == 0 || disk.id.is_empty() {
                    f.push(format!("incomplete disk: {disk:?}"));
                }
            }
        }
        Err(e) => f.push(format!("disks: {e}")),
    }
    if elevated {
        match rwm_win::health::counters() {
            Ok(c) => seen.push(format!("counters: {c:?}")),
            Err(e) => f.push(format!("counters: {e}")),
        }
        match rwm_win::health::boots(20) {
            Ok((b, s)) => seen.push(format!("{} boots timed, {} slowdowns; latest {:?}", b.len(), s.len(), b.first())),
            Err(e) => f.push(format!("boot log: {e}")),
        }
    }
    outcome(id, elevated, seen, f)
}

/// Devices and drivers: the devices Device Manager shows are listed with an ID and a class; a
/// processor is among them; each problem code has words; the page reads them. In the Sandbox,
/// with administrator rights, a harmless device (a print queue or software device) is turned off
/// through the journal, shows code 22 with "Turn on", and undoing the session turns it on again.
fn devices_check(e: &Engine, ex: &mut Router, elevated: bool) -> Outcome {
    use rwm_core::devices::{explain, old_drivers, problems, today};
    let id = "tools.devices";
    let mut f = Vec::new();
    let mut seen = Vec::new();
    match rwm_win::devices::devices() {
        Ok(d) => {
            let problem = problems(&d);
            let old = old_drivers(&d, today());
            seen.push(format!("{} devices, {} with a problem, {} old drivers", d.len(), problem.len(), old.len()));
            for x in &problem {
                seen.push(format!("problem {}: {} [{}] {}", x.problem, x.name, x.class, explain(x.problem).0.1));
            }
            for x in &old {
                seen.push(format!("old driver: {} [{}] {:?}", x.name, x.class, x.driver));
            }
            if d.len() < 5 {
                f.push(format!("only {} devices listed", d.len()));
            }
            if !d.iter().any(|x| x.class.eq_ignore_ascii_case("Processor")) {
                f.push("no processor listed".into());
            }
            if let Some(x) = d.iter().find(|x| x.id.is_empty()) {
                f.push(format!("incomplete device: {x:?}"));
            }
            if elevated && in_sandbox() {
                device_round_trip(e, ex, &d, &mut seen, &mut f);
            }
            let page = crate::devices::DevicesPage { list: Some(Ok(d)), ..Default::default() };
            let (head, _, tone) = page.summary();
            let rows: Vec<String> = page.problem_rows().iter().map(|r| format!("{} ({})", r.name, r.detail)).collect();
            seen.push(format!("page: {head} (tone {tone}), {} kinds; rows {rows:?}", page.kind_rows().len()));
            if head.is_empty() || tone == 0 {
                f.push("the page has no summary".into());
            }
        }
        Err(e) => f.push(format!("devices: {e}")),
    }
    outcome(id, elevated && in_sandbox(), seen, f)
}

fn device_round_trip(e: &Engine, ex: &mut Router, all: &[rwm_core::devices::Device], seen: &mut Vec<String>, f: &mut Vec<String>) {
    use rwm_core::devices::DISABLED;
    use rwm_win::devices::{devices, enabled};
    let Some(dev) = ["PrintQueue", "SoftwareDevice"]
        .iter()
        .find_map(|c| all.iter().find(|d| d.class.eq_ignore_ascii_case(c) && d.problem == 0 && rwm_core::policy::valid_device_id(&d.id)))
    else {
        seen.push("no print queue or software device to turn off and on".into());
        return;
    };
    let target = rwm_core::policy::device_enabled_target(&dev.id);
    let off = rwm_core::journal::Change { tweak: "devices.turn-on".into(), target, before: None, after: Some(RegData::Dword(0)) };
    let Some(session) = apply_or_fail(e, ex, "verify: turn a device off", vec![off], f) else { return };
    let state = enabled(&dev.id).ok().flatten();
    let row = devices().ok().and_then(|l| l.into_iter().find(|d| d.id == dev.id)).map(|d| d.problem);
    seen.push(format!("{} [{}] off: enabled {state:?}, code {row:?}", dev.name, dev.class));
    if state != Some(false) || row != Some(DISABLED) {
        f.push(format!("{} did not turn off (enabled {state:?}, code {row:?})", dev.id));
    }
    match e.undo(ex, &session) {
        Ok(_) => {
            let back = enabled(&dev.id).ok().flatten();
            seen.push(format!("after undo: enabled {back:?}"));
            if back != Some(true) {
                f.push(format!("{} did not turn on again", dev.id));
            }
        }
        Err(err) => f.push(format!("undo: {err}")),
    }
}

/// Folder lock on a folder made for the test: a plain lock stops reading, listing and adding,
/// even by full path, and opening gives back the same permissions; a strong lock makes
/// Administrators the owner and gives the owner back; a locked folder that was renamed is
/// found again; the rules refuse system folders; the PIN and the right-click command work.
fn lock_check(elevated: bool) -> Outcome {
    use rwm_win::folderlock as fl;
    let id = "tools.lock";
    let mut f: Vec<String> = Vec::new();
    let mut seen = Vec::new();
    let perms = |p: &std::path::Path| fl::sddl(p).map(|s| s.replace("D:AI(", "D:(").replace("D:PAI(", "D:P(")).unwrap_or_default();
    let base = std::path::PathBuf::from(format!(r"C:\RwmVerifyLock-{}", std::process::id()));
    let dir = base.join("Private");
    let note = dir.join("inner").join("note.txt");
    let _ = std::fs::create_dir_all(dir.join("inner"));
    let _ = std::fs::write(&note, b"private");
    let before = (perms(&dir), perms(&note));

    match fl::lock(&dir, false, true) {
        Err(e) => f.push(format!("plain lock: {e}")),
        Ok(done) => {
            if std::fs::read_dir(&dir).is_ok() {
                f.push("a locked folder still lists".into());
            }
            if std::fs::read(&note).is_ok() {
                f.push("a file in a locked folder still opens by its full path".into());
            }
            if std::fs::write(dir.join("new.txt"), b"x").is_ok() {
                f.push("a file can be added to a locked folder".into());
            }
            if !fl::is_locked(&dir).unwrap_or(false) {
                f.push("the lock entry isn't there".into());
            }
            // renamed while locked: found again by its place on the disk
            let moved = base.join("Moved");
            let target = match std::fs::rename(&dir, &moved) {
                Ok(()) => match fl::locate(done.volume, done.file_id) {
                    Some(p) if rwm_core::lock::norm(&p.to_string_lossy()) == rwm_core::lock::norm(&moved.to_string_lossy()) => {
                        seen.push("renamed while locked: found again".into());
                        moved.clone()
                    }
                    other => {
                        f.push(format!("renamed while locked: found {other:?}"));
                        moved.clone()
                    }
                },
                Err(e) => {
                    seen.push(format!("rename refused while locked ({e})"));
                    dir.clone()
                }
            };
            match fl::unlock(&target, rwm_core::lock::Kind::Folder, None, Some(done.attributes)) {
                Err(e) => f.push(format!("open: {e}")),
                Ok(()) => {
                    if std::fs::read(target.join("inner").join("note.txt")).ok().as_deref() != Some(b"private".as_slice()) {
                        f.push("the file inside doesn't read after opening".into());
                    }
                    if (perms(&target), perms(&target.join("inner").join("note.txt"))) != before {
                        f.push(format!("permissions differ after opening: {:?} -> {:?}", before, (perms(&target), perms(&target.join("inner").join("note.txt")))));
                    }
                    if fl::attributes(&target).ok() != Some(done.attributes) {
                        f.push("the attributes weren't put back".into());
                    }
                }
            }
            if target != dir {
                let _ = std::fs::rename(&target, &dir);
            }
        }
    }

    if elevated {
        let owner = fl::owner(&dir).unwrap_or_default();
        match fl::lock(&dir, true, false) {
            Err(e) => f.push(format!("strong lock: {e}")),
            Ok(done) => {
                let now = fl::owner(&dir).unwrap_or_default();
                if now != rwm_core::lock::ADMINS {
                    f.push(format!("strong lock: the owner is {now}"));
                }
                if done.owner.as_deref() != Some(owner.as_str()) {
                    f.push(format!("strong lock kept {:?} as the owner before, not {owner}", done.owner));
                }
                match fl::unlock(&dir, rwm_core::lock::Kind::Folder, done.owner.as_deref(), None) {
                    Err(e) => f.push(format!("strong open: {e}")),
                    Ok(()) => {
                        if fl::owner(&dir).unwrap_or_default() != owner {
                            f.push("strong open: the owner wasn't put back".into());
                        }
                        if perms(&dir) != before.0 {
                            f.push("strong open: permissions differ".into());
                        }
                    }
                }
                seen.push(format!("strong lock: owner {owner} -> {now} -> back"));
            }
        }
    }

    let s = rwm_core::lock::State::default();
    let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    for refused in [windir.as_str(), r"C:\", r"C:\Program Files"] {
        if crate::pinlock::why_not(&s, std::path::Path::new(refused)).is_none() {
            f.push(format!("{refused} may be locked"));
        }
    }
    if let Some(why) = crate::pinlock::why_not(&s, &dir) {
        f.push(format!("{} is refused: {why}", dir.display()));
    }
    match fl::new_pin("4821") {
        Ok(pin) if fl::pin_matches("4821", &pin).unwrap_or(false) && !fl::pin_matches("1284", &pin).unwrap_or(true) => {}
        other => f.push(format!("PIN: {other:?}")),
    }
    let had_menu = fl::has_menu();
    if let Ok(exe) = std::env::current_exe() {
        match fl::add_menu(&exe, "Lock or open with PIN") {
            Ok(()) if fl::has_menu() => {}
            other => f.push(format!("right-click command: {other:?}")),
        }
        if !had_menu {
            fl::remove_menu();
            if fl::has_menu() {
                f.push("the right-click command wasn't removed".into());
            }
        }
    }
    let _ = std::fs::remove_dir_all(&base);
    drive_lock_check(elevated, &mut seen, &mut f);
    outcome(id, false, seen, f)
}

/// Drive lock: a letter no drive uses is locked and opened again (this account's Explorer
/// policies, put back exactly), the Windows drive is refused, and BitLocker's lock answers for a
/// drive that isn't there without locking anything.
fn drive_lock_check(elevated: bool, seen: &mut Vec<String>, f: &mut Vec<String>) {
    use rwm_win::protect::{drive_policy, drives, system_letter};
    let sys = system_letter();
    if crate::pinlock::lock_drive(sys, "").is_ok() {
        f.push(format!("the Windows drive {sys}: was locked"));
        let _ = crate::pinlock::open_drive(sys);
    }
    let Some(free) = ('L'..='Y').rev().find(|l| drives().iter().all(|d| d.letter != *l)) else {
        seen.push("drive lock: no free letter to try".into());
        return;
    };
    let before = drive_policy(rwm_core::Hive::CurrentUser);
    let b = rwm_core::lock::drive_bit(free);
    match crate::pinlock::lock_drive(free, "Verify") {
        Err(e) => f.push(format!("drive lock {free}: {e}")),
        Ok(()) => {
            let locked = drive_policy(rwm_core::Hive::CurrentUser);
            if locked.0 & b == 0 || locked.1 & b == 0 {
                f.push(format!("drive lock {free}: policies are {locked:?}"));
            }
            let s = crate::pinlock::load();
            if !crate::pinlock::drive_locked(&s, locked, free) {
                f.push(format!("drive lock {free}: not listed as locked"));
            }
            if let Err(e) = crate::pinlock::open_drive(free) {
                f.push(format!("drive open {free}: {e}"));
            }
            let after = drive_policy(rwm_core::Hive::CurrentUser);
            if after != before {
                f.push(format!("drive open {free}: policies {before:?} -> {after:?}"));
            }
            if crate::pinlock::load().drive(free).is_some() {
                f.push(format!("drive open {free}: still listed"));
            }
            seen.push(format!("drive lock {free}: {before:?} -> {locked:?} -> {after:?}"));
        }
    }
    seen.push(format!("BitLocker on {sys}: {:?}", rwm_win::bitlocker::protection(sys)));
    if elevated {
        match rwm_win::bitlocker::lock(free, false) {
            Ok(rwm_win::bitlocker::LOCK_NOT_FOUND) => seen.push(format!("BitLocker lock {free}: no such volume")),
            Ok(code) => f.push(format!("BitLocker lock {free}: code {code:#x}")),
            // Windows editions without BitLocker have no such WMI namespace
            Err(e) => seen.push(format!("BitLocker lock {free}: {e}")),
        }
    }
}

/// Security check: the read-only probes answer, and every row it builds is complete. The hidden
/// tweaks its fixes stage are cycled with the rest of the catalog.
fn checkup_check(e: &Engine, ex: &mut Router) -> Outcome {
    use crate::checkup::Fix;
    let id = "tools.checkup";
    let mut f = Vec::new();
    let p = rwm_win::posture::probe();
    let mut seen = vec![format!(
        "antivirus {:?} ({} registered), firewall {:?}, updates {:?}, uac {:?}, secure boot {:?}",
        p.antivirus,
        p.antivirus_products.len(),
        p.firewall,
        p.auto_update,
        p.uac,
        p.secure_boot
    )];
    if p.guest_enabled.is_none() {
        f.push("the account list could not be read".into());
    }
    let states: std::collections::HashMap<String, State> = e
        .catalog
        .tweaks
        .iter()
        .filter_map(|t| Some((t.id.clone(), e.state(ex, &t.id).ok()?)))
        .collect();
    let state = |t: &str| states.get(t).copied();
    let list = crate::checkup::checks(&p, &state);
    let mut keys: Vec<_> = list.iter().map(|c| c.key).collect();
    keys.sort();
    keys.dedup();
    if keys.len() != list.len() {
        f.push("two rows share a key".into());
    }
    for c in &list {
        if c.detail.is_empty() {
            f.push(format!("{}: no detail", c.key));
        }
        if let Fix::Stage(ids) = &c.fix {
            for (t, _) in ids {
                if e.catalog.get(t).is_none() {
                    f.push(format!("{}: {t} is not in the catalog", c.key));
                }
            }
        }
    }
    seen.push(format!(
        "{} rows, {:?}",
        list.len(),
        list.iter().map(|c| (c.key, c.status)).collect::<Vec<_>>()
    ));
    outcome(id, false, seen, f)
}

/// Repairs: the quick ones run for real (the DNS cache, an online disk scan through the helper,
/// the icon cache with an Explorer restart), and a restore point is asked for. The long ones
/// (SFC, DISM) take too long for this run; their parsing is covered by unit tests.
fn repair_check(ex: &mut Router) -> Outcome {
    use rwm_core::repair::{Repair, RestorePoint, Verdict};
    let id = "tools.repair";
    let mut f = Vec::new();
    let mut seen = Vec::new();
    match ex.repair(Repair::FlushDns, &mut |_| {}) {
        Ok(o) if o.verdict == Verdict::Done => seen.push("dns: done".to_string()),
        Ok(o) => f.push(format!("dns: unexpected {o:?}")),
        Err(e) => f.push(format!("dns: {e}")),
    }
    let mut percents = Vec::new();
    match ex.repair(Repair::DiskScan, &mut |p| percents.push(p)) {
        Ok(o) if matches!(o.verdict, Verdict::Healthy | Verdict::Fixed) => seen.push(format!(
            "chkdsk: {:?}, {} progress reports, last {:?}",
            o.verdict,
            percents.len(),
            percents.last()
        )),
        Ok(o) => f.push(format!("chkdsk: {o:?}")),
        Err(e) => f.push(format!("chkdsk: {e}")),
    }
    if percents.windows(2).any(|w| w[1] < w[0]) {
        f.push(format!("chkdsk progress went back: {percents:?}"));
    }
    // The icon cache needs a desktop: this run may be a service account in session 0,
    // where no File Explorer runs and no user token can be borrowed.
    let shells_here = || {
        let list = rwm_win::procs::list().unwrap_or_default();
        let session = list
            .iter()
            .find(|p| p.pid == std::process::id())
            .map(|p| p.session);
        list.iter()
            .filter(|p| Some(p.session) == session && p.name.eq_ignore_ascii_case("explorer.exe"))
            .count()
    };
    if shells_here() == 0 {
        seen.push("icons: skipped, no File Explorer in this session".into());
    } else {
        match ex.repair(Repair::IconCache, &mut |_| {}) {
            Ok(o) => seen.push(format!("icons: {:?}, {} files", o.verdict, o.detail)),
            Err(e) => f.push(format!("icons: {e}")),
        }
        // the shell must be back either way
        std::thread::sleep(std::time::Duration::from_secs(2));
        if shells_here() == 0 {
            f.push("File Explorer is not running after the icon cache rebuild".into());
        }
    }
    match ex.restore_point("Rust Windows Manager verify") {
        Ok(RestorePoint::Made) => seen.push("restore point: made".into()),
        Ok(RestorePoint::ProtectionOff) => {
            seen.push("restore point: System Protection is off".into())
        }
        // The Sandbox has no volume shadow copies to keep a point in.
        Ok(RestorePoint::Failed(code)) if in_sandbox() => {
            seen.push(format!("restore point: failed with {code} (Sandbox)"))
        }
        Ok(RestorePoint::Failed(code)) => f.push(format!("restore point: failed with {code}")),
        Err(e) => f.push(format!("restore point: {e}")),
    }
    outcome(id, true, seen, f)
}

fn tool_checks(e: &Engine, ex: &mut Router, elevated: bool) -> Vec<Outcome> {
    use rwm_core::policy::StartupSource as S;
    let mut out = read_only_checks();
    for source in [
        S::UserRun,
        S::UserFolder,
        S::MachineRun,
        S::MachineRun32,
        S::CommonFolder,
    ] {
        if source.for_all_users() && !elevated {
            continue;
        }
        out.push(startup_cycle(e, ex, source));
    }
    if elevated {
        out.push(service_cycle(e, ex));
        out.push(task_cycle(e, ex));
        out.push(events_check());
        out.push(disk_check());
        out.push(clean_check(ex));
        out.push(dupes_check());
        out.push(apps_check());
        out.push(store_check());
        out.push(winsxs_check(ex));
        out.push(repair_check(ex));
        out.push(menu_check(e, ex));
        out.push(packaged_menu_check(e, ex));
        out.push(menu_files_check(e, ex));
        out.push(new_menu_check(e, ex));
        out.push(start_menu_check(e, ex));
        out.push(run_commands_check(e, ex));
        out.push(net_dns_check(e, ex));
        out.push(net_hosts_check(e, ex));
        out.push(prot_block_check(e, ex));
        out.push(prot_pages_check(e, ex));
        out.push(profiles_check(e, ex));
        out.push(modes_check(e, ex));
    }
    out.push(checkup_check(e, ex));
    out.push(scan_check(e, ex));
    out.push(maintenance_check(elevated));
    out.push(health_check(elevated));
    out.push(devices_check(e, ex, elevated));
    out.push(lock_check(elevated));
    out.push(net_wifi_check());
    out.push(net_connections_check());
    out.push(prot_drives_check(e, ex));
    out.push(prot_traces_check());
    out.push(prot_lockers_check());
    out.push(install_check());
    if elevated {
        // Last: it replaces this very exe.
        out.push(update_check(ex));
    }
    out
}

pub fn run(args: &[String]) -> Result<(), String> {
    let mut report_path = None;
    let mut allow_real = false;
    let mut ids = Vec::new();
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--report" => {
                report_path = Some(it.next().ok_or("--report needs a file path")?.clone())
            }
            "--allow-real-machine" => allow_real = true,
            "--tweaks-only" => {}
            other => ids.push(other.to_string()),
        }
    }
    if !in_sandbox() && !allow_real {
        return Err(
            "verify changes and restores real settings; run it inside Windows Sandbox \
                    (tools/sandbox/verify.ps1), or pass --allow-real-machine"
                .into(),
        );
    }

    // A scratch journal, so test sessions never reach the user's history.
    let dir = std::env::temp_dir().join(format!("rwm-verify-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let e = Engine::new(
        Catalog::builtin(),
        Journal::open(&dir).map_err(|e| e.to_string())?,
    );
    let elevated = rwm_win::process::is_elevated();
    let mut router = Router::new();

    let ids: Vec<String> = if ids.is_empty() {
        e.catalog.tweaks.iter().map(|t| t.id.clone()).collect()
    } else {
        ids
    };
    let mut results = Vec::new();
    for id in &ids {
        if e.catalog.get(id).is_none() {
            return Err(format!("unknown tweak {id}"));
        }
        let t = e.catalog.get(id).unwrap();
        let o = if t.needs_admin() && !elevated {
            Outcome {
                id: id.clone(),
                needs_admin: true,
                initial: e.state(&mut router, id).map(name).unwrap_or("error"),
                initial_values: Vec::new(),
                passed: false,
                failures: vec![
                    "skipped: needs administrator rights and this run is not elevated".into(),
                ],
            }
        } else {
            cycle(&e, &mut router, id)
        };
        println!(
            "{:<4} {:<34} start={:<8} {}",
            if o.passed { "PASS" } else { "FAIL" },
            o.id,
            o.initial,
            o.failures.join("; ")
        );
        results.push(o);
    }
    if !args.iter().any(|a| a == "--tweaks-only") {
        for o in tool_checks(&e, &mut router, elevated) {
            let tag = if o.initial == "skipped" {
                "SKIP"
            } else if o.passed {
                "PASS"
            } else {
                "FAIL"
            };
            let note = if o.passed {
                o.initial_values.join("; ")
            } else {
                o.failures.join("; ")
            };
            println!("{tag:<4} {:<34} {note}", o.id);
            results.push(o);
        }
    }
    let _ = std::fs::remove_dir_all(&dir);

    let os = rwm_win::system::os_info();
    let skipped = results.iter().filter(|o| o.initial == "skipped").count();
    let passed = results.iter().filter(|o| o.passed).count() - skipped;
    let report = Report {
        windows: os.product,
        build: os.build,
        user: std::env::var("USERNAME").unwrap_or_default(),
        elevated,
        tweaks: results.len(),
        passed,
        skipped,
        failed: results.len() - passed - skipped,
        defaults_differ: results
            .iter()
            .filter(|o| o.initial != "default" && o.initial != "skipped")
            .count(),
        results,
    };
    println!(
        "{} of {} passed, {} skipped; {} start somewhere other than the Windows default",
        report.passed, report.tweaks, report.skipped, report.defaults_differ
    );
    if let Some(p) = report_path {
        let json = serde_json::to_string_pretty(&report).map_err(|e| e.to_string())?;
        std::fs::write(&p, json).map_err(|e| format!("{p}: {e}"))?;
    }
    if report.failed > 0 {
        Err(format!("{} tweak(s) failed", report.failed))
    } else {
        Ok(())
    }
}
