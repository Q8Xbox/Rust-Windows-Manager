//! Repairs (see `rwm_core::repair`): fixed Windows tools, run without a window, with their
//! progress read from their output. System file check, image repair, disk scan and network reset
//! need administrator rights; the rest run as the signed-in user.

use rwm_core::repair::{Repair, RepairOutcome, RestorePoint, Verdict, last_percent};
use std::io::{self, Read};
use std::os::windows::ffi::OsStrExt;
use std::os::windows::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const CREATE_NO_WINDOW: u32 = 0x0800_0000;

fn system32(exe: &str) -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    Path::new(&root).join("System32").join(exe)
}

fn system_drive() -> String {
    std::env::var("SystemDrive").ok().filter(|d| d.len() == 2 && d.ends_with(':')).unwrap_or_else(|| "C:".into())
}

/// Output of a tool: UTF-16 when it has NUL bytes between characters (sfc), else UTF-8/OEM.
fn decode(bytes: &[u8]) -> String {
    let nuls = bytes.iter().skip(1).step_by(2).filter(|&&b| b == 0).count();
    if bytes.len() >= 4 && nuls * 3 > bytes.len() / 2 {
        let units: Vec<u16> = bytes.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect();
        String::from_utf16_lossy(&units)
    } else {
        String::from_utf8_lossy(bytes).into_owned()
    }
}

/// Run a tool, reporting each new percentage it prints. Returns its exit code and output.
fn run_tool(exe: &Path, args: &[&str], progress: &mut dyn FnMut(u8)) -> io::Result<(i32, String)> {
    let mut child = Command::new(exe)
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .creation_flags(CREATE_NO_WINDOW)
        .spawn()?;
    let mut out = child.stdout.take().ok_or_else(|| io::Error::other("no output"))?;
    let mut err = child.stderr.take().ok_or_else(|| io::Error::other("no output"))?;
    // stderr in the background, so a full pipe can never stall the tool
    let err_reader = std::thread::spawn(move || {
        let mut v = Vec::new();
        let _ = err.read_to_end(&mut v);
        v
    });
    let mut all = Vec::new();
    // ASCII view of the last few hundred bytes: digits and '%' survive both encodings
    let mut tail = String::new();
    let mut last = None;
    let mut buf = [0u8; 4096];
    loop {
        let n = out.read(&mut buf)?;
        if n == 0 {
            break;
        }
        all.extend_from_slice(&buf[..n]);
        tail.extend(buf[..n].iter().filter(|&&b| b != 0 && b.is_ascii()).map(|&b| b as char));
        if tail.len() > 400 {
            tail.drain(..tail.len() - 200);
        }
        // the bar only moves forward, whatever stages a tool goes through
        if let Some(p) = last_percent(&tail)
            && last.is_none_or(|l| p > l)
        {
            last = Some(p);
            progress(p);
        }
    }
    let status = child.wait()?;
    all.extend(err_reader.join().unwrap_or_default());
    Ok((status.code().unwrap_or(-1), decode(&all)))
}

/// The meaningful lines of a tool's output, for an error message.
fn summary(text: &str) -> String {
    let lines: Vec<&str> = text
        .lines()
        .flat_map(|l| l.split('\r'))
        .map(str::trim)
        .filter(|l| !l.is_empty() && last_percent(l).is_none() && !l.starts_with("The DISM log file") && !l.starts_with("Deployment Image") && !l.starts_with("Version:") && !l.starts_with("Image Version"))
        .collect();
    let keep = lines.len().saturating_sub(3);
    lines[keep..].join(" ")
}

