//! Scheduled maintenance, off until the user turns it on: one weekly Task Scheduler task
//! that waits until the PC is idle and cleans only the safe categories.
//!
//! - "My files": a task that runs as the user, without administrator rights, and cleans that
//!   user's temporary files, thumbnails, and shader and browser caches.
//! - "Windows files too": a second task, run by Local System, cleans Windows' temporary files,
//!   old update logs and error reports. It runs a copy of rwm.exe in Program Files, which only administrators
//!   may change. The installed app lives in the user's own folder, and a task that runs as
//!   System must never start a file that the user, or anything running as the user, can replace.
//!
//! Never cleaned on a schedule: the Recycle Bin (the user's own files), memory and crash dumps
//! (what a technician needs after a crash) and the update cache.

use rwm_core::junk::{CleanReport, Junk};
use rwm_win::tasks::RunInfo;
use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};

pub const USER_TASK: &str = "Rust Windows Manager weekly cleanup";
pub const SYSTEM_TASK: &str = "Rust Windows Manager weekly system cleanup";

pub const USER_KINDS: [Junk; 4] = [
    Junk::UserTemp,
    Junk::Thumbnails,
    Junk::ShaderCache,
    Junk::BrowserCache,
];
pub const SYSTEM_KINDS: [Junk; 3] = [Junk::WindowsTemp, Junk::WindowsLogs, Junk::SystemErrorReports];

/// What the last scheduled cleanup of the user's files did.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct LastRun {
    pub at: u64,
    pub bytes: u64,
    pub files: u64,
    pub skipped: u64,
}

fn record_path() -> PathBuf {
    crate::journal_dir().with_file_name("maintenance.json")
}

pub fn last_run() -> Option<LastRun> {
    std::fs::read(record_path())
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
}

/// Program Files\Rust Windows Manager: the System task's own copy of the app.
pub fn system_dir() -> PathBuf {
    let base = std::env::var_os("ProgramFiles")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    base.join("Rust Windows Manager")
}

pub fn system_exe() -> PathBuf {
    system_dir().join("rwm-maintenance.exe")
}

/// The installed app when there is one, so the task keeps working after an update; else this file.
fn user_exe() -> io::Result<PathBuf> {
    let installed = crate::install::install_dir().join("rwm.exe");
    if installed.is_file() {
        Ok(installed)
    } else {
        std::env::current_exe()
    }
}

fn xml_escape(s: &str) -> String {
    s.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// The task definition: weekly on Sunday at noon, or as soon as possible after a missed run,
/// only once the PC has been idle for 10 minutes and not on battery; it stops when the user
/// comes back and never runs longer than an hour.
/// `user`: the SID the user task runs as (named, so it never depends on who registers it).
pub fn task_xml(command: &Path, args: &str, system: bool, user: &str) -> String {
    let principal = if system {
        "<UserId>S-1-5-18</UserId><RunLevel>HighestAvailable</RunLevel>".to_string()
    } else {
        format!("<UserId>{}</UserId><LogonType>InteractiveToken</LogonType><RunLevel>LeastPrivilege</RunLevel>", xml_escape(user))
    };
    // the System task: administrators and System may change it, signed-in users only see it
    let sddl = if system {
        "<SecurityDescriptor>D:(A;;FA;;;BA)(A;;FA;;;SY)(A;;FR;;;AU)</SecurityDescriptor>"
    } else {
        ""
    };
    let what = if system {
        "Cleans Windows' temporary files, old update logs and error reports once a week while the PC is idle."
    } else {
        "Cleans your temporary files, thumbnails, and shader and browser caches once a week while the PC is idle."
    };
    format!(
        r#"<?xml version="1.0" encoding="UTF-16"?>
<Task version="1.4" xmlns="http://schemas.microsoft.com/windows/2004/02/mit/task">
  <RegistrationInfo><Author>Rust Windows Manager</Author><Description>{what} Turn it off in Rust Windows Manager, Cleanup.</Description>{sddl}</RegistrationInfo>
  <Triggers>
    <CalendarTrigger>
      <StartBoundary>2026-01-04T12:00:00</StartBoundary>
      <Enabled>true</Enabled>
      <ScheduleByWeek><DaysOfWeek><Sunday /></DaysOfWeek><WeeksInterval>1</WeeksInterval></ScheduleByWeek>
    </CalendarTrigger>
  </Triggers>
  <Principals><Principal id="Author">{principal}</Principal></Principals>
  <Settings>
    <MultipleInstancesPolicy>IgnoreNew</MultipleInstancesPolicy>
    <DisallowStartIfOnBatteries>true</DisallowStartIfOnBatteries>
    <StopIfGoingOnBatteries>true</StopIfGoingOnBatteries>
    <AllowHardTerminate>true</AllowHardTerminate>
    <StartWhenAvailable>true</StartWhenAvailable>
    <RunOnlyIfNetworkAvailable>false</RunOnlyIfNetworkAvailable>
    <IdleSettings>
      <Duration>PT10M</Duration>
      <WaitTimeout>PT23H</WaitTimeout>
      <StopOnIdleEnd>true</StopOnIdleEnd>
      <RestartOnIdle>false</RestartOnIdle>
    </IdleSettings>
    <AllowStartOnDemand>true</AllowStartOnDemand>
    <Enabled>true</Enabled>
    <Hidden>false</Hidden>
    <RunOnlyIfIdle>true</RunOnlyIfIdle>
    <WakeToRun>false</WakeToRun>
    <ExecutionTimeLimit>PT1H</ExecutionTimeLimit>
    <Priority>7</Priority>
  </Settings>
  <Actions Context="Author">
    <Exec><Command>{}</Command><Arguments>{}</Arguments></Exec>
  </Actions>
</Task>"#,
        xml_escape(&command.to_string_lossy()),
        xml_escape(args),
    )
}

pub fn enable_user() -> io::Result<()> {
    rwm_win::tasks::register_xml(
        USER_TASK,
        &task_xml(&user_exe()?, "clean --scheduled", false, &rwm_win::pipe::current_user_sid()?),
        false,
    )
}

pub fn disable_user() -> io::Result<()> {
    rwm_win::tasks::delete(USER_TASK)
}

/// Administrator only: copy this app to Program Files and register the System task.
pub fn enable_system() -> io::Result<()> {
    if !rwm_win::process::is_elevated() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "needs administrator rights",
        ));
    }
    let me = std::env::current_exe()?;
    std::fs::create_dir_all(system_dir())?;
    if !rwm_win::install::same_path(&me, &system_exe()) {
        std::fs::copy(&me, system_exe())?;
    }
    rwm_win::tasks::register_xml(
        SYSTEM_TASK,
        &task_xml(&system_exe(), "clean --scheduled --system", true, ""),
        true,
    )
}

