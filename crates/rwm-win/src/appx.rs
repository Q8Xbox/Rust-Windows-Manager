//! Microsoft Store apps of the current user, through the Windows package manager.
//! Removal is per user and needs no administrator rights; the app can be installed
//! again from the Store. Apps Windows itself depends on are never offered.

use std::io;
use windows::ApplicationModel::{Package, PackageSignatureKind};
use windows::Management::Deployment::{PackageManager, PackageTypes};
use windows::Win32::System::Com::{COINIT_MULTITHREADED, CoInitializeEx};
use windows::core::HSTRING;

#[derive(Debug, Clone, PartialEq)]
pub struct StoreApp {
    /// "Microsoft.BingWeather"
    pub name: String,
    pub full_name: String,
    pub display: String,
    pub publisher: String,
    /// Unix seconds.
    pub installed: Option<i64>,
    pub removable: bool,
    /// Came with Windows (Microsoft-published).
    pub microsoft: bool,
}

/// Packages that keep Windows, its language, the Store or app installation working
/// (matched as name prefixes).
const KEEP: &[&str] = &[
    "Microsoft.WindowsStore",
    "Microsoft.StorePurchaseApp",
    "Microsoft.DesktopAppInstaller",
    "Microsoft.SecHealthUI",
    "Microsoft.WindowsAppRuntime",
    "Microsoft.WinAppRuntime",
    "Microsoft.UI.Xaml",
    "Microsoft.VCLibs",
    "Microsoft.NET.",
    "Microsoft.Services.Store.Engagement",
    "Microsoft.AAD.BrokerPlugin",
    "Microsoft.AccountsControl",
    "Microsoft.LanguageExperiencePack",
    "Microsoft.MicrosoftEdge",
    "Microsoft.ApplicationCompatibilityEnhancements",
    "Microsoft.Windows.",
    "MicrosoftWindows.",
    "Windows.",
];

pub fn protected_name(name: &str) -> bool {
    // media codecs ("…VideoExtension", "…ImageExtension") are what Photos and players rely on
    KEEP.iter().any(|k| name.starts_with(k)) || (name.starts_with("Microsoft.") && (name.ends_with("Extension") || name.ends_with("Extensions")))
}

fn os_err(e: windows::core::Error) -> io::Error {
    io::Error::other(format!("{} ({:#x})", e.message(), e.code().0))
}

fn manager() -> io::Result<PackageManager> {
    // WinRT needs COM on this thread; an existing apartment of either kind is fine.
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    PackageManager::new().map_err(os_err)
}

fn app_of(p: &Package) -> Option<StoreApp> {
    let id = p.Id().ok()?;
    let name = id.Name().ok()?.to_string_lossy();
    let full_name = id.FullName().ok()?.to_string_lossy();
    let display = p.DisplayName().map(|s| s.to_string_lossy()).ok().filter(|s| !s.is_empty() && !s.starts_with("ms-resource:")).unwrap_or_else(|| name.clone());
    let publisher = p.PublisherDisplayName().map(|s| s.to_string_lossy()).unwrap_or_default();
    let installed = p.InstalledDate().ok().map(|d| d.universal_time / 10_000_000 - 11_644_473_600);
    let system = p.SignatureKind().map(|k| k == PackageSignatureKind::System).unwrap_or(true);
    let microsoft = publisher.starts_with("Microsoft") || name.starts_with("Microsoft") || name.starts_with("Clipchamp");
    Some(StoreApp { removable: !system && !protected_name(&name), microsoft, name, full_name, display, publisher, installed })
}

/// The current user's apps (no frameworks, resources or bundles), sorted by display name.
pub fn list() -> io::Result<Vec<StoreApp>> {
    let pm = manager()?;
    let found = pm.FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main).map_err(os_err)?;
    let mut out: Vec<StoreApp> = found.into_iter().filter_map(|p| app_of(&p)).collect();
    out.sort_by_key(|a| a.display.to_lowercase());
    Ok(out)
}

