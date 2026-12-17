//! Windows services through the Service Control Manager: the list with status and
//! description, and changing a start type (the SCM then updates the registry itself).

use crate::process::wide;
use std::io;
use windows::Win32::System::Services::{
    ChangeServiceConfigW, CloseServiceHandle, ControlService, ENUM_SERVICE_STATUS_PROCESSW,
    ENUM_SERVICE_TYPE, EnumServicesStatusExW, OpenSCManagerW, OpenServiceW, QUERY_SERVICE_CONFIGW,
    QueryServiceConfig2W, QueryServiceConfigW, QueryServiceStatus, SC_ENUM_PROCESS_INFO, SC_HANDLE,
    SC_MANAGER_CONNECT, SC_MANAGER_ENUMERATE_SERVICE, SERVICE_CHANGE_CONFIG,
    SERVICE_CONFIG_DESCRIPTION, SERVICE_CONTROL_STOP, SERVICE_DESCRIPTIONW, SERVICE_ERROR,
    SERVICE_NO_CHANGE, SERVICE_QUERY_CONFIG, SERVICE_QUERY_STATUS, SERVICE_RUNNING, SERVICE_START,
    SERVICE_START_TYPE, SERVICE_STATE_ALL, SERVICE_STATUS, SERVICE_STOP, SERVICE_STOPPED,
    SERVICE_WIN32, StartServiceW,
};
use windows::core::{PCWSTR, PWSTR};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Stopped,
    Running,
    /// Starting, stopping, pausing or paused.
    Changing,
}

#[derive(Debug, Clone)]
pub struct Service {
    pub name: String,
    pub display: String,
    pub description: String,
    pub status: Status,
    pub pid: u32,
    /// The program that runs the service, as registered (may contain arguments).
    pub image: String,
    /// A per-user service template or instance: Windows recreates its settings, so it is not offered.
    pub per_user: bool,
}

struct Handle(SC_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseServiceHandle(self.0);
        }
    }
}

fn os_err(e: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(e.code().0 & 0xFFFF)
}

fn manager(access: u32) -> io::Result<Handle> {
    unsafe {
        OpenSCManagerW(PCWSTR::null(), PCWSTR::null(), access)
            .map(Handle)
            .map_err(os_err)
    }
}

unsafe fn pwstr(p: PWSTR) -> String {
    if p.is_null() {
        String::new()
    } else {
        unsafe { p.to_string().unwrap_or_default() }
    }
}

/// Every Win32 service (drivers are not listed).
pub fn list() -> io::Result<Vec<Service>> {
    let scm = manager(SC_MANAGER_CONNECT | SC_MANAGER_ENUMERATE_SERVICE)?;
    let mut buf: Vec<u64> = Vec::new();
    let (mut needed, mut count) = (0u32, 0u32);
    let mut resume = 0u32;
    // First call sizes the buffer.
    let _ = unsafe {
        EnumServicesStatusExW(
            scm.0,
            SC_ENUM_PROCESS_INFO,
            SERVICE_WIN32,
            SERVICE_STATE_ALL,
            None,
            &mut needed,
            &mut count,
            Some(&mut resume),
            PCWSTR::null(),
        )
    };
    let mut out = Vec::new();
    loop {
        buf.resize((needed as usize).div_ceil(8) + 512, 0);
        let bytes =
            unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, buf.len() * 8) };
        let r = unsafe {
            EnumServicesStatusExW(
                scm.0,
                SC_ENUM_PROCESS_INFO,
                SERVICE_WIN32,
                SERVICE_STATE_ALL,
                Some(bytes),
                &mut needed,
                &mut count,
                Some(&mut resume),
                PCWSTR::null(),
            )
        };
        let items = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr() as *const ENUM_SERVICE_STATUS_PROCESSW,
                count as usize,
            )
        };
        for s in items {
            let st = &s.ServiceStatusProcess;
            let name = unsafe { pwstr(s.lpServiceName) };
            let (image, description) = details(&scm, &name);
            out.push(Service {
                display: unsafe { pwstr(s.lpDisplayName) },
                description,
                status: if st.dwCurrentState == SERVICE_RUNNING {
                    Status::Running
                } else if st.dwCurrentState == SERVICE_STOPPED {
                    Status::Stopped
                } else {
                    Status::Changing
                },
                pid: st.dwProcessId,
                image,
                per_user: st.dwServiceType.0 & 0xC0 != 0,
                name,
            });
        }
        match r {
            Ok(()) => break,
            // ERROR_MORE_DATA: continue from `resume`.
            Err(e) if e.code().0 & 0xFFFF == 234 => continue,
            Err(e) => return Err(os_err(e)),
        }
    }
    out.sort_by_key(|s| s.display.to_lowercase());
    Ok(out)
}

