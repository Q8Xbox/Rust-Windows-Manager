//! Updating the program itself from https://apps.fsworx.com/rwm/.
//!
//! Trust comes from one place: the program's own code-signing certificate, built into the exe.
//! The manifest must carry a valid signature by its key; the manifest then fixes the size and
//! SHA-256 of the new exe, which is checked in memory before a byte reaches the disk. A release
//! can never be older than the running copy. When the program sits in a folder only an
//! administrator can write (Program Files), the elevated helper repeats every check itself.

use rwm_core::update::{self as feed, Manifest};
use std::path::{Path, PathBuf};

/// The public half of the signing certificate (thumbprint E64D1D20…EB4F).
pub const SIGNER: &[u8] = include_bytes!("../assets/rwm-codesign.cer");
pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
/// Who makes the program, shown on the About page and in the exe's details.
pub const DEVELOPER: &str = "فهد سعد الظفيري";
pub const INSTAGRAM: &str = "fahadsaldaferi";
pub const INSTAGRAM_URL: &str = "https://www.instagram.com/fahadsaldaferi/";

#[derive(Debug, Clone)]
pub struct Offer {
    pub manifest: Manifest,
    /// The manifest exactly as signed, and its signature, for the helper to check again.
    pub raw: String,
    pub signature: String,
}

fn agent() -> String {
    format!("RustWindowsManager/{CURRENT}")
}

/// Check a manifest against its signature, then read it.
pub fn verify(raw: &[u8], signature: &str) -> Result<Manifest, String> {
    let sig = feed::base64_decode(signature).ok_or("the release signature is malformed")?;
    if !rwm_win::update::verify_rsa_sha256(SIGNER, raw, &sig) {
        return Err("the release is not signed with Rust Windows Manager's key".into());
    }
    feed::parse(raw)
}

/// Ask the update site for the latest release. `None`: this copy is up to date.
pub fn check() -> Result<Option<Offer>, String> {
    check_at(feed::FEED_URL)
}

pub fn check_at(url: &str) -> Result<Option<Offer>, String> {
    let raw = rwm_win::update::https_get(url, &agent(), feed::MAX_MANIFEST_BYTES as u64, &mut |_, _| true)?;
    let sig = rwm_win::update::https_get(&format!("{url}.sig"), &agent(), feed::MAX_SIGNATURE_BYTES as u64, &mut |_, _| true)?;
    let signature = String::from_utf8(sig).map_err(|_| "the release signature is malformed")?;
    let manifest = verify(&raw, &signature)?;
    let raw = String::from_utf8(raw).map_err(|_| "the release manifest is not UTF-8")?;
    Ok(feed::is_newer(&manifest.version, CURRENT).then_some(Offer { manifest, raw, signature }))
}

/// Read a release from a folder (latest.json, latest.json.sig and the exe): the publishing
/// script uses this to check a release with the program itself before it is uploaded.
pub fn read_local(dir: &Path) -> Result<(Offer, Vec<u8>), String> {
    let raw = std::fs::read(dir.join("latest.json")).map_err(|e| format!("latest.json: {e}"))?;
    let signature = std::fs::read_to_string(dir.join("latest.json.sig")).map_err(|e| format!("latest.json.sig: {e}"))?;
    let manifest = verify(&raw, &signature)?;
    let data = read_limited(&dir.join(&manifest.file.name), manifest.file.size)?;
    check_file(&manifest, &data)?;
    let raw = String::from_utf8(raw).map_err(|_| "the release manifest is not UTF-8")?;
    Ok((Offer { manifest, raw, signature }, data))
}

/// Download the new exe into memory and check it against the signed manifest.
pub fn download(offer: &Offer, progress: &mut dyn FnMut(u64, Option<u64>) -> bool) -> Result<Vec<u8>, String> {
    let url = feed::file_url(feed::FEED_URL, &offer.manifest);
    let data = rwm_win::update::https_get(&url, &agent(), offer.manifest.file.size, progress)?;
    check_file(&offer.manifest, &data)?;
    Ok(data)
}

