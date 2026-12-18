//! Command-line interface (English output: consoles do not lay out Arabic correctly).

use crate::router::Router;
use rwm_core::journal::Journal;
use rwm_core::reg::show;
use rwm_tweaks::{Catalog, Engine, Executor, State};
use std::process::ExitCode;

fn attach_console() {
    use windows::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    unsafe {
        let has_stdout =
            GetStdHandle(STD_OUTPUT_HANDLE).is_ok_and(|h| !h.is_invalid() && !h.0.is_null());
        if !has_stdout {
            let _ = AttachConsole(ATTACH_PARENT_PROCESS);
        }
    }
}

const HELP: &str = "\
usage: rwm <command>
  list                     show every tweak and its current state
  apply <id>...            turn tweaks on (one administrator prompt if needed)
  revert <id>...           set tweaks back to the Windows default
  history                  list journal sessions, newest first
  undo [session-id]        undo a session (default: the newest one)
  system                   processor, memory, disks, graphics and firmware
  processes                running processes, largest memory use first
  startup                  programs that start with Windows
  startup-on|startup-off <name>   turn a startup program on or off (journaled)
  services [text]          services, optionally only those matching text
  service <name> <auto|delayed|manual|disabled>   change a start type (journaled)
  tasks [text]             scheduled tasks, optionally only those matching text
  task-on|task-off <path>  enable or disable a scheduled task (journaled)
  events [system|application] [days]   recent errors and warnings, grouped
  junk                     how much each junk category would free
  clean <category>...|default   delete junk (temp, browsers, ...; see `junk`)
  clean --scheduled [--system] the weekly cleanup the scheduled task runs (safe categories only)
  schedule [on|off] [--system] show, turn on or turn off the weekly cleanup task
  health [details]         disk health; `details` adds counters and boot times (administrator)
  devices [all]            devices with a problem and old drivers; `all` lists every device
  upgrades                 programs with a newer version (winget)
  upgrade-app <id>         update one program with winget (its installer may ask for permission)
  disk <folder>            largest folders and files under a folder
  dupes [folder]           duplicate files (default: your own folders)
  apps                     installed desktop programs
  store-apps               Microsoft Store apps of this user
  winsxs [cleanup]         component store report (cleanup removes superseded parts)
  menu [text]              right-click menu entries, grouped by program
  shell [winx|new|sendto|start|run]
                           Win+X, New and Send to menus, Start menu shortcuts, Run commands
  net [adapters|hosts|wifi|connections]
                           network adapters and DNS, HOSTS entries, saved Wi-Fi, connections
  protect [traces|blocked|drives|settings]   counts and states only (read-only)
  protect lockers <file or folder>            programs that keep it in use
  profile                  ready-made profiles and how much of each is on
  profile apply <id|file> [--dry-run]   turn on a profile's tweaks (journaled)
  profile export <file>    save every tweak that is on now, and what the other pages changed, as a file
  changed                  tweaks you turned on that something has changed back
  version                  this copy's version
  install [--no-desktop]   install for this user: Start menu, desktop and Settings > Apps
  uninstall                remove the installed copy (asks first; changes to Windows stay)
  update [check]           look for a newer signed release on apps.fsworx.com
  update install [--from <folder>]   download (or take from a folder), verify and install it
  update verify <folder>   check a release folder (latest.json, .sig and exe) before publishing
  selftest                 check the helper, its permission checks and undo
  verify [--report f] [id] full on/default/undo cycle per tweak (Windows Sandbox only)";

pub fn run(args: &[String]) -> ExitCode {
    attach_console();
    let r = match args[0].as_str() {
        "list" => list(),
        "apply" => change(&args[1..], true),
        "revert" => change(&args[1..], false),
        "history" => history(),
        "undo" => undo(args.get(1).map(String::as_str)),
        "system" => system(),
        "processes" => processes(),
        "startup" => startup(),
        "startup-on" => startup_set(args.get(1), true),
        "startup-off" => startup_set(args.get(1), false),
        "services" => services(args.get(1)),
        "service" => service_set(args.get(1), args.get(2)),
        "tasks" => tasks(args.get(1)),
        "task-on" => task_set(args.get(1), true),
        "task-off" => task_set(args.get(1), false),
        "events" => events(args.get(1), args.get(2)),
        "junk" => junk(),
        "clean" if args.iter().any(|a| a == "--scheduled") => {
            let r = crate::maintenance::run(args.iter().any(|a| a == "--system"));
            println!(
                "freed {} in {} files; {} files skipped (in use)",
                mb(r.bytes),
                r.files,
                r.skipped
            );
            Ok(())
        }
        "clean" => clean(&args[1..]),
        "upgrades" => upgrades(),
        "upgrade-app" => args.get(1).ok_or("name a package ID; see `upgrades`".to_string()).and_then(|id| rwm_win::winget::upgrade(id)),
        "health" => health(args.get(1).is_some_and(|a| a == "details")),
        "devices" => devices(args.get(1).is_some_and(|a| a == "all")),
        "schedule" => schedule(
            args.get(1).map(String::as_str),
            args.iter().any(|a| a == "--system"),
        ),
        "disk" => disk(args.get(1)),
        "dupes" => dupes(args.get(1)),
        "apps" => apps(),
        "store-apps" => store_apps(),
        "menu" => menu(args.get(1).map(String::as_str).unwrap_or("")),
        "shell" => shell(args.get(1).map(String::as_str).unwrap_or("")),
        "net" => net(args.get(1).map(String::as_str).unwrap_or("")),
        "profile" => profile(&args[1..]),
        "changed" => changed(),
        "version" | "--version" => {
            println!("Rust Windows Manager {}", crate::update::CURRENT);
            Ok(())
        }
        "update" => update(&args[1..]),
        "install" => crate::install::install(!args.iter().any(|a| a == "--no-desktop"))
            .map(|exe| println!("installed: {}", exe.display())),
        "uninstall" => return crate::install::uninstall(&args[1..]),
        "protect" => protect(
            args.get(1).map(String::as_str).unwrap_or(""),
            args.get(2).map(String::as_str),
        ),
        "winsxs" => winsxs(args.get(1).is_some_and(|a| a == "cleanup")),
        "selftest" => selftest(),
        "verify" => crate::verify::run(&args[1..]),
        _ => {
            println!("{HELP}");
            return ExitCode::from(if matches!(args[0].as_str(), "help" | "--help" | "-h") {
                0
            } else {
                2
            });
        }
    };
    match r {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}

fn engine() -> Result<Engine, String> {
    Ok(Engine::new(
        Catalog::builtin(),
        Journal::open(crate::journal_dir()).map_err(|e| e.to_string())?,
    ))
}

fn state_name(s: State) -> &'static str {
    match s {
        State::On => "on",
        State::Off => "default",
        State::Custom => "custom",
    }
}

