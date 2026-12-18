//! Acting on a user's file or folder from the disk analyzer: show it in File Explorer,
//! or move it to the Recycle Bin. Never a permanent delete, and never a system,
//! program or settings folder.

use std::io;
use std::path::Path;
use windows::Win32::UI::Shell::{
    FO_DELETE, FOF_ALLOWUNDO, FOF_NOCONFIRMATION, FOF_SILENT, FOF_WANTNUKEWARNING, SHFILEOPSTRUCTW,
    SHFileOperationW,
};
use windows::core::PCWSTR;

fn lower(p: &Path) -> String {
    let s = p.to_string_lossy().replace('/', "\\").to_lowercase();
    let s = s.strip_prefix(r"\\?\").unwrap_or(&s).to_string();
    s.trim_end_matches('\\').to_string()
}

fn env_lower(name: &str) -> Option<String> {
    std::env::var_os(name)
        .filter(|v| !v.is_empty())
        .map(|v| lower(Path::new(&v)))
}

/// Folders under a drive root that belong to Windows or to programs.
const ROOT_DIRS: [&str; 15] = [
    "windows",
    "program files",
    "program files (x86)",
    "programdata",
    "users",
    "$recycle.bin",
    "system volume information",
    "recovery",
    "boot",
    "efi",
    "$windows.~bt",
    "$windows.~ws",
    "$winreagent",
    "documents and settings",
    "msocache",
];
/// Files at a drive root that Windows uses.
const ROOT_FILES: [&str; 6] = [
    "pagefile.sys",
    "hiberfil.sys",
    "swapfile.sys",
    "dumpstack.log",
    "dumpstack.log.tmp",
    "bootmgr",
];

/// True for anything the analyzer must not delete: a drive root, Windows, program
/// folders, ProgramData, profile roots and every AppData folder (programs keep their
/// settings there; the junk cleaner handles the caches inside).
pub fn is_protected(path: &Path) -> bool {
    let p = lower(path);
    if p.len() <= 2 || !p.is_char_boundary(3) || p.as_bytes().get(1) != Some(&b':') {
        return true; // drive roots and anything that is not a plain drive path
    }
    let rest: Vec<&str> = p[3..].split('\\').filter(|s| !s.is_empty()).collect();
    match rest.as_slice() {
        [] => return true,
        [one] if ROOT_DIRS.contains(one) || ROOT_FILES.contains(one) => return true,
        _ => {}
    }
    let under = |base: &str| p == base || p.starts_with(&format!("{base}\\"));
    for v in [
        "SystemRoot",
        "ProgramFiles",
        "ProgramFiles(x86)",
        "ProgramW6432",
        "ProgramData",
        "APPDATA",
        "LOCALAPPDATA",
    ] {
        if env_lower(v).is_some_and(|b| under(&b)) {
            return true;
        }
    }
    // any drive's Windows or program folders, e.g. D:\Program Files
    if let Some(first) = rest.first()
        && [
            "windows",
            "program files",
            "program files (x86)",
            "programdata",
            "$recycle.bin",
            "system volume information",
        ]
        .contains(first)
    {
        return true;
    }
    // a profile folder itself, or any AppData inside one
    if rest.first() == Some(&"users") && (rest.len() <= 2 || rest[2] == "appdata") {
        return true;
    }
    for v in ["USERPROFILE", "PUBLIC"] {
        if env_lower(v).is_some_and(|b| p == b || p.starts_with(&format!("{b}\\appdata"))) {
            return true;
        }
    }
    false
}

/// Move a file or folder to the Recycle Bin. If it is too large for the Recycle Bin,
/// Windows asks before deleting it for good; nothing is ever removed silently.
pub fn to_recycle_bin(path: &Path) -> io::Result<()> {
    if is_protected(path) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is protected", path.display()),
        ));
    }
    recycle_unchecked(path)
}

