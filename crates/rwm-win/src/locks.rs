//! Which programs keep a file open, found with the Restart Manager (the API installers use
//! to ask "close these programs first"). For a folder, the files inside it are checked.

use std::io;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{ERROR_MORE_DATA, WIN32_ERROR};
use windows::Win32::System::RestartManager::{
    CCH_RM_SESSION_KEY, RM_PROCESS_INFO, RmEndSession, RmGetList, RmRegisterResources, RmStartSession,
};
use windows::core::{PCWSTR, PWSTR};

/// Files of a folder checked at most.
pub const MAX_FILES: usize = 5000;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Locker {
    pub pid: u32,
    /// The name Windows shows for it (a window title or the service's display name).
    pub app: String,
    /// The service's short name when it is a service.
    pub service: String,
    /// RM_APP_TYPE: 1 main window, 2 other window, 3 service, 4 Explorer, 5 console, 1000 critical.
    pub kind: i32,
}

impl Locker {
    pub fn is_critical(&self) -> bool {
        self.kind == 1000
    }
    pub fn is_service(&self) -> bool {
        self.kind == 3
    }
    pub fn is_explorer(&self) -> bool {
        self.kind == 4
    }
}

fn err(e: WIN32_ERROR) -> io::Error {
    io::Error::from_raw_os_error(e.0 as i32)
}

fn wide(s: &Path) -> Vec<u16> {
    use std::os::windows::ffi::OsStrExt;
    s.as_os_str().encode_wide().chain(Some(0)).collect()
}

fn text(b: &[u16]) -> String {
    String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())])
}

/// The files to check for `path`: itself, or the files in a folder (links not followed).
pub fn files_of(path: &Path) -> Vec<PathBuf> {
    let Ok(m) = std::fs::symlink_metadata(path) else { return Vec::new() };
    if !m.is_dir() {
        return vec![path.to_path_buf()];
    }
    let mut out = Vec::new();
    let mut stack = vec![path.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        for e in rd.filter_map(Result::ok) {
            let Ok(t) = e.file_type() else { continue };
            if t.is_symlink() {
                continue;
            }
            if t.is_dir() {
                stack.push(e.path());
            } else {
                out.push(e.path());
                if out.len() >= MAX_FILES {
                    return out;
                }
            }
        }
    }
    out
}

/// Programs that have any of `files` open, one entry per process.
pub fn lockers(files: &[PathBuf]) -> io::Result<Vec<Locker>> {
    if files.is_empty() {
        return Ok(Vec::new());
    }
    let mut session = 0u32;
    let mut key = [0u16; CCH_RM_SESSION_KEY as usize + 1];
    let r = unsafe { RmStartSession(&mut session, None, PWSTR(key.as_mut_ptr())) };
    if r.is_err() {
        return Err(err(r));
    }
    let result = (|| {
        let names: Vec<Vec<u16>> = files.iter().map(|f| wide(f)).collect();
        for chunk in names.chunks(500) {
            let ptrs: Vec<PCWSTR> = chunk.iter().map(|n| PCWSTR(n.as_ptr())).collect();
            let r = unsafe { RmRegisterResources(session, Some(&ptrs), None, None) };
            if r.is_err() {
                return Err(err(r));
            }
        }
        let mut list: Vec<RM_PROCESS_INFO> = Vec::new();
        loop {
            let (mut needed, mut count, mut reasons) = (0u32, list.len() as u32, 0u32);
            let r = unsafe {
                RmGetList(session, &mut needed, &mut count, if list.is_empty() { None } else { Some(list.as_mut_ptr()) }, &mut reasons)
            };
            if r == ERROR_MORE_DATA {
                list = vec![RM_PROCESS_INFO::default(); needed as usize + 4];
                continue;
            }
            if r.is_err() {
                return Err(err(r));
            }
            list.truncate(count as usize);
            break;
        }
        let mut out: Vec<Locker> = Vec::new();
        for p in list {
            let pid = p.Process.dwProcessId;
            if out.iter().any(|l| l.pid == pid) {
                continue;
            }
            out.push(Locker { pid, app: text(&p.strAppName), service: text(&p.strServiceShortName), kind: p.ApplicationType.0 });
        }
        Ok(out)
    })();
    unsafe {
        let _ = RmEndSession(session);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::windows::fs::OpenOptionsExt;

    #[test]
    fn finds_this_process() {
        let dir = std::env::temp_dir().join(format!("rwm-locks-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let file = dir.join("held.txt");
        std::fs::write(&file, b"x").unwrap();
        {
            // opened without sharing, as an editor holding a document would
            let _held = std::fs::OpenOptions::new().read(true).share_mode(0).open(&file).unwrap();
            let found = lockers(&files_of(&dir)).unwrap();
            assert!(found.iter().any(|l| l.pid == std::process::id()), "{found:?}");
        }
        assert!(lockers(&files_of(&file)).unwrap().iter().all(|l| l.pid != std::process::id()));
        std::fs::remove_dir_all(&dir).unwrap();
        assert!(files_of(&dir).is_empty());
    }
}