fn list() -> Result<(), String> {
    let e = engine()?;
    let mut r = Router::new();
    for t in &e.catalog.tweaks {
        let s = e.state(&mut r, &t.id).map_err(|e| e.to_string())?;
        println!(
            "{:<34} {:<8} {:<6} {}",
            t.id,
            state_name(s),
            if t.needs_admin() { "admin" } else { "" },
            t.title.en
        );
    }
    Ok(())
}

fn change(ids: &[String], enable: bool) -> Result<(), String> {
    if ids.is_empty() {
        return Err("name at least one tweak id (see `rwm list`)".into());
    }
    let e = engine()?;
    let mut r = Router::new();
    let mut changes = Vec::new();
    for id in ids {
        changes.extend(
            e.plan(&mut r, id, enable)
                .map_err(|e| e.to_string())?
                .changes,
        );
    }
    if changes.is_empty() {
        println!("nothing to change");
        return Ok(());
    }
    for c in &changes {
        println!(
            "{}: {}  {} -> {}",
            c.tweak,
            c.target,
            show(&c.before),
            show(&c.after)
        );
    }
    let label = format!(
        "{} {}",
        if enable { "apply" } else { "revert" },
        ids.join(", ")
    );
    let s = e
        .apply(&mut r, &label, changes)
        .map_err(|e| e.to_string())?;
    println!("done: {} change(s), session {}", s.changes.len(), s.id);
    Ok(())
}

fn profile(args: &[String]) -> Result<(), String> {
    use rwm_tweaks::ProfileFile;
    let e = engine()?;
    let mut r = Router::new();
    let builtin = rwm_tweaks::profile::builtin();
    match args.first().map(String::as_str) {
        None | Some("list") => {
            for p in &builtin {
                let (wanted, _) = ProfileFile::from(p).resolve(&e.catalog);
                let done = wanted
                    .iter()
                    .filter(|(id, on)| {
                        e.state(&mut r, id).ok() == Some(if *on { State::On } else { State::Off })
                    })
                    .count();
                println!(
                    "{:<12} {:>2}/{:<2} on   {}",
                    p.id,
                    done,
                    wanted.len(),
                    p.title.en
                );
            }
            Ok(())
        }
        Some("apply") => {
            let which = args
                .get(1)
                .ok_or("usage: rwm profile apply <id|file> [--dry-run]")?;
            let dry = args.iter().any(|a| a == "--dry-run");
            let file = match builtin.iter().find(|p| p.id == *which) {
                Some(p) => ProfileFile::from(p),
                None => ProfileFile::parse(
                    &std::fs::read_to_string(which).map_err(|e| format!("{which}: {e}"))?,
                )?,
            };
            let (wanted, unknown) = file.resolve(&e.catalog);
            for id in &unknown {
                println!("skipped (not in this version's catalog): {id}");
            }
            let mut changes = Vec::new();
            for (id, on) in &wanted {
                changes.extend(e.plan(&mut r, id, *on).map_err(|e| e.to_string())?.changes);
            }
            // the file's other pages: staged through each page's checks, then planned the same way
            if file.extras() > 0 {
                let (mut tools, mut protect, mut network, mut modes) = (crate::tools::Tools::new(), crate::protect::Protect::new(), crate::network::Network::new(), crate::modes::Modes::load());
                let mut pages = crate::setupfile::Pages { tools: &mut tools, protect: &mut protect, network: &mut network, modes: &mut modes };
                let loaded = crate::setupfile::load(&file, false, false, false);
                let (plans, weekly_on, error) = crate::setupfile::take(loaded, &mut pages);
                if let Some(err) = error {
                    println!("services couldn't be read: {err}");
                }
                // a dry run saves nothing, not even the modes' choices
                let report = crate::setupfile::stage(&file, &mut pages, &plans, weekly_on, !dry);
                for name in &report.skipped {
                    println!("skipped (not on this PC, or refused): {name}");
                }
                for note in &report.notes {
                    println!("{note}");
                }
                changes.extend(tools.changes(&mut r)?);
                changes.extend(protect.changes(&mut |t| rwm_tweaks::Executor::read(&mut r, t))?);
                changes.extend(network.changes(&mut |t| rwm_tweaks::Executor::read(&mut r, t))?);
            }
            for c in &changes {
                println!(
                    "{}: {}  {} -> {}",
                    c.tweak,
                    c.target,
                    show(&c.before),
                    show(&c.after)
                );
            }
            if changes.is_empty() {
                println!("nothing to change: every tweak of the profile is already set");
                return Ok(());
            }
            if dry {
                println!("dry run: {} change(s), nothing written", changes.len());
                return Ok(());
            }
            let label = lf!(
                "ملف التعريف «{}»",
                "Profile “{}”",
                if file.title.is_empty() {
                    which.as_str()
                } else {
                    file.title.as_str()
                }
            );
            let s = e
                .apply(&mut r, &label, changes)
                .map_err(|e| e.to_string())?;
            if s.changes.iter().any(|c| c.target.key.eq_ignore_ascii_case(rwm_core::policy::EXPLORER_POLICIES)) {
                rwm_win::protect::notify_policy_change();
            }
            println!("done: {} change(s), session {}", s.changes.len(), s.id);
            Ok(())
        }
        Some("export") => {
            let path = args.get(1).ok_or("usage: rwm profile export <file>")?;
            let mut on = Vec::new();
            for t in e.catalog.tweaks.iter().filter(|t| t.listed()) {
                if e.state(&mut r, &t.id).map_err(|e| e.to_string())? == State::On {
                    on.push(t.id.clone());
                }
            }
            let mut f = ProfileFile {
                format: rwm_tweaks::profile::FORMAT,
                on,
                ..Default::default()
            };
            crate::setupfile::gather(&mut f, &crate::modes::Modes::load().saved);
            std::fs::write(path, f.to_toml()).map_err(|e| format!("{path}: {e}"))?;
            println!("saved {} tweak(s) and {} other setting(s) to {path}", f.on.len(), f.extras());
            Ok(())
        }
        Some(other) => Err(format!("unknown profile command {other}")),
    }
}

