//! Power plans: the installed ones, the active one, and switching between them. Switching is
//! what Settings and `powercfg /setactive` do, and needs no administrator rights.

use std::io;
use windows::Win32::Foundation::{ERROR_SUCCESS, HLOCAL, LocalFree, WIN32_ERROR};
use windows::Win32::System::Power::{
    ACCESS_SCHEME, PowerEnumerate, PowerGetActiveScheme, PowerReadFriendlyName,
    PowerSetActiveScheme,
};
use windows::core::GUID;

/// One installed power plan.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// Lower-case GUID without braces, as `powercfg` prints it.
    pub guid: String,
    pub name: String,
}

/// The plans Windows ships with, whatever their names in this language.
pub const BALANCED: &str = "381b4222-f694-41f0-9685-ff5bb260df2e";
pub const HIGH_PERFORMANCE: &str = "8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c";
pub const POWER_SAVER: &str = "a1841308-3541-4fab-bc81-f71556f20b4a";
pub const ULTIMATE: &str = "e9a42b02-d5df-448d-aa00-03f14749eb61";

fn check(e: WIN32_ERROR) -> io::Result<()> {
    if e == ERROR_SUCCESS {
        Ok(())
    } else {
        Err(io::Error::from_raw_os_error(e.0 as i32))
    }
}

pub fn guid_text(g: &GUID) -> String {
    format!("{g:?}")
        .trim_matches(|c| c == '{' || c == '}')
        .to_ascii_lowercase()
}

pub fn parse_guid(s: &str) -> Option<GUID> {
    let s = s.trim().trim_matches(|c| c == '{' || c == '}');
    let hex: String = s.chars().filter(|c| *c != '-').collect();
    let dashes = s.chars().filter(|c| *c == '-').count();
    if hex.len() != 32 || dashes != 4 || !hex.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    u128::from_str_radix(&hex, 16).ok().map(GUID::from_u128)
}

/// Every installed plan, in the order Windows lists them.
pub fn plans() -> io::Result<Vec<Plan>> {
    let mut out = Vec::new();
    for index in 0.. {
        let mut guid = GUID::zeroed();
        let mut size = size_of::<GUID>() as u32;
        let e = unsafe {
            PowerEnumerate(
                None,
                None,
                None,
                ACCESS_SCHEME,
                index,
                Some(&mut guid as *mut GUID as *mut u8),
                &mut size,
            )
        };
        if e != ERROR_SUCCESS {
            // ERROR_NO_MORE_ITEMS ends the list
            break;
        }
        out.push(Plan {
            guid: guid_text(&guid),
            name: friendly_name(&guid).unwrap_or_else(|_| guid_text(&guid)),
        });
    }
    Ok(out)
}

fn friendly_name(g: &GUID) -> io::Result<String> {
    let mut size = 0u32;
    check(unsafe { PowerReadFriendlyName(None, Some(g), None, None, None, &mut size) })?;
    let mut buf = vec![0u16; (size as usize).div_ceil(2).max(1)];
    check(unsafe {
        PowerReadFriendlyName(
            None,
            Some(g),
            None,
            None,
            Some(buf.as_mut_ptr() as *mut u8),
            &mut size,
        )
    })?;
    Ok(String::from_utf16_lossy(
        &buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())],
    ))
}

/// The active plan's GUID.
pub fn active() -> io::Result<String> {
    let mut p: *mut GUID = std::ptr::null_mut();
    check(unsafe { PowerGetActiveScheme(None, &mut p) })?;
    if p.is_null() {
        return Err(io::Error::other("no active power plan"));
    }
    let text = guid_text(unsafe { &*p });
    unsafe { LocalFree(Some(HLOCAL(p as *mut _))) };
    Ok(text)
}

/// Make a plan active. Only an installed plan is accepted.
pub fn set_active(guid: &str) -> io::Result<()> {
    let g = parse_guid(guid).ok_or_else(|| {
        io::Error::new(io::ErrorKind::InvalidInput, format!("{guid} is not a GUID"))
    })?;
    if !plans()?.iter().any(|p| p.guid == guid_text(&g)) {
        return Err(io::Error::new(
            io::ErrorKind::NotFound,
            format!("no power plan {guid}"),
        ));
    }
    check(unsafe { PowerSetActiveScheme(None, Some(&g)) })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_plans_without_switching() {
        let all = plans().unwrap();
        assert!(!all.is_empty());
        let now = active().unwrap();
        assert!(all.iter().any(|p| p.guid == now), "{now} in {all:?}");
        assert_eq!(
            parse_guid(BALANCED).map(|g| guid_text(&g)).as_deref(),
            Some(BALANCED)
        );
        assert_eq!(
            parse_guid("{8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C}")
                .map(|g| guid_text(&g))
                .as_deref(),
            Some(HIGH_PERFORMANCE)
        );
        assert!(parse_guid("8c5e7fda-e8bf-4a96-9a85").is_none());
        assert!(set_active("00000000-0000-0000-0000-000000000001").is_err());
    }
}
