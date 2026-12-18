//! BitLocker on a drive: its state as File Explorer shows it (any user), locking it again
//! (administrators), and Windows' own window that asks for its password.

use crate::events::os_err;
use crate::process::wide;
use std::io;
use std::process::Command;
use windows::Win32::System::Com::{COINIT_APARTMENTTHREADED, CoInitializeEx};
use windows::Win32::System::Com::StructuredStorage::{PROPVARIANT, PropVariantClear, PropVariantToInt32};
use windows::Win32::System::Variant::{VARIANT, VT_BOOL, VariantClear};
use windows::Win32::System::Wmi::{IWbemClassObject, WBEM_FLAG_RETURN_WBEM_COMPLETE};
use windows::Win32::UI::Shell::PropertiesSystem::{GPS_DEFAULT, IPropertyStore, PSGetPropertyKeyFromName, SHGetPropertyStoreFromParsingName};
use windows::core::{BSTR, PCWSTR};

const NAMESPACE: &str = r"ROOT\CIMV2\Security\MicrosoftVolumeEncryption";

/// Return codes of `Win32_EncryptableVolume.Lock`.
pub const LOCK_OK: u32 = 0;
/// Apps have files open on it.
pub const LOCK_IN_USE: u32 = 0x8007_0005;
pub const LOCK_NOT_ENCRYPTED: u32 = 0x8031_0001;
/// Protection is suspended: its key is in the clear on the disk.
pub const LOCK_PAUSED: u32 = 0x8031_0021;
/// No password or recovery key could open it again.
pub const LOCK_NO_PASSWORD: u32 = 0x8031_0022;
/// Not a code from Windows: this PC has no BitLocker volume with that letter.
pub const LOCK_NOT_FOUND: u32 = 1;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Protection {
    /// Not encrypted, or a drive BitLocker can't encrypt.
    Off,
    /// Encrypted and open.
    On,
    /// Encrypted and locked: it opens with its password or recovery key.
    Locked,
    /// Encrypting or decrypting now.
    Changing,
    /// Encrypted with protection suspended.
    Paused,
    Unknown,
}

/// What File Explorer knows (`System.Volume.BitLockerProtection`), readable without
/// administrator rights.
pub fn protection(letter: char) -> Protection {
    let root = wide(format!("{}:\\", letter.to_ascii_uppercase()));
    let name = wide("System.Volume.BitLockerProtection");
    let value = unsafe {
        // the shell needs COM on this thread; one already set up stays as it is
        let _ = CoInitializeEx(None, COINIT_APARTMENTTHREADED);
        let mut key = Default::default();
        if PSGetPropertyKeyFromName(PCWSTR(name.as_ptr()), &mut key).is_err() {
            return Protection::Unknown;
        }
        let Ok(store) = SHGetPropertyStoreFromParsingName::<_, _, IPropertyStore>(PCWSTR(root.as_ptr()), None, GPS_DEFAULT) else {
            return Protection::Unknown;
        };
        let Ok(mut v) = store.GetValue(&key) else { return Protection::Unknown };
        let n = PropVariantToInt32(&v).ok();
        let _ = PropVariantClear(&mut v as *mut PROPVARIANT);
        n
    };
    from_shell(value)
}

/// The shell's numbers, as File Explorer uses them for its drive icons.
fn from_shell(v: Option<i32>) -> Protection {
    match v {
        Some(0 | 2) => Protection::Off,
        Some(1) => Protection::On,
        Some(3 | 4) => Protection::Changing,
        Some(5) => Protection::Paused,
        Some(6) => Protection::Locked,
        _ => Protection::Unknown,
    }
}

