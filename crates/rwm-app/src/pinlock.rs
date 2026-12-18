//! Folder and file lock with a PIN: the list of locked items and the PIN live in `locks.json`
//! beside the history; the lock itself is a deny entry in the item's permissions (see
//! `rwm_core::lock` and `rwm_win::folderlock`). Locks are never saved in History: undoing one
//! there would open it without the PIN.

use crate::router::Router;
use rwm_core::lock::{self, DriveLock, Item, Kind, Places, Refusal, State};
use rwm_core::{Hive, RegData};
use rwm_win::bitlocker::{self, Protection};
use rwm_win::folderlock as fl;
use rwm_win::protect::{DriveKind, drive_policy, drive_target};
use std::path::{Path, PathBuf};

pub fn path() -> PathBuf {
    crate::journal_dir().parent().map(|p| p.join("locks.json")).unwrap_or_else(|| PathBuf::from("locks.json"))
}

pub fn load() -> State {
    std::fs::read(path()).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

pub fn save(s: &State) -> Result<(), String> {
    let p = path();
    if let Some(dir) = p.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    let tmp = p.with_extension("json.tmp");
    let body = serde_json::to_vec_pretty(s).map_err(|e| e.to_string())?;
    std::fs::write(&tmp, body).map_err(|e| e.to_string())?;
    std::fs::rename(&tmp, &p).map_err(|e| e.to_string())
}

fn text(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

/// What may never be locked, from this account's folders.
pub fn places() -> Places {
    let mut off: Vec<String> = fl::system_places().iter().map(|p| text(p)).collect();
    off.push(text(&crate::install::install_dir()));
    if let Some(data) = crate::journal_dir().parent() {
        off.push(text(data));
    }
    if let Some(dir) = std::env::current_exe().ok().and_then(|e| e.parent().map(Path::to_path_buf)) {
        off.push(text(&dir));
    }
    Places { off_limits: off, exact: fl::main_folders().iter().map(|p| text(p)).collect() }
}

fn refusal(r: Refusal) -> &'static str {
    match r {
        Refusal::NotAbsolute => l!("هذا ليس مسارًا كاملًا لمجلد أو ملف.", "This isn't the full path of a folder or file."),
        Refusal::Network => l!("لا يمكن قفل ما على الشبكة.", "Items on the network can't be locked."),
        Refusal::DriveRoot => l!("لا يمكن قفل قرص كامل بهذه الطريقة. اختر مجلدًا فيه.", "A whole drive can't be locked this way. Choose a folder on it."),
        Refusal::SystemPlace => l!(
            "هذا مجلد يحتاجه Windows أو البرامج، أو يحوي واحدًا منها، فقفله يوقفها.",
            "Windows or your apps need this folder, or it holds one they need, so locking it would stop them."
        ),
        Refusal::MainFolder => l!(
            "هذا مجلد رئيسي في حسابك، أو يحوي واحدًا منها. اقفل مجلدًا داخله.",
            "This is one of your account's main folders, or it holds one. Lock a folder inside it."
        ),
    }
}

/// Why this can't be locked, in words.
pub fn why_not(s: &State, p: &Path) -> Option<String> {
    if let Err(r) = lock::check(&text(p), &places()) {
        return Some(refusal(r).into());
    }
    s.overlapping(&text(p)).map(|other| {
        lf!(
            "«{}» في قائمة القفل، وهو داخل هذا أو يحويه. لا يُقفل أحدهما داخل الآخر.",
            "“{}” is in the lock list and is inside this or holds it. One can't be locked inside the other.",
            other.name()
        )
    })
}

pub enum PinCheck {
    Right,
    /// Wrong; this many tries are left before a wait.
    Wrong(u32),
    /// Wait this many seconds.
    Wait(u64),
    NoPin,
    Broken(String),
}

pub fn check_pin(pin: &str) -> PinCheck {
    let mut s = load();
    let now = crate::update::now();
    let Some(saved) = s.pin.clone() else { return PinCheck::NoPin };
    if let Some(w) = s.wait(now) {
        return PinCheck::Wait(w);
    }
    match fl::pin_matches(pin, &saved) {
        Ok(true) => {
            s.right();
            let _ = save(&s);
            PinCheck::Right
        }
        Ok(false) => {
            s.wrong(now);
            let _ = save(&s);
            match s.wait(now) {
                Some(w) => PinCheck::Wait(w),
                None => PinCheck::Wrong(lock::TRIES - s.failed % lock::TRIES),
            }
        }
        Err(e) => PinCheck::Broken(e.to_string()),
    }
}

/// The line under the PIN box after a wrong PIN.
pub fn pin_error(c: &PinCheck) -> String {
    match c {
        PinCheck::Right => String::new(),
        PinCheck::Wrong(1) => l!("الرمز غير صحيح. بقيت محاولة واحدة قبل الانتظار.", "That PIN isn't right. 1 more try before you have to wait.").into(),
        PinCheck::Wrong(n) => lf!("الرمز غير صحيح. بقيت {} محاولات قبل الانتظار.", "That PIN isn't right. {} more tries before you have to wait.", n),
        PinCheck::Wait(s) => {
            let m = s.div_ceil(60);
            if *s < 60 {
                lf!("محاولات خاطئة كثيرة. انتظر {} ثانية.", "Too many wrong PINs. Wait {} seconds.", s)
            } else {
                lf!("محاولات خاطئة كثيرة. انتظر {} دقيقة.", "Too many wrong PINs. Wait {} minutes.", m)
            }
        }
        PinCheck::NoPin => l!("لم يُختر رمز بعد.", "No PIN has been chosen yet.").into(),
        PinCheck::Broken(e) => lf!("تعذّر فحص الرمز: {}", "Couldn't check the PIN: {}", e),
    }
}

pub fn menu_label() -> &'static str {
    l!("قفل أو فتح بالرمز", "Lock or open with PIN")
}

