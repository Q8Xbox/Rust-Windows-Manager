//! Installing for this user and uninstalling, from the program itself (no separate installer).
//!
//!   rwm.exe install [--no-desktop]   copy to %LOCALAPPDATA%\Programs\Rust Windows Manager, add Start
//!                                    menu and desktop shortcuts, and an entry under Settings > Apps
//!   rwm.exe --uninstall [--quiet]    what Settings > Apps runs: asks, then removes all of that
//!
//! Uninstalling removes the program, never the changes made with it: those stay, and the history
//! that can undo them is kept unless the user chooses to delete it.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use rwm_win::install::{self as os, Value};

/// The key of the entry under Settings > Apps.
pub const KEY: &str = "RustWindowsManager";
const NAME: &str = "Rust Windows Manager";
const LINK: &str = "Rust Windows Manager.lnk";
const REPO: &str = "https://github.com/Q8Xbox/Rust-Windows-Manager";

pub fn install_dir() -> PathBuf {
    let base = std::env::var_os("LOCALAPPDATA")
        .map(PathBuf::from)
        .unwrap_or_else(std::env::temp_dir);
    base.join("Programs").join(NAME)
}

/// True when this copy is the installed one.
pub fn is_installed_copy() -> bool {
    std::env::current_exe().is_ok_and(|exe| {
        exe.parent()
            .is_some_and(|d| os::same_path(d, &install_dir()))
    }) && os::uninstall_value(KEY, "InstallLocation").is_some()
}

fn shortcuts() -> Vec<PathBuf> {
    [os::start_menu_programs(), os::desktop()]
        .into_iter()
        .flatten()
        .map(|d| d.join(LINK))
        .collect()
}

/// Copy this exe into the install folder (replacing an older copy there, even while it runs),
/// add the shortcuts and the Settings > Apps entry. Returns the installed exe.
pub fn install(desktop: bool) -> Result<PathBuf, String> {
    let me = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir();
    std::fs::create_dir_all(&dir).map_err(|e| format!("{}: {e}", dir.display()))?;
    let exe = dir.join("rwm.exe");
    if !os::same_path(&me, &exe) {
        let data = std::fs::read(&me).map_err(|e| e.to_string())?;
        if exe.exists() {
            crate::update::replace(&exe, &data).map_err(|e| format!("{}: {e}", exe.display()))?;
        } else {
            std::fs::write(&exe, &data).map_err(|e| format!("{}: {e}", exe.display()))?;
        }
    }
    let links = shortcuts();
    for (i, l) in links.iter().enumerate() {
        if i == 1 && !desktop {
            continue;
        }
        os::create_shortcut(l, &exe, NAME).map_err(|e| format!("{}: {e}", l.display()))?;
    }
    register(&exe).map_err(|e| e.to_string())?;
    Ok(exe)
}

fn size_kb(exe: &Path) -> u32 {
    std::fs::metadata(exe).map_or(0, |m| (m.len() / 1024) as u32)
}

fn register(exe: &Path) -> std::io::Result<()> {
    let q = |s: &Path| format!("\"{}\"", s.display());
    let dir = exe.parent().unwrap_or(exe);
    let today = {
        // yyyymmdd from the clock, without a date library
        let days = crate::update::now() / 86_400;
        let (y, m, d) = civil(days as i64);
        format!("{y:04}{m:02}{d:02}")
    };
    os::set_uninstall_entry(
        KEY,
        &[
            ("DisplayName", Value::Text(NAME.into())),
            ("DisplayVersion", Value::Text(crate::update::CURRENT.into())),
            ("Publisher", Value::Text(crate::update::DEVELOPER.into())),
            ("DisplayIcon", Value::Text(format!("{},0", exe.display()))),
            ("InstallLocation", Value::Text(dir.display().to_string())),
            ("InstallDate", Value::Text(today)),
            (
                "UninstallString",
                Value::Text(format!("{} --uninstall", q(exe))),
            ),
            (
                "QuietUninstallString",
                Value::Text(format!("{} --uninstall --quiet", q(exe))),
            ),
            ("URLInfoAbout", Value::Text(REPO.into())),
            (
                "URLUpdateInfo",
                Value::Text("https://apps.fsworx.com/rwm/".into()),
            ),
            ("HelpLink", Value::Text(REPO.into())),
            ("EstimatedSize", Value::Number(size_kb(exe))),
            ("NoModify", Value::Number(1)),
            ("NoRepair", Value::Number(1)),
        ],
    )
}

