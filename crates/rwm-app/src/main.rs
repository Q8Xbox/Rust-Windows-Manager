#![windows_subsystem = "windows"]

//! Rust Windows Manager: one executable, three roles.
//!   rwm.exe                     the window (runs as the signed-in user)
//!   rwm.exe <command> …         command line (list, apply, revert, undo, history, selftest)
//!   rwm.exe --broker …          elevated helper, started by the app through UAC
//!   rwm.exe --blocked <program> started by Windows instead of a program blocked on the Protection page
//!   rwm.exe --uninstall         what Settings > Apps runs to remove the installed copy
//!   rwm.exe pin-lock <path>     the right-click command that locks or opens with a PIN

// First, so l! and lf! are in scope in every module below.
#[macro_use]
mod lang;

mod broker;
mod checkup;
mod cleaner;
mod cli;
mod crash;
mod custom;
mod devices;
mod health;
mod install;
mod maintenance;
mod manage;
mod menus;
mod modes;
mod pinlock;
mod network;
mod programs;
mod protect;
mod repair;
mod router;
mod scan;
mod setupfile;
#[cfg(feature = "shots")]
mod shotdiff;
mod tools;
mod ui;
mod update;
mod upgrades;
mod verify;
mod welcome;

use std::process::ExitCode;

fn main() -> ExitCode {
    let args: Vec<String> = std::env::args().skip(1).collect();
    crash::install(match args.first().map(String::as_str) {
        None => "app window",
        Some("--broker") => "helper (administrator)",
        Some("pin-lock") => "PIN lock window",
        Some("--uninstall") => "uninstall",
        Some(a) if a == rwm_core::policy::BLOCKED_ARG => "blocked app notice",
        Some(_) => "command line",
    });
    lang::load();
    match args.first().map(String::as_str) {
        Some("--broker") => broker::run(&args[1..]),
        Some(rwm_core::policy::BLOCKED_ARG) => protect::blocked_start(&args[1..]),
        Some("--uninstall") => install::uninstall(&args[1..]),
        // the right-click command "Lock or open with PIN": a small window, no console
        Some("pin-lock") => ui::pin_lock(args.get(1).map(String::as_str)),
        #[cfg(feature = "shots")]
        Some("--shots-diff") => shotdiff::run(&args[1..]),
        #[cfg(feature = "shots")]
        Some("--shots") => ui::shots(
            std::path::Path::new(args.get(1).map(String::as_str).unwrap_or("shots")),
            args.get(2).map(String::as_str) == Some("en"),
        ),
        // debug builds only: stop on purpose, to check the crash reports
        #[cfg(debug_assertions)]
        Some("--crash-test") => {
            if args.get(1).map(String::as_str) == Some("native") {
                // an access violation, which no Rust code handles
                unsafe { std::ptr::without_provenance_mut::<u8>(8).write_volatile(1) };
            }
            panic!("crash test")
        }
        Some(_) => cli::run(&args),
        None => {
            // what the last update set aside, out of the way of the window
            std::thread::spawn(|| {
                if let Ok(exe) = std::env::current_exe() {
                    update::remove_old_copies(&exe);
                }
            });
            ui::run()
        }
    }
}

/// Where the change journal lives: %LOCALAPPDATA%\RustWindowsManager\journal, or, for a
/// portable copy (a file named `portable` beside rwm.exe), `RustWindowsManager-data\journal`
/// beside it, so the history travels with the program on a USB stick.
pub fn journal_dir() -> std::path::PathBuf {
    if let Some(dir) = portable_dir() {
        return dir.join("journal");
    }
    let base = std::env::var_os("LOCALAPPDATA")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    let dir = base.join("RustWindowsManager");
    // Keep the history recorded under the program's earlier working name.
    let old = base.join("Sanad");
    if !dir.exists() && old.is_dir() {
        let _ = std::fs::rename(&old, &dir);
    }
    dir.join("journal")
}

/// The data folder of a portable copy, when this is one.
pub fn portable_dir() -> Option<std::path::PathBuf> {
    let exe = std::env::current_exe().ok()?;
    let here = exe.parent()?;
    here.join("portable")
        .is_file()
        .then(|| here.join("RustWindowsManager-data"))
}
