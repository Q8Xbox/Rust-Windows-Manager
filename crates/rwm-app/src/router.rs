//! Executes registry operations for the engine: reads and HKCU writes run locally,
//! HKLM writes go to the elevated broker, which is started (one UAC prompt) on first need.

use rwm_core::ipc::{PROTOCOL_VERSION, Request, Response, read_frame, write_frame};
use rwm_core::junk::{CleanReport, Junk, JunkSize, StoreReport};
use rwm_core::{RegData, RegTarget};
use rwm_tweaks::Executor;
use rwm_win::pipe::{PipeServer, random_name};
use rwm_win::process::{LaunchError, ProcessHandle, is_elevated, launch};
use std::fs::File;
use std::time::Duration;

pub struct Broker {
    conn: File,
    _proc: ProcessHandle,
}

impl Broker {
    pub fn start(elevate: bool, extra_args: &str) -> Result<Self, String> {
        let exe = std::env::current_exe().map_err(|e| e.to_string())?;
        let name = random_name();
        let server = PipeServer::create(&name).map_err(|e| format!("could not create the pipe: {e}"))?;
        let args = format!("--broker --pipe {name} --parent {} {extra_args}", std::process::id());
        let proc = launch(&exe, &args, elevate).map_err(|e| match e {
            LaunchError::Cancelled => l!("تم رفض إذن المسؤول، فلم يُطبَّق شيء.", "Administrator permission was refused, so nothing was applied.").to_string(),
            LaunchError::Other(e) => format!("could not start the helper: {e}"),
        })?;
        let mut conn = server.accept(&proc, Duration::from_secs(30)).map_err(|e| e.to_string())?;
        write_frame(&mut conn, &Request::Hello { version: PROTOCOL_VERSION }).map_err(|e| e.to_string())?;
        match read_frame(&mut conn).map_err(|e| e.to_string())? {
            Response::Hello { version, elevated } if version == PROTOCOL_VERSION => {
                if elevate && !elevated {
                    return Err("the helper started without administrator rights".into());
                }
                Ok(Self { conn, _proc: proc })
            }
            other => Err(format!("unexpected helper reply: {other:?}")),
        }
    }

    pub fn write(&mut self, t: &RegTarget, data: Option<&RegData>) -> Result<Option<RegData>, String> {
        write_frame(&mut self.conn, &Request::Write { target: t.clone(), data: data.cloned() }).map_err(|e| e.to_string())?;
        match read_frame(&mut self.conn).map_err(|e| e.to_string())? {
            Response::Written { before } => Ok(before),
            Response::Denied { reason } => Err(format!("refused by the helper: {reason}")),
            Response::Failed { message } => Err(message),
            other => Err(format!("unexpected helper reply: {other:?}")),
        }
    }

    /// A request answered by `Progress` frames, then one final reply.
    fn ask_with_progress(&mut self, req: &Request, progress: &mut dyn FnMut(u8)) -> Result<Response, String> {
        write_frame(&mut self.conn, req).map_err(|e| e.to_string())?;
        loop {
            match read_frame(&mut self.conn).map_err(|e| e.to_string())? {
                Response::Progress { percent } => progress(percent),
                Response::Denied { reason } => return Err(format!("refused by the helper: {reason}")),
                Response::Failed { message } => return Err(message),
                r => return Ok(r),
            }
        }
    }

    fn ask(&mut self, req: &Request) -> Result<Response, String> {
        write_frame(&mut self.conn, req).map_err(|e| e.to_string())?;
        match read_frame(&mut self.conn).map_err(|e| e.to_string())? {
            Response::Denied { reason } => Err(format!("refused by the helper: {reason}")),
            Response::Failed { message } => Err(message),
            r => Ok(r),
        }
    }
}

impl Drop for Broker {
    fn drop(&mut self) {
        let _ = write_frame(&mut self.conn, &Request::Bye);
    }
}

pub struct Router {
    broker: Option<Broker>,
    /// Route every write through the broker (self-test).
    force_broker: bool,
    elevate: bool,
    extra_args: String,
}

impl Router {
    pub fn new() -> Self {
        Self { broker: None, force_broker: false, elevate: true, extra_args: String::new() }
    }

    /// Unelevated broker that may only touch the HKCU test key.
    pub fn for_selftest() -> Self {
        Self { broker: None, force_broker: true, elevate: false, extra_args: "--allow-test-key".into() }
    }

    pub fn broker_running(&self) -> bool {
        self.broker.is_some()
    }

    fn broker(&mut self) -> Result<&mut Broker, String> {
        if self.broker.is_none() {
            self.broker = Some(Broker::start(self.elevate, &self.extra_args)?);
        }
        Ok(self.broker.as_mut().unwrap())
    }
}

