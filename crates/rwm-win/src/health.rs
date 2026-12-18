//! Disk health through Windows' storage WMI classes, and boot times from the
//! Diagnostics-Performance event log. Everything here only reads.
//!
//! - `disks()`: any user. The health status Windows keeps for each physical disk.
//! - `details()`: administrators. Each disk's reliability counters (temperature, wear, hours,
//!   errors) and the boot history with what slowed it down.

use crate::events::{Handle, filetime_to_unix, os_err};
use crate::process::wide;
use rwm_core::health::{Boot, Counters, Details, Disk, Health, Media, Slow, SlowKind, event_data};
use std::io;
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_MULTITHREADED, CoCreateInstance, CoInitializeEx, CoSetProxyBlanket, EOAC_NONE,
    RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE,
};
use windows::Win32::System::EventLog::{
    EVT_VARIANT, EvtCreateRenderContext, EvtNext, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection, EvtRender,
    EvtRenderContextSystem, EvtRenderEventValues, EvtRenderEventXml, EvtSystemEventID, EvtSystemTimeCreated,
    EvtVarTypeFileTime,
};
use windows::Win32::System::Variant::{
    VARIANT, VT_BOOL, VT_BSTR, VT_I1, VT_I2, VT_I4, VT_I8, VT_UI1, VT_UI2, VT_UI4, VT_UI8, VariantClear,
};
use windows::Win32::System::Wmi::{
    IEnumWbemClassObject, IWbemClassObject, IWbemLocator, IWbemServices, WBEM_FLAG_FORWARD_ONLY,
    WBEM_FLAG_RETURN_IMMEDIATELY, WBEM_INFINITE, WbemLocator,
};
use windows::core::{BSTR, PCWSTR};

const STORAGE: &str = r"ROOT\Microsoft\Windows\Storage";

fn connect() -> io::Result<IWbemServices> {
    connect_to(STORAGE)
}

/// A WMI namespace on this PC.
pub(crate) fn connect_to(namespace: &str) -> io::Result<IWbemServices> {
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
        let loc: IWbemLocator = CoCreateInstance(&WbemLocator, None, CLSCTX_INPROC_SERVER).map_err(os_err)?;
        let svc = loc
            .ConnectServer(&BSTR::from(namespace), &BSTR::new(), &BSTR::new(), &BSTR::new(), 0, &BSTR::new(), None)
            .map_err(os_err)?;
        // RPC_C_AUTHN_WINNT, RPC_C_AUTHZ_NONE
        CoSetProxyBlanket(&svc, 10, 0, PCWSTR::null(), RPC_C_AUTHN_LEVEL_CALL, RPC_C_IMP_LEVEL_IMPERSONATE, None, EOAC_NONE)
            .map_err(os_err)?;
        Ok(svc)
    }
}

pub(crate) fn query(svc: &IWbemServices, wql: &str) -> io::Result<Vec<IWbemClassObject>> {
    let en: IEnumWbemClassObject = unsafe {
        svc.ExecQuery(&BSTR::from("WQL"), &BSTR::from(wql), WBEM_FLAG_FORWARD_ONLY | WBEM_FLAG_RETURN_IMMEDIATELY, None)
    }
    .map_err(os_err)?;
    let mut out = Vec::new();
    loop {
        let mut row = [None; 1];
        let mut got = 0u32;
        let hr = unsafe { en.Next(WBEM_INFINITE, &mut row, &mut got) };
        if hr.is_err() {
            return Err(os_err(hr.into()));
        }
        match row[0].take() {
            Some(o) if got > 0 => out.push(o),
            _ => break,
        }
    }
    Ok(out)
}

enum Val {
    Text(String),
    Num(i128),
}

fn get(o: &IWbemClassObject, name: &str) -> Option<Val> {
    let w = wide(name);
    let mut v = VARIANT::default();
    unsafe {
        o.Get(PCWSTR(w.as_ptr()), 0, &mut v, None, None).ok()?;
        let inner = &v.Anonymous.Anonymous;
        let val = match inner.vt {
            VT_BSTR => Some(Val::Text(String::from_utf16_lossy(&inner.Anonymous.bstrVal))),
            VT_I1 => Some(Val::Num(inner.Anonymous.cVal as i128)),
            VT_UI1 => Some(Val::Num(inner.Anonymous.bVal as i128)),
            VT_I2 => Some(Val::Num(inner.Anonymous.iVal as i128)),
            VT_UI2 => Some(Val::Num(inner.Anonymous.uiVal as i128)),
            VT_I4 => Some(Val::Num(inner.Anonymous.lVal as i128)),
            VT_UI4 => Some(Val::Num(inner.Anonymous.ulVal as i128)),
            VT_I8 => Some(Val::Num(inner.Anonymous.llVal as i128)),
            VT_UI8 => Some(Val::Num(inner.Anonymous.ullVal as i128)),
            VT_BOOL => Some(Val::Num((inner.Anonymous.boolVal.0 != 0) as i128)),
            _ => None, // VT_NULL: the disk does not report it
        };
        let _ = VariantClear(&mut v);
        val
    }
}

