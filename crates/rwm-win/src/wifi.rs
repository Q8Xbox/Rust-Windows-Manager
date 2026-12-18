//! Saved Wi-Fi networks, through the WLAN API (no `netsh`, no helper program).
//!
//! The setting for a profile (the virtual `Wifi` root) is its XML as Windows returns it by
//! default: the password stays encrypted with this machine's key, so the journal never holds
//! it in clear, and writing the same XML back restores the profile on this PC.

use rwm_core::{RegData, RegTarget};
use std::io;
use windows::Win32::Foundation::{ERROR_NOT_FOUND, HANDLE};
use windows::Win32::NetworkManagement::WiFi::{
    WLAN_CONNECTION_ATTRIBUTES, WLAN_INTERFACE_INFO_LIST, WLAN_PROFILE_GET_PLAINTEXT_KEY, WLAN_PROFILE_INFO_LIST, WlanCloseHandle, WlanDeleteProfile,
    WlanEnumInterfaces, WlanFreeMemory, WlanGetProfile, WlanGetProfileList, WlanOpenHandle, WlanQueryInterface, WlanSetProfile,
    wlan_intf_opcode_current_connection,
};
use windows::core::{GUID, HSTRING, PCWSTR, PWSTR};

#[derive(Debug, Clone)]
pub struct Profile {
    /// `{GUID}` of the Wi-Fi adapter that keeps it.
    pub interface: String,
    pub name: String,
    pub ssid: String,
    /// "WPA2PSK", "WPA3SAE", "open", …
    pub auth: String,
    /// Joins on its own when in range.
    pub auto: bool,
    pub connected: bool,
    /// The profile as saved (password encrypted).
    pub xml: String,
}

impl Profile {
    pub fn target(&self) -> RegTarget {
        target(&self.interface, &self.name)
    }

    /// No password: the app words this itself, in the interface language.
    pub fn is_open(&self) -> bool {
        self.auth.eq_ignore_ascii_case("open")
    }

    /// A readable name for the security type; empty for an open network (see `is_open`) or an
    /// unknown type.
    pub fn security(&self) -> &'static str {
        match self.auth.to_ascii_lowercase().as_str() {
            "wpa3sae" | "wpa3" => "WPA3",
            "wpa2psk" | "wpa2" => "WPA2",
            "wpapsk" | "wpa" => "WPA",
            "owe" => "OWE",
            _ => "",
        }
    }
}

pub fn target(interface: &str, name: &str) -> RegTarget {
    RegTarget { hive: rwm_core::Hive::Wifi, key: interface.to_string(), value: name.to_string() }
}

struct Wlan(HANDLE);

impl Wlan {
    fn open() -> io::Result<Self> {
        // Windows without the wireless service (Server) has no wlanapi.dll, which loads on first use
        if !crate::system_dll("wlanapi.dll") {
            return Err(io::Error::new(io::ErrorKind::NotFound, "this Windows has no Wi-Fi support (wlanapi.dll)"));
        }
        let (mut version, mut h) = (0u32, HANDLE::default());
        win(unsafe { WlanOpenHandle(2, None, &mut version, &mut h) })?;
        Ok(Self(h))
    }

    fn interfaces(&self) -> io::Result<Vec<GUID>> {
        let mut list: *mut WLAN_INTERFACE_INFO_LIST = std::ptr::null_mut();
        win(unsafe { WlanEnumInterfaces(self.0, None, &mut list) })?;
        let out = unsafe {
            let n = (*list).dwNumberOfItems as usize;
            let v = std::slice::from_raw_parts((*list).InterfaceInfo.as_ptr(), n).iter().map(|i| i.InterfaceGuid).collect();
            WlanFreeMemory(list as *const _);
            v
        };
        Ok(out)
    }

