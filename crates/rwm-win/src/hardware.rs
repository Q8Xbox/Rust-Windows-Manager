//! Read-only hardware facts for the System page: processor, memory, disks,
//! graphics and firmware, plus a sampler for live processor load.

use crate::process::wide;
use crate::registry;
use rwm_core::{RegData, RegTarget};
use windows::Win32::Foundation::FILETIME;
use windows::Win32::Graphics::Dxgi::{CreateDXGIFactory1, DXGI_ADAPTER_FLAG_SOFTWARE, IDXGIFactory1};
use windows::Win32::Storage::FileSystem::{GetDiskFreeSpaceExW, GetDriveTypeW, GetLogicalDrives, GetVolumeInformationW};
use windows::Win32::System::SystemInformation::{
    GetLogicalProcessorInformationEx, GetTickCount64, GlobalMemoryStatusEx, MEMORYSTATUSEX, RelationProcessorCore,
    SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX,
};
use windows::Win32::System::Threading::{ALL_PROCESSOR_GROUPS, GetActiveProcessorCount, GetSystemTimes};
use windows::core::PCWSTR;

fn read(key: &str, value: &str) -> Option<RegData> {
    registry::read(&RegTarget::parse(key, value).ok()?).ok().flatten()
}

fn read_sz(key: &str, value: &str) -> String {
    match read(key, value) {
        Some(RegData::Sz(s) | RegData::ExpandSz(s)) => s.trim().to_string(),
        _ => String::new(),
    }
}

#[derive(Debug, Clone, Default)]
pub struct Cpu {
    pub name: String,
    pub cores: u32,
    pub threads: u32,
    /// Nominal speed in MHz.
    pub mhz: u32,
}

pub fn cpu() -> Cpu {
    const KEY: &str = r"HKLM\HARDWARE\DESCRIPTION\System\CentralProcessor\0";
    // Vendors pad the name with spaces and sometimes repeat them inside.
    let name = read_sz(KEY, "ProcessorNameString").split_whitespace().collect::<Vec<_>>().join(" ");
    let mhz = match read(KEY, "~MHz") {
        Some(RegData::Dword(v)) => v,
        _ => 0,
    };
    let threads = unsafe { GetActiveProcessorCount(ALL_PROCESSOR_GROUPS) };
    Cpu { name, cores: physical_cores().unwrap_or(threads), threads, mhz }
}

fn physical_cores() -> Option<u32> {
    let mut len = 0u32;
    unsafe {
        let _ = GetLogicalProcessorInformationEx(RelationProcessorCore, None, &mut len);
    }
    if len == 0 {
        return None;
    }
    // u64 storage keeps the records aligned.
    let mut buf = vec![0u64; (len as usize).div_ceil(8)];
    let p = buf.as_mut_ptr() as *mut SYSTEM_LOGICAL_PROCESSOR_INFORMATION_EX;
    unsafe { GetLogicalProcessorInformationEx(RelationProcessorCore, Some(p), &mut len).ok()? };
    let bytes = unsafe { std::slice::from_raw_parts(buf.as_ptr() as *const u8, len as usize) };
    let (mut off, mut n) = (0usize, 0u32);
    while off + 8 <= bytes.len() {
        let size = u32::from_le_bytes(bytes[off + 4..off + 8].try_into().ok()?) as usize;
        if size == 0 {
            break;
        }
        n += 1;
        off += size;
    }
    (n > 0).then_some(n)
}

#[derive(Debug, Clone, Copy, Default)]
pub struct Memory {
    pub total: u64,
    pub available: u64,
}

pub fn memory() -> Memory {
    let mut m = MEMORYSTATUSEX { dwLength: size_of::<MEMORYSTATUSEX>() as u32, ..Default::default() };
    if unsafe { GlobalMemoryStatusEx(&mut m) }.is_err() {
        return Memory::default();
    }
    Memory { total: m.ullTotalPhys, available: m.ullAvailPhys }
}

/// Seconds since Windows started (counts sleep, not hibernation with fast startup).
pub fn uptime_secs() -> u64 {
    unsafe { GetTickCount64() / 1000 }
}

#[derive(Debug, Clone, Default)]
pub struct Disk {
    /// "C:"
    pub letter: String,
    pub label: String,
    pub fs: String,
    pub total: u64,
    pub free: u64,
}

pub fn disks() -> Vec<Disk> {
    const DRIVE_FIXED: u32 = 3;
    let mask = unsafe { GetLogicalDrives() };
    let mut out = Vec::new();
    for i in 0..26u8 {
        if mask & (1 << i) == 0 {
            continue;
        }
        let root = format!("{}:\\", (b'A' + i) as char);
        let w = wide(&root);
        if unsafe { GetDriveTypeW(PCWSTR(w.as_ptr())) } != DRIVE_FIXED {
            continue;
        }
        let (mut avail, mut total, mut free) = (0u64, 0u64, 0u64);
        if unsafe { GetDiskFreeSpaceExW(PCWSTR(w.as_ptr()), Some(&mut avail), Some(&mut total), Some(&mut free)) }.is_err() {
            continue;
        }
        let mut label = [0u16; 261];
        let mut fs = [0u16; 261];
        let _ = unsafe { GetVolumeInformationW(PCWSTR(w.as_ptr()), Some(&mut label), None, None, None, Some(&mut fs)) };
        let s = |b: &[u16]| String::from_utf16_lossy(&b[..b.iter().position(|&c| c == 0).unwrap_or(b.len())]);
        out.push(Disk { letter: root[..2].to_string(), label: s(&label), fs: s(&fs), total, free });
    }
    out
}

