//! Typed registry read/write on the 64-bit view, returning the previous value
//! so every write can be journaled.

use rwm_core::{Hive, RegData, RegTarget};
use std::borrow::Cow;
use std::io;
use winreg::RegKey;
use winreg::enums::*;

fn root(h: Hive) -> RegKey {
    RegKey::predef(match h {
        Hive::LocalMachine => HKEY_LOCAL_MACHINE,
        Hive::CurrentUser => HKEY_CURRENT_USER,
        // Never reached: read/write refuse tasks and files, which `setting` routes.
        _ => HKEY_CLASSES_ROOT,
    })
}

fn is_not_found(e: &io::Error) -> bool {
    e.kind() == io::ErrorKind::NotFound
}

fn utf16z(s: &str) -> Vec<u8> {
    s.encode_utf16().chain(std::iter::once(0)).flat_map(u16::to_le_bytes).collect()
}

fn from_utf16(b: &[u8]) -> String {
    let w: Vec<u16> = b.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes([c[0], c[1]])).collect();
    String::from_utf16_lossy(&w).trim_end_matches('\0').to_string()
}

fn decode(v: &winreg::RegValue) -> RegData {
    let b = &v.bytes[..];
    match v.vtype {
        REG_DWORD if b.len() >= 4 => RegData::Dword(u32::from_le_bytes([b[0], b[1], b[2], b[3]])),
        REG_QWORD if b.len() >= 8 => RegData::Qword(u64::from_le_bytes(b[..8].try_into().unwrap())),
        REG_SZ => RegData::Sz(from_utf16(b)),
        REG_EXPAND_SZ => RegData::ExpandSz(from_utf16(b)),
        REG_MULTI_SZ => RegData::MultiSz(
            from_utf16(b).split('\0').filter(|s| !s.is_empty()).map(String::from).collect(),
        ),
        _ => RegData::Binary(b.to_vec()),
    }
}

fn encode(d: &RegData) -> winreg::RegValue<'static> {
    let (bytes, vtype) = match d {
        RegData::Dword(v) => (v.to_le_bytes().to_vec(), REG_DWORD),
        RegData::Qword(v) => (v.to_le_bytes().to_vec(), REG_QWORD),
        RegData::Sz(s) => (utf16z(s), REG_SZ),
        RegData::ExpandSz(s) => (utf16z(s), REG_EXPAND_SZ),
        RegData::MultiSz(v) => {
            let mut b: Vec<u8> = v.iter().flat_map(|s| utf16z(s)).collect();
            b.extend_from_slice(&[0, 0]);
            (b, REG_MULTI_SZ)
        }
        RegData::Binary(b) => (b.clone(), REG_BINARY),
    };
    winreg::RegValue { bytes: Cow::Owned(bytes), vtype }
}