/// The image path and the description; empty strings when the service cannot be queried.
fn details(scm: &Handle, name: &str) -> (String, String) {
    let w = wide(name);
    let Ok(h) = (unsafe { OpenServiceW(scm.0, PCWSTR(w.as_ptr()), SERVICE_QUERY_CONFIG) }) else {
        return (String::new(), String::new());
    };
    let h = Handle(h);
    let mut image = String::new();
    let mut needed = 0u32;
    let _ = unsafe { QueryServiceConfigW(h.0, None, 0, &mut needed) };
    if needed > 0 {
        let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
        let p = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
        if unsafe { QueryServiceConfigW(h.0, Some(p), needed, &mut needed) }.is_ok() {
            image = unsafe { pwstr((*p).lpBinaryPathName) };
        }
    }
    let mut description = String::new();
    let mut needed = 0u32;
    let _ = unsafe { QueryServiceConfig2W(h.0, SERVICE_CONFIG_DESCRIPTION, None, &mut needed) };
    if needed > 0 {
        let mut buf = vec![0u64; (needed as usize).div_ceil(8)];
        let bytes =
            unsafe { std::slice::from_raw_parts_mut(buf.as_mut_ptr() as *mut u8, needed as usize) };
        if unsafe {
            QueryServiceConfig2W(h.0, SERVICE_CONFIG_DESCRIPTION, Some(bytes), &mut needed)
        }
        .is_ok()
        {
            let d = buf.as_ptr() as *const SERVICE_DESCRIPTIONW;
            description = unsafe { pwstr((*d).lpDescription) };
        }
    }
    (image, description)
}

/// The start type the Service Control Manager reports (0–4).
pub fn start_type(name: &str) -> io::Result<u32> {
    let scm = manager(SC_MANAGER_CONNECT)?;
    let w = wide(name);
    let h = Handle(
        unsafe { OpenServiceW(scm.0, PCWSTR(w.as_ptr()), SERVICE_QUERY_CONFIG) }.map_err(os_err)?,
    );
    let mut needed = 0u32;
    let _ = unsafe { QueryServiceConfigW(h.0, None, 0, &mut needed) };
    let mut buf = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    let p = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
    unsafe { QueryServiceConfigW(h.0, Some(p), needed, &mut needed) }.map_err(os_err)?;
    Ok(unsafe { (*p).dwStartType.0 })
}

/// Set the start type (2 automatic, 3 manual, 4 disabled). Needs administrator rights.
/// Per-user services and drivers are refused.
pub fn set_start(name: &str, start: u32) -> io::Result<()> {
    if !(2..=4).contains(&start) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "start type must be 2, 3 or 4",
        ));
    }
    let scm = manager(SC_MANAGER_CONNECT)?;
    let w = wide(name);
    let h = Handle(
        unsafe {
            OpenServiceW(
                scm.0,
                PCWSTR(w.as_ptr()),
                SERVICE_QUERY_CONFIG | SERVICE_CHANGE_CONFIG,
            )
        }
        .map_err(os_err)?,
    );
    let mut needed = 0u32;
    let _ = unsafe { QueryServiceConfigW(h.0, None, 0, &mut needed) };
    let mut buf = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    let p = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
    unsafe { QueryServiceConfigW(h.0, Some(p), needed, &mut needed) }.map_err(os_err)?;
    let kind = unsafe { (*p).dwServiceType.0 };
    if kind & SERVICE_WIN32.0 == 0 || kind & 0xC0 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{name} is not a system-wide Win32 service"),
        ));
    }
    unsafe {
        ChangeServiceConfigW(
            h.0,
            ENUM_SERVICE_TYPE(SERVICE_NO_CHANGE),
            SERVICE_START_TYPE(start),
            SERVICE_ERROR(SERVICE_NO_CHANGE),
            PCWSTR::null(),
            PCWSTR::null(),
            None,
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
            PCWSTR::null(),
        )
    }
    .map_err(os_err)
}

