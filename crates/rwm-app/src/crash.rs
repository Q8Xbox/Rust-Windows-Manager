//! Crash reports kept on this PC. When the program stops on an error it didn't expect (a panic,
//! or an exception from Windows such as an access violation), it leaves a short text file in
//! `<data>\crashes`. Nothing is sent anywhere: the next time the app opens, Home says what
//! happened and offers to copy the report, and you decide whether to share it.

use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Reports kept; older ones are deleted when a new one is saved.
const KEEP: usize = 10;
/// The name of the newest report already shown on Home.
const SEEN: &str = "seen.txt";

static RUNNING: OnceLock<&'static str> = OnceLock::new();

pub fn dir() -> PathBuf {
    crate::journal_dir().with_file_name("crashes")
}

/// Starts keeping reports for this process. `running` says which part of the program it is.
pub fn install(running: &'static str) {
    let _ = RUNNING.set(running);
    let previous = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let payload = info.payload();
        let what = payload
            .downcast_ref::<&str>()
            .map(|s| s.to_string())
            .or_else(|| payload.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "(no message)".into());
        let place = info.location().map(|l| format!("{}:{}", l.file(), l.line())).unwrap_or_default();
        let thread = std::thread::current();
        let _ = save(&dir(), &report(&format!(
            "Panic: {what}\nWhere: {place}\nThread: {}\n",
            thread.name().unwrap_or("unnamed")
        )));
        // the console still shows it (command line)
        previous(info);
    }));
    rwm_win::system::on_native_crash(|code, address, base| {
        let _ = save(&dir(), &report(&native(code, address, base)));
    });
}

fn native(code: u32, address: usize, base: usize) -> String {
    let name = match code {
        0xC000_0005 => "access violation",
        0xC000_00FD => "stack overflow",
        0xC000_0094 => "integer division by zero",
        0xC000_001D => "illegal instruction",
        0xC000_0374 => "heap corruption",
        0xC000_0409 => "stack buffer overrun",
        0x8000_0003 => "breakpoint",
        _ => "unexpected exception",
    };
    // An offset inside rwm.exe can be found in the build; an address elsewhere is in Windows.
    let place = if base != 0 && address >= base && address - base < 0x1000_0000 {
        format!("rwm.exe+0x{:x}", address - base)
    } else {
        format!("0x{address:x}, outside rwm.exe")
    };
    format!("Exception: 0x{code:08X} ({name})\nWhere: {place}\n")
}

/// The whole report: what ran, where, then `body`. No computer or user name.
fn report(body: &str) -> String {
    let os = rwm_win::system::os_info();
    let version = if os.version.is_empty() { String::new() } else { format!(" {}", os.version) };
    format!(
        "Rust Windows Manager {} crash report\nWhen: {}\nWindows: {}{version} (build {})\nRunning: {}\n{body}",
        crate::update::CURRENT,
        rwm_win::system::local_stamp(),
        os.product,
        os.build,
        RUNNING.get().copied().unwrap_or("app"),
    )
}

/// Writes one report and deletes the oldest beyond `KEEP`.
fn save(dir: &Path, text: &str) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    // sorts by time: crash-20261218-140322-1234.txt
    let stamp: String = rwm_win::system::local_stamp().chars().filter(char::is_ascii_digit).collect();
    let file = dir.join(format!("crash-{}-{}-{}.txt", &stamp[..8.min(stamp.len())], &stamp[8.min(stamp.len())..], std::process::id()));
    std::fs::write(&file, text)?;
    let mut all = reports(dir);
    while all.len() > KEEP {
        let _ = std::fs::remove_file(dir.join(all.remove(0)));
    }
    Ok(file)
}

/// Report file names, oldest first.
fn reports(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .map(|r| {
            r.flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("crash-") && n.ends_with(".txt"))
                .collect()
        })
        .unwrap_or_default();
    names.sort();
    names
}

/// A report not yet shown on Home.
#[derive(Debug, Clone, PartialEq)]
pub struct Unseen {
    pub name: String,
    pub text: String,
    /// when it was saved, in seconds since 1970
    pub at: u64,
    /// how many reports are new, this one included
    pub count: usize,
}

/// The newest report saved since Home last showed one.
pub fn unseen() -> Option<Unseen> {
    unseen_in(&dir())
}

fn unseen_in(dir: &Path) -> Option<Unseen> {
    let seen = std::fs::read_to_string(dir.join(SEEN)).unwrap_or_default();
    let seen = seen.trim();
    let new: Vec<String> = reports(dir).into_iter().filter(|n| n.as_str() > seen).collect();
    let name = new.last()?.clone();
    let text = std::fs::read_to_string(dir.join(&name)).ok()?;
    let at = std::fs::metadata(dir.join(&name))
        .and_then(|m| m.modified())
        .ok()
        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_secs());
    Some(Unseen { name, text, at, count: new.len() })
}

/// Home doesn't show this report, or any older one, again.
pub fn mark_seen(name: &str) -> std::io::Result<()> {
    mark_seen_in(&dir(), name)
}

fn mark_seen_in(dir: &Path, name: &str) -> std::io::Result<()> {
    std::fs::create_dir_all(dir)?;
    std::fs::write(dir.join(SEEN), name)
}

/// A report to show in the screenshots (the `--shots` renderer); nothing is written.
#[cfg(feature = "shots")]
pub fn sample() -> Unseen {
    let text = report(&native(0xC000_0005, 0x1_4004_2a10, 0x1_4000_0000));
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
    Unseen { name: "crash-sample.txt".into(), text, at: now.saturating_sub(2 * 3600), count: 1 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let d = std::env::temp_dir().join(format!("rwm-crash-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        d
    }

    #[test]
    fn keeps_the_newest_reports_and_remembers_what_home_showed() {
        let d = scratch();
        assert_eq!(unseen_in(&d), None);
        for i in 0..KEEP + 3 {
            std::fs::create_dir_all(&d).unwrap();
            std::fs::write(d.join(format!("crash-20260101-0000{i:02}-1.txt")), format!("x\nWhen: 2026-01-01 00:00:{i:02}\n")).unwrap();
        }
        let saved = save(&d, &report("Panic: test\n")).unwrap();
        let all = reports(&d);
        assert_eq!(all.len(), KEEP);
        assert_eq!(all.last().map(String::as_str), saved.file_name().and_then(|n| n.to_str()));

        let u = unseen_in(&d).unwrap();
        assert_eq!(u.count, KEEP);
        assert!(u.text.starts_with("Rust Windows Manager ") && u.text.contains("\nPanic: test\n"));
        assert!(u.at > 0);
        mark_seen_in(&d, &u.name).unwrap();
        assert_eq!(unseen_in(&d), None);
        let _ = std::fs::remove_dir_all(&d);
    }

    #[test]
    fn names_native_exceptions_and_where_they_happened() {
        assert_eq!(native(0xC000_0005, 0x1_4000_1234, 0x1_4000_0000), "Exception: 0xC0000005 (access violation)\nWhere: rwm.exe+0x1234\n");
        assert!(native(0xE06D_7363, 0x7ff8_0000_0000, 0x1_4000_0000).ends_with("(unexpected exception)\nWhere: 0x7ff800000000, outside rwm.exe\n"));
        // no computer or user name in a report
        let r = report("");
        let computer = std::env::var("COMPUTERNAME").unwrap_or_default();
        assert!(computer.is_empty() || !r.contains(&computer));
    }
}