/// Puts the right-click command in place (again, so it follows this copy and its language).
pub fn refresh_menu() {
    if let Ok(exe) = std::env::current_exe() {
        let _ = fl::add_menu(&exe, menu_label());
    }
}

pub fn set_pin(pin: &str, again: &str) -> Result<(), String> {
    if !lock::valid_pin(pin) {
        return Err(lf!("الرمز من {} إلى {} أرقام.", "A PIN has {} to {} digits.", lock::PIN_MIN, lock::PIN_MAX));
    }
    if pin != again {
        return Err(l!("الرمزان مختلفان. اكتبه مرة أخرى.", "The two PINs differ. Type it again.").into());
    }
    let mut s = load();
    s.pin = Some(fl::new_pin(pin).map_err(|e| e.to_string())?);
    s.right();
    save(&s)?;
    refresh_menu();
    Ok(())
}

/// Where a listed item is now: its path, or wherever it was moved to on the same disk.
pub fn resolve(item: &Item) -> Option<PathBuf> {
    let p = PathBuf::from(&item.path);
    if let Ok(id) = fl::identify(&p)
        && (item.file_id == 0 || (id.file_id == item.file_id && id.volume == item.volume))
    {
        return Some(p);
    }
    if item.file_id == 0 {
        return None;
    }
    fl::locate(item.volume, item.file_id)
}

/// Brings the list in line with the disk: moved items get their new path, and an item whose
/// lock entry was taken away elsewhere shows as open. Returns the items not found.
pub fn refresh(s: &mut State) -> Vec<String> {
    let mut missing = Vec::new();
    for item in &mut s.items {
        match resolve(item) {
            Some(p) => {
                item.path = text(&p);
                if let Ok(on) = fl::is_locked(&p) {
                    item.locked = on;
                }
            }
            None => missing.push(item.path.clone()),
        }
    }
    missing
}

fn friendly(e: String) -> String {
    if e.contains("(os error 5)") || e.to_lowercase().contains("access is denied") {
        lf!(
            "رفض Windows تغيير الأذونات. قد لا تملك هذا العنصر، أو يستعمله برنامج الآن. ({})",
            "Windows refused to change the permissions. You may not own this item, or an app is using it. ({})",
            e
        )
    } else {
        e
    }
}