fn text(o: &IWbemClassObject, name: &str) -> String {
    match get(o, name) {
        Some(Val::Text(s)) => s.trim().to_string(),
        Some(Val::Num(n)) => n.to_string(),
        None => String::new(),
    }
}

/// WMI gives 64-bit numbers as text.
pub(crate) fn num(o: &IWbemClassObject, name: &str) -> Option<u64> {
    match get(o, name)? {
        Val::Num(n) => u64::try_from(n).ok(),
        Val::Text(s) => s.trim().parse().ok(),
    }
}

fn bus_name(v: u64) -> &'static str {
    match v {
        1 => "SCSI",
        2 => "ATAPI",
        3 => "ATA",
        4 => "1394",
        5 => "SSA",
        6 => "Fibre Channel",
        7 => "USB",
        8 => "RAID",
        9 => "iSCSI",
        10 => "SAS",
        11 => "SATA",
        12 => "SD",
        13 => "MMC",
        14 | 15 => "Virtual",
        16 => "Storage Spaces",
        17 => "NVMe",
        _ => "",
    }
}

fn disk_of(o: &IWbemClassObject) -> Disk {
    Disk {
        id: text(o, "DeviceId"),
        name: text(o, "FriendlyName").split_whitespace().collect::<Vec<_>>().join(" "),
        media: match num(o, "MediaType") {
            Some(3) => Media::Hdd,
            Some(4) => Media::Ssd,
            _ => Media::Unknown,
        },
        bus: bus_name(num(o, "BusType").unwrap_or(0)).to_string(),
        size: num(o, "Size").unwrap_or(0),
        health: Health::from_status(num(o, "HealthStatus").map(|v| v as u32).unwrap_or(5)),
    }
}

/// Every physical disk with the health Windows reports for it, by disk number.
pub fn disks() -> io::Result<Vec<Disk>> {
    let svc = connect()?;
    let mut out: Vec<Disk> = query(&svc, "SELECT DeviceId, FriendlyName, MediaType, BusType, Size, HealthStatus FROM MSFT_PhysicalDisk")?
        .iter()
        .map(disk_of)
        .collect();
    out.sort_by_key(|d| d.id.parse::<u32>().unwrap_or(u32::MAX));
    Ok(out)
}

fn counters_of(o: &IWbemClassObject) -> Counters {
    let small = |n: &str| num(o, n).map(|v| v as u32);
    Counters {
        // 0 means "not reported" for these
        temperature: small("Temperature").filter(|&t| t > 0),
        temperature_max: small("TemperatureMax").filter(|&t| t > 0),
        wear: small("Wear"),
        power_on_hours: small("PowerOnHours"),
        read_errors: num(o, "ReadErrorsTotal"),
        write_errors: num(o, "WriteErrorsTotal"),
        uncorrected_errors: num(o, "ReadErrorsUncorrected"),
    }
}

/// Administrators only: each disk's reliability counters, by disk number.
pub fn counters() -> io::Result<Vec<(String, Counters)>> {
    let svc = connect()?;
    let mut out = Vec::new();
    for d in query(&svc, "SELECT DeviceId, __PATH FROM MSFT_PhysicalDisk")? {
        let id = text(&d, "DeviceId");
        let path = text(&d, "__PATH");
        if path.is_empty() {
            continue;
        }
        let wql = format!("ASSOCIATORS OF {{{path}}} WHERE ResultClass = MSFT_StorageReliabilityCounter");
        if let Some(c) = query(&svc, &wql)?.first() {
            out.push((id, counters_of(c)));
        }
    }
    Ok(out)
}

const BOOT_LOG: &str = "Microsoft-Windows-Diagnostics-Performance/Operational";

