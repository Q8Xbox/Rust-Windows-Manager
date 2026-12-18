//! Changes the app may make besides catalog tweaks, and the exact data each may hold:
//!
//! * **Startup approvals**: the switch Task Manager uses to turn a startup program
//!   on or off. The program's own entry is never edited or deleted.
//! * **Service start types**: Automatic, Automatic (delayed), Manual or Disabled,
//!   for services that are not essential to Windows.
//!
//! * **Right-click menu entries**: a command is hidden with the documented `LegacyDisable`
//!   value on its own key, and a menu extension is turned off by listing its CLSID under
//!   `Shell Extensions\Blocked`. Nothing is deleted, and the commands Explorer needs
//!   (open, explore, run as administrator, properties, New, Send to, Open with) stay.
//! * **Shortcuts** in the Start menu, Send to and Win+X folders (the virtual `File` root):
//!   only shortcut file types, only in those folders, written back byte for byte.
//! * **New menu entries**: a maker value (`NullFile`, `Data`, …) is moved to a twin
//!   `RwmHidden.<name>` beside it, so it can be put back. New folder and shortcut stay.
//! * **Run commands** (`App Paths`): the program path and its `Path` value.
//! * **DNS servers** of one network adapter (`Tcpip[6]\Parameters\Interfaces\{guid}` →
//!   `NameServer`): empty for automatic, or up to four addresses of the right family.
//! * **HOSTS entries** (the virtual `Hosts` root): a valid host name and an IP address.
//!   `localhost` is never redirected.
//! * **Saved Wi-Fi profiles** (the virtual `Wifi` root): deleted, or written back from the
//!   profile XML that was saved before (its key stays encrypted by Windows).
//! * **Blocked programs** (`Image File Execution Options\<name.exe>` → `Debugger`): only this
//!   app's own "blocked" handler, never for a program Windows needs to start or sign in.
//!   A debugger set by another program is shown but never changed.
//! * **Hidden Settings pages** (`Policies\Explorer` → `SettingsPageVisibility`): a
//!   `hide:` list of page names only.
//!
//! The elevated helper calls [`check`] before every write that is not in the catalog.

use crate::journal::Change;
use crate::reg::{Hive, RegData, RegTarget};

pub const STARTUP_APPROVED: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved";
pub const SERVICES: &str = r"SYSTEM\CurrentControlSet\Services";

/// Services that Windows needs to start, sign in, stay secure or reach the network.
/// Their start type is shown but cannot be changed.
pub const PROTECTED_SERVICES: &[&str] = &[
    "AppIDSvc",
    "Appinfo",
    "AppXSvc",
    "AudioEndpointBuilder",
    "Audiosrv",
    "BFE",
    "BrokerInfrastructure",
    "camsvc",
    "ClipSVC",
    "CoreMessagingRegistrar",
    "CryptSvc",
    "DcomLaunch",
    "DeviceInstall",
    "Dhcp",
    "DispBrokerDesktopSvc",
    "Dnscache",
    "EventLog",
    "gpsvc",
    "KeyIso",
    "LSM",
    "mpssvc",
    "msiserver",
    "netprofm",
    "NlaSvc",
    "nsi",
    "PlugPlay",
    "Power",
    "ProfSvc",
    "RpcEptMapper",
    "RpcSs",
    "SamSs",
    "Schedule",
    "SecurityHealthService",
    "Sense",
    "sppsvc",
    "StateRepository",
    "SystemEventsBroker",
    "TextInputManagementService",
    "TimeBrokerSvc",
    "TrustedInstaller",
    "UserManager",
    "VaultSvc",
    "WdNisSvc",
    "WinDefend",
    "Winmgmt",
    "wscsvc",
];

pub fn is_protected_service(name: &str) -> bool {
    PROTECTED_SERVICES
        .iter()
        .any(|p| p.eq_ignore_ascii_case(name))
}

/// Where a startup program is registered, and so which approval key switches it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum StartupSource {
    /// HKCU\…\Run: this user only.
    UserRun,
    /// HKLM\…\Run: every user (64-bit programs).
    MachineRun,
    /// HKLM\SOFTWARE\WOW6432Node\…\Run: every user (32-bit programs).
    MachineRun32,
    /// The user's Startup folder.
    UserFolder,
    /// The Startup folder shared by every user.
    CommonFolder,
}

impl StartupSource {
    pub const ALL: [StartupSource; 5] = [
        Self::UserRun,
        Self::MachineRun,
        Self::MachineRun32,
        Self::UserFolder,
        Self::CommonFolder,
    ];

    /// The approval value for an entry called `name` (the Run value name or the file name).
    pub fn approval(self, name: &str) -> RegTarget {
        let (hive, sub) = match self {
            Self::UserRun => (Hive::CurrentUser, "Run"),
            Self::MachineRun => (Hive::LocalMachine, "Run"),
            Self::MachineRun32 => (Hive::LocalMachine, "Run32"),
            Self::UserFolder => (Hive::CurrentUser, "StartupFolder"),
            Self::CommonFolder => (Hive::LocalMachine, "StartupFolder"),
        };
        RegTarget {
            hive,
            key: format!(r"{STARTUP_APPROVED}\{sub}"),
            value: name.to_string(),
        }
    }

    pub fn for_all_users(self) -> bool {
        matches!(
            self,
            Self::MachineRun | Self::MachineRun32 | Self::CommonFolder
        )
    }
}

/// Scheduled tasks that keep Windows secure or its disks recoverable; shown but not changeable.
pub const PROTECTED_TASK_FOLDERS: &[&str] = &[
    r"\Microsoft\Windows\Windows Defender\",
    r"\Microsoft\Windows\BitLocker\",
    r"\Microsoft\Windows\TPM\",
    r"\Microsoft\Windows\Plug and Play\",
    r"\Microsoft\Windows\SystemRestore\",
    r"\Microsoft\Windows\WindowsUpdate\",
    r"\Microsoft\Windows\UpdateOrchestrator\",
    r"\Microsoft\Windows\WaaSMedic\",
];

pub fn is_protected_task(path: &str) -> bool {
    let p = path.to_ascii_lowercase();
    PROTECTED_TASK_FOLDERS
        .iter()
        .any(|f| p.starts_with(&f.to_ascii_lowercase()))
}

/// The virtual target that holds a task's enabled flag (`Dword(1)` on, `Dword(0)` off).
pub fn task_target(path: &str) -> RegTarget {
    RegTarget {
        hive: Hive::Task,
        key: path.to_string(),
        value: "Enabled".into(),
    }
}

// ------------------------------------------------------------------ right-click menu

/// Where right-click entries are registered (under `Software\Classes`), longest first
/// so `Directory\Background` is matched before `Directory`.
pub const MENU_LOCATIONS: [&str; 8] = [
    r"LibraryFolder\background",
    r"Directory\Background",
    "AllFilesystemObjects",
    "DesktopBackground",
    "Directory",
    "Folder",
    "Drive",
    "*",
];

pub const BLOCKED_EXTENSIONS: &str =
    r"Software\Microsoft\Windows\CurrentVersion\Shell Extensions\Blocked";

/// Commands Explorer relies on; they are listed but never hidden.
const PROTECTED_VERBS: &[&str] = &[
    "open",
    "explore",
    "opennewwindow",
    "opennewtab",
    "opennewprocess",
    "runas",
    "properties",
    "pintohome",
];

