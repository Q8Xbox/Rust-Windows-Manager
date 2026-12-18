//! The one read/write path for every change the app makes (local and in the elevated helper).
//! A service start type goes through the Service Control Manager and a scheduled task through
//! the Task Scheduler, and an adapter's DNS servers through the IP Helper API, so Windows sees
//! the change at once; a shortcut is a file in its shell folder, a HOSTS entry a line of that
//! file and a Wi-Fi profile goes through the WLAN service, a service is started or stopped by the
//! Service Control Manager, the power plan switched by the power API and a device turned on or
//! off through SetupAPI, as Device Manager does; everything else is the registry.

use crate::{devices, hosts, net, power, registry, services, shortcuts, tasks, wifi};
use rwm_core::policy::{Managed, classify};
use rwm_core::{Hive, RegData, RegTarget};
use std::io;

/// Read a value; `None` when it does not exist.
pub fn read(t: &RegTarget) -> io::Result<Option<RegData>> {
    if t.hive == Hive::Task {
        return Ok(tasks::enabled(&t.key)?.map(|on| RegData::Dword(on as u32)));
    }
    match t.hive {
        Hive::File => return shortcuts::read(t),
        Hive::Hosts => return hosts::read(t),
        Hive::Wifi => return wifi::read(t),
        Hive::Service => return Ok(services::running(&t.key)?.map(|on| RegData::Dword(on as u32))),
        Hive::Power => return Ok(Some(RegData::Sz(power::active()?))),
        Hive::Device => return Ok(devices::enabled(&t.key)?.map(|on| RegData::Dword(on as u32))),
        _ => {}
    }
    if rwm_core::policy::dns_of(t).is_some() {
        // automatic is an empty value or none at all: one state, so undo compares equal
        return Ok(Some(
            registry::read(t)?.unwrap_or(RegData::Sz(String::new())),
        ));
    }
    registry::read(t)
}

/// Write (`Some`) or delete (`None`) a value and return what was there before.
pub fn write(t: &RegTarget, data: Option<&RegData>) -> io::Result<Option<RegData>> {
    if t.hive == Hive::Task {
        let Some(RegData::Dword(v @ (0 | 1))) = data else {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "a task is enabled (1) or disabled (0)",
            ));
        };
        let before = read(t)?
            .ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, format!("no task {}", t.key)))?;
        tasks::set_enabled(&t.key, *v == 1)?;
        return Ok(Some(before));
    }
    match t.hive {
        Hive::File => return shortcuts::write(t, data),
        Hive::Hosts => return hosts::write(t, data),
        Hive::Wifi => return wifi::write(t, data),
        Hive::Service => {
            let Some(RegData::Dword(v @ (0 | 1))) = data else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a service runs (1) or not (0)",
                ));
            };
            // the same list the Services page locks: never stopped, even from an elevated app
            if *v == 0 && rwm_core::policy::is_protected_service(&t.key) {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    format!("{} is essential to Windows and cannot be stopped", t.key),
                ));
            }
            let before = read(t)?.ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("no service {}", t.key))
            })?;
            services::set_running(&t.key, *v == 1)?;
            return Ok(Some(before));
        }
        Hive::Device => {
            let Some(RegData::Dword(v @ (0 | 1))) = data else {
                return Err(io::Error::new(io::ErrorKind::InvalidInput, "a device is on (1) or off (0)"));
            };
            let before = read(t)?.ok_or_else(|| {
                io::Error::new(io::ErrorKind::NotFound, format!("no device {} is plugged in", t.key))
            })?;
            devices::set_enabled(&t.key, *v == 1)?;
            return Ok(Some(before));
        }
        Hive::Power => {
            let Some(RegData::Sz(guid)) = data else {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "a power plan is its GUID",
                ));
            };
            let before = read(t)?;
            power::set_active(guid)?;
            return Ok(before);
        }
        _ => {}
    }
    if let Some((guid, v6)) = rwm_core::policy::dns_of(t) {
        let servers = match data {
            None => String::new(),
            Some(RegData::Sz(s)) => s.clone(),
            Some(_) => {
                return Err(io::Error::new(
                    io::ErrorKind::InvalidInput,
                    "DNS servers are a list of addresses",
                ));
            }
        };
        let before = read(t)?;
        net::set_dns(&guid, v6, &servers)?;
        return Ok(before);
    }
    if let (Some(Managed::ServiceStart(name)), Some(RegData::Dword(v @ 2..=4))) =
        (classify(t), data)
    {
        let before = registry::read(t)?;
        if before.is_some() {
            services::set_start(&name, *v)?;
            return Ok(before);
        }
    }
    registry::write(t, data)
}
