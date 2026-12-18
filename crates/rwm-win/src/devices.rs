//! The devices plugged into this PC, as Device Manager lists them, with their error code and
//! driver. Any user may read this; nothing here changes a device.

use rwm_core::devices::{Device, Driver};
use std::collections::HashMap;
use std::io;
use windows::Win32::Devices::DeviceAndDriverInstallation::{
    CM_DEVNODE_STATUS_FLAGS, CM_Get_DevNode_Status, CM_LOCATE_DEVNODE_NORMAL, CM_Locate_DevNodeW, CM_PROB,
    CM_PROB_DISABLED, CR_NO_SUCH_DEVINST, CR_SUCCESS, DICS_DISABLE, DICS_ENABLE, DICS_FLAG_GLOBAL, DIF_PROPERTYCHANGE,
    DIGCF_ALLCLASSES, DIGCF_PRESENT, DN_HAS_PROBLEM, DN_NO_SHOW_IN_DM, HDEVINFO, SP_CLASSINSTALL_HEADER, SP_DEVINFO_DATA,
    SP_PROPCHANGE_PARAMS, SetupDiCallClassInstaller, SetupDiCreateDeviceInfoList, SetupDiDestroyDeviceInfoList,
    SetupDiEnumDeviceInfo, SetupDiGetClassDescriptionW, SetupDiGetClassDevsW, SetupDiGetDevicePropertyW,
    SetupDiOpenDeviceInfoW, SetupDiSetClassInstallParamsW,
};
use windows::Win32::Devices::Properties::{
    DEVPKEY_Device_Class, DEVPKEY_Device_DeviceDesc, DEVPKEY_Device_DriverDate, DEVPKEY_Device_DriverProvider,
    DEVPKEY_Device_DriverVersion, DEVPKEY_Device_FriendlyName, DEVPKEY_Device_InstanceId, DEVPROP_TYPE_FILETIME,
    DEVPROP_TYPE_STRING, DEVPROPTYPE,
};
use windows::Win32::Foundation::DEVPROPKEY;
use windows::core::{GUID, HSTRING, PCWSTR};

struct List(HDEVINFO);

impl Drop for List {
    fn drop(&mut self) {
        unsafe {
            let _ = SetupDiDestroyDeviceInfoList(self.0);
        }
    }
}

fn raw(set: HDEVINFO, dev: &SP_DEVINFO_DATA, key: &DEVPROPKEY, want: DEVPROPTYPE) -> Option<Vec<u8>> {
    let mut ty = DEVPROPTYPE::default();
    let mut need = 0u32;
    // The first call only asks for the size.
    let _ = unsafe { SetupDiGetDevicePropertyW(set, dev, key, &mut ty, None, Some(&mut need), 0) };
    if need == 0 {
        return None;
    }
    let mut buf = vec![0u8; need as usize];
    unsafe { SetupDiGetDevicePropertyW(set, dev, key, &mut ty, Some(&mut buf), Some(&mut need), 0) }.ok()?;
    (ty == want).then_some(buf)
}

fn text(set: HDEVINFO, dev: &SP_DEVINFO_DATA, key: &DEVPROPKEY) -> String {
    let Some(buf) = raw(set, dev, key, DEVPROP_TYPE_STRING) else { return String::new() };
    let w: Vec<u16> = buf.as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).take_while(|&c| c != 0).collect();
    String::from_utf16_lossy(&w).trim().to_string()
}

/// The driver date: a FILETIME at midnight UTC of the date in the setup file.
fn date(set: HDEVINFO, dev: &SP_DEVINFO_DATA) -> Option<(i32, u32, u32)> {
    let buf = raw(set, dev, &DEVPKEY_Device_DriverDate, DEVPROP_TYPE_FILETIME)?;
    let ft = u64::from_le_bytes(buf.get(..8)?.try_into().ok()?);
    // 100 ns ticks from 1601 to Unix seconds.
    let secs = (ft / 10_000_000) as i64 - 11_644_473_600;
    Some(rwm_core::devices::date_of(secs))
}

fn class_title(guid: &GUID, cache: &mut HashMap<GUID, String>) -> String {
    cache
        .entry(*guid)
        .or_insert_with(|| {
            let mut buf = [0u16; 256];
            match unsafe { SetupDiGetClassDescriptionW(guid, &mut buf, None) } {
                Ok(()) => String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]),
                Err(_) => String::new(),
            }
        })
        .clone()
}