/// Whether a service is running; `None` when there is no such service. A service on its way
/// up or down counts as where it is going.
pub fn running(name: &str) -> io::Result<Option<bool>> {
    let scm = manager(SC_MANAGER_CONNECT)?;
    let w = wide(name);
    let h = match unsafe { OpenServiceW(scm.0, PCWSTR(w.as_ptr()), SERVICE_QUERY_STATUS) } {
        Ok(h) => Handle(h),
        // ERROR_SERVICE_DOES_NOT_EXIST
        Err(e) if e.code().0 & 0xFFFF == 1060 => return Ok(None),
        Err(e) => return Err(os_err(e)),
    };
    let mut st = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(h.0, &mut st) }.map_err(os_err)?;
    // stopped (1) and stop pending (3) are on the way down
    Ok(Some(!matches!(st.dwCurrentState.0, 1 | 3)))
}

/// Start or stop a service, then wait (up to 30 seconds) until it gets there. Needs
/// administrator rights. Per-user services and drivers are refused.
pub fn set_running(name: &str, run: bool) -> io::Result<()> {
    let scm = manager(SC_MANAGER_CONNECT)?;
    let w = wide(name);
    let h = Handle(
        unsafe {
            OpenServiceW(
                scm.0,
                PCWSTR(w.as_ptr()),
                SERVICE_QUERY_STATUS | SERVICE_QUERY_CONFIG | SERVICE_START | SERVICE_STOP,
            )
        }
        .map_err(os_err)?,
    );
    let mut needed = 0u32;
    let _ = unsafe { QueryServiceConfigW(h.0, None, 0, &mut needed) };
    let mut buf = vec![0u64; (needed as usize).div_ceil(8).max(1)];
    let p = buf.as_mut_ptr() as *mut QUERY_SERVICE_CONFIGW;
    unsafe { QueryServiceConfigW(h.0, Some(p), needed, &mut needed) }.map_err(os_err)?;
    let kind = unsafe { (*p).dwServiceType.0 };
    if kind & SERVICE_WIN32.0 == 0 || kind & 0xC0 != 0 {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{name} is not a system-wide Win32 service"),
        ));
    }
    let mut st = SERVICE_STATUS::default();
    unsafe { QueryServiceStatus(h.0, &mut st) }.map_err(os_err)?;
    let target = if run {
        SERVICE_RUNNING
    } else {
        SERVICE_STOPPED
    };
    if st.dwCurrentState != target {
        let r = if run {
            unsafe { StartServiceW(h.0, None) }
        } else {
            unsafe { ControlService(h.0, SERVICE_CONTROL_STOP, &mut st) }
        };
        match r {
            Ok(()) => {}
            // already running (1056) / not running (1062): someone else got there first
            Err(e) if matches!(e.code().0 & 0xFFFF, 1056 | 1062) => {}
            Err(e) => return Err(os_err(e)),
        }
    }
    let until = std::time::Instant::now() + std::time::Duration::from_secs(30);
    loop {
        unsafe { QueryServiceStatus(h.0, &mut st) }.map_err(os_err)?;
        if st.dwCurrentState == target {
            return Ok(());
        }
        if std::time::Instant::now() > until {
            return Err(io::Error::new(
                io::ErrorKind::TimedOut,
                format!(
                    "{name} did not {} within 30 seconds",
                    if run { "start" } else { "stop" }
                ),
            ));
        }
        std::thread::sleep(std::time::Duration::from_millis(250));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_services() {
        let all = list().unwrap();
        assert!(all.len() > 50, "only {} services", all.len());
        let rpc = all
            .iter()
            .find(|s| s.name.eq_ignore_ascii_case("RpcSs"))
            .expect("RpcSs listed");
        assert_eq!(rpc.status, Status::Running);
        assert!(!rpc.description.is_empty() && !rpc.image.is_empty());
        assert!(set_start("RpcSs", 9).is_err());
        assert_eq!(running("RpcSs").unwrap(), Some(true));
        assert_eq!(running("RwmNoSuchService").unwrap(), None);
    }
}