/// Move several items to the Recycle Bin in one shell operation. Protected or missing
/// items are refused before anything moves.
pub fn to_recycle_bin_many(paths: &[std::path::PathBuf]) -> io::Result<()> {
    if let Some(p) = paths.iter().find(|p| is_protected(p)) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            format!("{} is protected", p.display()),
        ));
    }
    recycle_paths(paths)
}

/// The shell operation itself; callers check what may be deleted.
pub(crate) fn recycle_unchecked(path: &Path) -> io::Result<()> {
    recycle_paths(&[path.to_path_buf()])
}

fn recycle_paths(paths: &[std::path::PathBuf]) -> io::Result<()> {
    let paths: Vec<&std::path::PathBuf> = paths
        .iter()
        .filter(|p| std::fs::symlink_metadata(p).is_ok())
        .collect();
    if paths.is_empty() {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            "nothing left to delete",
        ));
    }
    // double-NUL-terminated list
    let mut from: Vec<u16> = Vec::new();
    for p in &paths {
        from.extend(p.as_os_str().to_string_lossy().encode_utf16());
        from.push(0);
    }
    from.push(0);
    let mut op = SHFILEOPSTRUCTW {
        wFunc: FO_DELETE,
        pFrom: PCWSTR(from.as_ptr()),
        fFlags: (FOF_ALLOWUNDO | FOF_NOCONFIRMATION | FOF_WANTNUKEWARNING | FOF_SILENT).0 as u16,
        ..Default::default()
    };
    let rc = unsafe { SHFileOperationW(&mut op) };
    if rc != 0 {
        return Err(io::Error::other(format!(
            "the shell could not delete it (code {rc:#x})"
        )));
    }
    if op.fAnyOperationsAborted.as_bool()
        || paths.iter().any(|p| std::fs::symlink_metadata(p).is_ok())
    {
        return Err(io::Error::new(
            io::ErrorKind::Interrupted,
            "cancelled or partly deleted",
        ));
    }
    Ok(())
}

/// Open an https:// address in the default browser (fixed addresses from the app only).
pub fn open_url(url: &str) -> io::Result<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    if !url.starts_with("https://") {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only https addresses are opened",
        ));
    }
    let wide: Vec<u16> = url.encode_utf16().chain(std::iter::once(0)).collect();
    let r = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    // Values above 32 mean success.
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "could not open the browser ({})",
            r.0 as isize
        )))
    }
}

/// Open a page of Settings or Windows Security ("ms-settings:…", "windowsdefender://…").
/// App Installer in the Microsoft Store (it brings winget).
pub const APP_INSTALLER: &str = "ms-windows-store://pdp/?ProductId=9NBLGGH4NNS1";

pub fn open_settings(uri: &str) -> io::Result<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    // and exactly one Store page: App Installer, which brings winget
    if !(uri.starts_with("ms-settings:") || uri.starts_with("windowsdefender://") || uri == APP_INSTALLER) {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "only Settings and Windows Security pages are opened",
        ));
    }
    let wide: Vec<u16> = uri.encode_utf16().chain(std::iter::once(0)).collect();
    let r = unsafe {
        ShellExecuteW(
            None,
            windows::core::w!("open"),
            PCWSTR(wide.as_ptr()),
            PCWSTR::null(),
            PCWSTR::null(),
            SW_SHOWNORMAL,
        )
    };
    if r.0 as isize > 32 {
        Ok(())
    } else {
        Err(io::Error::other(format!(
            "could not open {uri} ({})",
            r.0 as isize
        )))
    }
}

/// Open File Explorer with the item selected.
pub fn show_in_explorer(path: &Path) -> io::Result<()> {
    let mut arg = std::ffi::OsString::from("/select,\"");
    arg.push(path.as_os_str());
    arg.push("\"");
    use std::os::windows::process::CommandExt;
    std::process::Command::new("explorer.exe")
        .raw_arg(arg)
        .spawn()
        .map(|_| ())
}

