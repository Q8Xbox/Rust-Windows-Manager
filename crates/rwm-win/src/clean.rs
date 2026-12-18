//! Junk cleaning. Every safety rule lives here, so the window, the command line and the
//! elevated helper all clean the same way:
//! - a category resolves to fixed folders; a folder that is emptied entirely must sit at
//!   least two levels below a drive and must not be a system, program or profile folder;
//! - reparse points (junctions, symbolic links, cloud placeholders) are never followed
//!   and never deleted;
//! - files created or changed in the last 24 hours stay where temporary files are
//!   concerned, since an installer may still need them;
//! - a file that cannot be deleted is skipped and counted. Nothing is forced or unlocked.

use rwm_core::junk::{CleanReport, Junk, JunkSize};
use std::collections::HashSet;
use std::fs;
use std::io;
use std::os::windows::fs::MetadataExt;
use std::path::{Component, Path, PathBuf};
use std::time::{Duration, SystemTime};
use windows::Win32::UI::Shell::{SHEmptyRecycleBinW, SHQUERYRBINFO, SHQueryRecycleBinW};
use windows::core::PCWSTR;

const DAY: Duration = Duration::from_secs(24 * 3600);
const NOW: Duration = Duration::ZERO;
const ATTR_READONLY: u32 = 0x1;
const ATTR_REPARSE: u32 = 0x400;

/// One folder of a category.
#[derive(Clone, Debug)]
pub struct Rule {
    pub root: PathBuf,
    /// Accepts a lower-case file name; `None` means every file.
    pub only: Option<fn(&str) -> bool>,
    pub recurse: bool,
    /// Files created or changed less than this long ago are kept.
    pub keep_newer_than: Duration,
}

impl Rule {
    fn all(root: PathBuf, keep_newer_than: Duration) -> Self {
        Self { root, only: None, recurse: true, keep_newer_than }
    }
}

fn env_path(name: &str) -> Option<PathBuf> {
    std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from)
}

fn windir() -> PathBuf {
    env_path("SystemRoot").unwrap_or_else(|| PathBuf::from(r"C:\Windows"))
}

struct Browser {
    name: &'static str,
    process: &'static str,
    /// Under %LOCALAPPDATA%.
    data: &'static str,
    firefox: bool,
}

const BROWSERS: [Browser; 5] = [
    Browser { name: "Edge", process: "msedge.exe", data: r"Microsoft\Edge\User Data", firefox: false },
    Browser { name: "Chrome", process: "chrome.exe", data: r"Google\Chrome\User Data", firefox: false },
    Browser { name: "Brave", process: "brave.exe", data: r"BraveSoftware\Brave-Browser\User Data", firefox: false },
    Browser { name: "Vivaldi", process: "vivaldi.exe", data: r"Vivaldi\User Data", firefox: false },
    Browser { name: "Firefox", process: "firefox.exe", data: r"Mozilla\Firefox\Profiles", firefox: true },
];

fn plain_dirs(dir: &Path) -> Vec<PathBuf> {
    let Ok(rd) = fs::read_dir(dir) else { return Vec::new() };
    rd.flatten()
        .filter(|e| e.metadata().is_ok_and(|m| m.is_dir() && m.file_attributes() & ATTR_REPARSE == 0))
        .map(|e| e.path())
        .collect()
}

/// Cache folders of installed browsers. A running browser is left alone and reported as busy.
fn browser_rules() -> (Vec<Rule>, Vec<String>) {
    let Some(local) = env_path("LOCALAPPDATA") else { return (Vec::new(), Vec::new()) };
    let running = running();
    let (mut rules, mut busy) = (Vec::new(), Vec::new());
    for b in &BROWSERS {
        let root = local.join(b.data);
        if !root.is_dir() {
            continue;
        }
        if running.contains(b.process) {
            busy.push(b.name.to_string());
            continue;
        }
        if b.firefox {
            rules.extend(plain_dirs(&root).into_iter().map(|p| Rule::all(p.join("cache2"), NOW)));
            continue;
        }
        for sub in ["ShaderCache", "GrShaderCache"] {
            rules.push(Rule::all(root.join(sub), NOW));
        }
        // A Chromium profile folder is one that holds a Preferences file.
        for profile in plain_dirs(&root).into_iter().filter(|p| p.join("Preferences").is_file()) {
            for sub in ["Cache", "Code Cache", "GPUCache"] {
                rules.push(Rule::all(profile.join(sub), NOW));
            }
        }
    }
    (rules, busy)
}