/// Locks an item. An item already in the list keeps its own choices.
pub fn lock(router: &mut Router, p: &Path, strong: bool, hide: bool) -> Result<Item, String> {
    let s = load();
    if let Some(why) = why_not(&s, p) {
        return Err(why);
    }
    let (strong, hide) = s.find(&text(p)).map(|i| (s.items[i].strong, s.items[i].hidden)).unwrap_or((strong, hide));
    let id = fl::identify(p).map_err(|e| e.to_string())?;
    let done = router.lock(p, strong, hide).map_err(friendly)?;
    let item = Item {
        path: text(p),
        kind: id.kind,
        strong,
        hidden: hide,
        locked: true,
        attributes: done.attributes,
        owner: done.owner,
        volume: done.volume,
        file_id: done.file_id,
        at: crate::update::now(),
    };
    let mut s = load();
    match s.find(&item.path) {
        Some(i) => s.items[i] = item.clone(),
        None => s.items.push(item.clone()),
    }
    save(&s)?;
    Ok(item)
}

/// Opens a listed item (the PIN was checked before).
pub fn open(router: &mut Router, listed: &str) -> Result<Item, String> {
    let mut s = load();
    let i = s.find(listed).ok_or_else(|| l!("هذا العنصر لم يعد في القائمة.", "This item isn't in the list any more.").to_string())?;
    let item = s.items[i].clone();
    let at = resolve(&item).ok_or_else(|| l!("لم يُعثر على هذا العنصر في مكانه ولا في القرص نفسه.", "This item wasn't found where it was or anywhere on the same disk.").to_string())?;
    router.unlock(&at, item.kind, item.owner.clone(), item.hidden.then_some(item.attributes)).map_err(friendly)?;
    let it = &mut s.items[i];
    it.path = text(&at);
    it.locked = false;
    it.owner = None;
    it.at = crate::update::now();
    let out = it.clone();
    save(&s)?;
    Ok(out)
}

/// Takes an open item off the list.
pub fn forget(listed: &str) -> Result<(), String> {
    let mut s = load();
    if let Some(i) = s.find(listed) {
        if s.items[i].locked {
            return Err(l!("افتحه أولًا.", "Open it first.").into());
        }
        s.items.remove(i);
        save(&s)?;
    }
    Ok(())
}

// ---- drives

/// A drive on the page: one connected now, or one locked while it isn't.
#[derive(Debug, Clone)]
pub struct DriveInfo {
    pub letter: char,
    pub label: String,
    pub removable: bool,
    pub connected: bool,
    pub bitlocker: Protection,
    /// Why it can't be locked with the PIN.
    pub refusal: Option<&'static str>,
}

/// Why a drive can't be locked with the PIN: Windows runs from it, or folders Windows and this
/// account need are on it (File Explorer couldn't open the Desktop or Documents).
fn drive_refusal(letter: char, places: &Places) -> Option<&'static str> {
    if letter.eq_ignore_ascii_case(&rwm_win::protect::system_letter()) {
        return Some(l!("يعمل منه Windows.", "Windows runs from it."));
    }
    let on_it = |p: &String| p.len() >= 2 && p.as_bytes()[1] == b':' && p.chars().next().is_some_and(|c| c.eq_ignore_ascii_case(&letter));
    // this app's own folders may be on a USB drive: locking it doesn't stop the app
    if fl::system_places().iter().map(|p| text(p)).any(|p| on_it(&p)) || places.exact.iter().any(on_it) {
        return Some(l!("عليه مجلدات يحتاجها Windows أو حسابك.", "Folders Windows or your account need are on it."));
    }
    None
}

/// The drives the page shows (read on a worker thread).
pub fn drives(s: &State) -> Vec<DriveInfo> {
    let places = places();
    let mut out: Vec<DriveInfo> = rwm_win::protect::drives()
        .into_iter()
        .filter(|d| matches!(d.kind, DriveKind::Fixed | DriveKind::Removable))
        .map(|d| DriveInfo {
            letter: d.letter,
            label: d.label,
            removable: d.kind == DriveKind::Removable,
            connected: true,
            bitlocker: bitlocker::protection(d.letter),
            refusal: drive_refusal(d.letter, &places),
        })
        .collect();
    for d in &s.drives {
        if !out.iter().any(|o| o.letter.eq_ignore_ascii_case(&d.letter)) {
            out.push(DriveInfo { letter: d.letter, label: d.label.clone(), removable: true, connected: false, bitlocker: Protection::Unknown, refusal: None });
        }
    }
    out.sort_by_key(|d| d.letter);
    out
}