/// `C:\…` on a fixed local disk (not removable, network or optical), where a missing
/// file really is missing rather than just unplugged.
pub fn is_fixed_drive(path: &str) -> bool {
    use windows::Win32::Storage::FileSystem::GetDriveTypeW;
    let b = path.as_bytes();
    if b.len() < 3 || !b[0].is_ascii_alphabetic() || b[1] != b':' || b[2] != b'\\' {
        return false;
    }
    let root = crate::process::wide(Path::new(&path[..3]));
    unsafe { GetDriveTypeW(PCWSTR(root.as_ptr())) == 3 } // DRIVE_FIXED
}

/// Ask for a program file with the standard Open dialog, owned by `owner` (a window handle,
/// 0 for none). Runs on its own thread, which the dialog needs as a single-threaded apartment.
pub fn pick_program(owner: isize, title: &str) -> Option<std::path::PathBuf> {
    pick(owner, title, Some(("Programs", "*.exe")), false, None)
}

/// Ask for any file, or with `folder` for a folder, with the standard Open dialog.
pub fn pick_path(owner: isize, title: &str, folder: bool) -> Option<std::path::PathBuf> {
    pick(owner, title, None, folder, None)
}

/// Ask for a file of one type: `filter` is (name, pattern), e.g. ("Profiles", "*.toml").
pub fn pick_file(owner: isize, title: &str, filter: (&str, &str)) -> Option<std::path::PathBuf> {
    pick(owner, title, Some(filter), false, None)
}

/// Ask where to save a file with the standard Save dialog, suggesting `name`.
pub fn pick_save(
    owner: isize,
    title: &str,
    filter: (&str, &str),
    name: &str,
) -> Option<std::path::PathBuf> {
    pick(owner, title, Some(filter), false, Some(name))
}

fn pick(
    owner: isize,
    title: &str,
    filter: Option<(&str, &str)>,
    folder: bool,
    save_as: Option<&str>,
) -> Option<std::path::PathBuf> {
    let title = title.to_string();
    let filter = filter.map(|(a, b)| (a.to_string(), b.to_string()));
    let save_as = save_as.map(str::to_string);
    std::thread::spawn(move || pick_here(owner, &title, filter, folder, save_as))
        .join()
        .ok()
        .flatten()
}

fn pick_here(
    owner: isize,
    title: &str,
    filter: Option<(String, String)>,
    folder: bool,
    save_as: Option<String>,
) -> Option<std::path::PathBuf> {
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::Com::{
        CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance,
        CoInitializeEx, CoTaskMemFree, CoUninitialize,
    };
    use windows::Win32::UI::Shell::Common::COMDLG_FILTERSPEC;
    use windows::Win32::UI::Shell::{
        FOS_FILEMUSTEXIST, FOS_FORCEFILESYSTEM, FOS_OVERWRITEPROMPT, FOS_PICKFOLDERS,
        FileOpenDialog, FileSaveDialog, IFileDialog, IFileOpenDialog, IFileSaveDialog,
        SIGDN_FILESYSPATH,
    };
    use windows::core::{HSTRING, Interface};

    unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) }
        .ok()
        .ok()?;
    let result = (|| -> Option<std::path::PathBuf> {
        let dialog: IFileDialog = if save_as.is_some() {
            unsafe {
                CoCreateInstance::<_, IFileSaveDialog>(&FileSaveDialog, None, CLSCTX_INPROC_SERVER)
            }
            .ok()?
            .cast()
            .ok()?
        } else {
            unsafe {
                CoCreateInstance::<_, IFileOpenDialog>(&FileOpenDialog, None, CLSCTX_INPROC_SERVER)
            }
            .ok()?
            .cast()
            .ok()?
        };
        let (name, spec) = filter
            .as_ref()
            .map(|(n, p)| (HSTRING::from(n.as_str()), HSTRING::from(p.as_str())))
            .unwrap_or_default();
        let filters = [COMDLG_FILTERSPEC {
            pszName: PCWSTR(name.as_ptr()),
            pszSpec: PCWSTR(spec.as_ptr()),
        }];
        unsafe {
            if filter.is_some() {
                dialog.SetFileTypes(&filters).ok()?;
            }
            let opts = dialog.GetOptions().ok()?;
            let extra = match (&save_as, folder) {
                (Some(_), _) => FOS_OVERWRITEPROMPT,
                (None, true) => FOS_PICKFOLDERS,
                (None, false) => FOS_FILEMUSTEXIST,
            };
            dialog.SetOptions(opts | extra | FOS_FORCEFILESYSTEM).ok()?;
            dialog.SetTitle(&HSTRING::from(title)).ok()?;
            if let Some(n) = &save_as {
                dialog.SetFileName(&HSTRING::from(n.as_str())).ok()?;
                if let Some((_, p)) = &filter
                    && let Some(ext) = p.strip_prefix("*.")
                {
                    dialog.SetDefaultExtension(&HSTRING::from(ext)).ok()?;
                }
            }
            let parent = (owner != 0).then_some(HWND(owner as *mut core::ffi::c_void));
            dialog.Show(parent).ok()?; // cancelled → None
            let item = dialog.GetResult().ok()?;
            let p = item.GetDisplayName(SIGDN_FILESYSPATH).ok()?;
            let path = p.to_string().ok();
            CoTaskMemFree(Some(p.0 as *const _));
            path.map(std::path::PathBuf::from)
        }
    })();
    unsafe { CoUninitialize() };
    result
}