/// Where a desktop app keeps its web-view caches.
enum Shape {
    /// An Electron app: the cache folders sit in the data folder itself.
    Electron(&'static [&'static str]),
    /// A WebView2 user data folder: GPU caches at the top, page caches in each profile.
    WebView2,
}

struct App {
    name: &'static str,
    process: &'static str,
    roaming: bool,
    /// Under %APPDATA% when `roaming`, else under %LOCALAPPDATA%.
    data: &'static str,
    shape: Shape,
}

const ELECTRON: &[&str] = &["Cache", "Code Cache", "GPUCache", "DawnGraphiteCache", "DawnWebGPUCache"];

const APPS: [App; 6] = [
    App { name: "VS Code", process: "code.exe", roaming: true, data: "Code", shape: Shape::Electron(&["CachedData", "CachedExtensionVSIXs"]) },
    App { name: "Discord", process: "discord.exe", roaming: true, data: "discord", shape: Shape::Electron(&[]) },
    App { name: "Slack", process: "slack.exe", roaming: true, data: "Slack", shape: Shape::Electron(&[]) },
    App { name: "Teams", process: "teams.exe", roaming: true, data: r"Microsoft\Teams", shape: Shape::Electron(&[]) },
    App {
        name: "Teams",
        process: "ms-teams.exe",
        roaming: false,
        data: r"Packages\MSTeams_8wekyb3d8bbwe\LocalCache\Microsoft\MSTeams\EBWebView",
        shape: Shape::WebView2,
    },
    App { name: "Steam", process: "steamwebhelper.exe", roaming: false, data: r"Steam\htmlcache", shape: Shape::Electron(&[]) },
];

fn running() -> HashSet<String> {
    crate::procs::list().unwrap_or_default().into_iter().map(|p| p.name.to_ascii_lowercase()).collect()
}

/// Cache folders of known desktop apps. A running app is left alone and reported as busy.
fn app_rules() -> (Vec<Rule>, Vec<String>) {
    let (local, roaming) = (env_path("LOCALAPPDATA"), env_path("APPDATA"));
    let running = running();
    let (mut rules, mut busy) = (Vec::new(), Vec::<String>::new());
    for a in &APPS {
        let Some(base) = (if a.roaming { roaming.as_ref() } else { local.as_ref() }) else { continue };
        let root = base.join(a.data);
        if !root.is_dir() {
            continue;
        }
        if running.contains(a.process) {
            if !busy.iter().any(|b| b == a.name) {
                busy.push(a.name.to_string());
            }
            continue;
        }
        match a.shape {
            Shape::Electron(extra) => {
                rules.extend(ELECTRON.iter().chain(extra).map(|sub| Rule::all(root.join(sub), NOW)));
            }
            Shape::WebView2 => {
                for sub in ["ShaderCache", "GrShaderCache", "GraphiteDawnCache"] {
                    rules.push(Rule::all(root.join(sub), NOW));
                }
                for profile in plain_dirs(&root).into_iter().filter(|p| p.join("Preferences").is_file()) {
                    for sub in ["Cache", "Code Cache", "GPUCache"] {
                        rules.push(Rule::all(profile.join(sub), NOW));
                    }
                }
            }
        }
    }
    (rules, busy)
}

/// Log files only: Windows keeps other records in the same folders.
fn log_file(n: &str) -> bool {
    [".log", ".etl", ".cab", ".txt"].iter().any(|e| n.ends_with(e))
}