pub fn check_file(m: &Manifest, data: &[u8]) -> Result<(), String> {
    if data.len() as u64 != m.file.size {
        return Err("the downloaded file has the wrong size".into());
    }
    if feed::to_hex(&rwm_win::update::sha256(data)) != m.file.sha256 {
        return Err("the downloaded file does not match the signed release".into());
    }
    Ok(())
}

fn read_limited(path: &Path, size: u64) -> Result<Vec<u8>, String> {
    use std::io::Read;
    let mut data = Vec::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(size + 1).read_to_end(&mut data))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    Ok(data)
}

/// Where a verified download waits for the elevated helper.
pub fn staging_path(m: &Manifest) -> PathBuf {
    crate::journal_dir().with_file_name("update").join(&m.file.name)
}

/// Replace the exe at `exe` with `data`. The running file is renamed aside (Windows allows that),
/// so nothing is lost if the second step fails: it is renamed back.
pub fn replace(exe: &Path, data: &[u8]) -> std::io::Result<()> {
    let dir = exe.parent().ok_or_else(|| std::io::Error::other("no folder"))?;
    let name = exe.file_name().ok_or_else(|| std::io::Error::other("no name"))?.to_string_lossy().to_string();
    let fresh = dir.join(format!("{name}.new"));
    std::fs::write(&fresh, data)?;
    let mut old = dir.join(format!("{name}.old"));
    if old.exists() && std::fs::remove_file(&old).is_err() {
        // An older copy is still running from there: step past it.
        let stamp = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs());
        old = dir.join(format!("{name}.{stamp}.old"));
    }
    if let Err(e) = std::fs::rename(exe, &old) {
        let _ = std::fs::remove_file(&fresh);
        return Err(e);
    }
    if let Err(e) = std::fs::rename(&fresh, exe) {
        let _ = std::fs::rename(&old, exe);
        let _ = std::fs::remove_file(&fresh);
        return Err(e);
    }
    Ok(())
}

/// The helper's side: check everything again, from the signature down, then replace its own exe
/// (which is the program's exe). Nothing the unelevated app says is taken on trust.
pub fn install_verified(raw: &str, signature: &str, file: &Path) -> Result<String, String> {
    let m = verify(raw.as_bytes(), signature)?;
    if !feed::is_newer(&m.version, CURRENT) {
        return Err(format!("{} is not newer than {CURRENT}", m.version));
    }
    let data = read_limited(file, m.file.size)?;
    check_file(&m, &data)?;
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    replace(&exe, &data).map_err(|e| e.to_string())?;
    Ok(m.version)
}

/// Install a verified download for this copy: directly when its folder is writable, else through
/// the elevated helper (one permission prompt).
pub fn install(offer: &Offer, data: &[u8], router: &mut crate::router::Router) -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    match replace(&exe, data) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == std::io::ErrorKind::PermissionDenied && !rwm_win::process::is_elevated() => {
            let staged = staging_path(&offer.manifest);
            std::fs::create_dir_all(staged.parent().unwrap()).map_err(|e| e.to_string())?;
            std::fs::write(&staged, data).map_err(|e| e.to_string())?;
            let r = router.install_update(&offer.raw, &offer.signature, &staged);
            let _ = std::fs::remove_file(&staged);
            r
        }
        Err(e) => Err(e.to_string()),
    }
}

/// Remove what an earlier update left beside the exe (the replaced copy), and stale downloads.
pub fn tidy() {
    let Ok(exe) = std::env::current_exe() else { return };
    let (Some(dir), Some(name)) = (exe.parent(), exe.file_name()) else { return };
    let name = name.to_string_lossy().to_string();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for e in entries.flatten() {
            let f = e.file_name().to_string_lossy().to_string();
            let Some(middle) = f.strip_prefix(&format!("{name}.")).and_then(|r| r.strip_suffix("old")) else { continue };
            if middle.is_empty() || middle.strip_suffix('.').is_some_and(|d| d.bytes().all(|b| b.is_ascii_digit())) {
                let _ = std::fs::remove_file(e.path());
            }
        }
    }
    let _ = std::fs::remove_dir_all(crate::journal_dir().with_file_name("update"));
}

/// Start the new copy and let this one end.
pub fn restart() -> Result<(), String> {
    let exe = std::env::current_exe().map_err(|e| e.to_string())?;
    std::process::Command::new(exe).spawn().map(|_| ()).map_err(|e| e.to_string())
}

