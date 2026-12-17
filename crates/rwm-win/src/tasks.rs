//! Scheduled tasks through the Task Scheduler COM API: the full list with state, last and
//! next run and what each task starts, plus enabling and disabling one task.

use crate::process::wide;
use std::io;
use windows::Win32::Foundation::{VARIANT_FALSE, VARIANT_TRUE};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx,
};
use windows::Win32::System::TaskScheduler::{
    IExecAction, ITaskFolder, ITaskService, TASK_ACTION_EXEC, TASK_CREATE_OR_UPDATE, TASK_VALIDATE_ONLY,
    TASK_ENUM_HIDDEN, TASK_LOGON_INTERACTIVE_TOKEN, TASK_LOGON_SERVICE_ACCOUNT,
    TASK_STATE_DISABLED, TASK_STATE_RUNNING, TaskScheduler,
};
use windows::Win32::System::Variant::{VARIANT, VT_I4};
use windows::Win32::UI::Shell::SHLoadIndirectString;
use windows::core::{BSTR, Interface, PCWSTR};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TaskState {
    Ready,
    Running,
    Disabled,
    Other,
}

#[derive(Debug, Clone)]
pub struct Task {
    /// Full path, e.g. `\Microsoft\Windows\Defrag\ScheduledDefrag`.
    pub path: String,
    pub name: String,
    /// The folder, e.g. `\Microsoft\Windows\Defrag` (`\` for the root).
    pub folder: String,
    pub enabled: bool,
    pub state: TaskState,
    pub author: String,
    pub description: String,
    /// What the task runs (the first program action), if any.
    pub command: String,
    /// Last and next run as Unix seconds (local clock); `None` = never / not scheduled.
    pub last_run: Option<i64>,
    pub next_run: Option<i64>,
    /// HRESULT of the last run (0 = success).
    pub last_result: i32,
}

/// Has never run (SCHED_S_TASK_HAS_NOT_RUN) or is running now (SCHED_S_TASK_RUNNING): not failures.
pub fn result_is_failure(code: i32) -> bool {
    !matches!(code as u32, 0 | 0x0004_1301 | 0x0004_1303 | 0x0004_1325)
}

fn os_err(e: windows::core::Error) -> io::Error {
    let code = e.code().0 as u32;
    // E_ACCESSDENIED and Win32 access errors map to PermissionDenied so callers can escalate.
    if code == 0x8007_0005 {
        return io::Error::from_raw_os_error(5);
    }
    if code & 0xFFFF_0000 == 0x8007_0000 {
        return io::Error::from_raw_os_error((code & 0xFFFF) as i32);
    }
    io::Error::other(format!("{} (0x{code:08X})", e.message()))
}

fn text(b: &BSTR) -> String {
    String::from_utf16_lossy(b)
}

fn variant_i4(v: i32) -> VARIANT {
    let mut var = VARIANT::default();
    // SAFETY: plain VT_I4 variant; nothing to free.
    unsafe {
        let inner = &mut *var.Anonymous.Anonymous;
        inner.vt = VT_I4;
        inner.Anonymous.lVal = v;
    }
    var
}

fn service() -> io::Result<ITaskService> {
    unsafe {
        // The UI thread may already be in a single-threaded apartment; COM works either way.
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let s: ITaskService =
            CoCreateInstance(&TaskScheduler, None, CLSCTX_INPROC_SERVER).map_err(os_err)?;
        let empty = VARIANT::default();
        s.Connect(&empty, &empty, &empty, &empty).map_err(os_err)?;
        Ok(s)
    }
}

/// Resolve "$(@%SystemRoot%\system32\x.dll,-101)" style strings to their text.
pub(crate) fn indirect(s: &str) -> String {
    let t = s.trim();
    let src = match t.strip_prefix("$(").and_then(|r| r.strip_suffix(')')) {
        Some(inner) if inner.starts_with('@') => inner,
        _ if t.starts_with('@') => t,
        _ => return t.to_string(),
    };
    let w = wide(src);
    let mut buf = vec![0u16; 2048];
    match unsafe { SHLoadIndirectString(PCWSTR(w.as_ptr()), &mut buf, None) } {
        Ok(()) => {
            String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())])
        }
        Err(_) => String::new(),
    }
}