/// Run one repair here (the caller has the rights it needs).
pub fn run(repair: Repair, progress: &mut dyn FnMut(u8)) -> io::Result<RepairOutcome> {
    let (verdict, detail) = match repair {
        Repair::SystemFiles => system_files(progress)?,
        Repair::WindowsImage => windows_image(progress)?,
        Repair::DiskScan => disk_scan(progress)?,
        Repair::DiskAtRestart => {
            let (code, text) = run_tool(&system32("fsutil.exe"), &["dirty", "set", &system_drive()], &mut |_| {})?;
            if code != 0 {
                return Err(tool_error("fsutil", code, &text));
            }
            (Verdict::AfterRestart, String::new())
        }
        Repair::FlushDns => {
            let (code, text) = run_tool(&system32("ipconfig.exe"), &["/flushdns"], &mut |_| {})?;
            if code != 0 {
                return Err(tool_error("ipconfig", code, &text));
            }
            (Verdict::Done, String::new())
        }
        Repair::NetworkReset => {
            let netsh = system32("netsh.exe");
            let (code, text) = run_tool(&netsh, &["winsock", "reset"], &mut |_| {})?;
            if code != 0 {
                return Err(tool_error("netsh winsock reset", code, &text));
            }
            // "int ip reset" can report one protected key it may not touch; the rest is reset
            let (code, _) = run_tool(&netsh, &["int", "ip", "reset"], &mut |_| {})?;
            (Verdict::AfterRestart, if code == 0 { String::new() } else { "partial".into() })
        }
        Repair::RestartExplorer => {
            restart_explorer(|| Ok(()))?;
            (Verdict::Done, String::new())
        }
        Repair::IconCache => {
            let mut removed = 0;
            restart_explorer(|| {
                removed = clear_icon_cache();
                Ok(())
            })?;
            (Verdict::Done, removed.to_string())
        }
    };
    Ok(RepairOutcome { repair, verdict, detail })
}

fn tool_error(name: &str, code: i32, text: &str) -> io::Error {
    if code == 740 || code == 5 {
        return io::Error::new(io::ErrorKind::PermissionDenied, format!("{name} needs administrator rights"));
    }
    let why = summary(text);
    io::Error::other(if why.is_empty() { format!("{name}: exit code {code}") } else { format!("{name}: {why}") })
}

// ------------------------------------------------------------------ system files

/// Where Windows logs what sfc found and did, in English whatever the language of Windows.
fn cbs_log() -> PathBuf {
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    Path::new(&root).join(r"Logs\CBS\CBS.log")
}

/// What sfc did, from the "[SR]" lines of the log written during this run:
/// (files repaired, files it could not repair, saw any [SR] line).
fn read_sr(log: &str) -> (usize, usize, bool) {
    let mut repaired = 0;
    let mut unfixed = 0;
    let mut seen = false;
    for line in log.lines().filter(|l| l.contains("[SR]")) {
        seen = true;
        if line.contains("Cannot repair member file") || line.contains("Could not reproject corrupted file") {
            unfixed += 1;
        } else if line.contains("Repairing corrupted file") || line.contains("Repaired file") {
            repaired += 1;
        }
    }
    (repaired, unfixed, seen)
}

fn system_files(progress: &mut dyn FnMut(u8)) -> io::Result<(Verdict, String)> {
    let log = cbs_log();
    let start = std::fs::metadata(&log).map(|m| m.len()).unwrap_or(0);
    let (code, text) = run_tool(&system32("sfc.exe"), &["/scannow"], progress)?;
    // only what was appended during this run (the whole file if Windows started a new one)
    let new = std::fs::read(&log).ok().map(|b| {
        let from = if (b.len() as u64) >= start { start as usize } else { 0 };
        String::from_utf8_lossy(&b[from..]).into_owned()
    });
    let (repaired, unfixed, seen) = new.as_deref().map(read_sr).unwrap_or_default();
    if !seen {
        // sfc did not get as far as checking (a repair waiting for a restart, another check running)
        return if code == 0 { Ok((Verdict::Done, String::new())) } else { Err(tool_error("sfc", code, &text)) };
    }
    Ok(match (repaired, unfixed) {
        (_, u) if u > 0 => (Verdict::Unfixed, format!("{repaired}/{u}")),
        (r, _) if r > 0 => (Verdict::Fixed, format!("{r}/0")),
        _ => (Verdict::Healthy, String::new()),
    })
}