    fn profile_names(&self, i: &GUID) -> io::Result<Vec<String>> {
        let mut list: *mut WLAN_PROFILE_INFO_LIST = std::ptr::null_mut();
        win(unsafe { WlanGetProfileList(self.0, i, None, &mut list) })?;
        let out = unsafe {
            let n = (*list).dwNumberOfItems as usize;
            let v = std::slice::from_raw_parts((*list).ProfileInfo.as_ptr(), n).iter().map(|p| from_wide(&p.strProfileName)).collect();
            WlanFreeMemory(list as *const _);
            v
        };
        Ok(out)
    }

    /// The profile XML; with `plain`, the password in clear (administrators only).
    fn profile(&self, i: &GUID, name: &str, plain: bool) -> io::Result<Option<String>> {
        let mut xml = PWSTR::null();
        let mut flags = if plain { WLAN_PROFILE_GET_PLAINTEXT_KEY } else { 0 };
        let r = unsafe { WlanGetProfile(self.0, i, &HSTRING::from(name), None, &mut xml, Some(&mut flags), None) };
        if r == ERROR_NOT_FOUND.0 {
            return Ok(None);
        }
        win(r)?;
        let s = unsafe { xml.to_string().unwrap_or_default() };
        unsafe { WlanFreeMemory(xml.0 as *const _) };
        Ok(Some(s))
    }

    fn connected_profile(&self, i: &GUID) -> Option<String> {
        let (mut size, mut data) = (0u32, std::ptr::null_mut());
        let r = unsafe { WlanQueryInterface(self.0, i, wlan_intf_opcode_current_connection, None, &mut size, &mut data, None) };
        if r != 0 || data.is_null() {
            return None;
        }
        let name = unsafe { from_wide(&(*(data as *const WLAN_CONNECTION_ATTRIBUTES)).strProfileName) };
        unsafe { WlanFreeMemory(data) };
        Some(name)
    }
}

impl Drop for Wlan {
    fn drop(&mut self) {
        unsafe { WlanCloseHandle(self.0, None) };
    }
}

fn win(r: u32) -> io::Result<()> {
    if r == 0 { Ok(()) } else { Err(io::Error::from_raw_os_error(r as i32)) }
}

fn from_wide(w: &[u16]) -> String {
    String::from_utf16_lossy(&w[..w.iter().position(|c| *c == 0).unwrap_or(w.len())])
}

fn guid(s: &str) -> io::Result<GUID> {
    let hex: String = s.trim_matches(['{', '}']).chars().filter(|c| *c != '-').collect();
    u128::from_str_radix(&hex, 16)
        .ok()
        .filter(|_| hex.len() == 32)
        .map(GUID::from_u128)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("not an interface GUID: {s}")))
}

/// The text of the first `<tag>` after `after` (when given), XML entities decoded.
fn tag<'a>(xml: &'a str, name: &str, after: Option<&str>) -> Option<String> {
    let from = match after {
        Some(a) => xml.find(a)?,
        None => 0,
    };
    let rest: &'a str = &xml[from..];
    let open = format!("<{name}>");
    let start = rest.find(&open)? + open.len();
    let end = rest[start..].find(&format!("</{name}>"))? + start;
    Some(rest[start..end].replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&amp;", "&"))
}

pub fn parse(interface: &str, xml: &str, connected: Option<&str>) -> Profile {
    let name = tag(xml, "name", None).unwrap_or_default();
    Profile {
        interface: interface.to_string(),
        ssid: tag(xml, "name", Some("<SSID>")).unwrap_or_else(|| name.clone()),
        auth: tag(xml, "authentication", None).unwrap_or_default(),
        auto: tag(xml, "connectionMode", None).is_none_or(|m| m == "auto"),
        connected: connected == Some(name.as_str()),
        name,
        xml: xml.to_string(),
    }
}

/// Every saved profile on every Wi-Fi adapter. Empty when there is no Wi-Fi.
pub fn list() -> io::Result<Vec<Profile>> {
    let w = match Wlan::open() {
        Ok(w) => w,
        // no WLAN service (desktops without Wi-Fi, Windows Sandbox)
        Err(_) => return Ok(Vec::new()),
    };
    let mut out = Vec::new();
    for i in w.interfaces()? {
        let id = crate::net::guid_string(&i);
        let connected = w.connected_profile(&i);
        for name in w.profile_names(&i)? {
            if let Some(xml) = w.profile(&i, &name, false)? {
                out.push(parse(&id, &xml, connected.as_deref()));
            }
        }
    }
    Ok(out)
}

/// The password of a saved network; `None` for an open network. Windows hands it out in
/// clear only to an administrator; otherwise this fails with PermissionDenied.
pub fn password(interface: &str, name: &str) -> io::Result<Option<String>> {
    let w = Wlan::open()?;
    let xml = w.profile(&guid(interface)?, name, true)?.ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "no such profile"))?;
    if tag(&xml, "protected", None).as_deref() == Some("true") {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "Windows shows the password to administrators only"));
    }
    Ok(tag(&xml, "keyMaterial", None))
}