#[derive(Debug, Clone, Default)]
pub struct Gpu {
    pub name: String,
    /// Dedicated video memory in bytes (0 for integrated graphics that share RAM).
    pub memory: u64,
}

/// Whether this PC has a battery of its own (a laptop or tablet). A desktop on a UPS that
/// Windows knows about may count too.
pub fn has_battery() -> bool {
    use windows::Win32::System::Power::{GetSystemPowerStatus, SYSTEM_POWER_STATUS};
    let mut s = SYSTEM_POWER_STATUS::default();
    // BatteryFlag 128: no system battery; 255: unknown
    unsafe { GetSystemPowerStatus(&mut s) }.is_ok() && s.BatteryFlag != 128 && s.BatteryFlag != 255
}

pub fn gpus() -> Vec<Gpu> {
    let mut out: Vec<Gpu> = Vec::new();
    let Ok(factory) = (unsafe { CreateDXGIFactory1::<IDXGIFactory1>() }) else { return out };
    for i in 0.. {
        let Ok(adapter) = (unsafe { factory.EnumAdapters1(i) }) else { break };
        let Ok(d) = (unsafe { adapter.GetDesc1() }) else { continue };
        if d.Flags & DXGI_ADAPTER_FLAG_SOFTWARE.0 as u32 != 0 {
            continue;
        }
        let name = String::from_utf16_lossy(&d.Description[..d.Description.iter().position(|&c| c == 0).unwrap_or(128)]);
        // The same adapter is listed once per output on some systems.
        if !out.iter().any(|g| g.name == name) {
            out.push(Gpu { name, memory: d.DedicatedVideoMemory as u64 });
        }
    }
    out
}

#[derive(Debug, Clone, Default)]
pub struct Firmware {
    pub maker: String,
    pub model: String,
    pub board: String,
    pub bios: String,
    pub bios_date: String,
}

pub fn firmware() -> Firmware {
    const KEY: &str = r"HKLM\HARDWARE\DESCRIPTION\System\BIOS";
    let board = format!("{} {}", read_sz(KEY, "BaseBoardManufacturer"), read_sz(KEY, "BaseBoardProduct"));
    Firmware {
        maker: read_sz(KEY, "SystemManufacturer"),
        model: read_sz(KEY, "SystemProductName"),
        board: board.trim().to_string(),
        bios: format!("{} {}", read_sz(KEY, "BIOSVendor"), read_sz(KEY, "BIOSVersion")).trim().to_string(),
        bios_date: read_sz(KEY, "BIOSReleaseDate"),
    }
}

/// When Windows was installed (or last upgraded in place), as Unix seconds.
pub fn install_date() -> Option<u64> {
    match read(r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion", "InstallDate")? {
        RegData::Dword(v) if v > 0 => Some(v as u64),
        _ => None,
    }
}

/// Whole-machine processor load between two calls.
#[derive(Default)]
pub struct CpuSampler {
    last: Option<(u64, u64)>,
}

fn ft(f: FILETIME) -> u64 {
    (f.dwHighDateTime as u64) << 32 | f.dwLowDateTime as u64
}

impl CpuSampler {
    /// Load in 0.0–1.0 since the previous call; `None` on the first call.
    pub fn sample(&mut self) -> Option<f32> {
        let (mut idle, mut kernel, mut user) = (FILETIME::default(), FILETIME::default(), FILETIME::default());
        unsafe { GetSystemTimes(Some(&mut idle), Some(&mut kernel), Some(&mut user)).ok()? };
        // Kernel time includes idle time.
        let (idle, total) = (ft(idle), ft(kernel) + ft(user));
        let prev = self.last.replace((idle, total));
        let (pi, pt) = prev?;
        let dt = total.saturating_sub(pt);
        if dt == 0 {
            return Some(0.0);
        }
        Some((1.0 - idle.saturating_sub(pi) as f32 / dt as f32).clamp(0.0, 1.0))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_hardware() {
        let c = cpu();
        assert!(c.threads >= 1 && c.cores >= 1 && c.cores <= c.threads, "{c:?}");
        let m = memory();
        assert!(m.total > 0 && m.available <= m.total);
        assert!(disks().iter().any(|d| d.total > 0));
        assert!(uptime_secs() > 0);
        let mut s = CpuSampler::default();
        assert!(s.sample().is_none());
        std::thread::sleep(std::time::Duration::from_millis(50));
        assert!(s.sample().is_some_and(|v| (0.0..=1.0).contains(&v)));
        let _ = gpus();
        let _ = firmware();
    }
}