/// Menu extensions that are part of how Explorer works: New, Send to, Open with,
/// Library location, Pin to Quick access.
const PROTECTED_MENU_HANDLERS: &[&str] = &[
    "{D969A300-E7FF-11d0-A93B-00A0C91E6BF6}",
    "{7BA4C740-9E81-11CF-99D3-00AA004AE837}",
    "{09799AFB-AD67-11d1-ABCD-00C04FC30936}",
    "{3dad6c5d-2167-4cae-9914-f99e41c12cfa}",
    "{b455f46e-e4af-4035-b0a4-cf18d2f6f28e}",
];

pub fn is_protected_verb(verb: &str) -> bool {
    PROTECTED_VERBS.iter().any(|v| v.eq_ignore_ascii_case(verb))
}

pub fn is_protected_menu_handler(clsid: &str) -> bool {
    PROTECTED_MENU_HANDLERS
        .iter()
        .any(|c| c.eq_ignore_ascii_case(clsid))
}

/// `{8-4-4-4-12}` in hexadecimal.
pub fn is_guid(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() == 38
        && b[0] == b'{'
        && b[37] == b'}'
        && b[1..37].iter().enumerate().all(|(i, c)| {
            if [8, 13, 18, 23].contains(&i) {
                *c == b'-'
            } else {
                c.is_ascii_hexdigit()
            }
        })
}

/// The value that hides a command: `<hive>\Software\Classes\<location>\shell\<verb>` → `LegacyDisable`.
pub fn menu_verb_target(hive: Hive, location: &str, verb: &str) -> RegTarget {
    RegTarget {
        hive,
        key: format!(r"Software\Classes\{location}\shell\{verb}"),
        value: "LegacyDisable".into(),
    }
}

/// The value that turns a menu extension off everywhere.
pub fn menu_block_target(hive: Hive, clsid: &str) -> RegTarget {
    RegTarget {
        hive,
        key: BLOCKED_EXTENSIONS.into(),
        value: clsid.into(),
    }
}

// ------------------------------------------------------------------ shell folders

/// Folders whose shortcuts the app may remove and put back, through the `File` root.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ShellFolder {
    /// This user's Start menu programs.
    UserPrograms,
    /// The Start menu programs shared by every user (needs administrator rights).
    CommonPrograms,
    SendTo,
    /// `WinX\GroupN`: the Win+X menu.
    WinX,
    /// Where hidden Win+X and Send to entries wait, so they can be shown again.
    Hidden,
}

/// File types a shell folder holds as entries.
pub const SHORTCUT_EXTENSIONS: &[&str] = &[
    "lnk",
    "url",
    "zfsendtotarget",
    "desklink",
    "mapimail",
    "mydocs",
    "appref-ms",
];
/// The largest shortcut the app will write (real ones are a few kilobytes).
pub const MAX_SHORTCUT_BYTES: usize = 256 * 1024;

impl ShellFolder {
    pub const ALL: [ShellFolder; 5] = [
        Self::UserPrograms,
        Self::CommonPrograms,
        Self::SendTo,
        Self::WinX,
        Self::Hidden,
    ];

    pub fn path(self) -> Option<String> {
        let env = |v: &str| {
            std::env::var(v)
                .ok()
                .filter(|s| !s.is_empty())
                .map(|s| s.trim_end_matches('\\').to_string())
        };
        Some(match self {
            Self::UserPrograms => {
                format!(r"{}\Microsoft\Windows\Start Menu\Programs", env("APPDATA")?)
            }
            Self::CommonPrograms => format!(
                r"{}\Microsoft\Windows\Start Menu\Programs",
                env("ProgramData")?
            ),
            Self::SendTo => format!(r"{}\Microsoft\Windows\SendTo", env("APPDATA")?),
            Self::WinX => format!(r"{}\Microsoft\Windows\WinX", env("LOCALAPPDATA")?),
            Self::Hidden => format!(r"{}\RustWindowsManager\hidden", env("LOCALAPPDATA")?),
        })
    }

    /// May a file sit in these subfolders (path components below the folder)?
    fn allows(self, sub: &[&str]) -> bool {
        let group = |s: &str| {
            s.len() > 5
                && s[..5].eq_ignore_ascii_case("group")
                && s[5..].bytes().all(|b| b.is_ascii_digit())
        };
        match self {
            Self::UserPrograms | Self::CommonPrograms => sub.len() <= 8,
            Self::SendTo => sub.is_empty(),
            Self::WinX => sub.len() == 1 && group(sub[0]),
            Self::Hidden => match sub {
                [s] => s.eq_ignore_ascii_case("sendto"),
                [w, g] => w.eq_ignore_ascii_case("winx") && group(g),
                _ => false,
            },
        }
    }
}