/// Administrator only: remove the System task and its copy of the app.
pub fn disable_system() -> io::Result<()> {
    if !rwm_win::process::is_elevated() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "needs administrator rights",
        ));
    }
    rwm_win::tasks::delete(SYSTEM_TASK)?;
    match std::fs::remove_dir_all(system_dir()) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Whether the System task is set up; true when it is there, or when this user may not see it
/// but its copy of the app is.
pub fn system_on(info: Option<&RunInfo>) -> bool {
    info.is_some() || system_exe().is_file()
}

/// Ask for administrator permission once and run `rwm schedule on|off --system`.
pub fn set_system_elevated(on: bool) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    let args = if on {
        "schedule on --system"
    } else {
        "schedule off --system"
    };
    let h = rwm_win::process::launch(&exe, args, true).map_err(|e| e.to_string())?;
    match h.wait_exit(120_000) {
        Some(0) => Ok(()),
        Some(code) => Err(format!("the administrator step ended with code {code}")),
        None => Err("the administrator step did not finish in time".into()),
    }
}

/// The scheduled run itself (`rwm clean --scheduled [--system]`).
pub fn run(system: bool) -> CleanReport {
    let kinds: &[Junk] = if system { &SYSTEM_KINDS } else { &USER_KINDS };
    let mut total = CleanReport::default();
    for k in kinds {
        total.add(&rwm_win::clean::clean(*k));
    }
    if !system {
        let rec = LastRun {
            at: crate::update::now(),
            bytes: total.bytes,
            files: total.files,
            skipped: total.skipped,
        };
        let p = record_path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(b) = serde_json::to_vec_pretty(&rec) {
            let _ = std::fs::write(p, b);
        }
    }
    total
}

/// What the Cleanup page shows.
#[derive(Debug, Clone, Default)]
pub struct Status {
    pub user: Option<RunInfo>,
    pub system: bool,
    pub last: Option<LastRun>,
}

pub fn status() -> Status {
    let user = rwm_win::tasks::run_info(USER_TASK).ok().flatten();
    let sys = rwm_win::tasks::run_info(SYSTEM_TASK).ok().flatten();
    Status {
        user,
        system: system_on(sys.as_ref()),
        last: last_run(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn never_scheduled_categories() {
        for k in USER_KINDS.iter().chain(SYSTEM_KINDS.iter()) {
            assert!(!matches!(
                k,
                Junk::RecycleBin | Junk::MemoryDumps | Junk::CrashDumps | Junk::UpdateCache
            ));
        }
        assert!(USER_KINDS.iter().all(|k| !k.for_all_users()));
        assert!(SYSTEM_KINDS.iter().all(|k| k.for_all_users()));
    }

    #[test]
    fn task_definition() {
        let x = task_xml(Path::new(r"C:\A & B\rwm.exe"), "clean --scheduled", false, "S-1-5-21-1-2-3-1001");
        assert!(x.contains(r"<Command>C:\A &amp; B\rwm.exe</Command>"));
        assert!(x.contains("<RunOnlyIfIdle>true</RunOnlyIfIdle>"));
        assert!(x.contains("<UserId>S-1-5-21-1-2-3-1001</UserId>") && x.contains("LeastPrivilege") && !x.contains("S-1-5-18"));
        let s = task_xml(&system_exe(), "clean --scheduled --system", true, "");
        assert!(s.contains("S-1-5-18") && s.contains("(A;;FR;;;AU)"));
    }

    /// Task Scheduler accepts the user task for whoever runs the tests (validated, never created).
    #[test]
    fn task_scheduler_accepts_the_user_task() {
        let me = std::env::current_exe().unwrap();
        let sid = rwm_win::pipe::current_user_sid().unwrap();
        rwm_win::tasks::validate_xml(USER_TASK, &task_xml(&me, "clean --scheduled", false, &sid), false).unwrap();
        // and validation does check: a definition with no action is refused
        let broken = task_xml(&me, "clean --scheduled", false, &sid).replace("<Exec>", "<Nope>").replace("</Exec>", "</Nope>");
        assert!(rwm_win::tasks::validate_xml(USER_TASK, &broken, false).is_err());
    }
}
