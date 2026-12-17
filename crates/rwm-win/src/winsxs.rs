//! The component store (WinSxS), through DISM. Needs administrator rights.
//! The commands are fixed and DISM is asked for English output, so the report reads
//! the same whatever the language of Windows.

use rwm_core::junk::StoreReport;
use std::io;
use std::os::windows::process::CommandExt;
use std::process::Command;

fn dism(args: &[&str]) -> io::Result<String> {
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    let sys = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
    let out = Command::new(format!(r"{sys}\System32\Dism.exe"))
        .args(["/Online", "/Cleanup-Image"])
        .args(args)
        .args(["/English", "/NoRestart"])
        .creation_flags(CREATE_NO_WINDOW)
        .output()?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    match out.status.code() {
        Some(0) => Ok(text),
        Some(740) => Err(io::Error::new(io::ErrorKind::PermissionDenied, "DISM needs administrator rights")),
        code => {
            // "Error: 2", then the reason; the log-file line after it says nothing
            let why: Vec<&str> = text
                .lines()
                .map(str::trim)
                .skip_while(|l| !l.starts_with("Error:"))
                .filter(|l| !l.is_empty() && !l.starts_with("The DISM log file"))
                .collect();
            let why = if why.is_empty() { format!("exit code {code:?}") } else { why.join(" ") };
            Err(io::Error::other(format!("DISM: {why}")))
        }
    }
}

/// "7.95 GB", "208.24 MB", "0 bytes"
fn size(s: &str) -> u64 {
    let mut it = s.split_whitespace();
    let (Some(n), unit) = (it.next(), it.next().unwrap_or("bytes")) else { return 0 };
    let n: f64 = n.replace(',', "").parse().unwrap_or(0.0);
    let mult = match unit.to_ascii_uppercase().as_str() {
        "KB" => 1024.0,
        "MB" => 1024.0 * 1024.0,
        "GB" => 1024.0 * 1024.0 * 1024.0,
        "TB" => 1024.0_f64.powi(4),
        _ => 1.0,
    };
    (n * mult) as u64
}

pub fn parse(text: &str) -> Option<StoreReport> {
    let mut r = StoreReport::default();
    for line in text.lines() {
        let Some((k, v)) = line.split_once(" : ") else { continue };
        let (k, v) = (k.trim(), v.trim());
        match k {
            "Windows Explorer Reported Size of Component Store" => r.reported = size(v),
            "Actual Size of Component Store" => r.actual = size(v),
            "Shared with Windows" => r.shared_with_windows = size(v),
            "Backups and Disabled Features" => r.backups_and_disabled = size(v),
            "Cache and Temporary Data" => r.cache_and_temporary = size(v),
            "Date of Last Cleanup" => r.last_cleanup = v.to_string(),
            "Number of Reclaimable Packages" => r.reclaimable_packages = v.parse().unwrap_or(0),
            "Component Store Cleanup Recommended" => r.cleanup_recommended = v.eq_ignore_ascii_case("yes"),
            _ => {}
        }
    }
    (r.actual > 0).then_some(r)
}

pub fn analyze() -> io::Result<StoreReport> {
    let text = dism(&["/AnalyzeComponentStore"])?;
    parse(&text).ok_or_else(|| io::Error::other("could not read DISM's report"))
}

/// Remove superseded components. Installed updates can still be uninstalled afterwards
/// (no /ResetBase).
pub fn cleanup() -> io::Result<()> {
    dism(&["/StartComponentCleanup"]).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_dism_report() {
        let sample = "\r\nDeployment Image Servicing and Management tool\r\nVersion: 10.0.26100.1\r\n\r\nImage Version: 10.0.26100.2605\r\n\r\n[===========================99.8%==========================]\r\n\r\nComponent Store (WinSxS) information:\r\n\r\nWindows Explorer Reported Size of Component Store : 8.12 GB\r\n\r\nActual Size of Component Store : 7.95 GB\r\n\r\n    Shared with Windows : 5.62 GB\r\n    Backups and Disabled Features : 2.12 GB\r\n    Cache and Temporary Data :  208.24 MB\r\n\r\nDate of Last Cleanup : 2026-11-30 10:12:44\r\n\r\nNumber of Reclaimable Packages : 3\r\nComponent Store Cleanup Recommended : Yes\r\n\r\nThe operation completed successfully.\r\n";
        let r = parse(sample).unwrap();
        assert_eq!(r.actual, (7.95 * 1073741824.0) as u64);
        assert_eq!(r.cache_and_temporary, (208.24 * 1048576.0) as u64);
        assert_eq!(r.reclaimable_packages, 3);
        assert!(r.cleanup_recommended);
        assert_eq!(r.last_cleanup, "2026-11-30 10:12:44");
        assert!(parse("Error: 740\r\nElevated permissions are required").is_none());
    }
}