/// OLE automation date (days since 1899-12-30, local time) to Unix seconds; `None` for "never".
fn ole_date(d: f64) -> Option<i64> {
    // Dates before 1999 mean "never" (the API returns 1899-12-30 or 1999-11-30 for unset times).
    (d > 36_500.0).then(|| ((d - 25_569.0) * 86_400.0).round() as i64)
}

fn collect(folder: &ITaskFolder, out: &mut Vec<Task>) {
    unsafe {
        let folder_path = folder.Path().map(|b| text(&b)).unwrap_or_default();
        if let Ok(tasks) = folder.GetTasks(TASK_ENUM_HIDDEN.0) {
            let n = tasks.Count().unwrap_or(0);
            for i in 1..=n {
                let Ok(t) = tasks.get_Item(&variant_i4(i)) else {
                    continue;
                };
                let path = t.Path().map(|b| text(&b)).unwrap_or_default();
                let state = t.State().unwrap_or_default();
                let mut task = Task {
                    name: t.Name().map(|b| text(&b)).unwrap_or_default(),
                    folder: folder_path.clone(),
                    enabled: t.Enabled().map(|v| v.as_bool()).unwrap_or(false),
                    state: if state == TASK_STATE_RUNNING {
                        TaskState::Running
                    } else if state == TASK_STATE_DISABLED {
                        TaskState::Disabled
                    } else if state.0 == 2 || state.0 == 3 {
                        TaskState::Ready
                    } else {
                        TaskState::Other
                    },
                    author: String::new(),
                    description: String::new(),
                    command: String::new(),
                    last_run: t.LastRunTime().ok().and_then(ole_date),
                    next_run: t.NextRunTime().ok().and_then(ole_date),
                    last_result: t.LastTaskResult().unwrap_or(0),
                    path,
                };
                if let Ok(def) = t.Definition() {
                    if let Ok(info) = def.RegistrationInfo() {
                        let mut b = BSTR::new();
                        if info.Author(&mut b).is_ok() {
                            task.author = indirect(&text(&b));
                        }
                        let mut b = BSTR::new();
                        if info.Description(&mut b).is_ok() {
                            task.description = indirect(&text(&b));
                        }
                    }
                    if let Ok(actions) = def.Actions() {
                        let mut count = 0;
                        let _ = actions.Count(&mut count);
                        for a in 1..=count {
                            let Ok(action) = actions.get_Item(a) else {
                                continue;
                            };
                            let mut kind = Default::default();
                            if action.Type(&mut kind).is_err() || kind != TASK_ACTION_EXEC {
                                continue;
                            }
                            let Ok(exec) = action.cast::<IExecAction>() else {
                                continue;
                            };
                            let (mut p, mut args) = (BSTR::new(), BSTR::new());
                            let _ = exec.Path(&mut p);
                            let _ = exec.Arguments(&mut args);
                            let (p, args) = (text(&p), text(&args));
                            task.command = if args.is_empty() {
                                p
                            } else {
                                format!("{p} {args}")
                            };
                            break;
                        }
                    }
                }
                out.push(task);
            }
        }
        if let Ok(subs) = folder.GetFolders(0) {
            let n = subs.Count().unwrap_or(0);
            for i in 1..=n {
                if let Ok(f) = subs.get_Item(&variant_i4(i)) {
                    collect(&f, out);
                }
            }
        }
    }
}

/// Every task this user may see, hidden ones included, sorted by path.
pub fn list() -> io::Result<Vec<Task>> {
    let s = service()?;
    let root = unsafe { s.GetFolder(&BSTR::from("\\")) }.map_err(os_err)?;
    let mut out = Vec::new();
    collect(&root, &mut out);
    out.sort_by_key(|t| t.path.to_lowercase());
    Ok(out)
}

/// Whether a task is enabled; `None` when it does not exist.
pub fn enabled(path: &str) -> io::Result<Option<bool>> {
    let s = service()?;
    let root = unsafe { s.GetFolder(&BSTR::from("\\")) }.map_err(os_err)?;
    match unsafe { root.GetTask(&BSTR::from(path)) } {
        Ok(t) => Ok(Some(unsafe { t.Enabled() }.map_err(os_err)?.as_bool())),
        // ERROR_FILE_NOT_FOUND / ERROR_PATH_NOT_FOUND
        Err(e) if matches!(e.code().0 as u32, 0x8007_0002 | 0x8007_0003) => Ok(None),
        Err(e) => Err(os_err(e)),
    }
}

