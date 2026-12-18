//! Locks a folder or a file by adding a deny entry for Everyone to its permissions (see
//! `rwm_core::lock`), and opens it again by taking exactly that entry away. Nothing else in the
//! permissions is touched, and the files themselves are never read or changed.
//!
//! A folder gets two entries, written in this order:
//! 1. an inherit-only entry, through `SetNamedSecurityInfoW`, which copies it to everything
//!    inside (the folder can still be listed while Windows walks it);
//! 2. an entry for the folder itself, through `SetFileSecurityW`, which doesn't walk the
//!    folder again: by then it couldn't be listed any more.
//!
//! Without the copies inside, a program that already knows the full path of a file in the
//! folder (a recent-files list, a shortcut) could still open it, because Windows lets everyone
//! pass through folders they can't list. Opening takes the two entries away in reverse order.

use rwm_core::lock::{DENY_MASK, Kind, Pin};
use std::fs;
use std::io;
use std::os::windows::fs::{MetadataExt, OpenOptionsExt};
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use windows::Win32::Foundation::{CloseHandle, HANDLE, HLOCAL, LUID, LocalFree};
use windows::Win32::Security::Authorization::{
    ConvertSecurityDescriptorToStringSecurityDescriptorW, ConvertSidToStringSidW, ConvertStringSidToSidW, GetNamedSecurityInfoW,
    SDDL_REVISION_1, SE_FILE_OBJECT, SetNamedSecurityInfoW,
};
use windows::Win32::Security::Cryptography::{
    BCRYPT_ALG_HANDLE, BCRYPT_ALG_HANDLE_HMAC_FLAG, BCRYPT_SHA256_ALGORITHM, BCRYPT_USE_SYSTEM_PREFERRED_RNG, BCryptCloseAlgorithmProvider,
    BCryptDeriveKeyPBKDF2, BCryptGenRandom, BCryptOpenAlgorithmProvider,
};
use windows::Win32::Security::{
    ACL, AdjustTokenPrivileges, DACL_SECURITY_INFORMATION, GetSecurityDescriptorControl, InitializeSecurityDescriptor, LUID_AND_ATTRIBUTES,
    LookupPrivilegeValueW, OBJECT_SECURITY_INFORMATION, OWNER_SECURITY_INFORMATION, PROTECTED_DACL_SECURITY_INFORMATION, PSECURITY_DESCRIPTOR,
    PSID, SE_DACL_AUTO_INHERITED, SE_DACL_PROTECTED, SE_PRIVILEGE_ENABLED, SECURITY_DESCRIPTOR, SECURITY_DESCRIPTOR_CONTROL, SetFileSecurityW,
    SetSecurityDescriptorControl, SetSecurityDescriptorDacl, TOKEN_ADJUST_PRIVILEGES, TOKEN_PRIVILEGES, TOKEN_QUERY, UNPROTECTED_DACL_SECURITY_INFORMATION,
};
use windows::Win32::Storage::FileSystem::{
    BY_HANDLE_FILE_INFORMATION, FILE_FLAG_BACKUP_SEMANTICS, FILE_FLAGS_AND_ATTRIBUTES, FILE_ID_DESCRIPTOR, FILE_NAME_NORMALIZED, FILE_READ_ATTRIBUTES,
    FILE_SHARE_DELETE, FILE_SHARE_READ, FILE_SHARE_WRITE, FileIdType, GetFileInformationByHandle, GetFinalPathNameByHandleW, GetLogicalDrives,
    GetVolumeInformationW, GetVolumePathNameW, OpenFileById, SetFileAttributesW,
};
use windows::Win32::System::Threading::{GetCurrentProcess, OpenProcessToken};
use windows::core::{HSTRING, PCWSTR, PWSTR};

const ACCESS_DENIED_ACE: u8 = 1;
/// Object inherit, container inherit, inherit only: copied to everything inside, not the folder.
const INSIDE: u8 = 0x01 | 0x02 | 0x08;
const ITSELF: u8 = 0;
/// S-1-1-0 as bytes: revision 1, one sub-authority, authority 1, sub-authority 0.
const EVERYONE_SID: [u8; 12] = [1, 1, 0, 0, 0, 0, 0, 1, 0, 0, 0, 0];
const ATTR_HIDDEN: u32 = 0x2;
const ATTR_SYSTEM: u32 = 0x4;
const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_REPARSE: u32 = 0x400;
const FILE_PERSISTENT_ACLS: u32 = 0x8;
const PIN_ROUNDS: u32 = 200_000;

