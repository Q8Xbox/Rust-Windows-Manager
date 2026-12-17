//! Process identity, elevation and launching the elevated broker.

use std::ffi::OsStr;
use std::io;
use std::os::windows::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HWND};
use windows::Win32::Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation};
use windows::Win32::System::Threading::{
    GetCurrentProcess, GetProcessId, OpenProcess, OpenProcessToken, PROCESS_NAME_WIN32,
    PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
};
use windows::Win32::UI::Shell::{SEE_MASK_NOASYNC, SEE_MASK_NOCLOSEPROCESS, SHELLEXECUTEINFOW, ShellExecuteExW};
use windows::Win32::UI::WindowsAndMessaging::{SW_HIDE, SW_SHOWNORMAL};
use windows::core::PCWSTR;

pub(crate) fn wide(s: impl AsRef<OsStr>) -> Vec<u16> {
    s.as_ref().encode_wide().chain(std::iter::once(0)).collect()
}

/// An owned process handle, closed on drop.
pub struct ProcessHandle(pub(crate) HANDLE);

unsafe impl Send for ProcessHandle {}

impl ProcessHandle {
    pub fn pid(&self) -> u32 {
        unsafe { GetProcessId(self.0) }
    }
    pub fn raw(&self) -> HANDLE {
        self.0
    }

    /// Wait up to `ms` for the process to exit; returns its exit code if it did.
    pub fn wait_exit(&self, ms: u32) -> Option<u32> {
        unsafe {
            if windows::Win32::System::Threading::WaitForSingleObject(self.0, ms) != windows::Win32::Foundation::WAIT_OBJECT_0 {
                return None;
            }
            let mut code = 0u32;
            windows::Win32::System::Threading::GetExitCodeProcess(self.0, &mut code).ok()?;
            Some(code)
        }
    }
}

impl Drop for ProcessHandle {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.0);
        }
    }
}

/// True when the current process token is elevated.
pub fn is_elevated() -> bool {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).is_err() {
            return false;
        }
        let mut e = TOKEN_ELEVATION::default();
        let mut len = 0u32;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            Some(&mut e as *mut _ as *mut _),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut len,
        )
        .is_ok();
        let _ = CloseHandle(token);
        ok && e.TokenIsElevated != 0
    }
}

/// Full image path of another process.
pub fn image_path(pid: u32) -> io::Result<PathBuf> {
    unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).map_err(io::Error::other)?;
        let h = ProcessHandle(h);
        let mut buf = vec![0u16; 32768];
        let mut len = buf.len() as u32;
        QueryFullProcessImageNameW(h.0, PROCESS_NAME_WIN32, windows::core::PWSTR(buf.as_mut_ptr()), &mut len)
            .map_err(io::Error::other)?;
        Ok(PathBuf::from(String::from_utf16_lossy(&buf[..len as usize])))
    }
}

pub fn same_file(a: &Path, b: &Path) -> bool {
    match (a.canonicalize(), b.canonicalize()) {
        (Ok(x), Ok(y)) => x.as_os_str().eq_ignore_ascii_case(y.as_os_str()),
        _ => false,
    }
}

#[derive(Debug)]
pub enum LaunchError {
    /// The user dismissed the UAC prompt.
    Cancelled,
    Other(io::Error),
}

impl std::fmt::Display for LaunchError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            LaunchError::Cancelled => write!(f, "the administrator prompt was declined"),
            LaunchError::Other(e) => write!(f, "{e}"),
        }
    }
}

/// Start `exe args` through the UAC prompt ("runas"), hidden, and return its handle.
/// With `elevate = false` it starts normally (used by tests).
pub fn launch(exe: &Path, args: &str, elevate: bool) -> Result<ProcessHandle, LaunchError> {
    shell_execute(exe, args, if elevate { "runas" } else { "open" }, false)
}

/// Start a program the user will see and work with (e.g. an uninstaller). Windows shows
/// the permission prompt itself when the program asks for administrator rights.
pub fn launch_shown(exe: &Path, args: &str) -> Result<ProcessHandle, LaunchError> {
    shell_execute(exe, args, "open", true)
}

fn shell_execute(exe: &Path, args: &str, verb: &str, shown: bool) -> Result<ProcessHandle, LaunchError> {
    let file = wide(exe);
    let params = wide(args);
    let verb = wide(verb);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: size_of::<SHELLEXECUTEINFOW>() as u32,
        fMask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC,
        hwnd: HWND::default(),
        lpVerb: PCWSTR(verb.as_ptr()),
        lpFile: PCWSTR(file.as_ptr()),
        lpParameters: PCWSTR(params.as_ptr()),
        nShow: if shown { SW_SHOWNORMAL.0 } else { SW_HIDE.0 },
        ..Default::default()
    };
    match unsafe { ShellExecuteExW(&mut info) } {
        Ok(()) if !info.hProcess.is_invalid() => Ok(ProcessHandle(info.hProcess)),
        Ok(()) => Err(LaunchError::Other(io::Error::other("no process handle returned"))),
        // ERROR_CANCELLED (1223) as HRESULT 0x800704C7
        Err(e) if e.code().0 as u32 == 0x8007_04C7 => Err(LaunchError::Cancelled),
        Err(e) => Err(LaunchError::Other(io::Error::other(e))),
    }
}