/// Writes this account's `NoDrives` and `NoViewOnDrive` where they change, then tells File
/// Explorer to read them again.
fn write_masks(now: (u32, u32), want: (u32, u32)) -> Result<(), String> {
    for (value, was, to) in [("NoDrives", now.0, want.0), ("NoViewOnDrive", now.1, want.1)] {
        if was != to {
            let data = (to != 0).then_some(RegData::Dword(to));
            rwm_win::registry::write(&drive_target(Hive::CurrentUser, value), data.as_ref()).map_err(|e| e.to_string())?;
        }
    }
    rwm_win::protect::notify_policy_change();
    Ok(())
}

/// The drive is locked with the PIN now: listed, and both its policy bits set.
pub fn drive_locked(s: &State, masks: (u32, u32), letter: char) -> bool {
    let b = lock::drive_bit(letter);
    s.drive(letter).is_some() && masks.0 & b != 0 && masks.1 & b != 0
}

/// Hides a drive from File Explorer and blocks it there, until it is opened with the PIN.
pub fn lock_drive(letter: char, label: &str) -> Result<(), String> {
    if let Some(why) = drive_refusal(letter, &places()) {
        return Err(why.into());
    }
    let mut s = load();
    let now = drive_policy(Hive::CurrentUser);
    let b = lock::drive_bit(letter);
    let entry = match s.drive(letter) {
        // listed already (its bits were cleared elsewhere): it keeps what it had before
        Some(i) => s.drives.remove(i),
        None => DriveLock { letter: letter.to_ascii_uppercase(), label: label.into(), was_hidden: now.0 & b != 0, was_blocked: now.1 & b != 0, at: 0 },
    };
    write_masks(now, lock::lock_masks(now, letter))?;
    s.drives.push(DriveLock { label: if label.is_empty() { entry.label.clone() } else { label.into() }, at: crate::update::now(), ..entry });
    if let Err(e) = save(&s) {
        let _ = write_masks(lock::lock_masks(now, letter), now);
        return Err(e);
    }
    Ok(())
}

/// Shows a locked drive again, as it was before (the PIN was checked before).
pub fn open_drive(letter: char) -> Result<(), String> {
    let mut s = load();
    let Some(i) = s.drive(letter) else { return Ok(()) };
    let now = drive_policy(Hive::CurrentUser);
    write_masks(now, lock::open_masks(now, &s.drives[i]))?;
    s.drives.remove(i);
    save(&s)
}

/// The page's list, the drives and this account's drive policies, read on a worker thread.
pub struct Snapshot {
    pub state: State,
    pub missing: Vec<String>,
    pub drives: Vec<DriveInfo>,
    pub masks: (u32, u32),
}

pub fn snapshot() -> Snapshot {
    let mut state = load();
    let missing = refresh(&mut state);
    let drives = drives(&state);
    Snapshot { missing, drives, masks: drive_policy(Hive::CurrentUser), state }
}

impl LockPage {
    pub fn take(&mut self, s: Snapshot) {
        self.state = Some(s.state);
        self.missing = s.missing;
        self.drives = s.drives;
        self.masks = s.masks;
    }
}