/// Days since 1970-01-01 → (year, month, day).
fn civil(z: i64) -> (i64, u32, u32) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = (doy - (153 * mp + 2) / 5 + 1) as u32;
    let m = if mp < 10 { mp + 3 } else { mp - 9 } as u32;
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

/// After an update the installed copy is a new version: keep Settings > Apps in step.
pub fn refresh() {
    if is_installed_copy()
        && let Ok(exe) = std::env::current_exe()
    {
        let _ = os::update_uninstall_entry(
            KEY,
            &[
                ("DisplayVersion", Value::Text(crate::update::CURRENT.into())),
                ("EstimatedSize", Value::Number(size_kb(&exe))),
            ],
        );
    }
}

/// `rwm.exe --uninstall [--quiet]`.
pub fn uninstall(args: &[String]) -> ExitCode {
    let quiet = args.iter().any(|a| a == "--quiet");
    let say = |text: &str, warn: bool| {
        if !quiet {
            os::tell(NAME, text, warn);
        }
    };
    let Ok(exe) = std::env::current_exe() else {
        return ExitCode::FAILURE;
    };
    let dir = install_dir();
    // Only the copy in the install folder removes itself; a copy elsewhere is the user's own file.
    if !exe.parent().is_some_and(|d| os::same_path(d, &dir)) {
        say(
            l!(
                "هذه النسخة ليست النسخة المثبّتة، فلم يُحذف شيء.\nالنسخة المثبّتة في مجلد «Programs» داخل AppData لحسابك.",
                "This copy isn't the installed one, so nothing was removed.\nThe installed copy is in the “Programs” folder in your AppData."
            ),
            true,
        );
        return ExitCode::FAILURE;
    }

    // Another window of the installed copy keeps its file open.
    let me = std::process::id();
    let others = rwm_win::procs::list()
        .unwrap_or_default()
        .into_iter()
        .filter(|p| p.pid != me && p.name.eq_ignore_ascii_case("rwm.exe"))
        .filter(|p| {
            os::image_path(p.pid)
                .is_some_and(|i| i.parent().is_some_and(|d| os::same_path(d, &dir)))
        })
        .count();
    if others > 0 {
        say(
            l!(
                "Rust Windows Manager مفتوح الآن. أغلقه، ثم أعد الإزالة.",
                "Rust Windows Manager is open. Close it, then uninstall again."
            ),
            true,
        );
        return ExitCode::FAILURE;
    }

    // Something still locked would stay locked with no app to open it with the PIN.
    let locked = crate::pinlock::load().locked_count();
    if locked > 0 {
        say(
            &lf!(
                "{} بالرمز. افتحها من صفحة «قفل المجلدات» في البرنامج، ثم أعد الإزالة.\n\nإن نسيت الرمز فاختر «نسيت الرمز؟» هناك.",
                "{} with a PIN. Open them on the Folder lock page in the app, then uninstall again.\n\nIf you forgot the PIN, choose “Forgot your PIN?” there.",
                crate::lang::count(locked, ["عنصر واحد مقفل", "عنصران مقفلان", "عناصر مقفلة", "عنصرًا مقفلًا"], ["item is locked", "items are locked"])
            ),
            true,
        );
        return ExitCode::FAILURE;
    }

    if !quiet {
        let mut text = String::from(l!(
            "هل تريد إزالة Rust Windows Manager من هذا الجهاز؟\n\nالتغييرات التي طبّقتها على Windows تبقى كما هي. إن أردت التراجع عنها فافتح «السجل» في البرنامج قبل الإزالة.",
            "Do you want to uninstall Rust Windows Manager from this PC?\n\nThe changes you applied to Windows stay as they are. To undo them, open History in the app before you uninstall."
        ));
        let blocked = rwm_win::protect::blocked()
            .into_iter()
            .filter(|(_, d)| {
                d.to_lowercase()
                    .contains(&exe.to_string_lossy().to_lowercase())
            })
            .count();
        if blocked > 0 {
            text.push_str(&lf!(
                "\n\nتنبيه: {} ممنوعة عن طريق هذا البرنامج. بعد الإزالة تبقى ممنوعة، لكن Windows يعرض رسالة خطأ بدل رسالة البرنامج. لرفع المنع افتح صفحة «الحماية» قبل الإزالة.",
                "\n\nNote: this app is blocking {}. After you uninstall, the block stays, but Windows shows an error message instead of this app's message. To lift the block, open Protection before you uninstall.",
                crate::lang::count(blocked, ["برنامج واحد", "برنامجان", "برامج", "برنامجًا"], ["app", "apps"])
            ));
        }
        if !os::ask(NAME, &text) {
            return ExitCode::SUCCESS;
        }
    }
    let delete_history = !quiet
        && os::ask(
            NAME,
            l!(
                "هل تحذف سجل التغييرات أيضًا؟\n\nإن أبقيته، تستطيع التراجع عن تغييراتك إذا ثبّتّ البرنامج مرة أخرى. وإن حذفته، تبقى التغييرات على Windows ولا تُحذف.",
                "Delete the change history too?\n\nIf you keep it, you can undo your changes after you install the app again. If you delete it, your changes stay in Windows; they aren't undone."
            ),
        );

    // the weekly cleanup goes with the app (its Windows-files task asks for permission once)
    let _ = crate::maintenance::disable_user();
    let system_task = rwm_win::tasks::run_info(crate::maintenance::SYSTEM_TASK)
        .ok()
        .flatten();
    if crate::maintenance::system_on(system_task.as_ref()) {
        let r = if rwm_win::process::is_elevated() {
            crate::maintenance::disable_system().map_err(|e| e.to_string())
        } else {
            crate::maintenance::set_system_elevated(false)
        };
        if let Err(e) = r {
            say(
                &lf!(
                    "لم تُحذف مهمة التنظيف الأسبوعي لملفات Windows: {}\nاحذف «{}» من «جدولة المهام».",
                    "The weekly cleanup of Windows files wasn't removed: {}\nDelete “{}” in Task Scheduler.",
                    e,
                    crate::maintenance::SYSTEM_TASK
                ),
                true,
            );
        }
    }
    for l in shortcuts() {
        os::remove_shortcut_to(&l, &exe);
    }
    rwm_win::folderlock::remove_menu();
    let _ = os::remove_uninstall_entry(KEY);
    let mut kept_hidden = false;
    if delete_history {
        kept_hidden = remove_data();
    }
    // A running exe cannot delete itself: a hidden command does it a moment after this ends.
    remove_folder_later(&dir);
    say(
        &if kept_hidden {
            l!(
                "أُزيل Rust Windows Manager.\n\nأُبقي مجلد «hidden» في بياناته، لأن فيه اختصارات أخفيتها من قائمة ابدأ.",
                "Rust Windows Manager was uninstalled.\n\nThe “hidden” folder in its data was kept because it holds shortcuts you hid from Start."
            )
            .to_string()
        } else {
            l!(
                "أُزيل Rust Windows Manager.",
                "Rust Windows Manager was uninstalled."
            )
            .to_string()
        },
        false,
    );
    ExitCode::SUCCESS
}