/// User choices about updates, beside the journal.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Settings {
    /// Look for a new version once a day when the window opens.
    #[serde(default = "yes")]
    pub auto_check: bool,
    #[serde(default)]
    pub last_check: u64,
    /// A version the user chose to skip.
    #[serde(default)]
    pub skipped: String,
}

fn yes() -> bool {
    true
}

impl Default for Settings {
    fn default() -> Self {
        Settings { auto_check: true, last_check: 0, skipped: String::new() }
    }
}

fn settings_path() -> PathBuf {
    crate::journal_dir().with_file_name("updates.json")
}

impl Settings {
    pub fn load() -> Self {
        std::fs::read(settings_path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self) {
        let p = settings_path();
        if let Some(dir) = p.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        if let Ok(b) = serde_json::to_vec_pretty(self) {
            let _ = std::fs::write(p, b);
        }
    }

    pub fn due(&self, now: u64) -> bool {
        self.auto_check && now.saturating_sub(self.last_check) >= feed::CHECK_EVERY_SECS
    }
}

pub fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Where updating stands in the window.
#[derive(Debug, Clone, PartialEq)]
pub enum Phase {
    Idle,
    Checking,
    Current,
    Available,
    /// Bytes so far, total.
    Downloading(u64, u64),
    Installing,
    Installed,
    Failed(String),
}

pub struct Updates {
    pub settings: Settings,
    pub phase: Phase,
    pub offer: Option<Offer>,
    /// "Not now" on Home, for this run.
    pub banner_hidden: bool,
    /// The check was started by "update the program": install what it finds.
    pub then_install: bool,
    pub cancel: std::sync::Arc<std::sync::atomic::AtomicBool>,
}

impl Updates {
    pub fn new() -> Self {
        Updates { settings: Settings::load(), phase: Phase::Idle, offer: None, banner_hidden: false, then_install: false, cancel: Default::default() }
    }

    pub fn busy(&self) -> bool {
        matches!(self.phase, Phase::Checking | Phase::Downloading(..) | Phase::Installing)
    }

    /// The phase as the window draws it (see `up-phase` in app.slint).
    pub fn phase_code(&self) -> i32 {
        match self.phase {
            Phase::Idle => 0,
            Phase::Checking => 1,
            Phase::Available => 2,
            Phase::Downloading(..) => 3,
            Phase::Installing => 4,
            Phase::Installed => 5,
            Phase::Failed(_) => 6,
            Phase::Current => 7,
        }
    }

    fn version(&self) -> String {
        self.offer.as_ref().map(|o| crate::ui::ltr(&o.manifest.version)).unwrap_or_default()
    }

    /// Title and detail of the update card.
    pub fn texts(&self) -> (String, String) {
        let last = if self.settings.last_check > 0 {
            format!("آخر تحقق: {}.", crate::ui::ago_ar(self.settings.last_check))
        } else {
            "لم يتحقق البرنامج من التحديثات بعد.".into()
        };
        match &self.phase {
            Phase::Idle => ("تحقق من وجود إصدار أحدث".into(), last),
            Phase::Checking => ("جارٍ التحقق من وجود إصدار أحدث…".into(), "يسأل apps.fsworx.com عن آخر إصدار.".into()),
            Phase::Current => ("لديك أحدث إصدار".into(), last),
            Phase::Available => {
                let m = self.offer.as_ref().map(|o| &o.manifest);
                (
                    format!("الإصدار {} متاح", self.version()),
                    match m {
                        Some(m) => format!(
                            "صدر في {}، وحجمه {}. توقيعه سليم، ويُتحقق من الملف نفسه قبل أن يحلّ محل هذه النسخة.",
                            crate::ui::ltr(&m.date),
                            crate::manage::size_ar(m.file.size)
                        ),
                        None => String::new(),
                    },
                )
            }
            Phase::Downloading(done, total) => (
                format!("جارٍ تنزيل الإصدار {}", self.version()),
                format!("{} من {}", crate::manage::size_ar(*done), crate::manage::size_ar(*total)),
            ),
            Phase::Installing => (format!("جارٍ تثبيت الإصدار {}…", self.version()), "قد يطلب Windows إذن المسؤول إن كان البرنامج في مجلد محمي.".into()),
            Phase::Installed => (
                format!("ثُبّت الإصدار {}", self.version()),
                "أعد تشغيل البرنامج ليعمل الإصدار الجديد. النسخة السابقة تُحذف تلقائيًا بعد ذلك.".into(),
            ),
            Phase::Failed(e) => ("تعذّر التحديث".into(), error_ar(e)),
        }
    }