/// A command an installed package adds to the Windows 11 right-click menu
/// (`desktop4/desktop5:FileExplorerContextMenus` in its manifest).
#[derive(Debug, Clone, PartialEq)]
pub struct PackagedCommand {
    /// `{…}`, upper case.
    pub clsid: String,
    /// The manifest's verb id, e.g. "OpenTerminalHere".
    pub verb: String,
    /// Item types: "*", "Directory", "Directory\Background", ".png", …
    pub types: Vec<String>,
    pub package: String,
    pub display: String,
    pub publisher: String,
    pub location: std::path::PathBuf,
    /// Comes with Windows (Terminal, Notepad, Paint, Photos, …).
    pub windows: bool,
}

/// The attributes of one XML start tag (`<x:Verb Id="a" Clsid="b"/>`).
fn attrs(tag: &str) -> Vec<(&str, String)> {
    let mut out = Vec::new();
    let mut rest = tag.split_once(char::is_whitespace).map(|(_, r)| r).unwrap_or("");
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq].trim();
        let after = rest[eq + 1..].trim_start();
        let Some(q) = after.chars().next().filter(|c| *c == '"' || *c == '\'') else { break };
        let Some(end) = after[1..].find(q) else { break };
        let v = after[1..1 + end].replace("&quot;", "\"").replace("&apos;", "'").replace("&lt;", "<").replace("&gt;", ">").replace("&amp;", "&");
        out.push((key, v));
        rest = &after[end + 2..];
    }
    out
}

/// `(verb, clsid, item types)` for every command in a manifest's FileExplorerContextMenus.
pub fn manifest_menu_commands(xml: &str) -> Vec<(String, String, Vec<String>)> {
    let mut out: Vec<(String, String, Vec<String>)> = Vec::new();
    let (mut inside, mut item_type) = (false, String::new());
    for piece in xml.split('<').skip(1) {
        let Some(tag) = piece.split('>').next() else { continue };
        if tag.starts_with('!') || tag.starts_with('?') {
            continue;
        }
        let closing = tag.starts_with('/');
        let body = tag.trim_start_matches('/');
        let name = body.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("");
        let local = name.rsplit(':').next().unwrap_or(name);
        match local {
            "FileExplorerContextMenus" => inside = !closing && !tag.ends_with('/'),
            "ItemType" if inside && !closing => {
                item_type = attrs(body).into_iter().find(|(k, _)| *k == "Type").map(|(_, v)| v).unwrap_or_default();
            }
            "Verb" if inside && !closing => {
                let a = attrs(body);
                let get = |k: &str| a.iter().find(|(n, _)| *n == k).map(|(_, v)| v.clone()).unwrap_or_default();
                let clsid = get("Clsid").trim_matches(['{', '}']).to_uppercase();
                if clsid.is_empty() {
                    continue;
                }
                let clsid = format!("{{{clsid}}}");
                match out.iter_mut().find(|(_, c, _)| *c == clsid) {
                    Some((_, _, types)) => {
                        if !item_type.is_empty() && !types.contains(&item_type) {
                            types.push(item_type.clone());
                        }
                    }
                    None => out.push((get("Id"), clsid, if item_type.is_empty() { Vec::new() } else { vec![item_type.clone()] })),
                }
            }
            _ => {}
        }
    }
    out.retain(|(_, c, _)| rwm_core::policy::is_guid(c));
    out
}

