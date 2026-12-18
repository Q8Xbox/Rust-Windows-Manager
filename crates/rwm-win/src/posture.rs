//! Read-only probes for the Security check: what Windows Security Center reports (it also knows
//! third-party antivirus and firewall products), and a few states it does not cover. Nothing here
//! changes anything, and every probe needs only standard user rights.

use crate::registry;
use rwm_core::{RegData, RegTarget};

/// What Windows Security Center says about one kind of protection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Health {
    Good,
    /// Turned off, out of date, or set to its weakest level.
    Poor,
    /// Paused for a while by the user.
    Snoozed,
    /// Nothing is registered for it (for antivirus: no product at all, or none turned on).
    NotMonitored,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Provider {
    Antivirus,
    Firewall,
    AutoUpdate,
    UserAccountControl,
}

/// One antivirus product Security Center knows about, whatever its state.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Product {
    pub name: String,
    pub on: bool,
    pub up_to_date: bool,
}

/// Everything the check reads, at once.
#[derive(Debug, Clone, Default)]
pub struct Probe {
    pub antivirus: Option<Health>,
    /// Registered antivirus products. A product that was uninstalled badly can stay here, turned off.
    pub antivirus_products: Vec<Product>,
    pub firewall: Option<Health>,
    pub auto_update: Option<Health>,
    pub uac: Option<Health>,
    /// "Check apps and files" in Windows Security: "Off", "Warn", "RequireAdmin" (None: not set).
    pub smartscreen_apps: Option<String>,
    /// None: the machine starts in legacy BIOS mode, where Secure Boot does not exist.
    pub secure_boot: Option<bool>,
    /// Memory integrity (hypervisor-protected code integrity).
    pub memory_integrity: bool,
    /// The built-in Guest account is enabled. None: could not be read.
    pub guest_enabled: Option<bool>,
    /// The SMB 1.0 client is installed and can start.
    pub smb1_installed: bool,
    /// WDigest keeps sign-in passwords in memory in a readable form.
    pub wdigest_plaintext: bool,
}

pub fn probe() -> Probe {
    Probe {
        antivirus: provider_health(Provider::Antivirus),
        antivirus_products: antivirus_products(),
        firewall: provider_health(Provider::Firewall),
        auto_update: provider_health(Provider::AutoUpdate),
        uac: provider_health(Provider::UserAccountControl),
        smartscreen_apps: match value(
            r"HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Explorer",
            "SmartScreenEnabled",
        ) {
            Some(RegData::Sz(s)) => Some(s),
            _ => None,
        },
        secure_boot: dword(
            r"HKLM\SYSTEM\CurrentControlSet\Control\SecureBoot\State",
            "UEFISecureBootEnabled",
        )
        .map(|v| v == 1),
        memory_integrity: dword(
            r"HKLM\SYSTEM\CurrentControlSet\Control\DeviceGuard\Scenarios\HypervisorEnforcedCodeIntegrity",
            "Enabled",
        ) == Some(1),
        guest_enabled: guest_enabled(),
        // removed with the optional feature; present and not disabled means it can load
        smb1_installed: dword(r"HKLM\SYSTEM\CurrentControlSet\Services\mrxsmb10", "Start")
            .is_some_and(|s| s != 4),
        wdigest_plaintext: dword(
            r"HKLM\SYSTEM\CurrentControlSet\Control\SecurityProviders\WDigest",
            "UseLogonCredential",
        ) == Some(1),
    }
}

fn value(key: &str, name: &str) -> Option<RegData> {
    registry::read(&RegTarget::parse(key, name).ok()?)
        .ok()
        .flatten()
}

fn dword(key: &str, name: &str) -> Option<u32> {
    match value(key, name) {
        Some(RegData::Dword(v)) => Some(v),
        _ => None,
    }
}