/// Locks an open BitLocker drive (administrators). `force` takes it from apps that have
/// files open on it. Gives `Win32_EncryptableVolume.Lock`'s code: `LOCK_OK` when done.
pub fn lock(letter: char, force: bool) -> io::Result<u32> {
    let l = letter.to_ascii_uppercase();
    if !l.is_ascii_uppercase() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a drive letter"));
    }
    let svc = crate::health::connect_to(NAMESPACE)?;
    let found = crate::health::query(&svc, &format!("SELECT DeviceID FROM Win32_EncryptableVolume WHERE DriveLetter = '{l}:'"))?;
    let Some(vol) = found.into_iter().next() else { return Ok(LOCK_NOT_FOUND) };
    let path = text(&vol, "__RELPATH").ok_or_else(|| io::Error::other("the volume has no path"))?;
    unsafe {
        let mut class: Option<IWbemClassObject> = None;
        svc.GetObject(&BSTR::from("Win32_EncryptableVolume"), WBEM_FLAG_RETURN_WBEM_COMPLETE, None, Some(&mut class), None).map_err(os_err)?;
        let class = class.ok_or_else(|| io::Error::other("no Win32_EncryptableVolume class"))?;
        let mut inp: Option<IWbemClassObject> = None;
        class.GetMethod(PCWSTR(wide("Lock").as_ptr()), 0, &mut inp, std::ptr::null_mut()).map_err(os_err)?;
        let params = inp.ok_or_else(|| io::Error::other("no Lock method"))?.SpawnInstance(0).map_err(os_err)?;
        let mut v = VARIANT::default();
        (*v.Anonymous.Anonymous).vt = VT_BOOL;
        (*v.Anonymous.Anonymous).Anonymous.boolVal = force.into();
        let put = params.Put(PCWSTR(wide("ForceDismount").as_ptr()), 0, &v, 0);
        let _ = VariantClear(&mut v);
        put.map_err(os_err)?;
        let mut out: Option<IWbemClassObject> = None;
        svc.ExecMethod(&BSTR::from(path), &BSTR::from("Lock"), WBEM_FLAG_RETURN_WBEM_COMPLETE, None, &params, Some(&mut out), None)
            .map_err(os_err)?;
        let out = out.ok_or_else(|| io::Error::other("Lock gave no result"))?;
        // ReturnValue is a uint32; an HRESULT comes back as its bits
        crate::health::num(&out, "ReturnValue").map(|n| n as u32).ok_or_else(|| io::Error::other("Lock gave no return value"))
    }
}

fn text(o: &IWbemClassObject, name: &str) -> Option<String> {
    let w = wide(name);
    let mut v = VARIANT::default();
    unsafe {
        o.Get(PCWSTR(w.as_ptr()), 0, &mut v, None, None).ok()?;
        let s = (v.Anonymous.Anonymous.vt == windows::Win32::System::Variant::VT_BSTR).then(|| String::from_utf16_lossy(&v.Anonymous.Anonymous.Anonymous.bstrVal));
        let _ = VariantClear(&mut v);
        s
    }
}

/// Windows' window that asks for a locked drive's password or recovery key, as this user.
/// The program ends when the window closes.
pub fn ask_password(letter: char) -> io::Result<std::process::Child> {
    let l = letter.to_ascii_uppercase();
    if !l.is_ascii_uppercase() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "not a drive letter"));
    }
    let root = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let tool = std::path::Path::new(&root).join(r"System32\bdeunlock.exe");
    if tool.exists() {
        Command::new(tool).arg(format!("{l}:")).spawn()
    } else {
        // File Explorer asks for the password when a locked drive is opened
        Command::new(std::path::Path::new(&root).join("explorer.exe")).arg(format!("{l}:\\")).spawn()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shell_numbers() {
        assert_eq!(from_shell(Some(1)), Protection::On);
        assert_eq!(from_shell(Some(6)), Protection::Locked);
        assert_eq!(from_shell(Some(2)), Protection::Off);
        assert_eq!(from_shell(None), Protection::Unknown);
    }

    #[test]
    fn reads_this_pc() {
        let sys = crate::protect::system_letter();
        assert_ne!(protection(sys), Protection::Locked, "Windows runs from it");
        // a letter nothing uses
        let free = (b'A'..=b'Z').map(|b| b as char).rev().find(|l| crate::protect::drives().iter().all(|d| d.letter != *l)).unwrap();
        assert!(matches!(protection(free), Protection::Unknown | Protection::Off));
        assert_ne!(protection(sys), Protection::Unknown, "File Explorer knows the Windows drive");
    }
}
