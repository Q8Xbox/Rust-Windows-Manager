//! The elevated helper. It only ever:
//!   * connects to the pipe of the parent that launched it (verified by PID and image path),
//!   * writes registry values that appear in the built-in catalog, startup approvals,
//!     service start types, task switches, right-click and New menu switches, Run commands
//!     and Start menu shortcuts, DNS, HOSTS and Wi-Fi, blocked programs and hidden Settings
//!     pages, with the exact data `rwm_core::policy` allows,
//!   * exits when the parent closes the pipe.

use rwm_core::ipc::{PROTOCOL_VERSION, Request, Response, read_frame, write_frame};
use rwm_core::{Hive, RegData, RegTarget};
use rwm_tweaks::Catalog;
use std::collections::HashSet;
use std::process::ExitCode;

/// HKCU key the self-test may use (never touches real settings).
pub const TEST_KEY: &str = r"Software\RwmTest";

pub struct Policy {
    allowed: HashSet<RegTarget>,
    allow_test_key: bool,
}

impl Policy {
    pub fn new(allow_test_key: bool) -> Self {
        Self { allowed: Catalog::builtin().targets(), allow_test_key }
    }

    pub fn check(&self, t: &RegTarget, data: Option<&RegData>) -> Result<(), String> {
        // Startup approvals and service start types always get the strict data check,
        // even when a catalog tweak uses the same value.
        if let Some(kind) = rwm_core::policy::classify(t) {
            rwm_core::policy::check(t, data)?;
            match kind {
                // Blocking is only for menu extensions: never a folder or any other class.
                rwm_core::policy::Managed::MenuBlock(clsid) if data.is_some() && !rwm_win::shellmenu::is_menu_handler(&clsid) => {
                    return Err(format!("{clsid} is not a right-click menu extension"));
                }
                // A New-menu value is only ever moved: what is written must already be in its twin.
                rwm_core::policy::Managed::ShellNew(_) if data.is_some() => {
                    let twin = rwm_core::policy::shellnew_twin(&t.value).ok_or("not a New-menu value")?;
                    let there = rwm_win::registry::read(&RegTarget { value: twin, ..t.clone() }).map_err(|e| e.to_string())?;
                    if there.as_ref() != data {
                        return Err(format!("{t}: only a value moved from its twin can be written"));
                    }
                }
                // A program is only ever sent to this very executable's blocked handler.
                rwm_core::policy::Managed::Block(_) if let Some(RegData::Sz(cmd)) = data => {
                    let path = rwm_core::policy::blocker_path(cmd).ok_or("not the blocked handler")?;
                    let me = std::env::current_exe().map_err(|e| e.to_string())?;
                    if !rwm_win::process::same_file(std::path::Path::new(path), &me) {
                        return Err(format!("{path} is not this app"));
                    }
                }
                _ => {}
            }
            return Ok(());
        }
        if self.allowed.contains(t) {
            return Ok(());
        }
        if self.allow_test_key
            && t.hive == Hive::CurrentUser
            && (t.key.eq_ignore_ascii_case(TEST_KEY) || t.key.to_ascii_lowercase().starts_with(&format!("{}\\", TEST_KEY.to_ascii_lowercase())))
        {
            return Ok(());
        }
        Err(format!("{t} is not in the catalog"))
    }
}

/// Junk requests name categories, never paths, and only machine-wide ones: per-user
/// folders would resolve to the administrator's profile here, not the user's.
pub fn junk_allowed(kinds: &[rwm_core::junk::Junk]) -> Result<(), String> {
    match kinds.iter().find(|k| !k.for_all_users()) {
        Some(k) => Err(format!("{} is cleaned without the helper", k.id())),
        None => Ok(()),
    }
}

/// The helper locks or opens only what the app itself would: never a system or program folder,
/// and it gives an item back only to an account (`S-1-5-…`), never to an arbitrary SID string.
pub fn lock_allowed(path: &str, owner: Option<&str>) -> Result<(), String> {
    rwm_core::lock::check(path, &crate::pinlock::places()).map_err(|r| format!("{path} may not be locked ({r:?})"))?;
    if let Some(sid) = owner {
        let ok = sid.starts_with("S-1-5-") && sid.len() <= 184 && sid[6..].bytes().all(|b| b.is_ascii_digit() || b == b'-');
        if !ok {
            return Err(format!("{sid} is not an account"));
        }
    }
    Ok(())
}

fn arg<'a>(args: &'a [String], name: &str) -> Option<&'a str> {
    args.iter().position(|a| a == name).and_then(|i| args.get(i + 1)).map(String::as_str)
}