/// Put text on the clipboard (Unicode).
pub fn copy_text(text: &str) -> io::Result<()> {
    use windows::Win32::Foundation::{GlobalFree, HANDLE, HGLOBAL};
    use windows::Win32::System::DataExchange::{
        CloseClipboard, EmptyClipboard, OpenClipboard, SetClipboardData,
    };
    use windows::Win32::System::Memory::{GMEM_MOVEABLE, GlobalAlloc, GlobalLock, GlobalUnlock};
    const CF_UNICODETEXT: u32 = 13;
    let wide: Vec<u16> = text.encode_utf16().chain(std::iter::once(0)).collect();
    unsafe {
        OpenClipboard(None).map_err(io::Error::other)?;
        let r = (|| -> windows::core::Result<()> {
            EmptyClipboard()?;
            let mem: HGLOBAL = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2)?;
            let p = GlobalLock(mem) as *mut u16;
            if p.is_null() {
                let _ = GlobalFree(Some(mem));
                return Err(windows::core::Error::from_thread());
            }
            std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
            let _ = GlobalUnlock(mem);
            // the clipboard owns the memory from here on
            if let Err(e) = SetClipboardData(CF_UNICODETEXT, Some(HANDLE(mem.0))) {
                let _ = GlobalFree(Some(mem));
                return Err(e);
            }
            Ok(())
        })();
        let _ = CloseClipboard();
        r.map_err(io::Error::other)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_drives() {
        let sys = std::env::var("SystemRoot").unwrap();
        assert!(is_fixed_drive(&sys));
        assert!(!is_fixed_drive(r"\\server\share\a.exe"));
        assert!(!is_fixed_drive("relative.exe"));
    }

    #[test]
    fn protects_system_and_profile_folders() {
        for p in [
            r"C:\",
            r"D:",
            r"C:\Windows",
            r"C:\Windows\Temp\x",
            r"C:\Program Files\App",
            r"D:\Program Files (x86)\Game",
            r"C:\ProgramData\Vendor",
            r"C:\pagefile.sys",
            r"C:\Users",
            r"C:\Users\someone",
            r"C:\Users\someone\AppData\Local\Big",
            r"C:\System Volume Information\x",
            r"\\server\share\file",
        ] {
            assert!(is_protected(Path::new(p)), "{p}");
        }
        for p in [
            r"C:\Users\someone\Downloads\setup.iso",
            r"D:\Videos\old",
            r"C:\Games\Old Game",
            r"E:\backup.zip",
        ] {
            assert!(!is_protected(Path::new(p)), "{p}");
        }
    }
}
