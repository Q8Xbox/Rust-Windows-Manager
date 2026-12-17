//! Running processes, read in one call the way Task Manager does
//! (no handle is opened per process, so protected processes are listed too).

use std::io;
use windows::Wdk::System::SystemInformation::{NtQuerySystemInformation, SystemProcessInformation};
use windows::Win32::Foundation::CloseHandle;
use windows::Win32::System::Threading::{OpenProcess, PROCESS_TERMINATE, TerminateProcess};

#[derive(Debug, Clone, Default)]
pub struct Proc {
    pub pid: u32,
    pub parent: u32,
    pub name: String,
    pub session: u32,
    pub threads: u32,
    /// Private working set in bytes (what Task Manager shows as "Memory").
    pub memory: u64,
    /// Kernel + user processor time in 100 ns units.
    pub cpu_time: u64,
}

#[repr(C)]
struct UnicodeString {
    length: u16,
    maximum_length: u16,
    buffer: *const u16,
}

/// Leading part of SYSTEM_PROCESS_INFORMATION; this layout has been stable since Windows Vista.
#[repr(C)]
struct RawProcess {
    next_entry_offset: u32,
    number_of_threads: u32,
    working_set_private_size: i64,
    hard_fault_count: u32,
    number_of_threads_high_watermark: u32,
    cycle_time: u64,
    create_time: i64,
    user_time: i64,
    kernel_time: i64,
    image_name: UnicodeString,
    base_priority: i32,
    unique_process_id: usize,
    inherited_from_unique_process_id: usize,
    handle_count: u32,
    session_id: u32,
}

const STATUS_INFO_LENGTH_MISMATCH: i32 = 0xC000_0004_u32 as i32;

pub fn list() -> io::Result<Vec<Proc>> {
    let mut buf: Vec<u64> = vec![0; 64 * 1024];
    loop {
        let mut needed = 0u32;
        let bytes = (buf.len() * 8) as u32;
        let status = unsafe { NtQuerySystemInformation(SystemProcessInformation, buf.as_mut_ptr().cast(), bytes, &mut needed) };
        if status.0 == STATUS_INFO_LENGTH_MISMATCH {
            // Processes may start between the two calls: leave some room.
            buf = vec![0; (needed as usize + 64 * 1024).div_ceil(8)];
            continue;
        }
        if status.0 < 0 {
            return Err(io::Error::other(format!("NtQuerySystemInformation failed: 0x{:08X}", status.0)));
        }
        break;
    }
    let base = buf.as_ptr() as *const u8;
    let mut out = Vec::new();
    let mut off = 0usize;
    loop {
        // SAFETY: the kernel filled a chain of records inside `buf`, each starting on an 8-byte boundary.
        let p = unsafe { &*(base.add(off) as *const RawProcess) };
        let name = if p.image_name.buffer.is_null() || p.image_name.length == 0 {
            if p.unique_process_id == 0 { "System Idle Process".to_string() } else { String::new() }
        } else {
            let s = unsafe { std::slice::from_raw_parts(p.image_name.buffer, p.image_name.length as usize / 2) };
            String::from_utf16_lossy(s)
        };
        if p.unique_process_id != 0 {
            out.push(Proc {
                pid: p.unique_process_id as u32,
                parent: p.inherited_from_unique_process_id as u32,
                name,
                session: p.session_id,
                threads: p.number_of_threads,
                memory: p.working_set_private_size.max(0) as u64,
                cpu_time: (p.user_time.max(0) + p.kernel_time.max(0)) as u64,
            });
        }
        if p.next_entry_offset == 0 {
            break;
        }
        off += p.next_entry_offset as usize;
        if off >= buf.len() * 8 {
            break;
        }
    }
    Ok(out)
}

/// Processes Windows cannot run without; ending one crashes or logs off the session.
pub fn is_critical(name: &str, pid: u32) -> bool {
    const CRITICAL: &[&str] = &[
        "System", "Registry", "Secure System", "Memory Compression", "smss.exe", "csrss.exe", "wininit.exe",
        "winlogon.exe", "services.exe", "lsass.exe", "lsaiso.exe", "fontdrvhost.exe", "dwm.exe", "svchost.exe",
        "LsaIso.exe", "MsMpEng.exe", "MsMpEngCP.exe", "NisSrv.exe", "SecurityHealthService.exe",
    ];
    pid <= 4 || pid == std::process::id() || CRITICAL.iter().any(|c| c.eq_ignore_ascii_case(name))
}

/// End a process. Fails with PermissionDenied for processes running with more rights than ours.
pub fn terminate(pid: u32) -> io::Result<()> {
    unsafe {
        let h = OpenProcess(PROCESS_TERMINATE, false, pid).map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
        let r = TerminateProcess(h, 1);
        let _ = CloseHandle(h);
        r.map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_this_process() {
        let ps = list().unwrap();
        let me = ps.iter().find(|p| p.pid == std::process::id()).expect("own process listed");
        assert!(me.memory > 0 && me.threads > 0);
        assert!(me.name.to_ascii_lowercase().ends_with(".exe"));
        assert!(ps.iter().any(|p| p.pid == 4), "System is listed");
        assert!(is_critical("CSRSS.EXE", 1234));
        assert!(!is_critical("notepad.exe", 1234));
    }
}