// ------------------------------------------------------------------ Windows image

fn windows_image(progress: &mut dyn FnMut(u8)) -> io::Result<(Verdict, String)> {
    let dism = system32("Dism.exe");
    let base = ["/Online", "/Cleanup-Image"];
    let tail = ["/English", "/NoRestart"];
    let args = |step: &'static str| base.iter().copied().chain([step]).chain(tail.iter().copied()).collect::<Vec<_>>();
    // the scan is the first half of the bar, the repair (if needed) the second
    let (code, text) = run_tool(&dism, &args("/ScanHealth"), &mut |p| progress(p / 2))?;
    if code != 0 {
        return Err(tool_error("DISM", code, &text));
    }
    if text.contains("No component store corruption detected") {
        progress(100);
        return Ok((Verdict::Healthy, String::new()));
    }
    let (code, text) = run_tool(&dism, &args("/RestoreHealth"), &mut |p| progress(50 + p / 2))?;
    if code == 0 {
        return Ok((Verdict::Fixed, String::new()));
    }
    // 0x800f081f / 0x800f0906: the repair files could not be downloaded
    let why = summary(&text);
    Ok((Verdict::Unfixed, if why.is_empty() { format!("exit code {code}") } else { why }))
}

// ------------------------------------------------------------------ disk

fn disk_scan(progress: &mut dyn FnMut(u8)) -> io::Result<(Verdict, String)> {
    let drive = system_drive();
    let (code, text) = run_tool(&system32("chkdsk.exe"), &[&drive, "/scan"], progress)?;
    // 0 no errors; 1 errors found and fixed; 2 clean-up done (or skipped without /f);
    // 3 errors that need the drive offline: a check at the next restart
    match code {
        0 | 2 => Ok((Verdict::Healthy, String::new())),
        1 => Ok((Verdict::Fixed, String::new())),
        3 => Ok((Verdict::Unfixed, String::new())),
        _ => Err(tool_error("chkdsk", code, &text)),
    }
}

// ------------------------------------------------------------------ Explorer

/// This user's File Explorer processes (the shell and any separate folder windows).
fn explorer_pids() -> Vec<u32> {
    let Ok(list) = crate::procs::list() else { return Vec::new() };
    let me = std::process::id();
    let Some(session) = list.iter().find(|p| p.pid == me).map(|p| p.session) else { return Vec::new() };
    list.iter().filter(|p| p.session == session && p.name.eq_ignore_ascii_case("explorer.exe")).map(|p| p.pid).collect()
}

/// This user's ordinary (not elevated) token, borrowed from another of their processes in
/// this session: an app running with administrator rights starts the shell with it, never
/// with its own.
struct UserToken(windows::Win32::Foundation::HANDLE);

impl Drop for UserToken {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::Foundation::CloseHandle(self.0);
        }
    }
}