fn os(e: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(e.code().0 & 0xFFFF)
}

/// What a lock found and changed, for opening it again later.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Locked {
    pub attributes: u32,
    pub owner: Option<String>,
    pub volume: u32,
    pub file_id: u64,
}

/// Where an item is on the disk, without reading it: attributes may be read even when locked.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Ident {
    pub kind: Kind,
    pub attributes: u32,
    pub volume: u32,
    pub file_id: u64,
}

pub fn identify(path: &Path) -> io::Result<Ident> {
    let f = fs::OpenOptions::new()
        .access_mode(FILE_READ_ATTRIBUTES.0)
        .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
        .custom_flags((FILE_FLAG_BACKUP_SEMANTICS.0) | 0x0020_0000)
        .open(path)?;
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) }.map_err(os)?;
    Ok(Ident {
        kind: if info.dwFileAttributes & ATTR_DIRECTORY != 0 { Kind::Folder } else { Kind::File },
        attributes: info.dwFileAttributes,
        volume: info.dwVolumeSerialNumber,
        file_id: (u64::from(info.nFileIndexHigh) << 32) | u64::from(info.nFileIndexLow),
    })
}

fn volume_root(path: &Path) -> io::Result<HSTRING> {
    let mut buf = [0u16; 261];
    unsafe { GetVolumePathNameW(&HSTRING::from(path.as_os_str()), &mut buf) }.map_err(os)?;
    let n = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Ok(HSTRING::from_wide(&buf[..n]))
}

/// The disk keeps permissions (NTFS, ReFS). FAT32 and exFAT, used by most USB sticks, don't.
pub fn keeps_permissions(path: &Path) -> io::Result<bool> {
    let root = volume_root(path)?;
    let mut flags = 0u32;
    unsafe { GetVolumeInformationW(&root, None, None, None, Some(&mut flags), None) }.map_err(os)?;
    Ok(flags & FILE_PERSISTENT_ACLS != 0)
}

/// A self-relative security descriptor from the system, freed on drop.
struct Sd(PSECURITY_DESCRIPTOR);

impl Drop for Sd {
    fn drop(&mut self) {
        if !self.0.0.is_null() {
            unsafe { LocalFree(Some(HLOCAL(self.0.0))) };
        }
    }
}

impl Sd {
    fn control(&self) -> u16 {
        let (mut c, mut rev) = (0u16, 0u32);
        let _ = unsafe { GetSecurityDescriptorControl(self.0, &mut c, &mut rev) };
        c
    }
}

fn read(path: &Path, info: OBJECT_SECURITY_INFORMATION, owner: Option<&mut PSID>, dacl: Option<&mut *mut ACL>) -> io::Result<Sd> {
    let mut sd = PSECURITY_DESCRIPTOR::default();
    let r = unsafe {
        GetNamedSecurityInfoW(
            &HSTRING::from(path.as_os_str()),
            SE_FILE_OBJECT,
            info,
            owner.map(|o| o as *mut PSID),
            None,
            dacl.map(|d| d as *mut *mut ACL),
            None,
            &mut sd,
        )
    };
    let sd = Sd(sd);
    if r.0 != 0 {
        return Err(io::Error::from_raw_os_error(r.0 as i32));
    }
    Ok(sd)
}

/// The entries of an access list, each as its bytes.
fn entries(acl: *const ACL) -> Vec<Vec<u8>> {
    let mut out = Vec::new();
    unsafe {
        let head = &*acl;
        let base = acl as *const u8;
        let size = usize::from(head.AclSize);
        let mut at = 8usize;
        for _ in 0..head.AceCount {
            if at + 4 > size {
                break;
            }
            let len = usize::from(u16::from_le_bytes([*base.add(at + 2), *base.add(at + 3)]));
            if len < 4 || at + len > size {
                break;
            }
            out.push(std::slice::from_raw_parts(base.add(at), len).to_vec());
            at += len;
        }
    }
    out
}

fn our_entry(flags: u8) -> Vec<u8> {
    let mut e = vec![ACCESS_DENIED_ACE, flags, 20, 0];
    e.extend_from_slice(&DENY_MASK.to_le_bytes());
    e.extend_from_slice(&EVERYONE_SID);
    e
}