pub fn run(args: &[String]) -> ExitCode {
    let (Some(pipe), Some(parent)) = (arg(args, "--pipe"), arg(args, "--parent").and_then(|p| p.parse::<u32>().ok())) else {
        return ExitCode::from(2);
    };
    let policy = Policy::new(args.iter().any(|a| a == "--allow-test-key"));
    let Ok(mut conn) = rwm_win::pipe::connect_to_parent(pipe, parent) else {
        return ExitCode::from(3);
    };
    loop {
        let req: Request = match read_frame(&mut conn) {
            Ok(r) => r,
            Err(_) => return ExitCode::SUCCESS, // parent closed the pipe
        };
        let resp = match req {
            Request::Hello { .. } => {
                Response::Hello { version: PROTOCOL_VERSION, elevated: rwm_win::process::is_elevated() }
            }
            Request::Write { target, data } => match policy.check(&target, data.as_ref()) {
                Err(reason) => Response::Denied { reason },
                Ok(()) => match rwm_win::setting::write(&target, data.as_ref()) {
                    Ok(before) => Response::Written { before },
                    Err(e) => Response::Failed { message: e.to_string() },
                },
            },
            Request::Measure { kinds } | Request::Clean { kinds } if let Err(reason) = junk_allowed(&kinds) => {
                Response::Denied { reason }
            }
            Request::Measure { kinds } => {
                Response::Measured { sizes: kinds.into_iter().map(|k| (k, rwm_win::clean::measure(k))).collect() }
            }
            Request::Clean { kinds } => {
                let mut report = rwm_core::junk::CleanReport::default();
                for k in kinds {
                    report.add(&rwm_win::clean::clean(k));
                }
                Response::Cleaned { report }
            }
            Request::ComponentStore { cleanup } => {
                let run = if cleanup { rwm_win::winsxs::cleanup() } else { Ok(()) };
                match run.and_then(|_| rwm_win::winsxs::analyze()) {
                    Ok(report) => Response::ComponentStore { report },
                    Err(e) => Response::Failed { message: e.to_string() },
                }
            }
            Request::WifiPassword { interface, name } => match rwm_win::wifi::password(&interface, &name) {
                Ok(value) => Response::Secret { value },
                Err(e) => Response::Failed { message: e.to_string() },
            },
            Request::InstallUpdate { manifest, signature, file } => {
                match crate::update::install_verified(&manifest, &signature, std::path::Path::new(&file)) {
                    Ok(version) => Response::Updated { version },
                    Err(reason) => Response::Denied { reason },
                }
            }
            Request::Repair { repair } => {
                if !repair.runs_in_helper() {
                    Response::Denied { reason: format!("{} runs without the helper", repair.key()) }
                } else {
                    // progress frames first; a write error ends the run like a closed pipe
                    let mut lost = false;
                    let result = rwm_win::repair::run(repair, &mut |percent| {
                        if !lost && write_frame(&mut conn, &Response::Progress { percent }).is_err() {
                            lost = true;
                        }
                    });
                    match result {
                        Ok(outcome) => Response::Repaired { outcome },
                        Err(e) => Response::Failed { message: e.to_string() },
                    }
                }
            }
            Request::RestorePoint { description } => {
                let description: String = description.chars().filter(|c| !c.is_control()).take(64).collect();
                Response::RestorePoint { result: rwm_win::repair::restore_point(&description) }
            }
            // read only: fixed WMI queries and one event log, nothing from the request
            Request::Health => Response::Health { details: rwm_win::health::details() },
            // a path the user chose, checked here again against the same rules as the app
            Request::Lock { path, strong, hide } => match lock_allowed(&path, None) {
                Err(reason) => Response::Denied { reason },
                Ok(()) => match rwm_win::folderlock::lock(std::path::Path::new(&path), strong, hide) {
                    Ok(d) => Response::Locked { attributes: d.attributes, owner: d.owner, volume: d.volume, file_id: d.file_id },
                    Err(e) => Response::Failed { message: e.to_string() },
                },
            },
            Request::Unlock { path, kind, owner, attributes } => match lock_allowed(&path, owner.as_deref()) {
                Err(reason) => Response::Denied { reason },
                Ok(()) => match rwm_win::folderlock::unlock(std::path::Path::new(&path), kind, owner.as_deref(), attributes) {
                    Ok(()) => Response::Unlocked,
                    Err(e) => Response::Failed { message: e.to_string() },
                },
            },
            Request::BitLockerLock { letter, force } => {
                if !letter.is_ascii_alphabetic() || letter.eq_ignore_ascii_case(&rwm_win::protect::system_letter()) {
                    Response::Denied { reason: "not a drive this app locks".into() }
                } else {
                    match rwm_win::bitlocker::lock(letter, force) {
                        Ok(code) => Response::BitLocker { code },
                        Err(e) => Response::Failed { message: e.to_string() },
                    }
                }
            }
            Request::Bye => return ExitCode::SUCCESS,
        };
        if write_frame(&mut conn, &resp).is_err() {
            return ExitCode::SUCCESS;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn policy_allows_only_catalog_targets() {
        let p = Policy::new(false);
        let one = Some(&RegData::Dword(1));
        let ok = RegTarget::parse(r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Power", "HiberbootEnabled").unwrap();
        assert!(p.check(&ok, one).is_ok());
        let other_value = RegTarget::parse(r"HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Power", "Other").unwrap();
        assert!(p.check(&other_value, one).is_err());
        let run_key = RegTarget::parse(r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Run", "x").unwrap();
        assert!(p.check(&run_key, one).is_err());
        let test = RegTarget::parse(r"HKCU\Software\RwmTest\a", "v").unwrap();
        assert!(p.check(&test, one).is_err(), "test key needs the flag");
        assert!(Policy::new(true).check(&test, one).is_ok());
        let sneaky = RegTarget::parse(r"HKCU\Software\RwmTestEvil", "v").unwrap();
        assert!(Policy::new(true).check(&sneaky, one).is_err());
        // Beyond the catalog: startup approvals and service start types, with checked data.
        let approval = rwm_core::policy::StartupSource::UserRun.approval("App");
        assert!(p.check(&approval, Some(&rwm_core::policy::startup_flag(false, 1))).is_ok());
        assert!(p.check(&approval, one).is_err());
        let (start, _) = rwm_core::policy::service_targets("SysMain");
        assert!(p.check(&start, Some(&RegData::Dword(4))).is_ok());
        assert!(p.check(&start, Some(&RegData::Dword(0))).is_err());
        let (core, _) = rwm_core::policy::service_targets("RpcSs");
        assert!(p.check(&core, Some(&RegData::Dword(4))).is_err());
        // Right-click menu: only a registered menu extension can be blocked.
        let this_pc = rwm_core::policy::menu_block_target(Hive::LocalMachine, "{20D04FE0-3AEA-1069-A2D8-08002B30309D}");
        assert!(p.check(&this_pc, Some(&RegData::Sz(String::new()))).is_err());
        assert!(p.check(&this_pc, None).is_ok(), "unblocking is always allowed");
        let verb = rwm_core::policy::menu_verb_target(Hive::LocalMachine, "Directory", "git_shell");
        assert!(p.check(&verb, Some(&RegData::Sz(String::new()))).is_ok());
        // New menu: a value is written only as a copy of its twin.
        let made_up = RegTarget::parse(r"HKCU\Software\Classes\.rwmnotreal\ShellNew", "NullFile").unwrap();
        assert!(p.check(&made_up, Some(&RegData::Sz(String::new()))).is_err(), "no twin, nothing to move");
        assert!(p.check(&made_up, None).is_ok());
        // Start menu shortcuts: files of shortcut types in the Start menu folders only.
        let common = rwm_core::policy::ShellFolder::CommonPrograms.path().unwrap();
        let lnk = RegTarget { hive: Hive::File, key: common.clone(), value: "x.lnk".into() };
        assert!(p.check(&lnk, None).is_ok());
        let exe = RegTarget { hive: Hive::File, key: common, value: "x.exe".into() };
        assert!(p.check(&exe, Some(&RegData::Binary(vec![1]))).is_err());
        let sys = RegTarget { hive: Hive::File, key: std::env::var("SystemRoot").unwrap(), value: "x.lnk".into() };
        assert!(p.check(&sys, None).is_err());
        // Blocked programs: only this executable's handler.
        let me = std::env::current_exe().unwrap();
        let block = rwm_core::policy::block_target("game.exe");
        assert!(p.check(&block, Some(&RegData::Sz(rwm_core::policy::blocker_command(&me.to_string_lossy())))).is_ok());
        let other = std::env::var("SystemRoot").unwrap() + r"\System32\notepad.exe";
        assert!(p.check(&block, Some(&RegData::Sz(rwm_core::policy::blocker_command(&other)))).is_err());
    }

    #[test]
    fn junk_only_machine_wide() {
        use rwm_core::junk::Junk;
        assert!(junk_allowed(&[Junk::WindowsTemp, Junk::UpdateCache]).is_ok());
        assert!(junk_allowed(&[Junk::WindowsTemp, Junk::RecycleBin]).is_err());
        assert!(junk_allowed(&[Junk::UserTemp]).is_err());
    }

    #[test]
    fn lock_requests_are_checked() {
        let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        assert!(lock_allowed(&windir, None).is_err());
        assert!(lock_allowed(r"C:\", None).is_err());
        assert!(lock_allowed(r"D:\Private\Photos", None).is_ok());
        assert!(lock_allowed(r"D:\Private\Photos", Some("S-1-5-21-1-2-3-1001")).is_ok());
        assert!(lock_allowed(r"D:\Private\Photos", Some("S-1-5-32-544")).is_ok());
        assert!(lock_allowed(r"D:\Private\Photos", Some("S-1-1-0")).is_err());
        assert!(lock_allowed(r"D:\Private\Photos", Some("S-1-5-21-x")).is_err());
    }
}