fn update(args: &[String]) -> Result<(), String> {
    use crate::update;
    match args.first().map(String::as_str).unwrap_or("check") {
        "check" => {
            match update::check()? {
                Some(offer) => {
                    let m = &offer.manifest;
                    println!(
                        "version {} is available (this copy: {}), {} bytes, {}",
                        m.version,
                        update::CURRENT,
                        m.file.size,
                        m.date
                    );
                    println!("signature verified; run `rwm update install` to install it");
                }
                None => println!("up to date ({})", update::CURRENT),
            }
            Ok(())
        }
        "install" => {
            // --from <folder>: a release copied by hand (no network), checked the same way.
            let (offer, data) =
                if let Some(dir) = args.get(1).filter(|a| *a == "--from").and(args.get(2)) {
                    let (offer, data) = update::read_local(std::path::Path::new(dir))?;
                    if !rwm_core::update::is_newer(&offer.manifest.version, update::CURRENT) {
                        return Err(format!(
                            "{} is not newer than this copy ({})",
                            offer.manifest.version,
                            update::CURRENT
                        ));
                    }
                    (offer, data)
                } else {
                    let Some(offer) = update::check()? else {
                        println!("up to date ({})", update::CURRENT);
                        return Ok(());
                    };
                    println!("downloading {}...", offer.manifest.file.name);
                    let data = update::download(&offer, &mut |_, _| true)?;
                    (offer, data)
                };
            update::install(&offer, &data, &mut Router::new())?;
            println!(
                "installed {}; it starts the next time rwm.exe runs",
                offer.manifest.version
            );
            Ok(())
        }
        "verify" => {
            let dir = args.get(1).ok_or("usage: rwm update verify <folder>")?;
            let (offer, _) = update::read_local(std::path::Path::new(dir))?;
            let m = &offer.manifest;
            println!(
                "ok: {} {} ({} bytes, sha256 {}), signed with the pinned key",
                m.file.name, m.version, m.file.size, m.file.sha256
            );
            if !rwm_core::update::is_newer(&m.version, update::CURRENT) {
                println!(
                    "note: {} is not newer than this copy ({}), so this copy would not offer it",
                    m.version,
                    update::CURRENT
                );
            }
            Ok(())
        }
        other => Err(format!(
            "unknown update command {other:?} (check, install, verify <folder>)"
        )),
    }
}

fn changed() -> Result<(), String> {
    let e = engine()?;
    let list = e.reverted(&mut Router::new()).map_err(|e| e.to_string())?;
    if list.is_empty() {
        println!("every tweak you turned on is still on");
    }
    for c in list {
        println!("{:<36} turned on in session {}", c.tweak, c.session);
    }
    Ok(())
}

fn history() -> Result<(), String> {
    for s in engine()?.journal.list().map_err(|e| e.to_string())? {
        let status = if s.undone_by.is_some() {
            "undone"
        } else if s.undoes.is_some() {
            "undo"
        } else {
            ""
        };
        println!(
            "{}  {:>2} change(s)  {:<6}  {}",
            s.id,
            s.changes.len(),
            status,
            s.label
        );
    }
    Ok(())
}

fn undo(id: Option<&str>) -> Result<(), String> {
    let e = engine()?;
    let id = match id {
        Some(id) => id.to_string(),
        None => {
            e.journal
                .last_undoable()
                .map_err(|e| e.to_string())?
                .ok_or("nothing to undo")?
                .id
        }
    };
    let s = e.undo(&mut Router::new(), &id).map_err(|e| e.to_string())?;
    println!(
        "undone: restored {} value(s), session {}",
        s.changes.len(),
        s.id
    );
    Ok(())
}

// ---------------------------------------------------------------- system tools

fn gb(b: u64) -> String {
    format!("{:.1} GB", b as f64 / (1u64 << 30) as f64)
}

fn system() -> Result<(), String> {
    use rwm_win::hardware as hw;
    let os = rwm_win::system::os_info();
    println!(
        "windows    {} {} (build {})",
        os.product, os.version, os.build
    );
    let c = hw::cpu();
    println!(
        "processor  {} ({} cores, {} threads, {} MHz)",
        c.name, c.cores, c.threads, c.mhz
    );
    let m = hw::memory();
    println!(
        "memory     {} of {} in use",
        gb(m.total - m.available),
        gb(m.total)
    );
    for d in hw::disks() {
        println!(
            "disk       {} {:<12} {:<5} {} free of {}",
            d.letter,
            d.label,
            d.fs,
            gb(d.free),
            gb(d.total)
        );
    }
    for g in hw::gpus() {
        println!("graphics   {} ({})", g.name, gb(g.memory));
    }
    let f = hw::firmware();
    println!("device     {} {}", f.maker, f.model);
    println!("board      {}", f.board);
    println!("bios       {} {}", f.bios, f.bios_date);
    let up = hw::uptime_secs();
    println!(
        "uptime     {}d {}h {}m",
        up / 86400,
        up % 86400 / 3600,
        up % 3600 / 60
    );
    Ok(())
}

