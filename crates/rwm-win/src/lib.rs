//! Thin, safe wrappers over the Windows APIs the app needs.

pub mod apppaths;
pub mod apps;
pub mod appx;
pub mod bitlocker;
pub mod clean;
pub mod devices;
pub mod diskscan;
pub mod dupes;
pub mod events;
pub mod files;
pub mod folderlock;
pub mod hardware;
pub mod health;
pub mod hosts;
pub mod install;
pub mod locks;
pub mod net;
pub mod pipe;
pub mod posture;
pub mod power;
pub mod process;
pub mod procs;
pub mod protect;
pub mod registry;
pub mod repair;
pub mod services;
pub mod setting;
pub mod shellmenu;
pub mod shellnew;
pub mod shortcuts;
pub mod startup;
pub mod system;
pub mod tasks;
pub mod traces;
pub mod update;
pub mod wifi;
pub mod winget;
pub mod winsxs;

/// Whether a DLL that only some Windows editions have is in System32. The ones loaded on
/// first use (see .cargo/config.toml) are checked with this before any call into them.
pub fn system_dll(name: &str) -> bool {
    use windows::Win32::Foundation::FreeLibrary;
    use windows::Win32::System::LibraryLoader::{LOAD_LIBRARY_AS_DATAFILE, LOAD_LIBRARY_SEARCH_SYSTEM32, LoadLibraryExW};
    let w: Vec<u16> = name.encode_utf16().chain(Some(0)).collect();
    match unsafe { LoadLibraryExW(windows::core::PCWSTR(w.as_ptr()), None, LOAD_LIBRARY_SEARCH_SYSTEM32 | LOAD_LIBRARY_AS_DATAFILE) } {
        Ok(h) => {
            let _ = unsafe { FreeLibrary(h) };
            true
        }
        Err(_) => false,
    }
}
