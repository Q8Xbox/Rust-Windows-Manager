//! A private, local-only named pipe between the UI (server) and the broker (client).
//!
//! Security model:
//! * The unelevated UI creates the pipe (first instance only, remote clients rejected)
//!   with a DACL that admits only the current user, Administrators and SYSTEM.
//! * The UI accepts exactly one client and checks its PID equals the broker it launched.
//! * The broker checks the pipe's server PID equals the parent PID it was given and that
//!   the parent runs the same executable as itself.
//! * The broker is the client, so no unelevated process can drive an elevated listener.

use crate::process::{ProcessHandle, image_path, same_file, wide};
use std::fs::File;
use std::io;
use std::os::windows::io::{AsRawHandle, FromRawHandle};
use std::sync::mpsc;
use std::time::Duration;
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSidToStringSidW, ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
};
use windows::Win32::Security::{
    GetTokenInformation, PSECURITY_DESCRIPTOR, SECURITY_ATTRIBUTES, TOKEN_QUERY, TOKEN_USER, TokenUser,
};
use windows::Win32::Storage::FileSystem::{FILE_FLAG_FIRST_PIPE_INSTANCE, PIPE_ACCESS_DUPLEX};
use windows::Win32::System::Pipes::{
    ConnectNamedPipe, CreateNamedPipeW, GetNamedPipeClientProcessId, GetNamedPipeServerProcessId,
    PIPE_READMODE_BYTE, PIPE_REJECT_REMOTE_CLIENTS, PIPE_TYPE_BYTE, PIPE_WAIT,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{PCWSTR, PWSTR};

pub fn pipe_path(name: &str) -> String {
    format!(r"\\.\pipe\{name}")
}

/// A fresh, unguessable pipe name.
pub fn random_name() -> String {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher, Hasher};
    let mut h = RandomState::new().build_hasher();
    h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap_or_default().as_nanos());
    let a = h.finish();
    let b = RandomState::new().build_hasher().finish();
    format!("rwm-broker-{}-{a:016x}{b:016x}", std::process::id())
}

/// The SID of the account this process runs as, e.g. `S-1-5-21-…`.
pub fn current_user_sid() -> io::Result<String> {
    unsafe {
        let mut token = HANDLE::default();
        OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &mut token).map_err(io::Error::other)?;
        let mut len = 0u32;
        let _ = GetTokenInformation(token, TokenUser, None, 0, &mut len);
        let mut buf = vec![0u8; len as usize];
        let r = GetTokenInformation(token, TokenUser, Some(buf.as_mut_ptr() as *mut _), len, &mut len);
        let _ = CloseHandle(token);
        r.map_err(io::Error::other)?;
        let user = &*(buf.as_ptr() as *const TOKEN_USER);
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(user.User.Sid, &mut s).map_err(io::Error::other)?;
        let out = s.to_string().map_err(io::Error::other);
        let _ = LocalFree(Some(HLOCAL(s.0 as *mut _)));
        out
    }
}

/// Server side (UI). Owns the pipe until a verified client connects.
pub struct PipeServer {
    handle: HANDLE,
}

unsafe impl Send for PipeServer {}

impl PipeServer {
    pub fn create(name: &str) -> io::Result<Self> {
        let sddl = format!("D:P(A;;GA;;;{})(A;;GA;;;BA)(A;;GA;;;SY)", current_user_sid()?);
        unsafe {
            let mut sd = PSECURITY_DESCRIPTOR::default();
            ConvertStringSecurityDescriptorToSecurityDescriptorW(
                PCWSTR(wide(&sddl).as_ptr()),
                SDDL_REVISION_1,
                &mut sd,
                None,
            )
            .map_err(io::Error::other)?;
            let sa = SECURITY_ATTRIBUTES {
                nLength: size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: sd.0,
                bInheritHandle: false.into(),
            };
            let h = CreateNamedPipeW(
                PCWSTR(wide(pipe_path(name)).as_ptr()),
                PIPE_ACCESS_DUPLEX | FILE_FLAG_FIRST_PIPE_INSTANCE,
                PIPE_TYPE_BYTE | PIPE_READMODE_BYTE | PIPE_WAIT | PIPE_REJECT_REMOTE_CLIENTS,
                1,
                64 * 1024,
                64 * 1024,
                0,
                Some(&sa),
            );
            let _ = LocalFree(Some(HLOCAL(sd.0)));
            if h.is_invalid() {
                return Err(io::Error::last_os_error());
            }
            Ok(Self { handle: h })
        }
    }

    /// Wait for the broker to connect, then verify it is `expected` (by PID).
    /// Gives up after `timeout` or as soon as the broker process exits.
    pub fn accept(self, expected: &ProcessHandle, timeout: Duration) -> io::Result<File> {
        let raw = self.handle.0 as usize;
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let r = unsafe { ConnectNamedPipe(HANDLE(raw as *mut _), None) };
            // ERROR_PIPE_CONNECTED (535) means the client connected before we waited: success.
            let ok = r.is_ok() || r.as_ref().err().is_some_and(|e| e.code().0 as u32 == 0x8007_0217);
            let _ = tx.send(ok);
        });
        let deadline = std::time::Instant::now() + timeout;
        loop {
            match rx.recv_timeout(Duration::from_millis(100)) {
                Ok(true) => break,
                Ok(false) => return Err(io::Error::other("pipe connection failed")),
                Err(mpsc::RecvTimeoutError::Disconnected) => return Err(io::Error::other("pipe thread died")),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    let exited = unsafe {
                        windows::Win32::System::Threading::WaitForSingleObject(expected.raw(), 0)
                            == windows::Win32::Foundation::WAIT_OBJECT_0
                    };
                    if exited || std::time::Instant::now() >= deadline {
                        // Unblock ConnectNamedPipe by closing the handle; the thread then reports failure.
                        unsafe {
                            let _ = CloseHandle(self.handle);
                        }
                        std::mem::forget(self);
                        return Err(io::Error::new(
                            io::ErrorKind::TimedOut,
                            if exited { "the broker exited before connecting" } else { "the broker did not connect in time" },
                        ));
                    }
                }
            }
        }
        let mut client_pid = 0u32;
        unsafe { GetNamedPipeClientProcessId(self.handle, &mut client_pid) }.map_err(io::Error::other)?;
        if client_pid != expected.pid() {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                format!("unexpected pipe client {client_pid} (expected {})", expected.pid()),
            ));
        }
        let file = unsafe { File::from_raw_handle(self.handle.0 as _) };
        std::mem::forget(self);
        Ok(file)
    }
}

impl Drop for PipeServer {
    fn drop(&mut self) {
        unsafe {
            let _ = CloseHandle(self.handle);
        }
    }
}

/// Client side (broker): connect and verify the server is our parent running our own exe.
pub fn connect_to_parent(name: &str, parent_pid: u32) -> io::Result<File> {
    let file = std::fs::OpenOptions::new().read(true).write(true).open(pipe_path(name))?;
    let mut server_pid = 0u32;
    unsafe { GetNamedPipeServerProcessId(HANDLE(file.as_raw_handle() as *mut _), &mut server_pid) }
        .map_err(io::Error::other)?;
    if server_pid != parent_pid {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "pipe server is not the parent process"));
    }
    let me = std::env::current_exe()?;
    if !same_file(&image_path(parent_pid)?, &me) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "parent runs a different executable"));
    }
    Ok(file)
}