fn processes() -> Result<(), String> {
    let mut ps = rwm_win::procs::list().map_err(|e| e.to_string())?;
    ps.sort_by_key(|p| std::cmp::Reverse(p.memory));
    println!("{:>7}  {:>10}  {:>7}  name", "pid", "memory", "threads");
    for p in &ps {
        println!(
            "{:>7}  {:>7} MB  {:>7}  {}{}",
            p.pid,
            p.memory >> 20,
            p.threads,
            p.name,
            if rwm_win::procs::is_critical(&p.name, p.pid) {
                "  (critical)"
            } else {
                ""
            }
        );
    }
    println!("{} processes", ps.len());
    Ok(())
}

fn startup() -> Result<(), String> {
    for e in rwm_win::startup::list() {
        println!(
            "{:<4} {:<13} {:<32} {}{}",
            if e.enabled { "on" } else { "off" },
            format!("{:?}", e.source),
            e.name,
            e.command,
            if e.missing { "  (file missing)" } else { "" }
        );
    }
    Ok(())
}

fn apply_changes(label: &str, changes: Vec<rwm_core::journal::Change>) -> Result<(), String> {
    if changes.is_empty() {
        println!("nothing to change");
        return Ok(());
    }
    for c in &changes {
        println!("{}  {} -> {}", c.target, show(&c.before), show(&c.after));
    }
    let s = engine()?
        .apply(&mut Router::new(), label, changes)
        .map_err(|e| e.to_string())?;
    println!(
        "done: {} change(s), session {} (undo with `rwm undo`)",
        s.changes.len(),
        s.id
    );
    Ok(())
}

fn startup_set(name: Option<&String>, enable: bool) -> Result<(), String> {
    let name = name.ok_or("name a startup entry (see `rwm startup`)")?;
    let all = rwm_win::startup::list();
    let found: Vec<_> = all
        .iter()
        .filter(|e| e.name.eq_ignore_ascii_case(name))
        .collect();
    let e = match found.as_slice() {
        [e] => *e,
        [] => return Err(format!("no startup entry called {name}")),
        _ => {
            return Err(format!(
                "{name} is registered more than once; use the app to pick one"
            ));
        }
    };
    let label = format!(
        "{} {} at startup",
        if enable { "Start" } else { "Stop starting" },
        e.name
    );
    apply_changes(
        &label,
        crate::manage::startup_change(e, enable)
            .into_iter()
            .collect(),
    )
}

fn services(filter: Option<&String>) -> Result<(), String> {
    let f = filter.map(|s| s.to_lowercase()).unwrap_or_default();
    let mut r = Router::new();
    for s in rwm_win::services::list().map_err(|e| e.to_string())? {
        if !f.is_empty()
            && !s.name.to_lowercase().contains(&f)
            && !s.display.to_lowercase().contains(&f)
        {
            continue;
        }
        let (mode, _, _) = crate::manage::service_mode(&mut r, &s.name)?;
        let lock = if rwm_core::policy::is_protected_service(&s.name) {
            "  (essential)"
        } else if s.per_user {
            "  (per-user)"
        } else {
            ""
        };
        println!(
            "{:<30} {:<8} {:<11} {}{lock}",
            s.name,
            format!("{:?}", s.status).to_lowercase(),
            crate::manage::mode_en(mode),
            s.display
        );
    }
    Ok(())
}

fn service_set(name: Option<&String>, mode: Option<&String>) -> Result<(), String> {
    let (Some(name), Some(mode)) = (name, mode) else {
        return Err("usage: rwm service <name> <auto|delayed|manual|disabled>".into());
    };
    let want = crate::manage::parse_mode(mode)
        .ok_or("start type must be auto, delayed, manual or disabled")?;
    if rwm_core::policy::is_protected_service(name) {
        return Err(format!(
            "{name} is essential to Windows and cannot be changed"
        ));
    }
    let s = rwm_win::services::list()
        .map_err(|e| e.to_string())?
        .into_iter()
        .find(|s| s.name.eq_ignore_ascii_case(name))
        .ok_or_else(|| format!("no service called {name}"))?;
    if s.per_user {
        return Err(format!(
            "{} is a per-user service; Windows manages its start type",
            s.name
        ));
    }
    let changes = crate::manage::service_plan(&mut Router::new(), &s.name, want)?;
    apply_changes(
        &format!("Set {} to {}", s.display, crate::manage::mode_en(want)),
        changes,
    )
}

fn tasks(filter: Option<&String>) -> Result<(), String> {
    let f = filter.map(|s| s.to_lowercase()).unwrap_or_default();
    for t in rwm_win::tasks::list().map_err(|e| e.to_string())? {
        if !f.is_empty() && !t.path.to_lowercase().contains(&f) {
            continue;
        }
        let failed = rwm_win::tasks::result_is_failure(t.last_result);
        println!(
            "{:<4} {:<8} {}{}{}",
            if t.enabled { "on" } else { "off" },
            format!("{:?}", t.state).to_lowercase(),
            t.path,
            if failed {
                format!("  (last run failed 0x{:08X})", t.last_result)
            } else {
                String::new()
            },
            if rwm_core::policy::is_protected_task(&t.path) {
                "  (protected)"
            } else {
                ""
            }
        );
    }
    Ok(())
}

fn task_set(path: Option<&String>, on: bool) -> Result<(), String> {
    let path = path.ok_or("give the task path, e.g. \\Vendor\\Updater (see `rwm tasks`)")?;
    if rwm_core::policy::is_protected_task(path) {
        return Err(format!("{path} keeps Windows secure and cannot be changed"));
    }
    let changes = crate::manage::task_change(&mut Router::new(), path, on)?;
    apply_changes(
        &format!("{} task {path}", if on { "Enable" } else { "Disable" }),
        changes.into_iter().collect(),
    )
}