/// What a BitLocker lock's code means.
pub fn bitlocker_result(code: u32) -> Result<(), String> {
    Err(match code {
        bitlocker::LOCK_OK => return Ok(()),
        bitlocker::LOCK_IN_USE => l!(
            "برنامج يستعمل ملفات على القرص الآن. أغلقه ثم حاول مرة أخرى، أو اقفله على أي حال: يفقد البرنامج وصوله إليه، وقد يضيع ما لم يُحفظ عليه.",
            "An app is using files on the drive. Close it and try again, or lock it anyway: the app loses the drive, and work on it that isn't saved may be lost."
        )
        .into(),
        bitlocker::LOCK_NOT_ENCRYPTED | bitlocker::LOCK_NOT_FOUND => l!("هذا القرص غير مشفّر بـ BitLocker.", "This drive isn't encrypted with BitLocker.").into(),
        bitlocker::LOCK_PAUSED => l!(
            "حماية BitLocker موقوفة مؤقتًا على هذا القرص. استأنفها من إعدادات BitLocker أولًا.",
            "BitLocker protection is suspended on this drive. Resume it in BitLocker settings first."
        )
        .into(),
        bitlocker::LOCK_NO_PASSWORD => l!(
            "لا كلمة مرور ولا مفتاح استرداد يفتحه بعد القفل، فلم يُقفل. أضف كلمة مرور له من إعدادات BitLocker.",
            "It has no password or recovery key to open it again, so it wasn't locked. Add a password in BitLocker settings."
        )
        .into(),
        other => lf!("رفض Windows قفل القرص (الرمز 0x{:08X}).", "Windows refused to lock the drive (code 0x{:08X}).", other),
    })
}

// ---- the page

/// What the PIN dialog is asking for.
#[derive(Debug, Clone, PartialEq)]
pub enum Ask {
    NewPin,
    ChangeOld,
    ChangeNew,
    /// A new PIN after Windows Hello or an administrator confirmed it's the owner.
    AfterForgot,
    /// Open this listed item.
    Open(String),
    /// Show this drive again.
    OpenDrive(char),
}

#[derive(Default)]
pub struct LockPage {
    pub state: Option<State>,
    pub missing: Vec<String>,
    pub loading: bool,
    /// The listed item being locked or opened ("" while a PIN is saved or checked).
    pub busy: Option<String>,
    pub strong: bool,
    pub hide: bool,
    pub ask: Option<Ask>,
    pub error: String,
    /// Bumped to empty the PIN boxes.
    pub attempt: i32,
    pub drives: Vec<DriveInfo>,
    /// This account's `NoDrives` and `NoViewOnDrive`, read with the list.
    pub masks: (u32, u32),
    /// The drive whose BitLocker lock found apps using it: its button now locks anyway.
    pub force: Option<char>,
}

/// The `busy` name of a drive.
pub fn drive_key(letter: char) -> String {
    format!("drive:{}", letter.to_ascii_uppercase())
}

/// "Data (D:)", or the kind of drive when it has no name.
fn drive_name(d: &DriveInfo) -> String {
    let letter = if crate::lang::en() { format!("({}:)", d.letter) } else { format!("\u{2066}({}:)\u{2069}", d.letter) };
    let label = if d.label.is_empty() {
        if d.removable { l!("قرص قابل للإزالة", "Removable disk") } else { l!("قرص محلي", "Local disk") }.to_string()
    } else {
        isolate(&d.label)
    };
    format!("{label} {letter}")
}

/// A path that may hold Latin and Arabic: isolated, so it keeps its own direction.
fn isolate(s: &str) -> String {
    if crate::lang::en() { s.to_string() } else { format!("\u{2068}{s}\u{2069}") }
}

impl LockPage {
    pub fn has_pin(&self) -> bool {
        self.state.as_ref().is_some_and(|s| s.pin.is_some())
    }

    pub fn rows(&self) -> Vec<crate::ui::LockRow> {
        let Some(s) = &self.state else { return Vec::new() };
        s.items
            .iter()
            .map(|i| {
                let missing = self.missing.contains(&i.path);
                let place = Path::new(&i.path).parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                let when = crate::ui::ago_ar(i.at);
                let status = if missing {
                    l!("لم يُعثر عليه في مكانه ولا في القرص نفسه.", "Not found where it was or anywhere on the same disk.").to_string()
                } else if i.locked {
                    lf!("قُفل {}.", "Locked {}.", when)
                } else {
                    lf!("فُتح {}، ويبقى مفتوحًا حتى تقفله.", "Opened {}. It stays open until you lock it.", when)
                };
                crate::ui::LockRow {
                    path: i.path.clone().into(),
                    name: isolate(i.name()).into(),
                    place: isolate(&place).into(),
                    kind: if i.kind == Kind::Folder { 0 } else { 1 },
                    locked: i.locked,
                    strong: i.strong,
                    hidden: i.hidden,
                    status: status.into(),
                    missing,
                    busy: self.busy.as_deref() == Some(i.path.as_str()),
                }
            })
            .collect()
    }