fn is_ours(e: &[u8], flags: u8) -> bool {
    e.len() == 20 && e[..4] == our_entry(flags)[..4] && e[4..8] == DENY_MASK.to_le_bytes() && e[8..] == EVERYONE_SID
}

/// An access list from entries, in a buffer aligned for the system.
fn build(revision: u8, list: &[Vec<u8>]) -> io::Result<Vec<u32>> {
    let size = 8 + list.iter().map(Vec::len).sum::<usize>();
    let size16 = u16::try_from(size).map_err(|_| io::Error::other("the permissions list is too long"))?;
    let count = u16::try_from(list.len()).map_err(|_| io::Error::other("the permissions list is too long"))?;
    let mut bytes = Vec::with_capacity(size);
    bytes.extend_from_slice(&[revision.max(2), 0]);
    bytes.extend_from_slice(&size16.to_le_bytes());
    bytes.extend_from_slice(&count.to_le_bytes());
    bytes.extend_from_slice(&[0, 0]);
    for e in list {
        bytes.extend_from_slice(e);
    }
    let mut buf = vec![0u32; size.div_ceil(4)];
    unsafe { std::ptr::copy_nonoverlapping(bytes.as_ptr(), buf.as_mut_ptr() as *mut u8, size) };
    Ok(buf)
}

/// Rewrites the access list. `walk` hands it to `SetNamedSecurityInfoW`, which also updates
/// what is inside a folder; otherwise only the item itself changes.
fn edit(path: &Path, walk: bool, change: impl FnOnce(Vec<Vec<u8>>) -> Vec<Vec<u8>>) -> io::Result<()> {
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let sd = read(path, DACL_SECURITY_INFORMATION, None, Some(&mut dacl))?;
    if dacl.is_null() {
        // A missing list means everyone may do anything; a list with only our entry would
        // mean no one may do anything once it is opened again.
        return Err(io::Error::other("this item has no permissions list, so it can't be locked"));
    }
    let revision = unsafe { (*dacl).AclRevision };
    let control = sd.control();
    let old = entries(dacl);
    let new = change(old.clone());
    if new == old {
        return Ok(());
    }
    let buf = build(revision, &new)?;
    let acl = buf.as_ptr() as *const ACL;
    let name = HSTRING::from(path.as_os_str());
    if walk {
        let protect = if control & SE_DACL_PROTECTED.0 != 0 { PROTECTED_DACL_SECURITY_INFORMATION } else { UNPROTECTED_DACL_SECURITY_INFORMATION };
        let r = unsafe { SetNamedSecurityInfoW(&name, SE_FILE_OBJECT, DACL_SECURITY_INFORMATION | protect, None, None, Some(acl), None) };
        if r.0 != 0 {
            return Err(io::Error::from_raw_os_error(r.0 as i32));
        }
        return Ok(());
    }
    unsafe {
        let mut abs = SECURITY_DESCRIPTOR::default();
        let psd = PSECURITY_DESCRIPTOR(&mut abs as *mut _ as *mut _);
        InitializeSecurityDescriptor(psd, 1).map_err(os)?;
        SetSecurityDescriptorDacl(psd, true, Some(acl), false).map_err(os)?;
        let keep = SE_DACL_PROTECTED.0 | SE_DACL_AUTO_INHERITED.0;
        SetSecurityDescriptorControl(psd, SECURITY_DESCRIPTOR_CONTROL(keep), SECURITY_DESCRIPTOR_CONTROL(control & keep)).map_err(os)?;
        if !SetFileSecurityW(&name, DACL_SECURITY_INFORMATION, psd).as_bool() {
            return Err(io::Error::last_os_error());
        }
    }
    Ok(())
}

fn add(path: &Path, flags: u8, walk: bool) -> io::Result<()> {
    edit(path, walk, |old| {
        let mut list = vec![our_entry(flags)];
        list.extend(old.into_iter().filter(|e| !is_ours(e, flags)));
        list
    })
}

fn take_away(path: &Path, flags: u8, walk: bool) -> io::Result<()> {
    edit(path, walk, |old| old.into_iter().filter(|e| !is_ours(e, flags)).collect())
}

/// The item carries the lock entry for itself (whatever the list of locked items says).
pub fn is_locked(path: &Path) -> io::Result<bool> {
    let mut dacl: *mut ACL = std::ptr::null_mut();
    let _sd = read(path, DACL_SECURITY_INFORMATION, None, Some(&mut dacl))?;
    Ok(!dacl.is_null() && entries(dacl).iter().any(|e| is_ours(e, ITSELF)))
}