fn render_xml(event: &Handle) -> Option<String> {
    let (mut used, mut count) = (0u32, 0u32);
    let _ = unsafe { EvtRender(None, event.0, EvtRenderEventXml.0, 0, None, &mut used, &mut count) };
    if used == 0 {
        return None;
    }
    let mut buf = vec![0u16; used as usize / 2 + 1];
    unsafe { EvtRender(None, event.0, EvtRenderEventXml.0, (buf.len() * 2) as u32, Some(buf.as_mut_ptr().cast()), &mut used, &mut count) }.ok()?;
    let end = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
    Some(String::from_utf16_lossy(&buf[..end]))
}

fn ms(xml: &str, name: &str) -> u32 {
    event_data(xml, name).and_then(|v| v.trim().parse().ok()).unwrap_or(0)
}

/// Administrators only: the boots Windows timed (newest first, at most `limit`) and what it
/// found slowed them down.
pub fn boots(limit: usize) -> io::Result<(Vec<Boot>, Vec<Slow>)> {
    let query = "*[System[(EventID=100 or (EventID>=101 and EventID<=110))]]";
    let (wlog, wq) = (wide(BOOT_LOG), wide(query));
    let results = Handle(
        unsafe { EvtQuery(None, PCWSTR(wlog.as_ptr()), PCWSTR(wq.as_ptr()), EvtQueryChannelPath.0 | EvtQueryReverseDirection.0) }
            .map_err(os_err)?,
    );
    let context = Handle(unsafe { EvtCreateRenderContext(None, EvtRenderContextSystem.0) }.map_err(os_err)?);
    let mut values: Vec<u64> = vec![0; 2048];
    let (mut boots, mut slow) = (Vec::new(), Vec::new());
    let mut seen = 0usize;
    'outer: loop {
        let mut batch = [0isize; 32];
        let mut got = 0u32;
        if unsafe { EvtNext(results.0, &mut batch, 2000, 0, &mut got) }.is_err() || got == 0 {
            break;
        }
        for &raw in &batch[..got as usize] {
            let event = Handle(windows::Win32::System::EventLog::EVT_HANDLE(raw));
            seen += 1;
            if boots.len() >= limit || seen > 2000 {
                break 'outer;
            }
            let (mut used, mut count) = (0u32, 0u32);
            let bytes = (values.len() * 8) as u32;
            if unsafe { EvtRender(Some(context.0), event.0, EvtRenderEventValues.0, bytes, Some(values.as_mut_ptr().cast()), &mut used, &mut count) }
                .is_err()
            {
                continue;
            }
            let props = unsafe { std::slice::from_raw_parts(values.as_ptr() as *const EVT_VARIANT, count as usize) };
            let id = props.get(EvtSystemEventID.0 as usize).map(|v| unsafe { v.Anonymous.UInt16Val } as u32).unwrap_or(0);
            let at = match props.get(EvtSystemTimeCreated.0 as usize) {
                Some(v) if v.Type == EvtVarTypeFileTime.0 as u32 => filetime_to_unix(unsafe { v.Anonymous.FileTimeVal }),
                _ => 0,
            };
            let Some(xml) = render_xml(&event) else { continue };
            if id == 100 {
                let total_ms = ms(&xml, "BootTime");
                if total_ms > 0 {
                    boots.push(Boot { at, total_ms, main_ms: ms(&xml, "MainPathBootTime"), post_ms: ms(&xml, "BootPostBootTime") });
                }
            } else if let Some(kind) = SlowKind::from_event(id) {
                let name = [event_data(&xml, "FriendlyName"), event_data(&xml, "Name")]
                    .into_iter()
                    .flatten()
                    .map(str::trim)
                    .find(|s| !s.is_empty())
                    .unwrap_or_default()
                    .to_string();
                let extra_ms = ms(&xml, "DegradationTime");
                if !name.is_empty() && extra_ms > 0 {
                    slow.push(Slow { kind, name, extra_ms, at });
                }
            }
        }
    }
    Ok((boots, slow))
}

/// Administrators only: counters and boot history together. A part that cannot be read is
/// left empty rather than failing the rest.
pub fn details() -> Details {
    let counters = counters().unwrap_or_default();
    let (boots, slow) = boots(20).unwrap_or_default();
    Details { counters, boots, slow }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_disks_without_admin() {
        let d = disks().unwrap();
        assert!(!d.is_empty());
        assert!(d.iter().all(|d| !d.id.is_empty() && d.size > 0));
    }
}
