//! Read-only facts about the machine and the user's display preferences,
//! plus title-bar styling so the window matches the app's theme.

use crate::registry;
use rwm_core::{RegData, RegTarget};
use std::ffi::c_void;
use windows::Win32::Foundation::HWND;
use windows::Win32::Graphics::Dwm::{
    DWMWA_BORDER_COLOR, DWMWA_CAPTION_COLOR, DWMWA_TEXT_COLOR, DWMWA_USE_IMMERSIVE_DARK_MODE, DwmSetWindowAttribute,
};
use windows::Win32::System::SystemInformation::GetLocalTime;

fn read(key: &str, value: &str) -> Option<RegData> {
    registry::read(&RegTarget::parse(key, value).ok()?).ok().flatten()
}

fn read_sz(key: &str, value: &str) -> Option<String> {
    match read(key, value)? {
        RegData::Sz(s) | RegData::ExpandSz(s) => Some(s),
        _ => None,
    }
}

#[derive(Debug, Clone, Default)]
pub struct OsInfo {
    /// e.g. "Windows 11 Pro"
    pub product: String,
    /// e.g. "24H2" (empty on old builds)
    pub version: String,
    pub build: u32,
    pub computer: String,
}

pub fn os_info() -> OsInfo {
    const CV: &str = r"HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion";
    let build = read_sz(CV, "CurrentBuild").and_then(|b| b.parse().ok()).unwrap_or(0);
    let mut product = read_sz(CV, "ProductName").unwrap_or_else(|| "Windows".into());
    // Windows 11 still reports "Windows 10 …" in ProductName; the build number tells them apart.
    if build >= 22000 {
        product = product.replacen("Windows 10", "Windows 11", 1);
    }
    OsInfo {
        product,
        version: read_sz(CV, "DisplayVersion").unwrap_or_default(),
        build,
        computer: std::env::var("COMPUTERNAME").unwrap_or_default(),
    }
}

/// The user's accent palette as 0xRRGGBB, light → dark:
/// [Light3, Light2, Light1, Base, Dark1, Dark2, Dark3]. `None` if unavailable.
pub fn accent_palette() -> Option<[u32; 7]> {
    let RegData::Binary(b) = read(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Accent", "AccentPalette")?
    else {
        return None;
    };
    if b.len() < 28 {
        return None;
    }
    let mut out = [0u32; 7];
    for (i, c) in b.as_chunks::<4>().0.iter().take(7).enumerate() {
        out[i] = (c[0] as u32) << 16 | (c[1] as u32) << 8 | c[2] as u32;
    }
    Some(out)
}

/// The colours of a Windows contrast theme, as 0xRRGGBB, while one is on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct HighContrast {
    pub window: u32,
    pub text: u32,
    /// disabled text
    pub gray: u32,
    /// selected background, and its text
    pub highlight: u32,
    pub highlight_text: u32,
    /// links
    pub hotlight: u32,
    pub button: u32,
    pub button_text: u32,
}

/// The contrast theme's colours (Settings > Accessibility > Contrast themes), or None when off.
pub fn high_contrast() -> Option<HighContrast> {
    use windows::Win32::Graphics::Gdi::{
        COLOR_BTNFACE, COLOR_BTNTEXT, COLOR_GRAYTEXT, COLOR_HIGHLIGHT, COLOR_HIGHLIGHTTEXT, COLOR_HOTLIGHT, COLOR_WINDOW,
        COLOR_WINDOWTEXT, GetSysColor, SYS_COLOR_INDEX,
    };
    use windows::Win32::UI::Accessibility::{HCF_HIGHCONTRASTON, HIGHCONTRASTW};
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETHIGHCONTRAST, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
    let mut hc = HIGHCONTRASTW { cbSize: size_of::<HIGHCONTRASTW>() as u32, ..Default::default() };
    unsafe {
        SystemParametersInfoW(SPI_GETHIGHCONTRAST, hc.cbSize, Some(&mut hc as *mut _ as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).ok()?;
    }
    if hc.dwFlags.0 & HCF_HIGHCONTRASTON.0 == 0 {
        return None;
    }
    // COLORREF is 0x00BBGGRR
    let get = |i: SYS_COLOR_INDEX| {
        let c = unsafe { GetSysColor(i) };
        (c & 0xff) << 16 | (c & 0xff00) | (c >> 16 & 0xff)
    };
    Some(HighContrast {
        window: get(COLOR_WINDOW),
        text: get(COLOR_WINDOWTEXT),
        gray: get(COLOR_GRAYTEXT),
        highlight: get(COLOR_HIGHLIGHT),
        highlight_text: get(COLOR_HIGHLIGHTTEXT),
        hotlight: get(COLOR_HOTLIGHT),
        button: get(COLOR_BTNFACE),
        button_text: get(COLOR_BTNTEXT),
    })
}

/// The primary screen's work area (without the taskbar): its left, top, width and height in
/// pixels, and the display scale (1.5 at 150%).
pub fn work_area() -> Option<(i32, i32, u32, u32, f32)> {
    use windows::Win32::Foundation::RECT;
    use windows::Win32::UI::HiDpi::GetDpiForSystem;
    use windows::Win32::UI::WindowsAndMessaging::{SPI_GETWORKAREA, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS, SystemParametersInfoW};
    let mut r = RECT::default();
    unsafe {
        SystemParametersInfoW(SPI_GETWORKAREA, 0, Some(&mut r as *mut _ as *mut c_void), SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0)).ok()?;
    }
    let scale = unsafe { GetDpiForSystem() } as f32 / 96.0;
    let (w, h) = ((r.right - r.left).max(0) as u32, (r.bottom - r.top).max(0) as u32);
    (w > 0 && h > 0 && scale > 0.0).then_some((r.left, r.top, w, h, scale))
}