pub fn read(t: &RegTarget) -> io::Result<Option<RegData>> {
    let w = match Wlan::open() {
        Ok(w) => w,
        Err(_) => return Ok(None),
    };
    Ok(w.profile(&guid(&t.key)?, &t.value, false)?.map(RegData::Sz))
}

/// Delete (`None`) or restore (`Some(xml)`) a profile; returns what was there.
pub fn write(t: &RegTarget, data: Option<&RegData>) -> io::Result<Option<RegData>> {
    let w = Wlan::open()?;
    let i = guid(&t.key)?;
    let before = w.profile(&i, &t.value, false)?.map(RegData::Sz);
    match data {
        None if before.is_some() => win(unsafe { WlanDeleteProfile(w.0, &i, &HSTRING::from(t.value.as_str()), None) })?,
        None => {}
        Some(RegData::Sz(xml)) => {
            if tag(xml, "name", None).as_deref() != Some(t.value.as_str()) {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "the profile XML names another network"));
            }
            let mut reason = 0u32;
            let r = unsafe { WlanSetProfile(w.0, &i, 0, &HSTRING::from(xml.as_str()), PCWSTR::null(), true, None, &mut reason) };
            if r != 0 {
                return Err(io::Error::other(format!("Windows refused the profile (error {r}, reason {reason})")));
            }
        }
        Some(_) => return Err(io::Error::new(io::ErrorKind::InvalidInput, "a Wi-Fi profile is its XML")),
    }
    Ok(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    const XML: &str = r#"<?xml version="1.0"?>
<WLANProfile xmlns="http://www.microsoft.com/networking/WLAN/profile/v1">
	<name>Home &amp; Office</name>
	<SSIDConfig><SSID><hex>486F6D65</hex><name>Home-5G</name></SSID></SSIDConfig>
	<connectionType>ESS</connectionType>
	<connectionMode>manual</connectionMode>
	<MSM><security><authEncryption><authentication>WPA2PSK</authentication><encryption>AES</encryption></authEncryption>
	<sharedKey><keyType>passPhrase</keyType><protected>true</protected><keyMaterial>01000000D08C9DDF</keyMaterial></sharedKey></security></MSM>
</WLANProfile>"#;

    #[test]
    fn reads_a_profile() {
        let p = parse("{X}", XML, Some("Home & Office"));
        assert_eq!(p.name, "Home & Office");
        assert_eq!(p.ssid, "Home-5G");
        assert_eq!(p.auth, "WPA2PSK");
        assert_eq!(p.security(), "WPA2");
        assert!(!p.is_open());
        assert!(!p.auto && p.connected);
        assert_eq!(tag(XML, "protected", None).as_deref(), Some("true"));
    }

    #[test]
    fn lists_this_machine() {
        // never prints a password: only that listing works
        let list = list().unwrap();
        assert!(list.iter().all(|p| p.xml.contains("<WLANProfile") && !p.name.is_empty()));
    }
}