    /// The Home banner (title, detail); empty when there is nothing to say.
    pub fn banner(&self) -> (String, String) {
        let Some(o) = self.offer.as_ref() else { return Default::default() };
        if self.banner_hidden || self.settings.skipped == o.manifest.version || !matches!(self.phase, Phase::Available) {
            return Default::default();
        }
        (format!("الإصدار {} من البرنامج متاح", self.version()), o.manifest.notes.first().cloned().unwrap_or_default())
    }
}

/// A made-up release for the screenshots (never fetched, never installable: the hash is zero).
#[cfg(feature = "shots")]
pub fn sample_offer() -> Offer {
    let manifest = Manifest {
        format: feed::FORMAT,
        version: "0.7.0".into(),
        date: "2027-01-12".into(),
        notes: vec![
            "واجهة باللغة الإنجليزية، مع زر لتبديل اللغة.".into(),
            "فحص أسرع لمساحة القرص على الأقراص الكبيرة.".into(),
            "إصلاح ترتيب العمليات حسب استهلاك المعالج.".into(),
        ],
        file: feed::ReleaseFile { name: "rwm-0.7.0.exe".into(), size: 14_500_000, sha256: "0".repeat(64) },
    };
    Offer { manifest, raw: String::new(), signature: String::new() }
}

/// Plain words for what went wrong; nothing was installed in any of these cases.
pub fn error_ar(e: &str) -> String {
    if e.contains("cannot reach") || e.contains("no answer") || e.contains("download stopped") || e.contains("cut short") {
        "تعذّر الوصول إلى apps.fsworx.com. تحقق من اتصالك بالإنترنت، ثم حاول مرة أخرى.".into()
    } else if e.contains("answered 404") {
        "لا يوجد إصدار منشور على موقع التحديثات بعد.".into()
    } else if e.contains("not signed") || e.contains("does not match") || e.contains("wrong size") || e.contains("malformed") || e.contains("larger than expected") {
        "رُفض التحديث لأن توقيعه أو محتواه لا يطابق ما نشره البرنامج. لم يُثبَّت شيء، وهذه النسخة كما هي.".into()
    } else if e.contains("cancelled") {
        "أوقفتَ التنزيل. لم يتغيّر شيء.".into()
    } else if e.contains("تم رفض إذن المسؤول") {
        "رُفض إذن المسؤول، فلم يُثبَّت التحديث. البرنامج في مجلد لا يكتب فيه إلا المسؤول.".into()
    } else {
        format!("لم يُثبَّت شيء. التفاصيل: {}", crate::ui::ltr(e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_pinned_certificate_is_a_certificate() {
        // A signature check against junk fails, but the certificate itself must load: a broken
        // pin would make every update fail as "not signed".
        assert!(SIGNER.len() > 500 && SIGNER[0] == 0x30);
        assert!(!rwm_win::update::verify_rsa_sha256(SIGNER, b"x", &[0; 384]));
        assert!(verify(b"{}", "AAAA").is_err());
    }

    #[test]
    fn replaces_and_keeps_the_old_copy_aside() {
        let dir = std::env::temp_dir().join(format!("rwm-update-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let exe = dir.join("rwm.exe");
        std::fs::write(&exe, b"old").unwrap();
        replace(&exe, b"new").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"new");
        assert_eq!(std::fs::read(dir.join("rwm.exe.old")).unwrap(), b"old");
        replace(&exe, b"newer").unwrap();
        assert_eq!(std::fs::read(&exe).unwrap(), b"newer");
        assert!(!dir.join("rwm.exe.new").exists());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn settings_check_once_a_day() {
        let mut s = Settings::default();
        assert!(s.due(now()));
        s.last_check = now();
        assert!(!s.due(now()));
        s.auto_check = false;
        assert!(!s.due(now() + 3 * 86_400));
    }
}