/// Every Windows 11 menu command of the current user's packages.
pub fn menu_commands() -> io::Result<Vec<PackagedCommand>> {
    let pm = manager()?;
    let found = pm.FindPackagesByUserSecurityIdWithPackageTypes(&HSTRING::new(), PackageTypes::Main).map_err(os_err)?;
    let mut out: Vec<PackagedCommand> = Vec::new();
    for p in found {
        let Ok(dir) = p.InstalledPath().map(|s| std::path::PathBuf::from(s.to_string_lossy())) else { continue };
        let Ok(xml) = std::fs::read_to_string(dir.join("AppxManifest.xml")) else { continue };
        if !xml.contains("FileExplorerContextMenus") {
            continue;
        }
        let Some(app) = app_of(&p) else { continue };
        let system = p.SignatureKind().map(|k| k == PackageSignatureKind::System).unwrap_or(false);
        let windows = system || app.name.starts_with("Microsoft.Windows") || app.name == "Microsoft.Paint";
        for (verb, clsid, types) in manifest_menu_commands(&xml) {
            if out.iter().any(|c| c.clsid == clsid) {
                continue;
            }
            out.push(PackagedCommand {
                clsid,
                verb,
                types,
                package: app.name.clone(),
                display: app.display.clone(),
                publisher: app.publisher.clone(),
                location: dir.clone(),
                windows,
            });
        }
    }
    Ok(out)
}

/// Remove an app for the current user. Refuses the packages Windows relies on.
pub fn remove(full_name: &str) -> io::Result<()> {
    let name = full_name.split('_').next().unwrap_or(full_name);
    if protected_name(name) {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, format!("{name} is part of Windows")));
    }
    let pm = manager()?;
    let result = pm.RemovePackageAsync(&HSTRING::from(full_name)).map_err(os_err)?.join().map_err(os_err)?;
    let code = result.ExtendedErrorCode().map_err(os_err)?;
    if code.is_err() {
        let text = result.ErrorText().map(|t| t.to_string_lossy()).unwrap_or_default();
        return Err(io::Error::other(format!("{text} ({:#x})", code.0)));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_what_windows_needs() {
        assert!(protected_name("Microsoft.WindowsStore"));
        assert!(protected_name("Microsoft.Windows.ShellExperienceHost"));
        assert!(protected_name("Microsoft.VCLibs.140.00"));
        assert!(protected_name("MicrosoftWindows.Client.CBS"));
        assert!(protected_name("Microsoft.LanguageExperiencePackar-SA"));
        assert!(protected_name("Microsoft.HEVCVideoExtension"));
        assert!(!protected_name("Microsoft.BingWeather"));
        assert!(!protected_name("Microsoft.WindowsCalculator"));
        assert!(!protected_name("SpotifyAB.SpotifyMusic"));
    }

    #[test]
    fn reads_menu_commands_from_a_manifest() {
        let xml = r#"<Package><Extensions>
            <desktop4:Extension Category="windows.fileExplorerContextMenus">
              <desktop4:FileExplorerContextMenus>
                <desktop5:ItemType Type="Directory">
                  <desktop5:Verb Id="OpenTerminalHere" Clsid="9f156763-7844-4dc4-b2b1-901f640f5155" />
                </desktop5:ItemType>
                <desktop5:ItemType Type="Directory\Background">
                  <desktop5:Verb Id="OpenTerminalHere" Clsid="9f156763-7844-4dc4-b2b1-901f640f5155" />
                </desktop5:ItemType>
              </desktop4:FileExplorerContextMenus>
            </desktop4:Extension>
            <uap3:Verb Id="Edit" Parameters="&quot;%1&quot;"/>
          </Extensions></Package>"#;
        let c = manifest_menu_commands(xml);
        assert_eq!(c.len(), 1, "file-type verbs outside the menu block are not commands");
        assert_eq!(c[0].0, "OpenTerminalHere");
        assert_eq!(c[0].1, "{9F156763-7844-4DC4-B2B1-901F640F5155}");
        assert_eq!(c[0].2, vec!["Directory".to_string(), r"Directory\Background".to_string()]);
    }

    #[test]
    fn lists_current_user_apps() {
        let apps = list().unwrap();
        assert!(!apps.is_empty());
        assert!(apps.iter().any(|a| !a.removable), "some apps are part of Windows");
    }
}