impl Router {
    /// Sizes of machine-wide junk, when that needs no new permission prompt
    /// (already elevated, or the helper is running). `None` otherwise.
    pub fn measure_machine(&mut self, kinds: &[Junk]) -> Option<Vec<(Junk, JunkSize)>> {
        if kinds.is_empty() {
            return Some(Vec::new());
        }
        if is_elevated() {
            return Some(kinds.iter().map(|&k| (k, rwm_win::clean::measure(k))).collect());
        }
        let b = self.broker.as_mut()?;
        match b.ask(&Request::Measure { kinds: kinds.to_vec() }) {
            Ok(Response::Measured { sizes }) => Some(sizes),
            _ => None,
        }
    }

    /// Clean the given categories: this user's here, machine-wide ones through the
    /// elevated helper (one permission prompt) unless already elevated.
    pub fn clean(&mut self, kinds: &[Junk]) -> Result<CleanReport, String> {
        let mut report = CleanReport::default();
        let (machine, user): (Vec<Junk>, Vec<Junk>) = kinds.iter().partition(|k| k.for_all_users());
        for k in user {
            report.add(&rwm_win::clean::clean(k));
        }
        if machine.is_empty() {
            return Ok(report);
        }
        if is_elevated() && !self.force_broker {
            for k in machine {
                report.add(&rwm_win::clean::clean(k));
            }
            return Ok(report);
        }
        match self.broker()?.ask(&Request::Clean { kinds: machine }) {
            Ok(Response::Cleaned { report: r }) => {
                report.add(&r);
                Ok(report)
            }
            Ok(other) => Err(format!("unexpected helper reply: {other:?}")),
            Err(e) => {
                self.broker = None;
                Err(e)
            }
        }
    }
}

impl Router {
    /// Analyze the component store (after cleaning it when `cleanup`). DISM needs
    /// administrator rights, so this goes through the helper unless already elevated.
    pub fn component_store(&mut self, cleanup: bool) -> Result<StoreReport, String> {
        if is_elevated() && !self.force_broker {
            if cleanup {
                rwm_win::winsxs::cleanup().map_err(|e| e.to_string())?;
            }
            return rwm_win::winsxs::analyze().map_err(|e| e.to_string());
        }
        match self.broker()?.ask(&Request::ComponentStore { cleanup }) {
            Ok(Response::ComponentStore { report }) => Ok(report),
            Ok(other) => Err(format!("unexpected helper reply: {other:?}")),
            Err(e) => Err(e),
        }
    }
}

impl Router {
    /// Run a repair: here when it needs no administrator rights (or the app has them),
    /// else in the helper, which streams its progress back.
    pub fn repair(&mut self, repair: rwm_core::repair::Repair, progress: &mut dyn FnMut(u8)) -> Result<rwm_core::repair::RepairOutcome, String> {
        if !repair.needs_admin() || (is_elevated() && !self.force_broker) {
            return rwm_win::repair::run(repair, progress).map_err(|e| e.to_string());
        }
        match self.broker()?.ask_with_progress(&Request::Repair { repair }, progress) {
            Ok(Response::Repaired { outcome }) => Ok(outcome),
            Ok(other) => Err(format!("unexpected helper reply: {other:?}")),
            Err(e) => Err(e),
        }
    }

    /// Ask Windows for a restore point (needs administrator rights, so usually the helper).
    pub fn restore_point(&mut self, description: &str) -> Result<rwm_core::repair::RestorePoint, String> {
        if is_elevated() && !self.force_broker {
            return Ok(rwm_win::repair::restore_point(description));
        }
        match self.broker()?.ask(&Request::RestorePoint { description: description.into() }) {
            Ok(Response::RestorePoint { result }) => Ok(result),
            Ok(other) => Err(format!("unexpected helper reply: {other:?}")),
            Err(e) => Err(e),
        }
    }
}

impl Router {
    /// The disks' health counters and the boot history: read here when elevated, else by the
    /// helper (one administrator prompt per session, like every other helper request).
    pub fn health(&mut self) -> Result<rwm_core::health::Details, String> {
        if is_elevated() && !self.force_broker {
            return Ok(rwm_win::health::details());
        }
        match self.broker()?.ask(&Request::Health) {
            Ok(Response::Health { details }) => Ok(details),
            Ok(other) => Err(format!("unexpected helper reply: {other:?}")),
            Err(e) => Err(e),
        }
    }