/// A file or folder name with nothing that could leave the folder or confuse the shell.
fn plain_name(s: &str) -> bool {
    !s.is_empty()
        && s != "."
        && s != ".."
        && !s.ends_with(['.', ' '])
        && !s
            .chars()
            .any(|c| c.is_control() || r#"\/:*?"<>|"#.contains(c))
}

/// The shell folder a `File` target belongs to, when it is a shortcut the app may manage.
pub fn shell_folder_of(t: &RegTarget) -> Option<ShellFolder> {
    if t.hive != Hive::File || !plain_name(&t.value) {
        return None;
    }
    let ext = t.value.rsplit_once('.').map(|(_, e)| e)?;
    if !SHORTCUT_EXTENSIONS
        .iter()
        .any(|x| x.eq_ignore_ascii_case(ext))
    {
        return None;
    }
    let key = t.key.to_lowercase();
    ShellFolder::ALL.into_iter().find(|f| {
        let Some(base) = f.path() else { return false };
        let base = base.to_lowercase();
        let rest = if key == base {
            Some("")
        } else {
            key.strip_prefix(&base).and_then(|r| r.strip_prefix('\\'))
        };
        let Some(rest) = rest else { return false };
        let sub: Vec<&str> = if rest.is_empty() {
            Vec::new()
        } else {
            rest.split('\\').collect()
        };
        sub.iter().all(|s| plain_name(s)) && f.allows(&sub)
    })
}

// ------------------------------------------------------------------ the New menu

/// Values that put a file type in the New menu (one is enough).
pub const SHELLNEW_MAKERS: &[&str] = &[
    "NullFile",
    "FileName",
    "Data",
    "Command",
    "Directory",
    "Handler",
];
/// A hidden maker is kept beside it under this prefix, so it can be put back.
pub const HIDDEN_PREFIX: &str = "RwmHidden.";

/// `".txt"` for `Software\Classes\.txt\ShellNew` or `Software\Classes\.txt\txtfile\ShellNew`;
/// `"Folder"` for `Software\Classes\Folder\ShellNew`.
pub fn shellnew_of(key: &str) -> Option<String> {
    let rest = strip_prefix_ci(key, r"Software\Classes\")?;
    let parts: Vec<&str> = rest.split('\\').collect();
    let (class, last) = match parts.as_slice() {
        [c, l] | [c, _, l] => (*c, *l),
        _ => return None,
    };
    let class_ok = (class.starts_with('.') && class.len() > 1)
        || (parts.len() == 2 && class.eq_ignore_ascii_case("Folder"));
    (class_ok && last.eq_ignore_ascii_case("ShellNew") && parts.iter().all(|p| plain_name(p)))
        .then(|| class.to_string())
}

/// The maker a value name stands for: `("Data", false)` for `Data`, `("Data", true)` for `RwmHidden.Data`.
pub fn shellnew_value(name: &str) -> Option<(&'static str, bool)> {
    let (base, hidden) = match strip_prefix_ci(name, HIDDEN_PREFIX) {
        Some(b) => (b, true),
        None => (name, false),
    };
    SHELLNEW_MAKERS
        .iter()
        .find(|m| m.eq_ignore_ascii_case(base))
        .map(|m| (*m, hidden))
}

/// The other half of a maker pair: `Data` ↔ `RwmHidden.Data`.
pub fn shellnew_twin(name: &str) -> Option<String> {
    let (m, hidden) = shellnew_value(name)?;
    Some(if hidden {
        m.to_string()
    } else {
        format!("{HIDDEN_PREFIX}{m}")
    })
}

/// New folder and New shortcut stay.
pub fn is_protected_shellnew(class: &str) -> bool {
    class.eq_ignore_ascii_case("Folder") || class.eq_ignore_ascii_case(".lnk")
}

// ------------------------------------------------------------------ Run commands

/// Program names Run (Win+R) and the shell resolve without a path.
pub const APP_PATHS: &str = r"Software\Microsoft\Windows\CurrentVersion\App Paths";

/// The name under App Paths when `t` is its program path (`""`) or its `Path` value.
pub fn app_path_of(t: &RegTarget) -> Option<String> {
    if !matches!(t.hive, Hive::LocalMachine | Hive::CurrentUser)
        || !(t.value.is_empty() || t.value.eq_ignore_ascii_case("Path"))
    {
        return None;
    }
    let name = strip_prefix_ci(&t.key, APP_PATHS)?.strip_prefix('\\')?;
    plain_name(name).then(|| name.to_string())
}

pub fn app_path_target(hive: Hive, name: &str, value: &str) -> RegTarget {
    RegTarget {
        hive,
        key: format!(r"{APP_PATHS}\{name}"),
        value: value.into(),
    }
}

/// `(location, verb)` when `key` is a command key in one of [`MENU_LOCATIONS`].
pub fn menu_verb_of(key: &str) -> Option<(&'static str, String)> {
    let rest = strip_prefix_ci(key, r"Software\Classes\")?;
    MENU_LOCATIONS.iter().find_map(|loc| {
        let verb = strip_prefix_ci(rest, loc)?
            .strip_prefix('\\')
            .and_then(|r| strip_prefix_ci(r, r"shell\"))?;
        (!verb.is_empty() && !verb.contains(['\\', '\0'])).then(|| (*loc, verb.to_string()))
    })
}

/// What kind of managed value a registry target is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Managed {
    StartupApproval,
    ServiceStart(String),
    ServiceDelayed(String),
    TaskEnabled(String),
    /// `LegacyDisable` on a right-click command (the verb name).
    MenuVerb(String),
    /// A menu extension in the Blocked list (its CLSID).
    MenuBlock(String),
    /// A shortcut file in a shell folder.
    Shortcut(ShellFolder),
    /// A New-menu maker value, or its hidden twin (the class: ".txt", "Folder").
    ShellNew(String),
    /// A Run command under App Paths (its name).
    AppPath(String),
    /// The DNS servers of an adapter (its GUID; IPv6 when true).
    Dns(String, bool),
    /// One host name in the HOSTS file.
    Hosts(String),
    /// A saved Wi-Fi profile (its name).
    Wifi(String),
    /// The `Debugger` of a program name in Image File Execution Options (the lower-case name).
    Block(String),
    /// The list of hidden Settings pages.
    SettingsPages,
    /// Whether a service runs now (its name).
    ServiceRunning(String),
    /// The active power plan.
    PowerScheme,
    /// Whether a device is turned on (its instance ID).
    DeviceEnabled(String),
}

fn strip_prefix_ci<'a>(s: &'a str, prefix: &str) -> Option<&'a str> {
    (s.len() >= prefix.len()
        && s.is_char_boundary(prefix.len())
        && s[..prefix.len()].eq_ignore_ascii_case(prefix))
    .then(|| &s[prefix.len()..])
}

pub fn classify(t: &RegTarget) -> Option<Managed> {
    match t.hive {
        Hive::File => return shell_folder_of(t).map(Managed::Shortcut),
        Hive::Hosts => {
            return (t.key.is_empty() && valid_host(&t.value))
                .then(|| Managed::Hosts(t.value.clone()));
        }
        Hive::Wifi => {
            let ok = is_guid(&t.key)
                && !t.value.trim().is_empty()
                && t.value.chars().count() <= 255
                && !t.value.contains('\0');
            return ok.then(|| Managed::Wifi(t.value.clone()));
        }
        Hive::Service => {
            let ok = t.value == "Running" && valid_service_name(&t.key);
            return ok.then(|| Managed::ServiceRunning(t.key.clone()));
        }
        Hive::Power => {
            return (t.key.is_empty() && t.value == "ActiveScheme").then_some(Managed::PowerScheme);
        }
        Hive::Device => {
            let ok = t.value == "Enabled" && valid_device_id(&t.key);
            return ok.then(|| Managed::DeviceEnabled(t.key.clone()));
        }
        _ => {}
    }
    if let Some((guid, v6)) = dns_of(t) {
        return Some(Managed::Dns(guid, v6));
    }
    if let Some(name) = blocked_of(t) {
        return Some(Managed::Block(name));
    }
    if t.hive == Hive::LocalMachine
        && t.key.eq_ignore_ascii_case(EXPLORER_POLICIES)
        && t.value.eq_ignore_ascii_case("SettingsPageVisibility")
    {
        return Some(Managed::SettingsPages);
    }
    if t.hive != Hive::Task {
        if shellnew_value(&t.value).is_some()
            && let Some(class) = shellnew_of(&t.key)
        {
            return Some(Managed::ShellNew(class));
        }
        if let Some(name) = app_path_of(t) {
            return Some(Managed::AppPath(name));
        }
    }
    if t.hive == Hive::Task {
        let ok = t.key.starts_with('\\')
            && !t.key.ends_with('\\')
            && !t.key.contains('\0')
            && t.value == "Enabled";
        return ok.then(|| Managed::TaskEnabled(t.key.clone()));
    }
    if let Some(rest) = strip_prefix_ci(&t.key, STARTUP_APPROVED).and_then(|r| r.strip_prefix('\\'))
    {
        let sub_ok = ["Run", "Run32", "StartupFolder"]
            .iter()
            .any(|s| s.eq_ignore_ascii_case(rest));
        let name_ok = !t.value.is_empty() && !t.value.contains('\0');
        return (sub_ok && name_ok).then_some(Managed::StartupApproval);
    }
    if t.hive != Hive::Task {
        if t.value == "LegacyDisable"
            && let Some((_, verb)) = menu_verb_of(&t.key)
        {
            return Some(Managed::MenuVerb(verb));
        }
        if t.key.eq_ignore_ascii_case(BLOCKED_EXTENSIONS) && is_guid(&t.value) {
            return Some(Managed::MenuBlock(t.value.clone()));
        }
    }
    if t.hive == Hive::LocalMachine
        && let Some(name) = strip_prefix_ci(&t.key, SERVICES).and_then(|r| r.strip_prefix('\\'))
        && !name.is_empty()
        && !name.contains(['\\', '/', '\0'])
    {
        if t.value.eq_ignore_ascii_case("Start") {
            return Some(Managed::ServiceStart(name.to_string()));
        }
        if t.value.eq_ignore_ascii_case("DelayedAutostart") {
            return Some(Managed::ServiceDelayed(name.to_string()));
        }
    }
    None
}

/// May `data` be written to `t`? (`None` = delete the value.)
/// A service name as the Service Control Manager takes it: no path separators, no control
/// characters, at most 256 characters.
pub fn valid_service_name(name: &str) -> bool {
    !name.is_empty()
        && name.chars().count() <= 256
        && !name
            .chars()
            .any(|c| c == '\\' || c == '/' || c.is_control())
}

/// The virtual target for whether a service runs now.
pub fn service_running_target(name: &str) -> RegTarget {
    RegTarget {
        hive: Hive::Service,
        key: name.to_string(),
        value: "Running".into(),
    }
}

/// A device instance ID as Windows gives it ("PCI\\VEN_8086&DEV_…\\3&11583659&0&10"): a bus,
/// then parts separated by `\`, no control characters, at most 200 characters.
pub fn valid_device_id(id: &str) -> bool {
    let parts: Vec<&str> = id.split('\\').collect();
    id.chars().count() <= 200
        && parts.len() >= 2
        && parts.iter().all(|p| !p.is_empty() && *p != "." && *p != "..")
        && !id.chars().any(|c| c.is_control() || c == '/')
}

/// The virtual target for whether a device is turned on.
pub fn device_enabled_target(id: &str) -> RegTarget {
    RegTarget {
        hive: Hive::Device,
        key: id.to_string(),
        value: "Enabled".into(),
    }
}

/// The virtual target for the active power plan.
pub fn power_scheme_target() -> RegTarget {
    RegTarget {
        hive: Hive::Power,
        key: String::new(),
        value: "ActiveScheme".into(),
    }
}

pub fn check(t: &RegTarget, data: Option<&RegData>) -> Result<(), String> {
    match classify(t).ok_or_else(|| format!("{t} is not a value this app manages"))? {
        Managed::ServiceRunning(name) if is_protected_service(&name) => Err(format!(
            "{name} is essential to Windows and cannot be stopped"
        )),
        Managed::ServiceRunning(_) => match data {
            Some(RegData::Dword(0 | 1)) => Ok(()),
            _ => Err(format!("{t}: a service runs (1) or not (0)")),
        },
        Managed::DeviceEnabled(_) => match data {
            Some(RegData::Dword(0 | 1)) => Ok(()),
            _ => Err(format!("{t}: a device is on (1) or off (0)")),
        },
        Managed::PowerScheme => match data {
            Some(RegData::Sz(g)) if is_guid(g) || is_guid(&format!("{{{g}}}")) => Ok(()),
            _ => Err(format!("{t}: a power plan is its GUID")),
        },
        Managed::StartupApproval => match data {
            None => Ok(()),
            Some(RegData::Binary(b)) if (8..=16).contains(&b.len()) => Ok(()),
            Some(_) => Err(format!("{t}: a startup approval holds 8 to 16 bytes")),
        },
        Managed::ServiceStart(name) | Managed::ServiceDelayed(name)
            if is_protected_service(&name) =>
        {
            Err(format!(
                "{name} is essential to Windows and cannot be changed"
            ))
        }
        Managed::ServiceStart(_) => match data {
            Some(RegData::Dword(2..=4)) => Ok(()),
            _ => Err(format!("{t}: a start type is 2, 3 or 4")),
        },
        Managed::ServiceDelayed(_) => match data {
            None | Some(RegData::Dword(0 | 1)) => Ok(()),
            _ => Err(format!("{t}: the delayed flag is 0 or 1")),
        },
        Managed::TaskEnabled(path) if is_protected_task(&path) => {
            Err(format!("{path} keeps Windows secure and cannot be changed"))
        }
        Managed::TaskEnabled(_) => match data {
            Some(RegData::Dword(0 | 1)) => Ok(()),
            _ => Err(format!("{t}: a task is enabled (1) or disabled (0)")),
        },
        Managed::MenuVerb(verb) if is_protected_verb(&verb) && data.is_some() => Err(format!(
            "«{verb}» is needed by Explorer and stays in the menu"
        )),
        Managed::MenuVerb(_) => match data {
            None | Some(RegData::Sz(_)) => Ok(()),
            _ => Err(format!("{t}: LegacyDisable is an empty string")),
        },
        Managed::MenuBlock(clsid) if is_protected_menu_handler(&clsid) && data.is_some() => {
            Err(format!("{clsid} is part of Explorer and stays on"))
        }
        Managed::MenuBlock(_) => match data {
            None | Some(RegData::Sz(_)) => Ok(()),
            _ => Err(format!(
                "{t}: a blocked extension is listed with a text value"
            )),
        },
        Managed::Shortcut(_) => match data {
            None => Ok(()),
            Some(RegData::Binary(b)) if b.len() <= MAX_SHORTCUT_BYTES => Ok(()),
            Some(_) => Err(format!(
                "{t}: a shortcut is written as its bytes (at most 256 KB)"
            )),
        },
        Managed::ShellNew(class) => {
            let (_, hidden) = shellnew_value(&t.value).unwrap_or(("", false));
            // hiding = writing the hidden twin, then deleting the maker
            let hides = if hidden {
                data.is_some()
            } else {
                data.is_none()
            };
            if hides && is_protected_shellnew(&class) {
                return Err(format!("New {class} stays in the New menu"));
            }
            Ok(())
        }
        Managed::AppPath(_) => match data {
            None | Some(RegData::Sz(_) | RegData::ExpandSz(_)) => Ok(()),
            Some(_) => Err(format!("{t}: a Run command holds a path")),
        },
        Managed::Dns(_, v6) => match data {
            None => Ok(()),
            Some(RegData::Sz(s)) if dns_list(s, v6).is_some() => Ok(()),
            Some(_) => Err(format!(
                "{t}: up to four {} addresses, or empty for automatic",
                if v6 { "IPv6" } else { "IPv4" }
            )),
        },
        Managed::Hosts(host) if host == "localhost" && data.is_some() => {
            Err("localhost always points to this PC".into())
        }
        Managed::Hosts(_) => match data {
            None => Ok(()),
            Some(RegData::Sz(s)) if hosts_address(s).is_some() => Ok(()),
            Some(_) => Err(format!("{t}: a HOSTS entry holds an IP address")),
        },
        Managed::Wifi(_) => match data {
            None => Ok(()),
            Some(RegData::Sz(xml)) if xml.len() <= 64 * 1024 && xml.contains("<WLANProfile") => {
                Ok(())
            }
            Some(_) => Err(format!(
                "{t}: a Wi-Fi profile is written back from its saved XML"
            )),
        },
        Managed::Block(name) if is_protected_program(&name) && data.is_some() => {
            Err(format!("{name} is needed by Windows and cannot be blocked"))
        }
        Managed::Block(_) => match data {
            None => Ok(()),
            Some(RegData::Sz(s)) if blocker_path(s).is_some() => Ok(()),
            Some(_) => Err(format!("{t}: only this app's blocked handler can be set")),
        },
        Managed::SettingsPages => match data {
            None => Ok(()),
            Some(RegData::Sz(s)) if settings_hidden(s).is_some() => Ok(()),
            Some(_) => Err(format!("{t}: a hide: list of Settings page names")),
        },
    }
}

// ------------------------------------------------------------------ protection

/// Per-program options read by Windows when a program starts.
pub const IFEO: &str = r"SOFTWARE\Microsoft\Windows NT\CurrentVersion\Image File Execution Options";
/// Explorer policies (in HKLM for every user, in HKCU for this user).
pub const EXPLORER_POLICIES: &str = r"SOFTWARE\Microsoft\Windows\CurrentVersion\Policies\Explorer";
/// The argument this app's blocked handler is started with.
pub const BLOCKED_ARG: &str = "--blocked";

/// Programs Windows needs to start, sign in, show the desktop, install or stay secure,
/// and this app itself (so a block can always be lifted).
pub const PROTECTED_PROGRAMS: &[&str] = &[
    "smss.exe",
    "csrss.exe",
    "wininit.exe",
    "winlogon.exe",
    "services.exe",
    "lsass.exe",
    "lsaiso.exe",
    "svchost.exe",
    "userinit.exe",
    "logonui.exe",
    "dwm.exe",
    "explorer.exe",
    "sihost.exe",
    "fontdrvhost.exe",
    "conhost.exe",
    "ctfmon.exe",
    "taskhostw.exe",
    "runtimebroker.exe",
    "dllhost.exe",
    "rundll32.exe",
    "consent.exe",
    "werfault.exe",
    "startmenuexperiencehost.exe",
    "shellexperiencehost.exe",
    "shellhost.exe",
    "searchhost.exe",
    "textinputhost.exe",
    "applicationframehost.exe",
    "systemsettings.exe",
    "msiexec.exe",
    "trustedinstaller.exe",
    "tiworker.exe",
    "msmpeng.exe",
    "mpcmdrun.exe",
    "nissrv.exe",
    "securityhealthservice.exe",
    "securityhealthsystray.exe",
    "smartscreen.exe",
    "wuauclt.exe",
    "cmd.exe",
    "powershell.exe",
    "pwsh.exe",
    "spoolsv.exe",
    "audiodg.exe",
    "rwm.exe",
];

pub fn is_protected_program(name: &str) -> bool {
    PROTECTED_PROGRAMS
        .iter()
        .any(|p| p.eq_ignore_ascii_case(name))
}

/// A program's file name as Windows matches it: `name.exe`, no folder.
pub fn valid_program_name(name: &str) -> bool {
    (5..=255).contains(&name.len())
        && name.to_ascii_lowercase().ends_with(".exe")
        && !name.starts_with(['.', ' '])
        && !name.contains(['\\', '/', ':', '*', '?', '"', '<', '>', '|', '\0'])
}

/// The value that blocks a program name everywhere on this PC.
pub fn block_target(name: &str) -> RegTarget {
    RegTarget {
        hive: Hive::LocalMachine,
        key: format!(r"{IFEO}\{}", name.to_ascii_lowercase()),
        value: "Debugger".into(),
    }
}

/// The program name when `t` is its IFEO `Debugger`.
pub fn blocked_of(t: &RegTarget) -> Option<String> {
    if t.hive != Hive::LocalMachine || !t.value.eq_ignore_ascii_case("Debugger") {
        return None;
    }
    let name = strip_prefix_ci(&t.key, IFEO)?.strip_prefix('\\')?;
    (valid_program_name(name) && name == name.to_ascii_lowercase()).then(|| name.to_string())
}

/// What the Debugger value holds to send a start to this app's blocked handler.
pub fn blocker_command(exe: &str) -> String {
    format!("\"{exe}\" {BLOCKED_ARG}")
}

/// The handler's path when `s` is a [`blocker_command`].
pub fn blocker_path(s: &str) -> Option<&str> {
    let path = s
        .strip_prefix('"')?
        .strip_suffix(&format!("\" {BLOCKED_ARG}"))?;
    let ok = path.len() > 7
        && path.as_bytes()[1] == b':'
        && path.to_ascii_lowercase().ends_with(".exe")
        && !path.contains(['"', '\0', '\n', '\r']);
    ok.then_some(path)
}

/// The Settings page names in a `hide:` list (lower case), or `None` for any other value.
pub fn settings_hidden(s: &str) -> Option<Vec<String>> {
    if s.len() > 4096 {
        return None;
    }
    let rest = strip_prefix_ci(s.trim(), "hide:")?;
    let names: Vec<String> = rest
        .split(';')
        .map(|p| p.trim().to_ascii_lowercase())
        .filter(|p| !p.is_empty())
        .collect();
    names
        .iter()
        .all(|n| {
            n.bytes()
                .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_' || b == b'.')
        })
        .then_some(names)
}

/// The value that hides Settings pages for every user.
pub fn settings_pages_target() -> RegTarget {
    RegTarget {
        hive: Hive::LocalMachine,
        key: EXPLORER_POLICIES.into(),
        value: "SettingsPageVisibility".into(),
    }
}

// ------------------------------------------------------------------ network

pub const TCPIP_INTERFACES: &str = r"SYSTEM\CurrentControlSet\Services\Tcpip\Parameters\Interfaces";
pub const TCPIP6_INTERFACES: &str =
    r"SYSTEM\CurrentControlSet\Services\Tcpip6\Parameters\Interfaces";

/// The value holding the DNS servers typed for an adapter (empty = from DHCP).
pub fn dns_target(guid: &str, v6: bool) -> RegTarget {
    RegTarget {
        hive: Hive::LocalMachine,
        key: format!(
            r"{}\{guid}",
            if v6 {
                TCPIP6_INTERFACES
            } else {
                TCPIP_INTERFACES
            }
        ),
        value: "NameServer".into(),
    }
}

/// `(guid, v6)` when `t` is an adapter's `NameServer`.
pub fn dns_of(t: &RegTarget) -> Option<(String, bool)> {
    if t.hive != Hive::LocalMachine || !t.value.eq_ignore_ascii_case("NameServer") {
        return None;
    }
    for (base, v6) in [(TCPIP_INTERFACES, false), (TCPIP6_INTERFACES, true)] {
        if let Some(guid) = strip_prefix_ci(&t.key, base).and_then(|r| r.strip_prefix('\\'))
            && is_guid(guid)
        {
            return Some((guid.to_string(), v6));
        }
    }
    None
}

/// The addresses in a `NameServer` value (comma or space separated); `None` when one is not
/// an address of the family, or there are more than four. Empty = automatic.
pub fn dns_list(s: &str, v6: bool) -> Option<Vec<std::net::IpAddr>> {
    let list: Vec<std::net::IpAddr> = s
        .split([',', ' '])
        .filter(|p| !p.is_empty())
        .map(|p| p.parse().ok())
        .collect::<Option<_>>()?;
    (list.len() <= 4 && list.iter().all(|a| a.is_ipv6() == v6)).then_some(list)
}

/// A host name as HOSTS holds it: lower case, dot-separated labels of letters, digits,
/// `-` and `_`, at most 253 characters.
pub fn valid_host(h: &str) -> bool {
    (1..=253).contains(&h.len())
        && h.split('.').all(|l| {
            (1..=63).contains(&l.len())
                && !l.starts_with('-')
                && !l.ends_with('-')
                && l.bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'_')
        })
        && h.parse::<std::net::IpAddr>().is_err()
}

/// A HOSTS entry's data: an address, with `#` in front when the line is commented out.
/// Returns (address, active).
pub fn hosts_address(s: &str) -> Option<(std::net::IpAddr, bool)> {
    let (addr, active) = match s.strip_prefix('#') {
        Some(rest) => (rest, false),
        None => (s, true),
    };
    addr.parse().ok().map(|a| (a, active))
}

// ------------------------------------------------------------------ startup approvals

/// Absent or an even first byte means the program starts with Windows.
pub fn startup_enabled(d: Option<&RegData>) -> bool {
    match d {
        Some(RegData::Binary(b)) => b.first().is_none_or(|x| x & 1 == 0),
        _ => true,
    }
}

/// The value Task Manager writes: 02 = on; 03 + the time it was turned off.
pub fn startup_flag(enabled: bool, filetime: u64) -> RegData {
    let mut b = vec![0u8; 12];
    if enabled {
        b[0] = 2;
    } else {
        b[0] = 3;
        b[4..12].copy_from_slice(&filetime.to_le_bytes());
    }
    RegData::Binary(b)
}

// ------------------------------------------------------------------ service start types

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StartMode {
    Auto,
    Delayed,
    Manual,
    Disabled,
    /// Boot or system start (drivers): shown, never offered.
    Other,
}

impl StartMode {
    pub fn from_values(start: Option<&RegData>, delayed: Option<&RegData>) -> Self {
        match start {
            Some(RegData::Dword(2)) if matches!(delayed, Some(RegData::Dword(1))) => Self::Delayed,
            Some(RegData::Dword(2)) => Self::Auto,
            Some(RegData::Dword(3)) => Self::Manual,
            Some(RegData::Dword(4)) => Self::Disabled,
            _ => Self::Other,
        }
    }

    pub fn index(self) -> i32 {
        match self {
            Self::Auto => 0,
            Self::Delayed => 1,
            Self::Manual => 2,
            Self::Disabled => 3,
            Self::Other => -1,
        }
    }

    pub fn from_index(i: i32) -> Option<Self> {
        Some(match i {
            0 => Self::Auto,
            1 => Self::Delayed,
            2 => Self::Manual,
            3 => Self::Disabled,
            _ => return None,
        })
    }
}

pub fn service_targets(name: &str) -> (RegTarget, RegTarget) {
    let key = format!(r"{SERVICES}\{name}");
    (
        RegTarget {
            hive: Hive::LocalMachine,
            key: key.clone(),
            value: "Start".into(),
        },
        RegTarget {
            hive: Hive::LocalMachine,
            key,
            value: "DelayedAutostart".into(),
        },
    )
}

/// Changes that move a service to `want`, given its current values. `tag` names the change in the journal.
pub fn service_changes(
    name: &str,
    tag: &str,
    start: Option<RegData>,
    delayed: Option<RegData>,
    want: StartMode,
) -> Vec<Change> {
    let (st, dt) = service_targets(name);
    let mut out = Vec::new();
    let want_start = match want {
        StartMode::Auto | StartMode::Delayed => 2,
        StartMode::Manual => 3,
        StartMode::Disabled => 4,
        StartMode::Other => return out,
    };
    // The delayed flag only matters for automatic start; set it first so the service
    // is never briefly "automatic, not delayed" on the way to "delayed".
    let want_delayed = match want {
        StartMode::Delayed => Some(RegData::Dword(1)),
        StartMode::Auto if matches!(delayed, Some(RegData::Dword(1))) => Some(RegData::Dword(0)),
        _ => None,
    };
    if let Some(d) = want_delayed
        && delayed.as_ref() != Some(&d)
    {
        out.push(Change {
            tweak: tag.into(),
            target: dt,
            before: delayed,
            after: Some(d),
        });
    }
    if start != Some(RegData::Dword(want_start)) {
        out.push(Change {
            tweak: tag.into(),
            target: st,
            before: start,
            after: Some(RegData::Dword(want_start)),
        });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn classifies_and_checks() {
        let a = StartupSource::MachineRun32.approval("Steam");
        assert_eq!(classify(&a), Some(Managed::StartupApproval));
        assert!(check(&a, Some(&startup_flag(false, 7))).is_ok());
        assert!(check(&a, None).is_ok());
        assert!(check(&a, Some(&RegData::Dword(3))).is_err());
        let bad = RegTarget::parse(
            r"HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Other",
            "x",
        )
        .unwrap();
        assert!(check(&bad, None).is_err());
        let run =
            RegTarget::parse(r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run", "x").unwrap();
        assert!(
            check(&run, None).is_err(),
            "the program's own entry is never touched"
        );

        let (st, dt) = service_targets("SysMain");
        assert_eq!(classify(&st), Some(Managed::ServiceStart("SysMain".into())));
        assert!(check(&st, Some(&RegData::Dword(4))).is_ok());
        assert!(
            check(&st, Some(&RegData::Dword(1))).is_err(),
            "never boot/system start"
        );
        assert!(check(&st, None).is_err());
        assert!(check(&dt, None).is_ok());
        let (core, _) = service_targets("rpcss");
        assert!(
            check(&core, Some(&RegData::Dword(4))).is_err(),
            "protected, any case"
        );
        let nested = RegTarget::parse(
            r"HKLM\SYSTEM\CurrentControlSet\Services\X\Parameters",
            "Start",
        )
        .unwrap();
        assert_eq!(classify(&nested), None);
        let user = RegTarget::parse(r"HKCU\SYSTEM\CurrentControlSet\Services\X", "Start").unwrap();
        assert_eq!(classify(&user), None);
    }

    #[test]
    fn tasks() {
        let t = task_target(r"\Vendor\Updater");
        assert_eq!(
            classify(&t),
            Some(Managed::TaskEnabled(r"\Vendor\Updater".into()))
        );
        assert!(check(&t, Some(&RegData::Dword(0))).is_ok());
        assert!(check(&t, Some(&RegData::Dword(2))).is_err());
        assert!(check(&t, None).is_err(), "a task is never deleted");
        let def =
            task_target(r"\Microsoft\Windows\Windows Defender\Windows Defender Scheduled Scan");
        assert!(check(&def, Some(&RegData::Dword(0))).is_err());
        assert!(is_protected_task(
            r"\microsoft\windows\bitlocker\BitLocker MDM policy Refresh"
        ));
        assert!(
            classify(&RegTarget {
                hive: Hive::Task,
                key: "no-leading-slash".into(),
                value: "Enabled".into()
            })
            .is_none()
        );
        assert!(t.needs_admin());
    }

    #[test]
    fn menu_entries() {
        let v = menu_verb_target(Hive::LocalMachine, r"Directory\Background", "VSCode");
        assert_eq!(classify(&v), Some(Managed::MenuVerb("VSCode".into())));
        assert!(check(&v, Some(&RegData::Sz(String::new()))).is_ok());
        assert!(check(&v, None).is_ok());
        assert!(check(&v, Some(&RegData::Dword(1))).is_err());
        assert_eq!(
            menu_verb_of(r"software\classes\directory\background\shell\x"),
            Some((r"Directory\Background", "x".into()))
        );
        assert_eq!(
            menu_verb_of(r"Software\Classes\*\shell\7-Zip"),
            Some(("*", "7-Zip".into()))
        );
        assert_eq!(
            menu_verb_of(r"Software\Classes\Directory\shell\x\command"),
            None,
            "only the verb key"
        );
        assert_eq!(
            menu_verb_of(r"Software\Classes\txtfile\shell\open"),
            None,
            "only the shared locations"
        );
        let open = menu_verb_target(Hive::CurrentUser, "Directory", "Open");
        assert!(check(&open, Some(&RegData::Sz(String::new()))).is_err());
        assert!(
            check(&open, None).is_ok(),
            "showing it again is always allowed"
        );
        let other = RegTarget {
            value: "Icon".into(),
            ..v.clone()
        };
        assert_eq!(classify(&other), None);

        let b = menu_block_target(Hive::LocalMachine, "{23170F69-40C1-278A-1000-000100020000}");
        assert_eq!(
            classify(&b),
            Some(Managed::MenuBlock(
                "{23170F69-40C1-278A-1000-000100020000}".into()
            ))
        );
        assert!(check(&b, Some(&RegData::Sz("7-Zip".into()))).is_ok());
        assert!(check(&b, Some(&RegData::Dword(0))).is_err());
        let new = menu_block_target(Hive::LocalMachine, "{d969a300-e7ff-11d0-a93b-00a0c91e6bf6}");
        assert!(
            check(&new, Some(&RegData::Sz(String::new()))).is_err(),
            "New stays"
        );
        assert_eq!(
            classify(&menu_block_target(Hive::LocalMachine, "not-a-guid")),
            None
        );
        assert!(is_guid("{23170F69-40C1-278A-1000-000100020000}"));
        assert!(!is_guid("{23170F69-40C1-278A-1000-00010002000}}"));
    }

    #[test]
    fn shell_folders() {
        let programs = ShellFolder::UserPrograms.path().unwrap();
        let f = |key: &str, name: &str| RegTarget {
            hive: Hive::File,
            key: key.into(),
            value: name.into(),
        };
        assert_eq!(
            classify(&f(&programs, "App.lnk")),
            Some(Managed::Shortcut(ShellFolder::UserPrograms))
        );
        assert_eq!(
            classify(&f(&format!(r"{programs}\Vendor"), "App.url")),
            Some(Managed::Shortcut(ShellFolder::UserPrograms))
        );
        assert_eq!(
            classify(&f(&programs.to_uppercase(), "a.LNK")),
            Some(Managed::Shortcut(ShellFolder::UserPrograms)),
            "any case"
        );
        assert_eq!(classify(&f(&programs, "evil.exe")), None, "shortcuts only");
        assert_eq!(classify(&f(&programs, r"..\x.lnk")), None);
        assert_eq!(
            classify(&f(&format!(r"{programs}\..\.."), "x.lnk")),
            None,
            "never outside the folder"
        );
        assert_eq!(
            classify(&f(&format!(r"{programs}x"), "x.lnk")),
            None,
            "a sibling folder is not inside"
        );
        let winx = ShellFolder::WinX.path().unwrap();
        assert_eq!(
            classify(&f(&format!(r"{winx}\Group2"), "1 - Run.lnk")),
            Some(Managed::Shortcut(ShellFolder::WinX))
        );
        assert_eq!(
            classify(&f(&winx, "1 - Run.lnk")),
            None,
            "only inside a group"
        );
        let hidden = ShellFolder::Hidden.path().unwrap();
        assert_eq!(
            classify(&f(&format!(r"{hidden}\winx\Group3"), "x.lnk")),
            Some(Managed::Shortcut(ShellFolder::Hidden))
        );
        assert_eq!(
            classify(&f(&format!(r"{hidden}\sendto"), "Mail Recipient.MAPIMail")),
            Some(Managed::Shortcut(ShellFolder::Hidden))
        );
        assert_eq!(classify(&f(&hidden, "x.lnk")), None);
        let common = f(&ShellFolder::CommonPrograms.path().unwrap(), "App.lnk");
        assert!(common.needs_admin());
        assert!(check(&common, Some(&RegData::Binary(vec![0x4c, 0, 0, 0]))).is_ok());
        assert!(
            check(
                &common,
                Some(&RegData::Binary(vec![0; MAX_SHORTCUT_BYTES + 1]))
            )
            .is_err()
        );
        assert!(check(&common, Some(&RegData::Sz("x".into()))).is_err());
        assert!(check(&common, None).is_ok());
    }

    #[test]
    fn new_menu_and_run_commands() {
        let t = |key: &str, v: &str| RegTarget {
            hive: Hive::LocalMachine,
            key: key.into(),
            value: v.into(),
        };
        let txt = t(r"Software\Classes\.txt\ShellNew", "NullFile");
        assert_eq!(classify(&txt), Some(Managed::ShellNew(".txt".into())));
        assert_eq!(
            classify(&t(
                r"Software\Classes\.zip\CompressedFolder\ShellNew",
                "RwmHidden.Data"
            )),
            Some(Managed::ShellNew(".zip".into()))
        );
        assert_eq!(
            classify(&t(r"Software\Classes\.txt\ShellNew", "ItemName")),
            None,
            "only makers"
        );
        assert_eq!(
            classify(&t(r"Software\Classes\txtfile\ShellNew", "NullFile")),
            None,
            "only under a file type"
        );
        assert!(check(&txt, None).is_ok());
        let link = t(r"Software\Classes\.lnk\ShellNew", "Handler");
        assert!(check(&link, None).is_err(), "New shortcut stays");
        assert!(
            check(&link, Some(&RegData::Sz("{x}".into()))).is_ok(),
            "putting it back is fine"
        );
        assert!(
            check(
                &t(r"Software\Classes\Folder\ShellNew", "RwmHidden.Directory"),
                Some(&RegData::Sz(String::new()))
            )
            .is_err()
        );
        assert_eq!(shellnew_twin("Data").as_deref(), Some("RwmHidden.Data"));
        assert_eq!(
            shellnew_twin("rwmhidden.nullfile").as_deref(),
            Some("NullFile")
        );

        let run = app_path_target(Hive::CurrentUser, "np.exe", "");
        assert_eq!(classify(&run), Some(Managed::AppPath("np.exe".into())));
        assert!(check(&run, Some(&RegData::Sz(r"C:\x\np.exe".into()))).is_ok());
        assert!(check(&run, Some(&RegData::Dword(1))).is_err());
        assert_eq!(
            classify(&app_path_target(Hive::CurrentUser, "np.exe", "DropTarget")),
            None
        );
        assert_eq!(classify(&t(&format!(r"{APP_PATHS}\a\b"), "")), None);
    }

    #[test]
    fn network_settings() {
        let guid = "{E1992A07-9E58-4D79-A3D1-663E173B9921}";
        let v4 = dns_target(guid, false);
        assert_eq!(classify(&v4), Some(Managed::Dns(guid.into(), false)));
        assert_eq!(
            classify(&dns_target(guid, true)),
            Some(Managed::Dns(guid.into(), true))
        );
        let sz = |s: &str| Some(RegData::Sz(s.into()));
        assert!(check(&v4, sz("1.1.1.1,1.0.0.1").as_ref()).is_ok());
        assert!(check(&v4, sz("").as_ref()).is_ok(), "empty = automatic");
        assert!(
            check(&v4, sz("2606:4700:4700::1111").as_ref()).is_err(),
            "IPv6 in the IPv4 list"
        );
        assert!(check(&v4, sz("1.1.1.1;evil").as_ref()).is_err());
        assert!(
            check(&v4, sz("1.1.1.1,1.1.1.2,1.1.1.3,1.1.1.4,1.1.1.5").as_ref()).is_err(),
            "four at most"
        );
        let other = RegTarget {
            value: "DhcpNameServer".into(),
            ..v4.clone()
        };
        assert_eq!(classify(&other), None, "only the typed servers");

        let host = |h: &str| RegTarget {
            hive: Hive::Hosts,
            key: String::new(),
            value: h.into(),
        };
        assert_eq!(
            classify(&host("ads.example.com")),
            Some(Managed::Hosts("ads.example.com".into()))
        );
        assert_eq!(
            classify(&host("Ads.Example.com")),
            None,
            "stored lower case"
        );
        assert_eq!(classify(&host("bad name")), None);
        assert_eq!(classify(&host("1.2.3.4")), None, "an address is not a name");
        assert!(check(&host("ads.example.com"), sz("0.0.0.0").as_ref()).is_ok());
        assert!(check(&host("ads.example.com"), sz("#0.0.0.0").as_ref()).is_ok());
        assert!(check(&host("ads.example.com"), sz("nowhere").as_ref()).is_err());
        assert!(check(&host("localhost"), sz("0.0.0.0").as_ref()).is_err());
        assert!(check(&host("localhost"), None).is_ok());

        let wifi = RegTarget {
            hive: Hive::Wifi,
            key: guid.into(),
            value: "Home".into(),
        };
        assert_eq!(classify(&wifi), Some(Managed::Wifi("Home".into())));
        assert!(check(&wifi, None).is_ok());
        assert!(
            check(
                &wifi,
                sz("<WLANProfile><name>Home</name></WLANProfile>").as_ref()
            )
            .is_ok()
        );
        assert!(check(&wifi, sz("rm -rf").as_ref()).is_err());
        assert_eq!(
            classify(&RegTarget {
                key: "Wi-Fi".into(),
                ..wifi
            }),
            None
        );
    }

    #[test]
    fn protection() {
        let b = block_target("Game.exe");
        assert_eq!(b.key.rsplit('\\').next(), Some("game.exe"));
        assert_eq!(classify(&b), Some(Managed::Block("game.exe".into())));
        let handler = Some(RegData::Sz(blocker_command(r"C:\Tools\rwm.exe")));
        assert!(check(&b, handler.as_ref()).is_ok());
        assert!(check(&b, None).is_ok());
        assert!(
            check(&b, Some(&RegData::Sz(r"C:\evil.exe".into()))).is_err(),
            "only the blocked handler"
        );
        assert!(
            check(
                &b,
                Some(&RegData::Sz("\"C:\\x.exe\" --blocked & calc".into()))
            )
            .is_err()
        );
        assert!(check(&block_target("explorer.exe"), handler.as_ref()).is_err());
        assert!(
            check(&block_target("RWM.EXE"), handler.as_ref()).is_err(),
            "the app can always lift a block"
        );
        assert!(check(&block_target("explorer.exe"), None).is_ok());
        assert_eq!(
            classify(&RegTarget {
                value: "GlobalFlag".into(),
                ..b.clone()
            }),
            None
        );
        assert_eq!(
            classify(&RegTarget {
                key: format!(r"{IFEO}\a\b.exe"),
                ..b.clone()
            }),
            None
        );
        assert!(!valid_program_name("notes.txt"));
        assert!(!valid_program_name(r"..\x.exe"));
        assert_eq!(
            blocker_path(&blocker_command(r"D:\a b\rwm.exe")),
            Some(r"D:\a b\rwm.exe")
        );

        let p = settings_pages_target();
        assert_eq!(classify(&p), Some(Managed::SettingsPages));
        assert!(check(&p, Some(&RegData::Sz("hide:about;windowsupdate".into()))).is_ok());
        assert!(check(&p, Some(&RegData::Sz("showonly:about".into()))).is_err());
        assert!(check(&p, Some(&RegData::Sz("hide:about&x".into()))).is_err());
        assert!(check(&p, None).is_ok());
        assert_eq!(
            settings_hidden("Hide: About ;;network-wifi"),
            Some(vec!["about".into(), "network-wifi".into()])
        );
        assert!(p.needs_admin() && b.needs_admin());
    }

    #[test]
    fn devices_turn_on_and_off_by_instance_id() {
        let id = r"PCI\VEN_8086&DEV_A0F0&SUBSYS_00748086&REV_20\3&11583659&0&A3";
        let t = device_enabled_target(id);
        assert_eq!(classify(&t), Some(Managed::DeviceEnabled(id.into())));
        assert!(t.needs_admin());
        assert!(check(&t, Some(&RegData::Dword(1))).is_ok());
        assert!(check(&t, Some(&RegData::Dword(0))).is_ok());
        assert!(check(&t, Some(&RegData::Dword(2))).is_err());
        assert!(check(&t, None).is_err());
        for bad in ["", "PCI", r"PCI\", r"PCI\..\x", "PCI\\a\nb", "PCI/a", &format!("PCI\\{}", "a".repeat(200))] {
            assert!(classify(&device_enabled_target(bad)).is_none(), "{bad:?}");
        }
        assert!(classify(&RegTarget { value: "Other".into(), ..t.clone() }).is_none());
        assert_eq!(t.to_string(), format!("Device {id} → enabled"));
    }

    #[test]
    fn running_services_and_power_plans() {
        let t = service_running_target("SysMain");
        assert_eq!(
            classify(&t),
            Some(Managed::ServiceRunning("SysMain".into()))
        );
        assert!(t.needs_admin());
        assert!(check(&t, Some(&RegData::Dword(0))).is_ok());
        assert!(check(&t, Some(&RegData::Dword(2))).is_err());
        assert!(check(&t, None).is_err());
        assert!(
            check(&service_running_target("RpcSs"), Some(&RegData::Dword(0))).is_err(),
            "protected"
        );
        assert!(classify(&service_running_target(r"..\x")).is_none());
        assert!(
            classify(&RegTarget {
                value: "Start".into(),
                ..t.clone()
            })
            .is_none()
        );

        let p = power_scheme_target();
        assert_eq!(classify(&p), Some(Managed::PowerScheme));
        assert!(!p.needs_admin());
        assert!(
            check(
                &p,
                Some(&RegData::Sz("8c5e7fda-e8bf-4a96-9a85-a6e23a8c635c".into()))
            )
            .is_ok()
        );
        assert!(
            check(
                &p,
                Some(&RegData::Sz(
                    "{8C5E7FDA-E8BF-4A96-9A85-A6E23A8C635C}".into()
                ))
            )
            .is_ok()
        );
        assert!(check(&p, Some(&RegData::Sz("high".into()))).is_err());
        assert!(check(&p, None).is_err());
    }

    #[test]
    fn startup_flags() {
        assert!(startup_enabled(None));
        assert!(startup_enabled(Some(&startup_flag(true, 0))));
        assert!(!startup_enabled(Some(&startup_flag(false, 99))));
        assert!(startup_enabled(Some(&RegData::Binary(vec![
            6, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ]))));
    }

    #[test]
    fn service_mode_changes() {
        let d = |v| Some(RegData::Dword(v));
        assert_eq!(
            StartMode::from_values(d(2).as_ref(), d(1).as_ref()),
            StartMode::Delayed
        );
        assert_eq!(StartMode::from_values(d(2).as_ref(), None), StartMode::Auto);
        assert_eq!(
            StartMode::from_values(d(1).as_ref(), None),
            StartMode::Other
        );
        // auto → delayed: only the flag
        let c = service_changes("S", "t", d(2), None, StartMode::Delayed);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].target.value, "DelayedAutostart");
        // delayed → disabled: only Start (the flag is irrelevant and kept for undo symmetry)
        let c = service_changes("S", "t", d(2), d(1), StartMode::Disabled);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].after, d(4));
        // delayed → auto clears the flag
        let c = service_changes("S", "t", d(2), d(1), StartMode::Auto);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].after, d(0));
        // manual → delayed: flag then start
        let c = service_changes("S", "t", d(3), None, StartMode::Delayed);
        assert_eq!(
            c.iter()
                .map(|c| c.target.value.as_str())
                .collect::<Vec<_>>(),
            ["DelayedAutostart", "Start"]
        );
        assert!(service_changes("S", "t", d(3), None, StartMode::Manual).is_empty());
    }
}