/// The folders of a category, and the programs whose folders were left out because they run.
pub fn rules(kind: Junk) -> (Vec<Rule>, Vec<String>) {
    let local = env_path("LOCALAPPDATA");
    let under_local = |subs: &[&str], keep: Duration| -> Vec<Rule> {
        local.iter().flat_map(|l| subs.iter().map(move |s| Rule::all(l.join(s), keep))).collect()
    };
    let rules = match kind {
        Junk::UserTemp => vec![Rule::all(std::env::temp_dir(), DAY)],
        Junk::Thumbnails => local
            .iter()
            .map(|l| Rule {
                root: l.join(r"Microsoft\Windows\Explorer"),
                only: Some(|n| n.starts_with("thumbcache_") && n.ends_with(".db")),
                recurse: false,
                keep_newer_than: NOW,
            })
            .collect(),
        Junk::ShaderCache => {
            let mut r = under_local(&["D3DSCache", r"NVIDIA\DXCache", r"NVIDIA\GLCache", r"AMD\DxCache", r"AMD\DxcCache", r"AMD\GLCache"], NOW);
            if let Some(low) = local.as_ref().and_then(|l| l.parent()).map(|p| p.join("LocalLow")) {
                r.push(Rule::all(low.join(r"Intel\ShaderCache"), NOW));
            }
            r
        }
        Junk::CrashDumps => under_local(&["CrashDumps", r"Microsoft\Windows\WER\ReportArchive", r"Microsoft\Windows\WER\ReportQueue"], NOW),
        Junk::BrowserCache => return browser_rules(),
        Junk::AppCaches => return app_rules(),
        Junk::RecycleBin => Vec::new(),
        Junk::WindowsTemp => vec![Rule::all(windir().join("Temp"), DAY)],
        Junk::UpdateCache => vec![Rule::all(windir().join(r"SoftwareDistribution\Download"), DAY)],
        Junk::DeliveryOptimization => vec![Rule::all(
            windir().join(r"ServiceProfiles\NetworkService\AppData\Local\Microsoft\Windows\DeliveryOptimization\Cache"),
            DAY,
        )],
        // Only the servicing and update folders: MeasuredBoot, SystemRestore and the
        // recovery agent keep records there that are not junk.
        Junk::WindowsLogs => ["CBS", "DISM", "MoSetup", "WindowsUpdate", "waasmedic", "SIH", "NetSetup", "DPX"]
            .iter()
            .map(|s| Rule { root: windir().join("Logs").join(s), only: Some(log_file), recurse: true, keep_newer_than: 7 * DAY })
            .collect(),
        Junk::SystemErrorReports => {
            let data = env_path("ProgramData").unwrap_or_else(|| PathBuf::from(r"C:\ProgramData"));
            ["ReportArchive", "ReportQueue", "Temp"]
                .iter()
                .map(|s| Rule::all(data.join(r"Microsoft\Windows\WER").join(s), NOW))
                .collect()
        }
        Junk::MemoryDumps => vec![
            Rule::all(windir().join("Minidump"), NOW),
            Rule { root: windir(), only: Some(|n| n == "memory.dmp"), recurse: false, keep_newer_than: NOW },
            Rule { root: windir().join("LiveKernelReports"), only: Some(|n| n.ends_with(".dmp")), recurse: true, keep_newer_than: NOW },
        ],
    };
    (rules, Vec::new())
}

fn lower(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
    s.trim_end_matches('\\').to_string()
}

/// A folder that may be emptied: absolute, two levels below a drive at least, and not a
/// system, program or profile folder. A rule that keeps only some file names in one folder
/// (e.g. `MEMORY.DMP` in the Windows folder) is safe anywhere.
pub fn root_ok(rule: &Rule) -> bool {
    if !rule.root.is_absolute() {
        return false;
    }
    if rule.only.is_some() && !rule.recurse {
        return true;
    }
    if rule.root.components().filter(|c| matches!(c, Component::Normal(_))).count() < 2 {
        return false;
    }
    let root = lower(&rule.root);
    let profile = env_path("USERPROFILE");
    let mut forbidden: Vec<PathBuf> = ["SystemRoot", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "ProgramData", "LOCALAPPDATA", "APPDATA", "PUBLIC", "USERPROFILE"]
        .iter()
        .filter_map(|v| env_path(v))
        .collect();
    forbidden.push(windir().join("System32"));
    if let Some(users) = profile.as_ref().and_then(|p| p.parent()) {
        forbidden.push(users.to_path_buf());
    }
    if let Some(p) = &profile {
        forbidden.extend(["AppData", r"AppData\Local", r"AppData\Roaming", r"AppData\LocalLow", "Documents", "Desktop", "Downloads"].iter().map(|s| p.join(s)));
    }
    !forbidden.iter().any(|f| lower(f) == root)
}

fn young(md: &fs::Metadata, cutoff: SystemTime) -> bool {
    md.modified().ok().max(md.created().ok()).is_some_and(|t| t > cutoff)
}

fn remove(path: &Path, md: &fs::Metadata) -> bool {
    if fs::remove_file(path).is_ok() {
        return true;
    }
    if md.file_attributes() & ATTR_READONLY != 0 {
        let mut perms = md.permissions();
        #[allow(clippy::permissions_set_readonly_false)]
        perms.set_readonly(false);
        return fs::set_permissions(path, perms).is_ok() && fs::remove_file(path).is_ok();
    }
    false
}