pub fn owner(path: &Path) -> io::Result<String> {
    let mut sid = PSID::default();
    let _sd = read(path, OWNER_SECURITY_INFORMATION, Some(&mut sid), None)?;
    unsafe {
        let mut s = PWSTR::null();
        ConvertSidToStringSidW(sid, &mut s).map_err(os)?;
        let out = s.to_string().map_err(io::Error::other);
        let _ = LocalFree(Some(HLOCAL(s.0 as *mut _)));
        out
    }
}

/// Lets this process set any owner: only an elevated administrator holds these privileges.
fn enable_owner_privileges() {
    unsafe {
        let mut token = HANDLE::default();
        if OpenProcessToken(GetCurrentProcess(), TOKEN_ADJUST_PRIVILEGES | TOKEN_QUERY, &mut token).is_err() {
            return;
        }
        for name in ["SeTakeOwnershipPrivilege", "SeRestorePrivilege"] {
            let mut luid = LUID::default();
            if LookupPrivilegeValueW(PCWSTR::null(), &HSTRING::from(name), &mut luid).is_ok() {
                let tp = TOKEN_PRIVILEGES { PrivilegeCount: 1, Privileges: [LUID_AND_ATTRIBUTES { Luid: luid, Attributes: SE_PRIVILEGE_ENABLED }] };
                let _ = AdjustTokenPrivileges(token, false, Some(&tp), 0, None, None);
            }
        }
        let _ = CloseHandle(token);
    }
}

pub fn set_owner(path: &Path, sid: &str) -> io::Result<()> {
    enable_owner_privileges();
    unsafe {
        let mut psid = PSID::default();
        ConvertStringSidToSidW(&HSTRING::from(sid), &mut psid).map_err(os)?;
        let r = SetNamedSecurityInfoW(&HSTRING::from(path.as_os_str()), SE_FILE_OBJECT, OWNER_SECURITY_INFORMATION, Some(psid), None, None, None);
        let _ = LocalFree(Some(HLOCAL(psid.0)));
        if r.0 != 0 {
            return Err(io::Error::from_raw_os_error(r.0 as i32));
        }
    }
    Ok(())
}

fn set_attributes(path: &Path, attributes: u32) -> io::Result<()> {
    unsafe { SetFileAttributesW(&HSTRING::from(path.as_os_str()), FILE_FLAGS_AND_ATTRIBUTES(attributes)) }.map_err(os)
}

/// Locks a folder or file. `strong` makes Administrators its owner first, which needs an
/// elevated process. On failure everything done so far is put back.
pub fn lock(path: &Path, strong: bool, hide: bool) -> io::Result<Locked> {
    let id = identify(path)?;
    if id.attributes & ATTR_REPARSE != 0 {
        return Err(io::Error::other("this is a link to another place; lock the place itself"));
    }
    if !keeps_permissions(path)? {
        return Err(io::Error::other("this disk doesn't keep permissions (FAT32 or exFAT)"));
    }
    let mut done = Locked { attributes: id.attributes, owner: None, volume: id.volume, file_id: id.file_id };
    let undo = |done: &Locked, e: io::Error| -> io::Error {
        let _ = unlock(path, id.kind, done.owner.as_deref(), hide.then_some(done.attributes));
        e
    };
    if hide {
        set_attributes(path, id.attributes | ATTR_HIDDEN | ATTR_SYSTEM).map_err(|e| undo(&done, e))?;
    }
    if strong {
        let before = owner(path).map_err(|e| undo(&done, e))?;
        set_owner(path, rwm_core::lock::ADMINS).map_err(|e| undo(&done, e))?;
        done.owner = Some(before);
    }
    let r = match id.kind {
        Kind::Folder => add(path, INSIDE, true).and_then(|()| add(path, ITSELF, false)),
        Kind::File => add(path, ITSELF, true),
    };
    r.map_err(|e| undo(&done, e))?;
    Ok(done)
}

/// Opens an item: takes the lock entries away, then puts back the owner and the attributes.
pub fn unlock(path: &Path, kind: Kind, owner: Option<&str>, attributes: Option<u32>) -> io::Result<()> {
    match kind {
        Kind::Folder => {
            take_away(path, ITSELF, false)?;
            take_away(path, INSIDE, true)?;
        }
        Kind::File => take_away(path, ITSELF, true)?,
    }
    if let Some(sid) = owner {
        set_owner(path, sid)?;
    }
    if let Some(a) = attributes {
        set_attributes(path, a)?;
    }
    Ok(())
}