/// Delete the history and settings. Start menu shortcuts the user hid are kept: deleting them
/// would lose them for good. Returns true when that folder was kept.
fn remove_data() -> bool {
    let journal = crate::journal_dir();
    let Some(base) = journal.parent() else {
        return false;
    };
    let _ = std::fs::remove_dir_all(&journal);
    for f in [
        "updates.json",
        "ignored-changes.json",
        "repairs.json",
        "locks.json",
        "language",
    ] {
        let _ = std::fs::remove_file(base.join(f));
    }
    let _ = std::fs::remove_dir_all(base.join("update"));
    let hidden = base.join("hidden");
    let keep = std::fs::read_dir(&hidden).is_ok_and(|mut d| d.next().is_some());
    if !keep {
        let _ = std::fs::remove_dir_all(&hidden);
        let _ = std::fs::remove_dir(base);
    }
    keep
}

fn remove_folder_later(dir: &Path) {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    const DETACHED_PROCESS: u32 = 0x0000_0008;
    // The folder is always %LOCALAPPDATA%\Programs\Rust Windows Manager (checked above).
    let d = dir.display().to_string();
    let script = format!("/d /c ping -n 4 127.0.0.1 >nul & rd /s /q \"{d}\"");
    let _ = std::process::Command::new("cmd.exe")
        .raw_arg(script)
        .current_dir(std::env::temp_dir())
        .creation_flags(CREATE_NO_WINDOW | DETACHED_PROCESS)
        .spawn();
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dates_from_days() {
        assert_eq!(civil(0), (1970, 1, 1));
        assert_eq!(civil(20_804), (2026, 12, 17));
        assert_eq!(civil(11_016), (2000, 2, 29));
    }

    #[test]
    fn installs_into_programs() {
        assert!(install_dir().ends_with(r"Programs\Rust Windows Manager"));
    }
}