struct Walk<'a> {
    rule: &'a Rule,
    cutoff: SystemTime,
    delete: bool,
    report: CleanReport,
    denied: bool,
}

impl Walk<'_> {
    /// Returns true when `dir` ended up empty.
    fn dir(&mut self, dir: &Path, top: bool) -> bool {
        let rd = match fs::read_dir(dir) {
            Ok(rd) => rd,
            Err(e) => {
                if top && e.kind() == io::ErrorKind::PermissionDenied {
                    self.denied = true;
                }
                return false;
            }
        };
        let mut empty = true;
        for entry in rd.flatten() {
            // Metadata from the directory listing itself; links are not followed.
            let Ok(md) = entry.metadata() else {
                empty = false;
                continue;
            };
            if md.file_attributes() & ATTR_REPARSE != 0 {
                empty = false;
                continue;
            }
            let path = entry.path();
            if md.is_dir() {
                let gone = self.rule.recurse
                    && self.dir(&path, false)
                    && self.delete
                    && !young(&md, self.cutoff)
                    && fs::remove_dir(&path).is_ok();
                empty &= gone;
                continue;
            }
            let name = entry.file_name().to_string_lossy().to_lowercase();
            if self.rule.only.is_some_and(|f| !f(&name)) || young(&md, self.cutoff) {
                empty = false;
                continue;
            }
            if !self.delete {
                self.report.files += 1;
                self.report.bytes += md.len();
                empty = false;
            } else if remove(&path, &md) {
                self.report.files += 1;
                self.report.bytes += md.len();
            } else {
                self.report.skipped += 1;
                empty = false;
            }
        }
        empty
    }
}

fn run(rule: &Rule, delete: bool) -> io::Result<(CleanReport, bool)> {
    if !root_ok(rule) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, format!("refusing to clean {}", rule.root.display())));
    }
    let md = match fs::symlink_metadata(&rule.root) {
        Ok(md) => md,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok((CleanReport::default(), false)),
        Err(e) if e.kind() == io::ErrorKind::PermissionDenied => return Ok((CleanReport::default(), true)),
        Err(e) => return Err(e),
    };
    if !md.is_dir() || md.file_attributes() & ATTR_REPARSE != 0 {
        return Ok((CleanReport::default(), false));
    }
    let cutoff = SystemTime::now().checked_sub(rule.keep_newer_than).unwrap_or(SystemTime::UNIX_EPOCH);
    let mut w = Walk { rule, cutoff, delete, report: CleanReport::default(), denied: false };
    w.dir(&rule.root, true);
    Ok((w.report, w.denied))
}

/// What cleaning `rule` would delete now. The second value is true when the folder may not be read.
pub fn measure_rule(rule: &Rule) -> io::Result<(CleanReport, bool)> {
    run(rule, false)
}

pub fn clean_rule(rule: &Rule) -> io::Result<CleanReport> {
    run(rule, true).map(|r| r.0)
}

fn recycle_bin() -> SHQUERYRBINFO {
    let mut info = SHQUERYRBINFO { cbSize: size_of::<SHQUERYRBINFO>() as u32, ..Default::default() };
    // All drives at once (null root).
    let _ = unsafe { SHQueryRecycleBinW(PCWSTR::null(), &mut info) };
    info
}

pub fn measure(kind: Junk) -> JunkSize {
    if kind == Junk::RecycleBin {
        let info = recycle_bin();
        return JunkSize { bytes: info.i64Size.max(0) as u64, files: info.i64NumItems.max(0) as u64, ..Default::default() };
    }
    let (rules, busy) = rules(kind);
    let mut size = JunkSize { busy, ..Default::default() };
    for r in &rules {
        if let Ok((rep, denied)) = measure_rule(r) {
            size.bytes += rep.bytes;
            size.files += rep.files;
            size.denied |= denied;
        }
    }
    size
}

/// Empty every drive's Recycle Bin, without any dialog or sound. The shell wants a
/// single-threaded COM apartment, which the calling thread may not have, so this runs
/// on a short-lived thread of its own.
pub fn empty_recycle_bin() -> io::Result<()> {
    use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx, CoUninitialize};
    std::thread::spawn(|| {
        let init = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        const SHERB_NOCONFIRMATION: u32 = 1;
        const SHERB_NOPROGRESSUI: u32 = 2;
        const SHERB_NOSOUND: u32 = 4;
        let r = unsafe { SHEmptyRecycleBinW(None, PCWSTR::null(), SHERB_NOCONFIRMATION | SHERB_NOPROGRESSUI | SHERB_NOSOUND) };
        if init.is_ok() {
            unsafe { CoUninitialize() };
        }
        r.map_err(|e| io::Error::other(format!("{e} ({:#x})", e.code().0)))
    })
    .join()
    .unwrap_or_else(|_| Err(io::Error::other("the Recycle Bin thread panicked")))
}