fn mb(b: u64) -> String {
    format!("{:.1} MB", b as f64 / 1048576.0)
}

fn junk() -> Result<(), String> {
    use rwm_core::junk::Junk;
    let machine: Vec<Junk> = Junk::ALL
        .into_iter()
        .filter(|k| k.for_all_users())
        .collect();
    let elevated = crate::router::Router::new()
        .measure_machine(&machine)
        .unwrap_or_default();
    for k in Junk::ALL {
        let s = elevated
            .iter()
            .find(|(j, _)| *j == k)
            .map(|(_, s)| s.clone())
            .unwrap_or_else(|| rwm_win::clean::measure(k));
        let mut note = String::new();
        if s.denied {
            note.push_str("  (needs administrator to read)");
        }
        if !s.busy.is_empty() {
            note.push_str(&format!("  (skipped, running: {})", s.busy.join(", ")));
        }
        println!(
            "{:<21} {:>11} {:>8} files{}{note}",
            k.id(),
            mb(s.bytes),
            s.files,
            if k.default_on() {
                ""
            } else {
                "  [not in default]"
            }
        );
    }
    Ok(())
}

fn clean(args: &[String]) -> Result<(), String> {
    use rwm_core::junk::Junk;
    let kinds: Vec<Junk> = if args.iter().any(|a| a == "default") {
        Junk::ALL.into_iter().filter(|k| k.default_on()).collect()
    } else {
        args.iter()
            .map(|a| Junk::from_id(a).ok_or(format!("unknown category {a}; run `rwm junk`")))
            .collect::<Result<_, _>>()?
    };
    if kinds.is_empty() {
        return Err("name the categories to clean, or `default`".into());
    }
    let r = crate::router::Router::new().clean(&kinds)?;
    println!(
        "freed {} in {} files; {} files skipped (in use)",
        mb(r.bytes),
        r.files,
        r.skipped
    );
    Ok(())
}

fn upgrades() -> Result<(), String> {
    let l = rwm_win::winget::upgrades().map_err(|e| e.to_string())?;
    for u in &l {
        println!("{:<40} {:<40} {} -> {}", u.name, u.id, u.version, u.available);
    }
    println!("{} updates", l.len());
    Ok(())
}

fn health(details: bool) -> Result<(), String> {
    let disks = rwm_win::health::disks().map_err(|e| e.to_string())?;
    let d = if details { Some(crate::router::Router::new().health()?) } else { None };
    for disk in &disks {
        let c = d.as_ref().and_then(|d| d.counters.iter().find(|(id, _)| *id == disk.id)).map(|(_, c)| c);
        println!("disk {}: {} ({:?}, {}, {}) health {:?} -> {:?}", disk.id, disk.name, disk.media, disk.bus, mb(disk.size), disk.health, rwm_core::health::assess(disk, c));
        if let Some(c) = c {
            println!("  {c:?}");
        }
    }
    if let Some(d) = d {
        for b in d.boots.iter().take(10) {
            println!("boot at {}: {:.1} s (desktop {:.1} s, settling {:.1} s)", b.at, b.total_ms as f64 / 1000.0, b.main_ms as f64 / 1000.0, b.post_ms as f64 / 1000.0);
        }
        for s in rwm_core::health::slowest(&d.slow, 10) {
            println!("slow: {:?} {} +{:.1} s", s.kind, s.name, s.extra_ms as f64 / 1000.0);
        }
    }
    Ok(())
}

fn devices(all: bool) -> Result<(), String> {
    use rwm_core::devices as d;
    let list = rwm_win::devices::devices().map_err(|e| e.to_string())?;
    let driver = |x: &d::Device| match &x.driver {
        Some(v) => format!("{} {} {:?}", v.provider, v.version, v.date),
        None => "no driver".into(),
    };
    if all {
        for x in &list {
            println!("{} [{} / {}] code {} {} {}", x.name, x.class, x.class_title, x.problem, driver(x), x.id);
        }
    }
    let today = d::today();
    let problems = d::problems(&list);
    let old = d::old_drivers(&list, today);
    for x in &problems {
        println!("problem {} ({:?}): {} [{}]", x.problem, d::severity(x.problem), x.name, x.class_title);
    }
    for x in &old {
        println!("old driver: {} [{}] {}", x.name, x.class_title, driver(x));
    }
    println!("{} devices, {} with a problem, {} old drivers", list.len(), problems.len(), old.len());
    Ok(())
}

fn schedule(what: Option<&str>, system: bool) -> Result<(), String> {
    use crate::maintenance as m;
    let e = |e: std::io::Error| e.to_string();
    match (what, system) {
        (Some("on"), false) => m::enable_user().map_err(e)?,
        (Some("off"), false) => m::disable_user().map_err(e)?,
        (Some("on"), true) => m::enable_system().map_err(e)?,
        (Some("off"), true) => m::disable_system().map_err(e)?,
        (None | Some("status"), _) => {}
        (Some(other), _) => return Err(format!("unknown choice {other}; use on or off")),
    }
    let st = m::status();
    match &st.user {
        Some(i) => println!(
            "weekly cleanup: on (enabled {}, next run {:?}, last run {:?}, result 0x{:08X})",
            i.enabled, i.next_run, i.last_run, i.last_result
        ),
        None => println!("weekly cleanup: off"),
    }
    println!(
        "Windows files too: {}",
        if st.system { "on" } else { "off" }
    );
    if let Some(l) = st.last {
        println!(
            "last cleanup: {} freed in {} files at {}",
            mb(l.bytes),
            l.files,
            l.at
        );
    }
    Ok(())
}