/// Finds an item by where it is on the disk, after it was moved or renamed.
pub fn locate(volume: u32, file_id: u64) -> Option<PathBuf> {
    let drives = unsafe { GetLogicalDrives() };
    for i in 0..26u8 {
        if drives & (1 << i) == 0 {
            continue;
        }
        let root = format!("{}:\\", char::from(b'A' + i));
        let mut serial = 0u32;
        if unsafe { GetVolumeInformationW(&HSTRING::from(root.as_str()), None, Some(&mut serial), None, None, None) }.is_err() || serial != volume {
            continue;
        }
        let Ok(hint) = fs::OpenOptions::new()
            .access_mode(FILE_READ_ATTRIBUTES.0)
            .share_mode((FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE).0)
            .custom_flags(FILE_FLAG_BACKUP_SEMANTICS.0)
            .open(&root)
        else {
            continue;
        };
        let mut desc = FILE_ID_DESCRIPTOR { dwSize: std::mem::size_of::<FILE_ID_DESCRIPTOR>() as u32, Type: FileIdType, ..Default::default() };
        desc.Anonymous.FileId = file_id as i64;
        let Ok(h) = (unsafe {
            OpenFileById(
                HANDLE(hint.as_raw_handle()),
                &desc,
                FILE_READ_ATTRIBUTES.0,
                FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                None,
                FILE_FLAG_BACKUP_SEMANTICS,
            )
        }) else {
            continue;
        };
        let mut buf = vec![0u16; 1024];
        let n = unsafe { GetFinalPathNameByHandleW(h, &mut buf, FILE_NAME_NORMALIZED) } as usize;
        let _ = unsafe { CloseHandle(h) };
        if n == 0 || n > buf.len() {
            continue;
        }
        let s = String::from_utf16_lossy(&buf[..n]);
        return Some(PathBuf::from(s.strip_prefix(r"\\?\").unwrap_or(&s)));
    }
    None
}

/// Owner and permissions as text (SDDL), to compare before and after.
pub fn sddl(path: &Path) -> io::Result<String> {
    let info = OWNER_SECURITY_INFORMATION | DACL_SECURITY_INFORMATION;
    let sd = read(path, info, None, None)?;
    unsafe {
        let mut s = PWSTR::null();
        ConvertSecurityDescriptorToStringSecurityDescriptorW(sd.0, SDDL_REVISION_1, info, &mut s, None).map_err(os)?;
        let out = s.to_string().map_err(io::Error::other);
        let _ = LocalFree(Some(HLOCAL(s.0 as *mut _)));
        out
    }
}

/// The plain attributes of an item, without opening it.
pub fn attributes(path: &Path) -> io::Result<u32> {
    Ok(fs::symlink_metadata(path)?.file_attributes())
}

// ---- places and the right-click command

fn known(id: &windows::core::GUID) -> Option<PathBuf> {
    use windows::Win32::UI::Shell::{KF_FLAG_DEFAULT, SHGetKnownFolderPath};
    unsafe {
        let p = SHGetKnownFolderPath(id, KF_FLAG_DEFAULT, None).ok()?;
        let s = p.to_string().ok();
        windows::Win32::System::Com::CoTaskMemFree(Some(p.0 as *const _));
        s.map(PathBuf::from)
    }
}

/// Windows, the program folders, ProgramData and AppData: nothing inside them may be locked.
pub fn system_places() -> Vec<PathBuf> {
    use windows::Win32::UI::Shell::*;
    [&FOLDERID_Windows, &FOLDERID_ProgramFiles, &FOLDERID_ProgramFilesX86, &FOLDERID_ProgramData, &FOLDERID_RoamingAppData, &FOLDERID_LocalAppData, &FOLDERID_LocalAppDataLow]
        .into_iter()
        .filter_map(known)
        .collect()
}

/// The Users folder, the profile and its main folders: these themselves may not be locked.
pub fn main_folders() -> Vec<PathBuf> {
    use windows::Win32::UI::Shell::*;
    [
        &FOLDERID_UserProfiles,
        &FOLDERID_Profile,
        &FOLDERID_Desktop,
        &FOLDERID_Documents,
        &FOLDERID_Downloads,
        &FOLDERID_Pictures,
        &FOLDERID_Music,
        &FOLDERID_Videos,
        &FOLDERID_SkyDrive,
        &FOLDERID_PublicDesktop,
        &FOLDERID_Public,
    ]
    .into_iter()
    .filter_map(known)
    .collect()
}

/// The command in the classic right-click menu of folders and files (under "Show more
/// options" in Windows 11). Per user: no administrator permission.
const MENU_KEYS: [&str; 2] = [r"Software\Classes\Directory\shell\RustWindowsManager.PinLock", r"Software\Classes\*\shell\RustWindowsManager.PinLock"];

pub fn add_menu(exe: &Path, label: &str) -> io::Result<()> {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    for k in MENU_KEYS {
        let (key, _) = hkcu.create_subkey(k)?;
        key.set_value("MUIVerb", &label)?;
        key.set_value("Icon", &format!("\"{}\",0", exe.display()))?;
        let (cmd, _) = key.create_subkey("command")?;
        cmd.set_value("", &format!("\"{}\" pin-lock \"%1\"", exe.display()))?;
    }
    Ok(())
}

pub fn remove_menu() {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    let hkcu = RegKey::predef(HKEY_CURRENT_USER);
    for k in MENU_KEYS {
        let _ = hkcu.delete_subkey_all(k);
    }
}

pub fn has_menu() -> bool {
    use winreg::RegKey;
    use winreg::enums::HKEY_CURRENT_USER;
    RegKey::predef(HKEY_CURRENT_USER).open_subkey(MENU_KEYS[0]).is_ok()
}

// ---- Windows Hello

/// Windows Hello (face, fingerprint or the Windows PIN) is set up for this account.
pub fn hello_ready() -> bool {
    use windows::Security::Credentials::UI::{UserConsentVerifier, UserConsentVerifierAvailability};
    UserConsentVerifier::CheckAvailabilityAsync()
        .and_then(|op| op.join())
        .is_ok_and(|a| a == UserConsentVerifierAvailability::Available)
}

/// Asks Windows Hello to confirm it is the account's owner, over the given window.
pub fn hello_confirm(window: isize, message: &str) -> io::Result<bool> {
    use windows::Foundation::IAsyncOperation;
    use windows::Security::Credentials::UI::{UserConsentVerificationResult, UserConsentVerifier};
    use windows::Win32::Foundation::HWND;
    use windows::Win32::System::WinRT::IUserConsentVerifierInterop;
    let interop = windows::core::factory::<UserConsentVerifier, IUserConsentVerifierInterop>().map_err(os)?;
    let op: IAsyncOperation<UserConsentVerificationResult> =
        unsafe { interop.RequestVerificationForWindowAsync(HWND(window as *mut _), &HSTRING::from(message)) }.map_err(os)?;
    Ok(op.join().map_err(os)? == UserConsentVerificationResult::Verified)
}

// ---- PIN

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

fn unhex(s: &str) -> Option<Vec<u8>> {
    if !s.is_ascii() || !s.len().is_multiple_of(2) {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(&s[i..i + 2], 16).ok()).collect()
}

fn pbkdf2(pin: &str, salt: &[u8], rounds: u32) -> io::Result<[u8; 32]> {
    let mut out = [0u8; 32];
    unsafe {
        let mut alg = BCRYPT_ALG_HANDLE::default();
        BCryptOpenAlgorithmProvider(&mut alg, BCRYPT_SHA256_ALGORITHM, PCWSTR::null(), BCRYPT_ALG_HANDLE_HMAC_FLAG).ok().map_err(os)?;
        let r = BCryptDeriveKeyPBKDF2(alg, Some(pin.as_bytes()), Some(salt), u64::from(rounds), &mut out, 0);
        let _ = BCryptCloseAlgorithmProvider(alg, 0);
        r.ok().map_err(os)?;
    }
    Ok(out)
}

pub fn new_pin(pin: &str) -> io::Result<Pin> {
    let mut salt = [0u8; 16];
    unsafe { BCryptGenRandom(None, &mut salt, BCRYPT_USE_SYSTEM_PREFERRED_RNG) }.ok().map_err(os)?;
    Ok(Pin { salt: hex(&salt), hash: hex(&pbkdf2(pin, &salt, PIN_ROUNDS)?), rounds: PIN_ROUNDS })
}

pub fn pin_matches(pin: &str, saved: &Pin) -> io::Result<bool> {
    let (Some(salt), Some(want)) = (unhex(&saved.salt), unhex(&saved.hash)) else {
        return Err(io::Error::other("the saved PIN is damaged"));
    };
    let got = pbkdf2(pin, &salt, saved.rounds.max(1))?;
    // Same time whatever matches.
    Ok(want.len() == got.len() && want.iter().zip(got.iter()).fold(0u8, |d, (a, b)| d | (a ^ b)) == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Owner and entries. Windows marks a list it wrote through `SetNamedSecurityInfoW` as
    /// automatically inherited (`AI`); who may do what is the same.
    fn perms(p: &Path) -> String {
        sddl(p).unwrap().replace("D:AI(", "D:(").replace("D:PAI(", "D:P(")
    }

    fn scratch(name: &str) -> PathBuf {
        let p = std::env::temp_dir().join(format!("rwm-lock-test-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&p);
        fs::create_dir_all(p.join("inner")).unwrap();
        fs::write(p.join("inner").join("note.txt"), b"private").unwrap();
        fs::write(p.join("top.txt"), b"top").unwrap();
        p
    }

    #[test]
    fn pin_round_trip() {
        let p = new_pin("4821").unwrap();
        assert!(pin_matches("4821", &p).unwrap());
        assert!(!pin_matches("4822", &p).unwrap());
        assert_ne!(new_pin("4821").unwrap().salt, p.salt);
    }

    #[test]
    fn entries_round_trip() {
        let list = vec![our_entry(ITSELF), our_entry(INSIDE)];
        let buf = build(2, &list).unwrap();
        assert_eq!(entries(buf.as_ptr() as *const ACL), list);
        assert!(is_ours(&our_entry(INSIDE), INSIDE) && !is_ours(&our_entry(INSIDE), ITSELF));
    }

    /// Locks a folder of its own in %TEMP%: nothing inside can be read, even by full path,
    /// and opening it gives back exactly the permissions it had.
    #[test]
    fn locks_and_opens_a_folder() {
        let dir = scratch("folder");
        let before = (perms(&dir), perms(&dir.join("inner")), perms(&dir.join("inner").join("note.txt")));
        let attrs = attributes(&dir).unwrap();
        let done = lock(&dir, false, true).unwrap();
        assert!(is_locked(&dir).unwrap());
        assert!(fs::read_dir(&dir).is_err(), "the folder still lists");
        assert!(fs::read(dir.join("inner").join("note.txt")).is_err(), "a file inside still opens by its full path");
        assert!(fs::write(dir.join("new.txt"), b"x").is_err(), "a file can still be added");
        assert_eq!(attributes(&dir).unwrap() & (ATTR_HIDDEN | ATTR_SYSTEM), ATTR_HIDDEN | ATTR_SYSTEM);
        assert_eq!(identify(&dir).unwrap().file_id, done.file_id);
        // %TEMP% can be a short 8.3 path (CI runners); the volume gives back the long one
        let long = fs::canonicalize(&dir).unwrap().to_string_lossy().trim_start_matches(r"\\?\").to_string();
        assert_eq!(locate(done.volume, done.file_id).map(|p| rwm_core::lock::norm(&p.to_string_lossy())), Some(rwm_core::lock::norm(&long)));

        unlock(&dir, Kind::Folder, None, Some(done.attributes)).unwrap();
        assert!(!is_locked(&dir).unwrap());
        assert_eq!(fs::read(dir.join("inner").join("note.txt")).unwrap(), b"private");
        assert_eq!((perms(&dir), perms(&dir.join("inner")), perms(&dir.join("inner").join("note.txt"))), before);
        assert_eq!(attributes(&dir).unwrap(), attrs);
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn locks_and_opens_a_file() {
        let dir = scratch("file");
        let file = dir.join("top.txt");
        let before = perms(&file);
        let done = lock(&file, false, false).unwrap();
        assert!(fs::read(&file).is_err());
        assert!(fs::write(&file, b"changed").is_err());
        unlock(&file, Kind::File, None, None).unwrap();
        assert_eq!(perms(&file), before);
        assert_eq!(fs::read(&file).unwrap(), b"top");
        assert_eq!(done.owner, None);
        fs::remove_dir_all(&dir).unwrap();
    }
}