pub fn clean(kind: Junk) -> CleanReport {
    if kind == Junk::RecycleBin {
        let before = recycle_bin();
        if before.i64NumItems > 0 {
            let _ = empty_recycle_bin();
        }
        let after = recycle_bin();
        return CleanReport {
            bytes: (before.i64Size - after.i64Size).max(0) as u64,
            files: (before.i64NumItems - after.i64NumItems).max(0) as u64,
            skipped: after.i64NumItems.max(0) as u64,
        };
    }
    let mut report = CleanReport::default();
    for r in &rules(kind).0 {
        if let Ok(rep) = clean_rule(r) {
            report.add(&rep);
        }
    }
    report
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn refuses_shallow_and_profile_roots() {
        let rule = |root: &str| Rule::all(PathBuf::from(root), NOW);
        assert!(!root_ok(&rule(r"C:\")));
        assert!(!root_ok(&rule(r"C:\Temp")));
        assert!(!root_ok(&rule("relative\\dir")));
        assert!(!root_ok(&Rule::all(windir().join("System32"), NOW)));
        if let Some(p) = env_path("USERPROFILE") {
            assert!(!root_ok(&Rule::all(p.clone(), NOW)));
            assert!(!root_ok(&Rule::all(p.join("Documents"), NOW)));
        }
        if let Some(l) = env_path("LOCALAPPDATA") {
            assert!(!root_ok(&Rule::all(l.clone(), NOW)));
            assert!(root_ok(&Rule::all(l.join("CrashDumps"), NOW)));
        }
        assert!(root_ok(&Rule::all(windir().join("Temp"), DAY)));
        // one named file in a protected folder is fine
        assert!(root_ok(&rules(Junk::MemoryDumps).0[1]));
    }

    #[test]
    fn every_category_resolves_to_safe_roots() {
        for kind in Junk::ALL {
            for r in rules(kind).0 {
                assert!(root_ok(&r), "{kind:?}: {}", r.root.display());
            }
        }
    }

    #[test]
    fn cleans_only_old_plain_files() {
        let base = std::env::temp_dir().join(format!("rwm-clean-test-{}", std::process::id()));
        let root = base.join("junk");
        let keep = base.join("outside");
        fs::create_dir_all(root.join("sub")).unwrap();
        fs::create_dir_all(&keep).unwrap();
        let old = SystemTime::now() - Duration::from_secs(3 * 86400);
        let write_old = |p: &Path| {
            use std::os::windows::fs::FileTimesExt;
            fs::write(p, b"12345").unwrap();
            let times = fs::FileTimes::new().set_modified(old).set_created(old);
            fs::File::options().write(true).open(p).unwrap().set_times(times).unwrap();
        };
        write_old(&root.join("a.tmp"));
        write_old(&root.join("sub").join("b.tmp"));
        fs::write(root.join("new.tmp"), b"fresh").unwrap();
        write_old(&keep.join("precious.txt"));
        // A junction inside the junk folder that points outside it must not be followed.
        let link = root.join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&keep)
            .output()
            .is_ok_and(|o| o.status.success());

        // files from the last 24 hours stay
        let rule = Rule::all(root.clone(), DAY);
        let (m, denied) = measure_rule(&rule).unwrap();
        assert!(!denied);
        assert_eq!((m.files, m.bytes), (2, 10));
        let r = clean_rule(&rule).unwrap();
        assert_eq!((r.files, r.bytes, r.skipped), (2, 10, 0));
        assert!(root.join("new.tmp").exists() && root.join("sub").exists(), "new file and new folder kept");
        // without the age limit the rest goes, and the emptied folder with it
        let r = clean_rule(&Rule { keep_newer_than: NOW, ..rule }).unwrap();
        assert_eq!(r.files, 1, "{r:?}");
        assert!(!root.join("sub").exists(), "empty folder removed");
        assert!(root.exists(), "the root itself stays");
        assert!(keep.join("precious.txt").exists(), "nothing outside the root touched");
        if made {
            assert!(link.exists(), "junction left in place");
            let _ = fs::remove_dir(&link);
        }
        let _ = fs::remove_dir_all(&base);
    }
}