    pub fn drive_rows(&self) -> Vec<crate::ui::DriveRow> {
        let Some(s) = &self.state else { return Vec::new() };
        self.drives
            .iter()
            .map(|d| {
                let pin = drive_locked(s, self.masks, d.letter);
                let listed = s.drive(d.letter).map(|i| &s.drives[i]);
                let status = if pin {
                    lf!("مقفل برمز منذ {}. لا يظهر في المستكشف ولا يفتح فيه.", "Locked with your PIN {}. File Explorer doesn't show it or open it.", crate::ui::ago_ar(listed.map_or(0, |l| l.at)))
                } else if let Some(why) = d.refusal {
                    lf!("لا يُقفل برمز: {}", "Can't be locked with a PIN: {}", why)
                } else {
                    String::new()
                };
                let bitlocker = match d.bitlocker {
                    Protection::On => l!("مشفّر بـ BitLocker ومفتوح.", "Encrypted with BitLocker, and open."),
                    Protection::Locked => l!("مقفل بـ BitLocker. يُفتح بكلمة مروره أو مفتاح الاسترداد.", "Locked by BitLocker. It opens with its password or recovery key."),
                    Protection::Changing => l!("BitLocker يشفّره أو يفك تشفيره الآن.", "BitLocker is encrypting or decrypting it now."),
                    Protection::Paused => l!("مشفّر بـ BitLocker، والحماية موقوفة مؤقتًا.", "Encrypted with BitLocker, with protection suspended."),
                    Protection::Off | Protection::Unknown => "",
                };
                crate::ui::DriveRow {
                    letter: d.letter.to_string().into(),
                    name: drive_name(d).into(),
                    removable: d.removable,
                    connected: d.connected,
                    status: if d.connected { status } else { l!("غير موصول الآن. يبقى مقفلًا حين يُوصل بالحرف نفسه.", "Not connected now. It stays locked when it's back with the same letter.").into() }.into(),
                    bitlocker: bitlocker.into(),
                    pin_locked: pin,
                    can_pin: d.refusal.is_none(),
                    bl: match d.bitlocker {
                        Protection::On => 1,
                        Protection::Locked => 2,
                        _ => 0,
                    },
                    force: self.force == Some(d.letter),
                    busy: self.busy.as_deref() == Some(drive_key(d.letter).as_str()),
                }
            })
            .collect()
    }

    pub fn head(&self) -> (String, String) {
        let Some(s) = &self.state else {
            return (l!("جارٍ قراءة القائمة…", "Reading the list…").into(), String::new());
        };
        if s.pin.is_none() {
            return (
                l!("اقفل مجلدات وملفات برمز", "Lock folders and files with a PIN").into(),
                l!(
                    "اختر أولًا رمزًا من 4 إلى 8 أرقام. ستكتبه كل مرة تفتح فيها شيئًا مقفلًا.",
                    "First choose a PIN of 4 to 8 digits. You'll type it each time you open something locked."
                )
                .into(),
            );
        }
        let locked = s.locked_count();
        if s.items.is_empty() && s.drives.is_empty() {
            return (
                l!("لا شيء مقفل", "Nothing is locked").into(),
                l!("اختر مجلدًا أو ملفًا لتقفله. القفل لا يحتاج الرمز، والفتح يحتاجه.", "Choose a folder or file to lock. Locking doesn't need the PIN; opening does.").into(),
            );
        }
        if locked == 0 {
            return (
                l!("لا شيء مقفل الآن", "Nothing is locked now").into(),
                l!("ما في القائمة مفتوح، ويبقى كذلك حتى تقفله.", "What's in the list is open, and it stays open until you lock it.").into(),
            );
        }
        (
            crate::lang::count(locked, ["عنصر واحد مقفل", "عنصران مقفلان", "عناصر مقفلة", "عنصرًا مقفلًا"], ["item is locked", "items are locked"]),
            l!(
                "يبقى المقفل مقفلًا حتى تفتحه بالرمز، ويبقى ما تفتحه مفتوحًا حتى تقفله.",
                "A locked item stays locked until you open it with your PIN, and what you open stays open until you lock it."
            )
            .into(),
        )
    }