/// Read a value; `Ok(None)` when the key or the value does not exist.
pub fn read(t: &RegTarget) -> io::Result<Option<RegData>> {
    if t.hive.is_virtual() {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "a scheduled task, file or network setting is not a registry value"));
    }
    let key = match root(t.hive).open_subkey_with_flags(&t.key, KEY_READ | KEY_WOW64_64KEY) {
        Ok(k) => k,
        Err(e) if is_not_found(&e) => return Ok(None),
        Err(e) => return Err(e),
    };
    match key.get_raw_value(&t.value) {
        Ok(v) => Ok(Some(decode(&v))),
        Err(e) if is_not_found(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

fn open_read(hive: Hive, key: &str) -> io::Result<Option<RegKey>> {
    match root(hive).open_subkey_with_flags(key, KEY_READ | KEY_WOW64_64KEY) {
        Ok(k) => Ok(Some(k)),
        Err(e) if is_not_found(&e) => Ok(None),
        Err(e) => Err(e),
    }
}

/// Every value of a key, in registry order; empty when the key does not exist.
pub fn values(hive: Hive, key: &str) -> io::Result<Vec<(String, RegData)>> {
    let Some(k) = open_read(hive, key)? else { return Ok(Vec::new()) };
    Ok(k.enum_values().filter_map(Result::ok).map(|(n, v)| (n, decode(&v))).collect())
}

/// Names of the subkeys of a key; empty when the key does not exist.
pub fn subkeys(hive: Hive, key: &str) -> io::Result<Vec<String>> {
    let Some(k) = open_read(hive, key)? else { return Ok(Vec::new()) };
    Ok(k.enum_keys().filter_map(Result::ok).collect())
}

/// Write (`Some`) or delete (`None`) a value and return what was there before.
/// Deleting an absent value is a no-op; the key is created when writing.
pub fn write(t: &RegTarget, data: Option<&RegData>) -> io::Result<Option<RegData>> {
    if t.hive.is_virtual() {
        return Err(io::Error::new(io::ErrorKind::Unsupported, "a scheduled task, file or network setting is not a registry value"));
    }
    let before = read(t)?;
    match data {
        Some(d) => {
            let (key, _) = root(t.hive).create_subkey_with_flags(&t.key, KEY_SET_VALUE | KEY_QUERY_VALUE | KEY_WOW64_64KEY)?;
            key.set_raw_value(&t.value, &encode(d))?;
        }
        None => {
            if before.is_some() {
                let key = root(t.hive).open_subkey_with_flags(&t.key, KEY_SET_VALUE | KEY_WOW64_64KEY)?;
                key.delete_value(&t.value)?;
                drop(key);
                prune_class_keys(t)?;
                prune_app_path(t)?;
            }
        }
    }
    Ok(before)
}

/// Under a per-user class registration (`HKCU\Software\Classes\CLSID\{…}`), deleting a
/// value also removes the keys it left empty, up to and including the CLSID key. An empty
/// per-user key still hides the machine-wide registration from COM: an empty
/// `InprocServer32` is exactly how the classic Windows 11 menu is switched on, so undoing
/// it must take the key away, not just its value.
fn prune_class_keys(t: &RegTarget) -> io::Result<()> {
    const PREFIX: &str = r"Software\Classes\CLSID\";
    if t.hive != Hive::CurrentUser || t.key.len() < PREFIX.len() + 38 || !t.key[..PREFIX.len()].eq_ignore_ascii_case(PREFIX) {
        return Ok(());
    }
    let class_end = PREFIX.len() + 38;
    if !rwm_core::policy::is_guid(&t.key[PREFIX.len()..class_end]) || !matches!(t.key.as_bytes().get(class_end), None | Some(b'\\')) {
        return Ok(());
    }
    let hive = root(t.hive);
    let mut key = t.key.as_str();
    while key.len() >= class_end {
        let info = match hive.open_subkey_with_flags(key, KEY_QUERY_VALUE | KEY_WOW64_64KEY) {
            Ok(k) => k.query_info()?,
            Err(e) if is_not_found(&e) => return Ok(()),
            Err(e) => return Err(e),
        };
        if info.sub_keys > 0 || info.values > 0 {
            break;
        }
        hive.delete_subkey_with_flags(key, KEY_WOW64_64KEY)?;
        match key.rfind('\\') {
            Some(i) => key = &key[..i],
            None => break,
        }
    }
    Ok(())
}

/// A Run command whose last value was removed leaves no empty `App Paths\<name>` key behind.
fn prune_app_path(t: &RegTarget) -> io::Result<()> {
    if rwm_core::policy::app_path_of(t).is_none() {
        return Ok(());
    }
    let hive = root(t.hive);
    let info = match hive.open_subkey_with_flags(&t.key, KEY_QUERY_VALUE | KEY_WOW64_64KEY) {
        Ok(k) => k.query_info()?,
        Err(e) if is_not_found(&e) => return Ok(()),
        Err(e) => return Err(e),
    };
    if info.sub_keys == 0 && info.values == 0 {
        hive.delete_subkey_with_flags(&t.key, KEY_WOW64_64KEY)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleting_the_last_class_value_removes_the_emptied_keys() {
        // a made-up CLSID, unique to this run
        let clsid = format!("{{0badc0de-0000-4000-8000-{:012x}}}", std::process::id());
        let class = format!(r"Software\Classes\CLSID\{clsid}");
        let t = RegTarget { hive: Hive::CurrentUser, key: format!(r"{class}\InprocServer32"), value: String::new() };
        let keep = RegTarget { hive: Hive::CurrentUser, key: class.clone(), value: "Keep".into() };
        write(&t, Some(&RegData::Sz(String::new()))).unwrap();
        write(&keep, Some(&RegData::Dword(1))).unwrap();
        write(&t, None).unwrap();
        assert!(subkeys(Hive::CurrentUser, &class).unwrap().is_empty(), "the empty InprocServer32 key is gone");
        assert_eq!(read(&keep).unwrap(), Some(RegData::Dword(1)), "a key that still holds a value stays");
        write(&keep, None).unwrap();
        assert!(!subkeys(Hive::CurrentUser, r"Software\Classes\CLSID").unwrap().iter().any(|k| k.eq_ignore_ascii_case(&clsid)));
    }

    #[test]
    fn roundtrip_all_types_and_absent() {
        let key = format!(r"Software\RwmTest\unit-{}", std::process::id());
        let t = |v: &str| RegTarget { hive: Hive::CurrentUser, key: key.clone(), value: v.into() };
        let cases = [
            RegData::Dword(7),
            RegData::Qword(1 << 40),
            RegData::Sz("مرحبا".into()),
            RegData::ExpandSz("%TEMP%".into()),
            RegData::MultiSz(vec!["a".into(), "ب".into()]),
            RegData::Binary(vec![1, 2, 3]),
        ];
        for (i, d) in cases.iter().enumerate() {
            let tgt = t(&format!("v{i}"));
            assert_eq!(write(&tgt, Some(d)).unwrap(), None);
            assert_eq!(read(&tgt).unwrap().as_ref(), Some(d));
            assert_eq!(write(&tgt, None).unwrap().as_ref(), Some(d));
            assert_eq!(read(&tgt).unwrap(), None);
            assert_eq!(write(&tgt, None).unwrap(), None); // deleting absent is fine
        }
        RegKey::predef(HKEY_CURRENT_USER).delete_subkey_all(&key).unwrap();
        // Remove the parent too, but only if empty (fails harmlessly while another test still uses it).
        let _ = RegKey::predef(HKEY_CURRENT_USER).delete_subkey(r"Software\RwmTest");
    }
}