/// Enable or disable a task. Tasks owned by the system need administrator rights.
pub fn set_enabled(path: &str, on: bool) -> io::Result<()> {
    let s = service()?;
    let root = unsafe { s.GetFolder(&BSTR::from("\\")) }.map_err(os_err)?;
    let t = unsafe { root.GetTask(&BSTR::from(path)) }.map_err(os_err)?;
    unsafe { t.SetEnabled(if on { VARIANT_TRUE } else { VARIANT_FALSE }) }.map_err(os_err)
}

/// Create a task from its XML definition (or replace the one already at `path`). `system`
/// runs it as Local System, which needs administrator rights; otherwise it runs as the
/// signed-in user, only while they are signed in. The principal comes from the XML.
pub fn register_xml(path: &str, xml: &str, system: bool) -> io::Result<()> {
    register(path, xml, system, TASK_CREATE_OR_UPDATE.0)
}

/// Check a task definition as Task Scheduler would register it, without creating anything.
pub fn validate_xml(path: &str, xml: &str, system: bool) -> io::Result<()> {
    register(path, xml, system, TASK_VALIDATE_ONLY.0)
}

fn register(path: &str, xml: &str, system: bool, flags: i32) -> io::Result<()> {
    let s = service()?;
    let root = unsafe { s.GetFolder(&BSTR::from("\\")) }.map_err(os_err)?;
    let empty = VARIANT::default();
    let logon = if system {
        TASK_LOGON_SERVICE_ACCOUNT
    } else {
        TASK_LOGON_INTERACTIVE_TOKEN
    };
    match unsafe {
        root.RegisterTask(
            &BSTR::from(path),
            &BSTR::from(xml),
            flags,
            &empty,
            &empty,
            logon,
            &empty,
        )
    } {
        Ok(_) => Ok(()),
        // validating returns S_OK and no task, which the bindings report as an error with code 0
        Err(e) if e.code().0 == 0 && flags == TASK_VALIDATE_ONLY.0 => Ok(()),
        Err(e) => Err(os_err(e)),
    }
}

/// Delete a task; a task that is not there is not an error.
pub fn delete(path: &str) -> io::Result<()> {
    let s = service()?;
    let root = unsafe { s.GetFolder(&BSTR::from("\\")) }.map_err(os_err)?;
    match unsafe { root.DeleteTask(&BSTR::from(path), 0) } {
        Ok(()) => Ok(()),
        Err(e) if matches!(e.code().0 as u32, 0x8007_0002 | 0x8007_0003) => Ok(()),
        Err(e) => Err(os_err(e)),
    }
}

/// When one task last ran, with what result, and when it runs next; `None` when it does not
/// exist (or this user may not see it).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct RunInfo {
    pub enabled: bool,
    pub last_run: Option<i64>,
    pub last_result: i32,
    pub next_run: Option<i64>,
}

pub fn run_info(path: &str) -> io::Result<Option<RunInfo>> {
    let s = service()?;
    let root = unsafe { s.GetFolder(&BSTR::from("\\")) }.map_err(os_err)?;
    let t = match unsafe { root.GetTask(&BSTR::from(path)) } {
        Ok(t) => t,
        Err(e) if matches!(e.code().0 as u32, 0x8007_0002 | 0x8007_0003 | 0x8007_0005) => {
            return Ok(None);
        }
        Err(e) => return Err(os_err(e)),
    };
    unsafe {
        Ok(Some(RunInfo {
            enabled: t.Enabled().map(|b| b.as_bool()).unwrap_or(false),
            last_run: t.LastRunTime().ok().and_then(ole_date),
            last_result: t.LastTaskResult().unwrap_or(0),
            next_run: t.NextRunTime().ok().and_then(ole_date),
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_tasks() {
        let all = list().unwrap();
        assert!(!all.is_empty());
        assert!(
            all.iter()
                .all(|t| t.path.starts_with('\\') && !t.name.is_empty())
        );
        let first = &all[0];
        assert_eq!(enabled(&first.path).unwrap(), Some(first.enabled));
        assert_eq!(enabled(r"\RwmNoSuchTask\Nope").unwrap(), None);
        assert!(!result_is_failure(0x41303));
        assert!(result_is_failure(1));
        assert_eq!(ole_date(43_831.0), Some(1_577_836_800)); // 2020-01-01
        assert_eq!(ole_date(0.0), None);
    }
}