/// Security Center's verdict. None when it cannot be asked (the service is stopped, or a
/// Windows edition without it, such as Server).
pub fn provider_health(p: Provider) -> Option<Health> {
    use windows::Win32::System::SecurityCenter::*;
    let which = match p {
        Provider::Antivirus => WSC_SECURITY_PROVIDER_ANTIVIRUS,
        Provider::Firewall => WSC_SECURITY_PROVIDER_FIREWALL,
        Provider::AutoUpdate => WSC_SECURITY_PROVIDER_AUTOUPDATE_SETTINGS,
        Provider::UserAccountControl => WSC_SECURITY_PROVIDER_USER_ACCOUNT_CONTROL,
    };
    // wscapi.dll loads on first use, and not every edition has it
    if !crate::system_dll("wscapi.dll") {
        return None;
    }
    let mut health = WSC_SECURITY_PROVIDER_HEALTH::default();
    unsafe { WscGetSecurityProviderHealth(which.0 as u32, &mut health) }.ok()?;
    Some(match health {
        WSC_SECURITY_PROVIDER_HEALTH_GOOD => Health::Good,
        WSC_SECURITY_PROVIDER_HEALTH_SNOOZE => Health::Snoozed,
        WSC_SECURITY_PROVIDER_HEALTH_NOTMONITORED => Health::NotMonitored,
        _ => Health::Poor,
    })
}

/// The antivirus products Security Center lists (empty when it cannot be asked).
pub fn antivirus_products() -> Vec<Product> {
    use windows::Win32::System::Com::*;
    use windows::Win32::System::SecurityCenter::*;
    let _ = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
    let list = || -> windows::core::Result<Vec<Product>> {
        let list: IWSCProductList =
            unsafe { CoCreateInstance(&WSCProductList, None, CLSCTX_INPROC_SERVER)? };
        unsafe { list.Initialize(WSC_SECURITY_PROVIDER_ANTIVIRUS)? };
        let n = unsafe { list.Count()? }.max(0) as u32;
        let mut out = Vec::new();
        for i in 0..n {
            let p = unsafe { list.get_Item(i)? };
            out.push(Product {
                name: String::from_utf16_lossy(&unsafe { p.ProductName()? }),
                on: unsafe { p.ProductState()? } == WSC_SECURITY_PRODUCT_STATE_ON,
                up_to_date: unsafe { p.SignatureStatus()? } == WSC_SECURITY_PRODUCT_UP_TO_DATE,
            });
        }
        Ok(out)
    };
    list().unwrap_or_default()
}

/// The built-in Guest account (relative ID 501, whatever its name in this language).
fn guest_enabled() -> Option<bool> {
    use windows::Win32::NetworkManagement::NetManagement::*;
    use windows::core::PCWSTR;
    const GUEST_RID: u32 = 501;
    let mut buf: *mut u8 = std::ptr::null_mut();
    let (mut read, mut total) = (0u32, 0u32);
    let status = unsafe {
        NetUserEnum(
            PCWSTR::null(),
            3,
            FILTER_NORMAL_ACCOUNT,
            &mut buf,
            u32::MAX,
            &mut read,
            &mut total,
            None,
        )
    };
    if status != 0 || buf.is_null() {
        if !buf.is_null() {
            unsafe { NetApiBufferFree(Some(buf as *const _)) };
        }
        return None;
    }
    let users = unsafe { std::slice::from_raw_parts(buf as *const USER_INFO_3, read as usize) };
    let found = users
        .iter()
        .find(|u| u.usri3_user_id == GUEST_RID)
        .map(|u| u.usri3_flags.0 & UF_ACCOUNTDISABLE.0 == 0);
    unsafe { NetApiBufferFree(Some(buf as *const _)) };
    // no Guest account at all counts as not enabled
    Some(found.unwrap_or(false))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn probes_without_changing_anything() {
        let p = probe();
        // the account list is always readable
        assert!(p.guest_enabled.is_some());
        eprintln!("{p:?}");
    }
}