impl UserToken {
    fn find() -> io::Result<UserToken> {
        use windows::Win32::Foundation::{CloseHandle, HANDLE};
        use windows::Win32::Security::{
            DuplicateTokenEx, GetTokenInformation, SecurityImpersonation, TOKEN_ASSIGN_PRIMARY, TOKEN_DUPLICATE, TOKEN_ELEVATION, TOKEN_QUERY,
            TokenElevation, TokenPrimary,
        };
        use windows::Win32::System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION};
        let list = crate::procs::list()?;
        let me = std::process::id();
        let session = list.iter().find(|p| p.pid == me).map(|p| p.session).ok_or_else(|| io::Error::other("this process is not listed"))?;
        // processes every signed-in desktop runs as the user, without elevation
        for name in ["sihost.exe", "ctfmon.exe", "taskhostw.exe", "RuntimeBroker.exe"] {
            for p in list.iter().filter(|p| p.session == session && p.name.eq_ignore_ascii_case(name)) {
                unsafe {
                    let Ok(process) = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, p.pid) else { continue };
                    let mut token = HANDLE::default();
                    let opened = OpenProcessToken(process, TOKEN_DUPLICATE | TOKEN_QUERY, &mut token);
                    let _ = CloseHandle(process);
                    if opened.is_err() {
                        continue;
                    }
                    let mut elevation = TOKEN_ELEVATION::default();
                    let mut len = 0u32;
                    let read = GetTokenInformation(
                        token,
                        TokenElevation,
                        Some(&mut elevation as *mut _ as *mut _),
                        size_of::<TOKEN_ELEVATION>() as u32,
                        &mut len,
                    );
                    let mut primary = HANDLE::default();
                    let ok = read.is_ok()
                        && elevation.TokenIsElevated == 0
                        && DuplicateTokenEx(token, TOKEN_ASSIGN_PRIMARY | TOKEN_DUPLICATE | TOKEN_QUERY, None, SecurityImpersonation, TokenPrimary, &mut primary).is_ok();
                    let _ = CloseHandle(token);
                    if ok {
                        return Ok(UserToken(primary));
                    }
                }
            }
        }
        Err(io::Error::other("no unelevated process of this user to start File Explorer with"))
    }

    fn start_explorer(&self) -> io::Result<()> {
        use windows::Win32::System::Threading::{CREATE_PROCESS_LOGON_FLAGS, CreateProcessWithTokenW, PROCESS_CREATION_FLAGS, PROCESS_INFORMATION, STARTUPINFOW};
        use windows::core::{PCWSTR, PWSTR};
        let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        let exe: Vec<u16> = Path::new(&root).join("explorer.exe").as_os_str().encode_wide().chain([0]).collect();
        let mut cmd: Vec<u16> = "explorer.exe".encode_utf16().chain([0]).collect();
        let si = STARTUPINFOW { cb: size_of::<STARTUPINFOW>() as u32, ..Default::default() };
        let mut pi = PROCESS_INFORMATION::default();
        unsafe {
            CreateProcessWithTokenW(
                self.0,
                CREATE_PROCESS_LOGON_FLAGS(0),
                PCWSTR(exe.as_ptr()),
                Some(PWSTR(cmd.as_mut_ptr())),
                PROCESS_CREATION_FLAGS(0),
                None,
                PCWSTR::null(),
                &si,
                &mut pi,
            )
            .map_err(io::Error::other)?;
            let _ = windows::Win32::Foundation::CloseHandle(pi.hThread);
            let _ = windows::Win32::Foundation::CloseHandle(pi.hProcess);
        }
        Ok(())
    }
}