    /// (heading, body, mode, action, forgot) of the PIN dialog.
    pub fn dialog(&self) -> Option<(String, String, i32, String, String)> {
        let forgot = l!("نسيت الرمز؟", "Forgot your PIN?").to_string();
        let save_pin = l!("احفظ الرمز", "Save PIN").to_string();
        Some(match self.ask.as_ref()? {
            Ask::NewPin => (
                l!("اختر رمزًا", "Choose a PIN").into(),
                l!(
                    "من 4 إلى 8 أرقام. ستكتبه لفتح ما تقفله. إن نسيته، تؤكّد أنك صاحب الحساب بـ Windows Hello أو بإذن المسؤول، ثم تختار رمزًا جديدًا.",
                    "4 to 8 digits. You'll type it to open what you lock. If you forget it, you confirm it's your account with Windows Hello or administrator permission, then choose a new one."
                )
                .into(),
                1,
                save_pin,
                String::new(),
            ),
            Ask::ChangeOld => (l!("غيّر الرمز", "Change your PIN").into(), l!("اكتب رمزك الحالي أولًا.", "Type your current PIN first.").into(), 0, l!("التالي", "Next").into(), forgot),
            Ask::ChangeNew | Ask::AfterForgot => (
                l!("اختر رمزًا جديدًا", "Choose a new PIN").into(),
                l!("من 4 إلى 8 أرقام. يبقى ما هو مقفل مقفلًا، ويُفتح بالرمز الجديد.", "4 to 8 digits. What's locked stays locked, and opens with the new PIN.").into(),
                1,
                save_pin,
                String::new(),
            ),
            Ask::Open(p) => {
                let item = self.state.as_ref().and_then(|s| s.find(p).map(|i| s.items[i].clone()));
                let name = item.as_ref().map_or_else(|| p.clone(), |i| i.name().to_string());
                let body = if item.is_some_and(|i| i.strong) {
                    l!("هذا قفل قوي: بعد الرمز يطلب Windows إذن المسؤول.", "This is a strong lock: after the PIN, Windows asks for administrator permission.")
                } else {
                    ""
                };
                (lf!("افتح «{}»", "Open “{}”", isolate(&name)), body.into(), 0, l!("افتح", "Open").into(), forgot)
            }
            Ask::OpenDrive(c) => {
                let name = self.drives.iter().find(|d| d.letter == *c).map_or_else(|| format!("{c}:"), drive_name);
                (
                    lf!("افتح {}", "Open {}", name),
                    l!("يظهر في المستكشف ويفتح فيه مرة أخرى، ويبقى كذلك حتى تقفله.", "File Explorer shows it and opens it again, until you lock it.").into(),
                    0,
                    l!("افتح", "Open").into(),
                    forgot,
                )
            }
        })
    }
}

/// Confirms it's the account's owner when the PIN is forgotten: Windows Hello when it is set
/// up, else administrator permission (a helper started just for this, then closed).
pub fn confirm_owner(window: isize) -> Result<(), String> {
    if fl::hello_ready() {
        return match fl::hello_confirm(window, l!("أكّد أنك صاحب الحساب لتختار رمز قفل جديدًا.", "Confirm it's you to choose a new lock PIN.")) {
            Ok(true) => Ok(()),
            Ok(false) => Err(l!("لم يؤكّد Windows Hello أنك صاحب الحساب.", "Windows Hello didn't confirm it's you.").into()),
            Err(e) => Err(e.to_string()),
        };
    }
    crate::router::Broker::start(true, "").map(drop)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn this_accounts_places_are_refused() {
        let s = State::default();
        let p = places();
        assert!(!p.off_limits.is_empty() && !p.exact.is_empty());
        for d in p.exact.iter().chain(p.off_limits.iter()) {
            assert!(why_not(&s, Path::new(d)).is_some(), "{d} may be locked");
        }
        let windir = std::env::var("SystemRoot").unwrap_or_else(|_| r"C:\Windows".into());
        assert!(why_not(&s, &Path::new(&windir).join("Temp")).is_some());
        assert!(why_not(&s, Path::new(r"C:\")).is_some());
    }
}