/// Local hour of day, 0–23.
pub fn local_hour() -> u32 {
    unsafe { GetLocalTime().wHour as u32 }
}

/// Local date and time, "2026-12-18 14:03:22".
pub fn local_stamp() -> String {
    let t = unsafe { GetLocalTime() };
    format!("{:04}-{:02}-{:02} {:02}:{:02}:{:02}", t.wYear, t.wMonth, t.wDay, t.wHour, t.wMinute, t.wSecond)
}

/// What a crash that nothing handled is reported to: the exception code, where it happened and
/// where this exe starts in memory.
pub type CrashReport = fn(code: u32, address: usize, exe_base: usize);

static ON_CRASH: std::sync::OnceLock<CrashReport> = std::sync::OnceLock::new();

/// Calls `report` when the process is about to end on an exception that nothing handled (an
/// access violation, say). Windows then carries on as it would have without it.
pub fn on_native_crash(report: CrashReport) {
    use windows::Win32::System::Diagnostics::Debug::{EXCEPTION_POINTERS, SetUnhandledExceptionFilter};
    use windows::Win32::System::LibraryLoader::GetModuleHandleW;
    unsafe extern "system" fn filter(info: *const EXCEPTION_POINTERS) -> i32 {
        unsafe {
            if let (Some(report), Some(record)) = (ON_CRASH.get(), info.as_ref().and_then(|i| i.ExceptionRecord.as_ref())) {
                let base = GetModuleHandleW(None).map(|h| h.0 as usize).unwrap_or(0);
                report(record.ExceptionCode.0 as u32, record.ExceptionAddress as usize, base);
            }
        }
        0 // EXCEPTION_CONTINUE_SEARCH
    }
    if ON_CRASH.set(report).is_ok() {
        unsafe {
            SetUnhandledExceptionFilter(Some(filter));
        }
    }
}

/// Segoe Fluent Icons ships with Windows 11; Windows 10 has Segoe MDL2 Assets with the same code points.
pub fn icon_font() -> &'static str {
    let windir = std::env::var_os("WINDIR").map(std::path::PathBuf::from).unwrap_or_else(|| r"C:\Windows".into());
    if windir.join("Fonts").join("SegoeIcons.ttf").exists() { "Segoe Fluent Icons" } else { "Segoe MDL2 Assets" }
}

fn colorref(rgb: u32) -> u32 {
    // COLORREF is 0x00BBGGRR
    (rgb & 0xFF) << 16 | (rgb & 0xFF00) | (rgb >> 16) & 0xFF
}

/// Paint the system title bar in the app's colours (Windows 11; ignored on older systems).
pub fn style_title_bar(hwnd: isize, dark: bool, caption_rgb: u32, text_rgb: u32, border_rgb: u32) {
    let h = HWND(hwnd as *mut c_void);
    let dark = dark as i32;
    let caption = colorref(caption_rgb);
    let text = colorref(text_rgb);
    let border = colorref(border_rgb);
    unsafe {
        let _ = DwmSetWindowAttribute(h, DWMWA_USE_IMMERSIVE_DARK_MODE, &dark as *const _ as *const c_void, 4);
        let _ = DwmSetWindowAttribute(h, DWMWA_CAPTION_COLOR, &caption as *const _ as *const c_void, 4);
        let _ = DwmSetWindowAttribute(h, DWMWA_TEXT_COLOR, &text as *const _ as *const c_void, 4);
        let _ = DwmSetWindowAttribute(h, DWMWA_BORDER_COLOR, &border as *const _ as *const c_void, 4);
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn reads_the_screen_and_contrast_settings() {
        // read only; a service session has no screen
        if let Some((_, _, w, h, scale)) = work_area() {
            assert!(w > 0 && h > 0 && (0.5..=5.0).contains(&scale));
        }
        if let Some(c) = high_contrast() {
            assert_ne!(c.window, c.text, "a contrast theme's text stands out from its background");
        }
    }

    use super::*;

    #[test]
    fn reads_machine_facts() {
        let os = os_info();
        assert!(os.product.starts_with("Windows"), "{os:?}");
        assert!(os.build > 10000);
        assert!(local_hour() < 24);
        assert_eq!(colorref(0x112233), 0x332211);
    }
}