/// End File Explorer, run `between` while it is down, then make sure it is running again.
/// Windows usually restarts the shell by itself; if it has not within a few seconds, start it,
/// as the user without elevation even when this app has administrator rights.
fn restart_explorer(between: impl FnOnce() -> io::Result<()>) -> io::Result<()> {
    // with administrator rights: find the user's own token first, or touch nothing
    let token = if crate::process::is_elevated() { Some(UserToken::find()?) } else { None };
    let pids = explorer_pids();
    for pid in &pids {
        let _ = crate::procs::terminate(*pid);
    }
    // wait until they are gone (at most 3 s)
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(3) && explorer_pids().iter().any(|p| pids.contains(p)) {
        std::thread::sleep(Duration::from_millis(100));
    }
    let done = between();
    let t = Instant::now();
    while t.elapsed() < Duration::from_secs(4) {
        if !explorer_pids().is_empty() {
            return done;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    match token {
        // never start the shell with administrator rights
        Some(t) => t.start_explorer()?,
        None => {
            let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
            Command::new(Path::new(&root).join("explorer.exe")).spawn()?;
        }
    }
    done
}

/// Delete this user's icon cache files; returns how many were removed. Explorer must be down.
fn clear_icon_cache() -> usize {
    let Some(local) = std::env::var_os("LOCALAPPDATA").map(PathBuf::from) else { return 0 };
    let mut files = vec![local.join("IconCache.db")];
    if let Ok(dir) = std::fs::read_dir(local.join(r"Microsoft\Windows\Explorer")) {
        files.extend(dir.flatten().map(|e| e.path()).filter(|p| {
            p.file_name().and_then(|n| n.to_str()).is_some_and(|n| {
                let n = n.to_ascii_lowercase();
                n.starts_with("iconcache_") && n.ends_with(".db")
            })
        }));
    }
    let mut removed = 0;
    for f in files.iter().filter(|f| f.is_file()) {
        // the shell may still hold a file for a moment
        for _ in 0..10 {
            if std::fs::remove_file(f).is_ok() {
                removed += 1;
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
    }
    removed
}

// ------------------------------------------------------------------ restore point

/// Ask System Restore for a restore point. Needs administrator rights.
pub fn restore_point(description: &str) -> RestorePoint {
    use windows::Win32::Foundation::ERROR_SERVICE_DISABLED;
    use windows::Win32::System::Restore::*;
    // the structs are packed: build fields by value, never through references into them
    let mut text = [0u16; 256];
    for (d, s) in text.iter_mut().zip(description.encode_utf16().take(64)) {
        *d = s;
    }
    let begin = RESTOREPOINTINFOW { dwEventType: BEGIN_SYSTEM_CHANGE, dwRestorePtType: MODIFY_SETTINGS, llSequenceNumber: 0, szDescription: text };
    let mut status = STATEMGRSTATUS::default();
    if !unsafe { SRSetRestorePointW(&begin, &mut status) }.as_bool() {
        let code = { status.nStatus };
        return if code == ERROR_SERVICE_DISABLED { RestorePoint::ProtectionOff } else { RestorePoint::Failed(code.0) };
    }
    let end = RESTOREPOINTINFOW { dwEventType: END_SYSTEM_CHANGE, dwRestorePtType: MODIFY_SETTINGS, llSequenceNumber: { status.llSequenceNumber }, szDescription: text };
    let _ = unsafe { SRSetRestorePointW(&end, &mut status) };
    RestorePoint::Made
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn decodes_both_encodings() {
        let utf16: Vec<u8> = "Verification 45% complete.".encode_utf16().flat_map(|u| u.to_le_bytes()).collect();
        assert_eq!(decode(&utf16), "Verification 45% complete.");
        assert_eq!(decode(b"Total: 12%"), "Total: 12%");
    }

    #[test]
    fn reads_what_sfc_did() {
        let clean = "2026-12-17 10:00:00, Info CSI 00000008 [SR] Verify complete\n2026-12-17 10:00:00, Info CSI 00000009 [SR] Verifying 100 components";
        assert_eq!(read_sr(clean), (0, 0, true));
        let fixed = "x [SR] Repairing corrupted file \\??\\C:\\Windows\\a.dll\nx [SR] Repair complete";
        assert_eq!(read_sr(fixed), (1, 0, true));
        let unfixed = "x [SR] Cannot repair member file [l:10]\"a.dll\"";
        assert_eq!(read_sr(unfixed), (0, 1, true));
        assert_eq!(read_sr("Info CBS Loaded Servicing Stack"), (0, 0, false));
    }

    #[test]
    fn summary_keeps_the_last_words() {
        let t = "Deployment Image Servicing and Management tool\r\nVersion: 10.0\r\n\r\n[====  10.0%  ]\r\nError: 0x800f081f\r\n\r\nThe source files could not be found.\r\nThe DISM log file can be found at C:\\x.log";
        assert_eq!(summary(t), "Error: 0x800f081f The source files could not be found.");
    }

    #[test]
    fn this_session_has_an_explorer_list() {
        // no assertion on the count: a service session has no shell
        let _ = explorer_pids();
    }

    #[test]
    fn borrows_an_unelevated_token_on_a_desktop() {
        // read-only: opens tokens, starts nothing. A service session has none of these processes,
        // and GitHub's runners turn UAC off, so every process there is elevated.
        if !explorer_pids().is_empty() && std::env::var_os("GITHUB_ACTIONS").is_none() {
            assert!(UserToken::find().is_ok());
        }
    }
}