    /// Locks a folder or file. A strong lock always needs administrator rights (the helper,
    /// unless this process has them); a plain one runs here, and goes to the helper only when
    /// Windows refuses this account.
    pub fn lock(&mut self, path: &std::path::Path, strong: bool, hide: bool) -> Result<rwm_win::folderlock::Locked, String> {
        let here = !self.force_broker && (is_elevated() || !strong);
        if here {
            match rwm_win::folderlock::lock(path, strong, hide) {
                Ok(d) => return Ok(d),
                Err(e) if e.kind() != std::io::ErrorKind::PermissionDenied || is_elevated() => return Err(e.to_string()),
                Err(_) => {}
            }
        }
        match self.broker()?.ask(&Request::Lock { path: path.to_string_lossy().into_owned(), strong, hide }) {
            Ok(Response::Locked { attributes, owner, volume, file_id }) => Ok(rwm_win::folderlock::Locked { attributes, owner, volume, file_id }),
            Ok(other) => Err(format!("unexpected helper reply: {other:?}")),
            Err(e) => Err(e),
        }
    }

    /// Opens a locked item: here when this account may change it, else through the helper.
    pub fn unlock(&mut self, path: &std::path::Path, kind: rwm_core::lock::Kind, owner: Option<String>, attributes: Option<u32>) -> Result<(), String> {
        let here = !self.force_broker && (is_elevated() || owner.is_none());
        if here {
            match rwm_win::folderlock::unlock(path, kind, owner.as_deref(), attributes) {
                Ok(()) => return Ok(()),
                Err(e) if e.kind() != std::io::ErrorKind::PermissionDenied || is_elevated() => return Err(e.to_string()),
                Err(_) => {}
            }
        }
        match self.broker()?.ask(&Request::Unlock { path: path.to_string_lossy().into_owned(), kind, owner, attributes }) {
            Ok(Response::Unlocked) => Ok(()),
            Ok(other) => Err(format!("unexpected helper reply: {other:?}")),
            Err(e) => Err(e),
        }
    }

    /// Locks an open BitLocker drive: `Win32_EncryptableVolume.Lock`'s code. Administrators only,
    /// so through the helper unless this app already has those rights.
    pub fn bitlocker_lock(&mut self, letter: char, force: bool) -> Result<u32, String> {
        if letter.eq_ignore_ascii_case(&rwm_win::protect::system_letter()) {
            return Err("Windows runs from this drive".into());
        }
        if !self.force_broker && is_elevated() {
            return rwm_win::bitlocker::lock(letter, force).map_err(|e| e.to_string());
        }
        match self.broker()?.ask(&Request::BitLockerLock { letter, force }) {
            Ok(Response::BitLocker { code }) => Ok(code),
            Ok(other) => Err(format!("unexpected helper reply: {other:?}")),
            Err(e) => Err(e),
        }
    }

    /// A saved Wi-Fi password: read here when Windows allows it, else through the helper.
    pub fn wifi_password(&mut self, interface: &str, name: &str) -> Result<Option<String>, String> {
        match rwm_win::wifi::password(interface, name) {
            Ok(v) => return Ok(v),
            Err(e) if e.kind() != std::io::ErrorKind::PermissionDenied || is_elevated() => return Err(e.to_string()),
            Err(_) => {}
        }
        match self.broker()?.ask(&Request::WifiPassword { interface: interface.into(), name: name.into() }) {
            Ok(Response::Secret { value }) => Ok(value),
            Ok(other) => Err(format!("unexpected helper reply: {other:?}")),
            Err(e) => Err(e),
        }
    }
}

impl Router {
    /// Have the elevated helper install a verified download (it verifies it again).
    pub fn install_update(&mut self, manifest: &str, signature: &str, file: &std::path::Path) -> Result<(), String> {
        let req = Request::InstallUpdate { manifest: manifest.into(), signature: signature.into(), file: file.to_string_lossy().into() };
        match self.broker()?.ask(&req) {
            Ok(Response::Updated { .. }) => Ok(()),
            Ok(other) => Err(format!("unexpected helper reply: {other:?}")),
            Err(e) => Err(e),
        }
    }
}

impl Executor for Router {
    fn read(&mut self, t: &RegTarget) -> Result<Option<RegData>, String> {
        rwm_win::setting::read(t).map_err(|e| e.to_string())
    }

    fn write(&mut self, t: &RegTarget, data: Option<&RegData>) -> Result<Option<RegData>, String> {
        let local = !self.force_broker && (!t.needs_admin() || is_elevated());
        if local {
            match rwm_win::setting::write(t, data) {
                Ok(before) => return Ok(before),
                // Some other key is ACL-protected: let the elevated helper try.
                Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && !is_elevated() => {}
                Err(e) => return Err(e.to_string()),
            }
        }
        let r = self.broker()?.write(t, data);
        if r.is_err() && self.broker.is_some() {
            // A broken pipe means the helper is gone: start a fresh one next time.
            if let Err(e) = &r
                && (e.contains("pipe") || e.contains("os error 109") || e.contains("os error 232")) {
                    self.broker = None;
                }
        }
        r
    }
}