/// Every device that is plugged in and that Device Manager shows.
pub fn devices() -> io::Result<Vec<Device>> {
    let set = unsafe { SetupDiGetClassDevsW(None, PCWSTR::null(), None, DIGCF_PRESENT | DIGCF_ALLCLASSES) }
        .map_err(|e| io::Error::from_raw_os_error(e.code().0 & 0xFFFF))?;
    let list = List(set);
    let mut cache = HashMap::new();
    let mut out = Vec::new();
    for i in 0.. {
        let mut dev = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
        if unsafe { SetupDiEnumDeviceInfo(list.0, i, &mut dev) }.is_err() {
            break;
        }
        let mut status = CM_DEVNODE_STATUS_FLAGS::default();
        let mut problem = CM_PROB::default();
        let cr = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, dev.DevInst, 0) };
        if cr != CR_SUCCESS || status.0 & DN_NO_SHOW_IN_DM.0 != 0 {
            continue;
        }
        let problem = if status.0 & DN_HAS_PROBLEM.0 != 0 { problem.0 } else { 0 };
        let mut name = text(list.0, &dev, &DEVPKEY_Device_FriendlyName);
        if name.is_empty() {
            name = text(list.0, &dev, &DEVPKEY_Device_DeviceDesc);
        }
        // Empty when Windows has no name for it: the page calls it an unknown device.
        let id = text(list.0, &dev, &DEVPKEY_Device_InstanceId);
        let version = text(list.0, &dev, &DEVPKEY_Device_DriverVersion);
        let provider = text(list.0, &dev, &DEVPKEY_Device_DriverProvider);
        let driver = (!version.is_empty() || !provider.is_empty()).then(|| Driver { version, provider, date: date(list.0, &dev) });
        out.push(Device {
            id,
            name,
            class: text(list.0, &dev, &DEVPKEY_Device_Class),
            class_title: class_title(&dev.ClassGuid, &mut cache),
            problem,
            driver,
        });
    }
    Ok(out)
}

fn os(e: windows::core::Error) -> io::Error {
    io::Error::from_raw_os_error(e.code().0 & 0xFFFF)
}

/// Is the device with this instance ID turned on? `None` when no such device is plugged in.
/// Off means turned off in Device Manager (code 22), the one state "Turn on" changes.
pub fn enabled(id: &str) -> io::Result<Option<bool>> {
    let mut inst = 0u32;
    match unsafe { CM_Locate_DevNodeW(&mut inst, &HSTRING::from(id), CM_LOCATE_DEVNODE_NORMAL) } {
        CR_SUCCESS => {}
        CR_NO_SUCH_DEVINST => return Ok(None),
        cr => return Err(io::Error::other(format!("cannot find device {id} (CONFIGRET {})", cr.0))),
    }
    let mut status = CM_DEVNODE_STATUS_FLAGS::default();
    let mut problem = CM_PROB::default();
    let cr = unsafe { CM_Get_DevNode_Status(&mut status, &mut problem, inst, 0) };
    if cr != CR_SUCCESS {
        return Err(io::Error::other(format!("cannot read device {id} (CONFIGRET {})", cr.0)));
    }
    Ok(Some(!(status.0 & DN_HAS_PROBLEM.0 != 0 && problem == CM_PROB_DISABLED)))
}

/// Turn a device on or off for every hardware profile, as Device Manager does. Administrators
/// only. Some devices only change after a restart; `enabled` then still reads the old state.
pub fn set_enabled(id: &str, on: bool) -> io::Result<()> {
    let set = unsafe { SetupDiCreateDeviceInfoList(None, None) }.map_err(os)?;
    let list = List(set);
    let mut dev = SP_DEVINFO_DATA { cbSize: size_of::<SP_DEVINFO_DATA>() as u32, ..Default::default() };
    unsafe { SetupDiOpenDeviceInfoW(list.0, &HSTRING::from(id), None, 0, Some(&mut dev)) }.map_err(os)?;
    let params = SP_PROPCHANGE_PARAMS {
        ClassInstallHeader: SP_CLASSINSTALL_HEADER {
            cbSize: size_of::<SP_CLASSINSTALL_HEADER>() as u32,
            InstallFunction: DIF_PROPERTYCHANGE,
        },
        StateChange: if on { DICS_ENABLE } else { DICS_DISABLE },
        Scope: DICS_FLAG_GLOBAL,
        HwProfile: 0,
    };
    unsafe {
        SetupDiSetClassInstallParamsW(list.0, Some(&dev), Some(&params.ClassInstallHeader), size_of::<SP_PROPCHANGE_PARAMS>() as u32)
            .map_err(os)?;
        SetupDiCallClassInstaller(DIF_PROPERTYCHANGE, list.0, Some(&dev)).map_err(os)
    }
}

/// Open Device Manager.
pub fn open_device_manager() -> io::Result<()> {
    use windows::Win32::UI::Shell::ShellExecuteW;
    use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;
    let r = unsafe {
        ShellExecuteW(None, windows::core::w!("open"), windows::core::w!("devmgmt.msc"), PCWSTR::null(), PCWSTR::null(), SW_SHOWNORMAL)
    };
    if r.0 as isize > 32 { Ok(()) } else { Err(io::Error::other(format!("could not open Device Manager ({})", r.0 as isize))) }
}

#[cfg(test)]
mod tests {
    #[test]
    fn lists_the_devices_of_this_pc() {
        let all = super::devices().unwrap();
        // Every PC has at least a processor and a system board under Device Manager.
        assert!(all.len() > 5, "{all:?}");
        assert!(all.iter().all(|d| !d.id.is_empty()));
        assert!(all.iter().filter(|d| !d.name.is_empty()).count() > 5);
        assert!(all.iter().any(|d| d.class.eq_ignore_ascii_case("Processor")));
        assert!(all.iter().any(|d| d.driver.as_ref().is_some_and(|x| x.date.is_some_and(|t| t.0 >= 2000))));
        // a working device reads as on; a made-up one isn't there
        let cpu = all.iter().find(|d| d.class.eq_ignore_ascii_case("Processor") && d.problem == 0).unwrap();
        assert_eq!(super::enabled(&cpu.id).unwrap(), Some(true));
        assert_eq!(super::enabled(r"ROOT\RWM_NO_SUCH_DEVICE\0000").unwrap(), None);
    }
}