fn disk(path: Option<&String>) -> Result<(), String> {
    let root = std::path::PathBuf::from(path.map(String::as_str).unwrap_or(r"C:\"));
    let t = rwm_win::diskscan::scan(&root, &Default::default()).map_err(|e| e.to_string())?;
    let r = &t.dirs[0];
    println!(
        "{}: {} in {} files, {} folders, {} not readable, {:.2} s",
        root.display(),
        mb(r.bytes),
        r.files,
        t.dirs.len(),
        t.denied,
        t.took.as_secs_f64()
    );
    let mut top: Vec<u32> = t.children(0).collect();
    top.sort_by_key(|&c| std::cmp::Reverse(t.dirs[c as usize].bytes));
    for c in top.into_iter().take(15) {
        println!(
            "  {:>11}  {}",
            mb(t.dirs[c as usize].bytes),
            t.dirs[c as usize].name
        );
    }
    println!("largest files:");
    for (d, name, size) in t.largest.iter().take(10) {
        println!(
            "  {:>11}  {}",
            mb(*size),
            t.path(*d).join(&**name).display()
        );
    }
    Ok(())
}

fn dupes(folder: Option<&String>) -> Result<(), String> {
    let roots = match folder {
        Some(f) => vec![std::path::PathBuf::from(f)],
        None => rwm_win::dupes::user_folders(),
    };
    let start = std::time::Instant::now();
    let p = rwm_win::dupes::Progress::default();
    let groups = rwm_win::dupes::find(&roots, 1 << 20, &p).map_err(|e| e.to_string())?;
    let wasted: u64 = groups.iter().map(|g| g.wasted()).sum();
    println!(
        "{} groups, {} reclaimable, {} files looked at, {:.1} s",
        groups.len(),
        mb(wasted),
        p.files.load(std::sync::atomic::Ordering::Relaxed),
        start.elapsed().as_secs_f64()
    );
    for g in groups.iter().take(15) {
        println!("{} x{}", mb(g.size), g.files.len());
        for f in &g.files {
            println!("    {}", f.path.display());
        }
    }
    Ok(())
}

fn apps() -> Result<(), String> {
    let list = rwm_win::apps::list();
    for a in &list {
        println!(
            "{:<50} {:<16} {:>10}  {}",
            a.name,
            a.version,
            mb(a.size),
            a.publisher
        );
    }
    println!("{} programs", list.len());
    Ok(())
}

fn store_apps() -> Result<(), String> {
    let list = rwm_win::appx::list().map_err(|e| e.to_string())?;
    for a in &list {
        println!(
            "{:<45} {:<9} {}",
            a.display,
            if a.removable { "" } else { "[windows]" },
            a.name
        );
    }
    println!(
        "{} apps, {} removable",
        list.len(),
        list.iter().filter(|a| a.removable).count()
    );
    Ok(())
}

fn menu(q: &str) -> Result<(), String> {
    let q = q.to_lowercase();
    let list: Vec<_> = rwm_win::shellmenu::list()
        .into_iter()
        .filter(|e| {
            q.is_empty()
                || e.caption.to_lowercase().contains(&q)
                || e.program().to_lowercase().contains(&q)
        })
        .collect();
    for e in &list {
        println!(
            "{:<3} {:<40} {:<30} {:<4} {}",
            if !e.enabled {
                "off"
            } else if e.protected {
                "[w]"
            } else {
                ""
            },
            e.caption,
            e.program(),
            if e.extension {
                "ext"
            } else if e.extended {
                "+sh"
            } else {
                ""
            },
            e.places.join(", ")
        );
    }
    println!(
        "{} entries, {} from other programs, {} off",
        list.len(),
        list.iter().filter(|e| !e.microsoft).count(),
        list.iter().filter(|e| !e.enabled).count()
    );
    Ok(())
}

fn shell(which: &str) -> Result<(), String> {
    use rwm_core::Hive;
    let all = which.is_empty();
    if all || which == "winx" {
        println!("== Win+X");
        for f in rwm_win::shortcuts::winx() {
            println!(
                "  {:<4} g{} {:<32} {}",
                if f.shown { "" } else { "off" },
                f.group,
                f.title,
                f.link.map(|l| l.target).unwrap_or_default()
            );
        }
    }
    if all || which == "new" {
        println!("== New");
        for i in rwm_win::shellnew::list() {
            println!(
                "  {:<4} {:<12} {:<36} {} value(s)",
                if i.shown { "" } else { "off" },
                i.class,
                i.title,
                i.makers.len()
            );
        }
    }
    if all || which == "sendto" {
        println!("== Send to");
        for f in rwm_win::shortcuts::send_to() {
            println!(
                "  {:<4} {:<36} {}",
                if f.shown { "" } else { "off" },
                f.title,
                f.name
            );
        }
    }
    if all || which == "start" {
        let l = rwm_win::shortcuts::start_menu();
        println!(
            "== Start menu: {} shortcuts, {} broken, {} duplicate",
            l.len(),
            l.iter().filter(|s| s.broken).count(),
            l.iter().filter(|s| s.duplicate).count()
        );
        for s in l.iter().filter(|s| s.broken || s.duplicate) {
            println!(
                "  {:<6} {:<36} {}",
                if s.broken { "broken" } else { "dup" },
                s.title,
                s.link.as_ref().map(|l| l.target.as_str()).unwrap_or("")
            );
        }
    }
    if all || which == "run" {
        let l = rwm_win::apppaths::list();
        println!(
            "== Run commands: {} ({} broken)",
            l.len(),
            l.iter().filter(|c| c.broken).count()
        );
        for c in &l {
            println!(
                "  {:<6} {:<4} {:<24} {}",
                if c.broken { "broken" } else { "" },
                if c.hive == Hive::CurrentUser {
                    "user"
                } else {
                    "all"
                },
                c.alias(),
                c.program
            );
        }
    }
    Ok(())
}

fn protect(which: &str, path: Option<&str>) -> Result<(), String> {
    use rwm_win::traces::Trace;
    if which == "lockers" {
        let path =
            std::path::PathBuf::from(path.ok_or("usage: rwm protect lockers <file or folder>")?);
        let u = crate::protect::scan(path);
        println!(
            "== {} file(s) checked, {} program(s) using them",
            u.files,
            u.found.len()
        );
        for (l, exe) in u.found {
            println!(
                "  pid {:<6} type {:<4} {:<28} {} {}",
                l.pid, l.kind, exe, l.app, l.service
            );
        }
        return Ok(());
    }
    let all = which.is_empty();
    if all || which == "traces" {
        // counts only: the entries are the user's own activity
        println!("== Activity traces (this user)");
        for t in Trace::ALL {
            let f = rwm_win::traces::read(t);
            println!(
                "  {:<12} {:>6} item(s) {:>10} bytes, {} listed by name",
                t.id(),
                f.total,
                f.bytes,
                f.entries.len()
            );
        }
    }
    if all || which == "blocked" {
        let list = rwm_win::protect::blocked();
        println!(
            "== Programs with a Debugger in Image File Execution Options: {}",
            list.len()
        );
        for (name, d) in list {
            let who = if rwm_core::policy::blocker_path(&d).is_some() {
                "blocked by this app"
            } else {
                "another program"
            };
            println!("  {name:<32} {who}: {d}");
        }
    }
    if all || which == "drives" {
        let (u, m) = (
            rwm_win::protect::drive_policy(rwm_core::Hive::CurrentUser),
            rwm_win::protect::drive_policy(rwm_core::Hive::LocalMachine),
        );
        println!(
            "== Drives  NoDrives user {:#x} machine {:#x}  NoViewOnDrive user {:#x} machine {:#x}",
            u.0, m.0, u.1, m.1
        );
        for d in rwm_win::protect::drives() {
            println!(
                "  {}: {:<10} {:<24} {} GB{}",
                d.letter,
                format!("{:?}", d.kind),
                d.label,
                d.total / 1_000_000_000,
                if d.system { "  (Windows)" } else { "" }
            );
        }
    }
    if all || which == "settings" {
        let v = rwm_win::registry::read(&rwm_core::policy::settings_pages_target())
            .map_err(|e| e.to_string())?;
        println!("== SettingsPageVisibility: {}", rwm_core::reg::show(&v));
    }
    Ok(())
}

fn net(which: &str) -> Result<(), String> {
    let all = which.is_empty();
    if all || which == "adapters" {
        println!("== Adapters");
        let counters = rwm_win::net::counters();
        for a in rwm_win::net::adapters().map_err(|e| e.to_string())? {
            let (rx, tx) = counters.get(&a.guid).copied().unwrap_or_default();
            println!(
                "  {:<4} {:<8} {:<28} {:<40} {} Mb/s  ↓{} ↑{}",
                if a.up { "up" } else { "down" },
                if a.virtual_ { "virtual" } else { "card" },
                a.name,
                a.description,
                a.speed / 1_000_000,
                mb(rx),
                mb(tx)
            );
            println!(
                "       ip {:?} gw {:?} dns {:?} dhcp {}",
                a.ipv4, a.gateways, a.dns, a.dhcp
            );
            let typed = rwm_win::setting::read(&rwm_core::policy::dns_target(&a.guid, false))
                .map_err(|e| e.to_string())?;
            println!("       typed DNS {}", rwm_core::reg::show(&typed));
        }
    }
    if all || which == "hosts" {
        let bytes = std::fs::read(rwm_win::hosts::path()).unwrap_or_default();
        let e = rwm_win::hosts::entries(&bytes);
        println!("== HOSTS: {} entries ({} bytes)", e.len(), bytes.len());
        for x in &e {
            println!(
                "  {:<4} {:<16} {}",
                if x.active { "" } else { "off" },
                x.addr,
                x.host
            );
        }
    }
    if all || which == "wifi" {
        let l = rwm_win::wifi::list().map_err(|e| e.to_string())?;
        println!("== Saved Wi-Fi: {}", l.len());
        for p in &l {
            // whether the password can be read without elevation; never the password itself
            let key = match rwm_win::wifi::password(&p.interface, &p.name) {
                Ok(Some(_)) => "readable",
                Ok(None) => "none",
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied => "admin only",
                Err(_) => "error",
            };
            println!(
                "  {:<9} {:<5} {:<10} {:<10} {}",
                if p.connected { "connected" } else { "" },
                if p.auto { "auto" } else { "" },
                p.auth,
                key,
                p.name
            );
        }
    }
    if all || which == "connections" {
        let c = rwm_win::net::connections().map_err(|e| e.to_string())?;
        let est = c
            .iter()
            .filter(|x| x.tcp && x.state == rwm_win::net::TCP_ESTABLISHED)
            .count();
        let listen = c
            .iter()
            .filter(|x| x.tcp && x.state == rwm_win::net::TCP_LISTEN)
            .count();
        println!(
            "== Connections: {} endpoints, {est} established, {listen} listening (TCP), {} UDP",
            c.len(),
            c.iter().filter(|x| !x.tcp).count()
        );
    }
    Ok(())
}

fn winsxs(cleanup: bool) -> Result<(), String> {
    let r = crate::router::Router::new().component_store(cleanup)?;
    println!(
        "actual {}, shared with Windows {}, backups {}, cache {}",
        mb(r.actual),
        mb(r.shared_with_windows),
        mb(r.backups_and_disabled),
        mb(r.cache_and_temporary)
    );
    println!(
        "reclaimable packages {}, cleanup recommended {}, last cleanup {}",
        r.reclaimable_packages, r.cleanup_recommended, r.last_cleanup
    );
    Ok(())
}

fn events(log: Option<&String>, days: Option<&String>) -> Result<(), String> {
    let log = match log.map(|s| s.to_lowercase()).as_deref() {
        None | Some("system") => "System",
        Some("application" | "app") => "Application",
        Some(other) => return Err(format!("unknown log {other}; use system or application")),
    };
    let days: u32 = days
        .map(|d| d.parse().map_err(|_| "days must be a number"))
        .transpose()?
        .unwrap_or(7);
    for g in rwm_win::events::problems(log, days, 5000).map_err(|e| e.to_string())? {
        let first_line = g.message.lines().next().unwrap_or_default();
        println!(
            "{:<8} x{:<4} {:<40} {:>6}  {}",
            format!("{:?}", g.level).to_lowercase(),
            g.count,
            g.provider,
            g.id,
            first_line
        );
    }
    Ok(())
}

// ---------------------------------------------------------------- self-test

const SELFTEST_CATALOG: &str = r#"
[[tweak]]
id = "selftest.flag"
page = "test"
section = { ar = "اختبار", en = "Test" }
title = { ar = "اختبار", en = "Self-test flag" }
desc = { ar = "اختبار", en = "Self-test" }
risk = "safe"
effect = "immediate"
[[tweak.set]]
key = 'HKCU\Software\RwmTest\selftest'
value = "Flag"
on = { dword = 1 }
[[tweak.set]]
key = 'HKCU\Software\RwmTest\selftest'
value = "Name"
on = { sz = "اختبار" }
off = { sz = "default" }
"#;

fn check(name: &str, ok: bool, detail: impl std::fmt::Display) -> bool {
    println!(
        "[{}] {name}{}",
        if ok { "PASS" } else { "FAIL" },
        if ok {
            String::new()
        } else {
            format!(" ({detail})")
        }
    );
    ok
}

fn selftest() -> Result<(), String> {
    use rwm_core::{RegData, RegTarget};
    let dir = std::env::temp_dir().join(format!("rwm-selftest-{}", std::process::id()));
    let catalog = Catalog::parse(SELFTEST_CATALOG).map_err(|e| e.to_string())?;
    let e = Engine::new(catalog, Journal::open(&dir).map_err(|e| e.to_string())?);
    let flag = RegTarget::parse(r"HKCU\Software\RwmTest\selftest", "Flag").unwrap();
    let name = RegTarget::parse(r"HKCU\Software\RwmTest\selftest", "Name").unwrap();
    let mut all = true;

    // Start from a known state: Name exists with its default, Flag absent.
    rwm_win::registry::write(&name, Some(&RegData::Sz("default".into())))
        .map_err(|e| e.to_string())?;
    rwm_win::registry::write(&flag, None).map_err(|e| e.to_string())?;

    let mut r = Router::for_selftest();
    all &= check(
        "state before apply is default",
        e.state(&mut r, "selftest.flag")
            .map_err(|e| e.to_string())?
            == State::Off,
        "",
    );

    let plan = e
        .plan(&mut r, "selftest.flag", true)
        .map_err(|e| e.to_string())?;
    let s = e.apply(&mut r, "selftest", plan.changes);
    all &= check(
        "apply through the helper process",
        s.is_ok() && r.broker_running(),
        format!("{:?}", s.as_ref().err()),
    );
    let Ok(s) = s else {
        return Err("self-test failed".into());
    };
    all &= check(
        "values written by the helper",
        rwm_win::registry::read(&flag).ok().flatten() == Some(RegData::Dword(1))
            && rwm_win::registry::read(&name).ok().flatten() == Some(RegData::Sz("اختبار".into())),
        "",
    );
    all &= check(
        "journal recorded previous values",
        s.changes.iter().any(|c| c.before.is_none())
            && s.changes
                .iter()
                .any(|c| c.before == Some(RegData::Sz("default".into()))),
        "",
    );

    let evil = RegTarget::parse(r"HKCU\Software\RwmTestEvil", "x").unwrap();
    let denied = r.write(&evil, Some(&RegData::Dword(1)));
    all &= check(
        "helper refuses targets outside the catalog",
        denied.as_ref().is_err_and(|m| m.contains("refused")),
        format!("{denied:?}"),
    );
    let run = RegTarget::parse(r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Run", "x").unwrap();
    let denied = r.write(&run, Some(&RegData::Sz("evil.exe".into())));
    all &= check(
        "helper refuses the Run key",
        denied.as_ref().is_err_and(|m| m.contains("refused")),
        format!("{denied:?}"),
    );

    let u = e.undo(&mut r, &s.id);
    all &= check(
        "undo through the helper",
        u.is_ok(),
        format!("{:?}", u.err()),
    );
    all &= check(
        "undo restored exact previous values",
        rwm_win::registry::read(&flag).ok().flatten().is_none()
            && rwm_win::registry::read(&name).ok().flatten() == Some(RegData::Sz("default".into())),
        "",
    );
    all &= check("second undo is refused", e.undo(&mut r, &s.id).is_err(), "");
    drop(r); // closes the pipe; the helper exits

    // A helper told that some other process is its parent must refuse to serve us.
    let other_parent = rwm_win::process::image_path(std::process::id())
        .ok()
        .and(Some(4u32)); // PID 4 = System
    let impostor = (|| -> Result<Option<u32>, String> {
        let pipe = rwm_win::pipe::random_name();
        let server = rwm_win::pipe::PipeServer::create(&pipe).map_err(|e| e.to_string())?;
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let args = format!(
            "--broker --pipe {pipe} --parent {} --allow-test-key",
            other_parent.unwrap()
        );
        let p = rwm_win::process::launch(&exe, &args, false).map_err(|e| e.to_string())?;
        let _ = server.accept(&p, std::time::Duration::from_secs(5));
        Ok(p.wait_exit(5000))
    })();
    all &= check(
        "helper refuses a pipe not owned by its parent",
        impostor == Ok(Some(3)),
        format!("{impostor:?}"),
    );

    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::process::Command::new("reg")
        .args(["delete", r"HKCU\Software\RwmTest", "/f"])
        .output();
    if all {
        Ok(())
    } else {
        Err("self-test failed".into())
    }
}
