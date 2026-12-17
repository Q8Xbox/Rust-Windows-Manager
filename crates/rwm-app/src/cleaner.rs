//! State and wording of the two cleaner pages: junk cleaning and disk space.
//! Everything here runs on the UI thread; the work itself runs on worker threads in `ui.rs`.

use crate::manage::size_ar;
use crate::ui::{CategoryItem, CrumbItem, DiskItem, DupItem, JunkItem, count_ar, ltr};
use rwm_core::junk::{Junk, JunkSize, StoreReport};
use rwm_win::diskscan::{Progress, Tree};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::Ordering;

/// An action waiting in the confirmation dialog.
pub enum Pending {
    Clean(Vec<Junk>),
    Recycle { key: String, path: PathBuf, name: String },
    /// Extra copies of duplicate files.
    Dedupe(Vec<PathBuf>),
    CleanComponentStore,
    Uninstall(String),
    RemoveStoreApp { full_name: String, name: String },
    /// Activity traces to clear (Protection page).
    ClearTraces(Vec<rwm_win::traces::Trace>),
}

/// Groups shown at most; the rest wait until these are dealt with.
const DUP_GROUPS: usize = 200;

pub struct Cleaner {
    pub sizes: BTreeMap<Junk, JunkSize>,
    /// Categories still being measured.
    pub measuring: BTreeSet<Junk>,
    pub selected: BTreeSet<Junk>,
    pub cleaning: bool,
    pub pending: Option<Pending>,
    // disk space
    pub drives: Vec<rwm_win::hardware::Disk>,
    pub drive: String,
    pub tree: Option<Tree>,
    pub scanning: Option<Arc<Progress>>,
    pub dir: u32,
    /// 0 folders, 1 largest files
    pub mode: i32,
    // duplicates
    /// "" for the user's own folders, else a drive letter.
    pub dup_where: String,
    pub dup_scan: Option<Arc<rwm_win::dupes::Progress>>,
    pub dups: Option<Vec<rwm_win::dupes::Group>>,
    /// Group index → the copy to keep.
    pub dup_keep: std::collections::HashMap<usize, usize>,
    // component store
    pub sxs: Option<StoreReport>,
    /// DISM is running: Some(true) while cleaning.
    pub sxs_busy: Option<bool>,
}

pub fn title(k: Junk) -> &'static str {
    match k {
        Junk::UserTemp => "الملفات المؤقتة",
        Junk::Thumbnails => "الصور المصغّرة",
        Junk::ShaderCache => "ذاكرة التظليل للرسوميات",
        Junk::CrashDumps => "تقارير أعطال البرامج",
        Junk::BrowserCache => "ذاكرة المتصفحات المؤقتة",
        Junk::RecycleBin => "سلة المحذوفات",
        Junk::WindowsTemp => "ملفات Windows المؤقتة",
        Junk::UpdateCache => "تنزيلات Windows Update",
        Junk::SystemErrorReports => "تقارير أخطاء Windows",
        Junk::MemoryDumps => "ملفات تفريغ الذاكرة",
    }
}

fn desc(k: Junk) -> &'static str {
    match k {
        Junk::UserTemp => "ما تتركه البرامج والمثبّتات بعد انتهائها. يبقى ما تغيّر خلال آخر 24 ساعة.",
        Junk::Thumbnails => "معاينات الصور التي يعرضها المستكشف. يعيد إنشاءها حين تفتح المجلد.",
        Junk::ShaderCache => "يعيد Windows وبرنامج تشغيل الرسوميات بناءها. قد تبطؤ الألعاب قليلًا في أول تشغيل.",
        Junk::CrashDumps => "ما يُحفظ حين يتوقف برنامج فجأة. لا حاجة إليه ما لم يطلبه منك الدعم الفني.",
        Junk::BrowserCache => "صفحات وصور محفوظة لتسريع التصفح. تبقى كلمات المرور والسجل وتسجيلات الدخول.",
        Junk::RecycleBin => "ما حذفته من قبل. يُحذف نهائيًا ولا يمكن استرجاعه.",
        Junk::WindowsTemp => "ملفات مؤقتة للنظام والخدمات. يبقى ما تغيّر خلال آخر 24 ساعة.",
        Junk::UpdateCache => "تحديثات ثُبّتت ولم تعد لازمة. يعيد Windows تنزيل ما يحتاجه.",
        Junk::SystemErrorReports => "تقارير الأعطال التي يجمعها Windows لإرسالها إلى Microsoft.",
        Junk::MemoryDumps => "ما يحفظه Windows عند الشاشة الزرقاء. يفيد الفني في معرفة السبب.",
    }
}

fn icon(k: Junk) -> &'static str {
    match k {
        Junk::UserTemp | Junk::WindowsTemp => "\u{E8B7}",
        Junk::Thumbnails => "\u{E91B}",
        Junk::ShaderCache => "\u{E7FC}",
        Junk::CrashDumps | Junk::SystemErrorReports => "\u{EBE8}",
        Junk::BrowserCache => "\u{E774}",
        Junk::RecycleBin => "\u{E74D}",
        Junk::UpdateCache => "\u{E895}",
        Junk::MemoryDumps => "\u{E964}",
    }
}

fn files_ar(n: u64) -> String {
    count_ar(n as usize, "ملف واحد", "ملفان", "ملفات", "ملفًا")
}

impl Cleaner {
    pub fn new() -> Self {
        let drives = rwm_win::hardware::disks();
        let system = std::env::var("SystemDrive").unwrap_or_else(|_| "C:".into()).to_uppercase();
        let drive = drives.iter().find(|d| d.letter.eq_ignore_ascii_case(&system)).or(drives.first()).map(|d| d.letter.clone()).unwrap_or(system);
        Self {
            sizes: BTreeMap::new(),
            measuring: BTreeSet::new(),
            selected: Junk::ALL.into_iter().filter(|k| k.default_on()).collect(),
            cleaning: false,
            pending: None,
            drives,
            drive,
            tree: None,
            scanning: None,
            dir: 0,
            mode: 0,
            dup_where: String::new(),
            dup_scan: None,
            dups: None,
            dup_keep: std::collections::HashMap::new(),
            sxs: None,
            sxs_busy: None,
        }
    }

    // ---------------------------------------------------------------- junk

    pub fn toggle(&mut self, id: &str) {
        if let Some(k) = Junk::from_id(id)
            && !self.selected.remove(&k)
        {
            self.selected.insert(k);
        }
    }

    /// Selected categories that hold something (or whose size is unknown: no permission yet).
    pub fn to_clean(&self) -> Vec<Junk> {
        self.selected
            .iter()
            .copied()
            .filter(|k| self.sizes.get(k).is_some_and(|s| s.bytes > 0 || (s.denied && k.for_all_users())))
            .collect()
    }

    pub fn selected_bytes(&self) -> u64 {
        self.selected.iter().filter_map(|k| self.sizes.get(k)).map(|s| s.bytes).sum()
    }

    pub fn junk_items(&self) -> Vec<JunkItem> {
        let mut out = Vec::new();
        for (heading, machine) in [("لهذا المستخدم", false), ("لكل المستخدمين", true)] {
            out.push(JunkItem { kind: 0, title: heading.into(), ..Default::default() });
            for k in Junk::ALL.into_iter().filter(|k| k.for_all_users() == machine) {
                let size = self.sizes.get(&k);
                let measuring = self.measuring.contains(&k);
                let mut note = String::new();
                if let Some(s) = size {
                    if !s.busy.is_empty() {
                        note = format!("تخطّينا {} لأنه مفتوح. أغلقه ثم أعد الحساب.", s.busy.join(" و"));
                    } else if s.denied && s.bytes == 0 {
                        note = "يظهر الحجم بعد إذن المسؤول، ويُطلب الإذن عند التنظيف.".into();
                    }
                }
                out.push(JunkItem {
                    kind: 1,
                    id: k.id().into(),
                    icon: icon(k).into(),
                    title: title(k).into(),
                    desc: desc(k).into(),
                    size: match size {
                        _ if measuring => "".into(),
                        Some(s) if (s.denied || !s.busy.is_empty()) && s.bytes == 0 => "—".into(),
                        Some(s) if s.bytes == 0 => "فارغ".into(),
                        Some(s) => size_ar(s.bytes).into(),
                        None => "".into(),
                    },
                    files: match size {
                        Some(s) if !measuring && s.files > 0 => files_ar(s.files).into(),
                        _ => "".into(),
                    },
                    note: note.into(),
                    checked: self.selected.contains(&k),
                    measuring,
                    admin: machine,
                    permanent: k == Junk::RecycleBin,
                });
            }
        }
        out.push(JunkItem { kind: 0, title: "تنظيف أعمق".into(), ..Default::default() });
        out.push(JunkItem { kind: 3, ..Default::default() });
        out.push(JunkItem { kind: 2, ..Default::default() });
        out
    }

    /// (headline, detail, can clean) of the component store card.
    pub fn sxs_text(&self) -> (String, String, bool) {
        match (&self.sxs_busy, &self.sxs) {
            (Some(true), _) => ("يعمل DISM على التنظيف…".into(), "قد يستغرق من دقائق إلى نصف ساعة. لا تُطفئ الجهاز.".into(), false),
            (Some(false), _) => ("يحلّل DISM المخزن…".into(), "يستغرق عادة دقيقة أو اثنتين.".into(), false),
            (None, None) => (
                "مخزن مكونات Windows (WinSxS)".into(),
                "نسخ قديمة من مكونات النظام تبقى بعد التحديثات. يحلّلها DISM أولًا، ويحتاج ذلك إذن المسؤول.".into(),
                false,
            ),
            (None, Some(r)) => {
                let spare = r.backups_and_disabled + r.cache_and_temporary;
                let head = format!("الحجم الفعلي {}، ومنه {} مشترك مع Windows", size_ar(r.actual), size_ar(r.shared_with_windows));
                let detail = if r.cleanup_recommended {
                    format!("يُنصح بالتنظيف: {} من الحزم القديمة، وقد يوفّر حتى {}.", count_ar(r.reclaimable_packages as usize, "حزمة واحدة", "حزمتان", "حزم", "حزمة"), size_ar(spare))
                } else {
                    "لا حاجة إلى التنظيف الآن.".to_string()
                };
                (head, detail, r.cleanup_recommended)
            }
        }
    }

    pub fn junk_headline(&self) -> (String, String) {
        if self.cleaning {
            return ("جارٍ التنظيف…".into(), "قد يستغرق ذلك دقيقة إن كانت الملفات كثيرة.".into());
        }
        let n = self.selected.len();
        let bytes = self.selected_bytes();
        let unknown = self.selected.iter().any(|k| self.sizes.get(k).is_some_and(|s| s.denied && s.bytes == 0));
        let head = if !self.measuring.is_empty() && self.sizes.is_empty() {
            "جارٍ حساب الأحجام…".to_string()
        } else if bytes == 0 && !unknown {
            "لا شيء لتنظيفه في ما حدّدته".to_string()
        } else {
            format!("يمكن تحرير {}{}", size_ar(bytes), if unknown { " أو أكثر" } else { "" })
        };
        let sub = if !self.measuring.is_empty() {
            format!("ما زال الحساب جاريًا في {}.", count_ar(self.measuring.len(), "فئة واحدة", "فئتين", "فئات", "فئة"))
        } else {
            format!("من {} محددة. الحذف نهائي، لكنها ملفات تعيد البرامج إنشاءها عند الحاجة.", count_ar(n, "فئة واحدة", "فئتين", "فئات", "فئة"))
        };
        (head, sub)
    }

    /// Wording of the confirmation dialog for cleaning `kinds`.
    pub fn clean_prompt(&self, kinds: &[Junk]) -> (String, String) {
        let bytes: u64 = kinds.iter().filter_map(|k| self.sizes.get(k)).map(|s| s.bytes).sum();
        let names: Vec<&str> = kinds.iter().map(|&k| title(k)).collect();
        let mut body = format!("سيُحذف: {}. لا يمكن التراجع عن الحذف.", names.join("، "));
        if kinds.contains(&Junk::RecycleBin) {
            body.push_str(" وستُفرَّغ سلة المحذوفات نهائيًا.");
        }
        if kinds.iter().any(|k| k.for_all_users()) && !rwm_win::process::is_elevated() {
            body.push_str(" سيطلب Windows إذن المسؤول لملفات النظام.");
        }
        (format!("حذف {}؟", size_ar(bytes)), body)
    }

    // ---------------------------------------------------------------- disk space

    pub fn drive_chips(&self) -> Vec<CategoryItem> {
        // reversed: the first drive sits on the right
        self.drives
            .iter()
            .rev()
            .map(|d| CategoryItem {
                id: d.letter.clone().into(),
                label: format!("القرص {}", ltr(&d.letter)).into(),
                status: format!("{} فارغة من {}", size_ar(d.free), size_ar(d.total)).into(),
                progress: if d.total > 0 { 1.0 - d.free as f32 / d.total as f32 } else { 0.0 },
                ..Default::default()
            })
            .collect()
    }

    pub fn scan_text(&self) -> String {
        let Some(p) = &self.scanning else { return String::new() };
        let files = p.files.load(Ordering::Relaxed);
        format!("جارٍ فحص {}… {}، {}", ltr(&self.drive), files_ar(files), size_ar(p.bytes.load(Ordering::Relaxed)))
    }

    pub fn crumbs(&self) -> Vec<CrumbItem> {
        let Some(t) = &self.tree else { return Vec::new() };
        // deepest first: in a right-to-left row the root then sits on the right
        t.chain(self.dir)
            .into_iter()
            .rev()
            .map(|d| CrumbItem { id: d as i32, name: ltr(&t.dirs[d as usize].name).into() })
            .collect()
    }

    pub fn disk_summary(&self) -> String {
        let Some(t) = &self.tree else { return String::new() };
        let d = &t.dirs[self.dir as usize];
        let mut s = format!("{} في {}", size_ar(d.bytes), files_ar(d.files));
        if self.dir == 0 {
            s.push_str(&format!("، فُحص في {:.0} ثانية", t.took.as_secs_f64().max(1.0)));
            if t.denied > 0 {
                s.push_str(&format!(
                    "، وتعذّرت قراءة {}{}",
                    count_ar(t.denied as usize, "مجلد واحد", "مجلدين", "مجلدات", "مجلدًا"),
                    if rwm_win::process::is_elevated() { "" } else { " (شغّل البرنامج كمسؤول لنتيجة أدق)" }
                ));
            }
        }
        s
    }

    pub fn open_dir(&mut self, id: i32) {
        if let Some(t) = &self.tree
            && id >= 0
            && (id as usize) < t.dirs.len()
        {
            self.dir = id as u32;
            self.mode = 0;
        }
    }

    fn file_key(dir: u32, name: &str) -> String {
        format!("f:{dir}:{name}")
    }

    pub fn disk_items(&self) -> Vec<DiskItem> {
        let Some(t) = &self.tree else { return Vec::new() };
        let mut out = Vec::new();
        if self.mode == 1 {
            let max = t.largest.first().map(|l| l.2).unwrap_or(1).max(1);
            for (d, name, size) in &t.largest {
                let path = t.path(*d).join(&**name);
                out.push(DiskItem {
                    kind: 2,
                    key: Self::file_key(*d, name).into(),
                    name: ltr(name).into(),
                    detail: ltr(&t.path(*d).to_string_lossy()).into(),
                    size: size_ar(*size).into(),
                    share: *size as f32 / max as f32,
                    percent: "".into(),
                    protected: rwm_win::files::is_protected(&path),
                });
            }
        } else {
            let here = &t.dirs[self.dir as usize];
            let total = here.bytes.max(1);
            let mut rows: Vec<(u64, DiskItem)> = Vec::new();
            for c in t.children(self.dir) {
                let d = &t.dirs[c as usize];
                rows.push((
                    d.bytes,
                    DiskItem {
                        kind: 1,
                        key: format!("d:{c}").into(),
                        name: ltr(&d.name).into(),
                        detail: if d.denied {
                            "تعذّرت قراءته".into()
                        } else if d.files == 0 {
                            "فارغ".into()
                        } else {
                            files_ar(d.files).into()
                        },
                        size: size_ar(d.bytes).into(),
                        share: 0.0,
                        percent: "".into(),
                        protected: rwm_win::files::is_protected(&t.path(c)),
                    },
                ));
            }
            let dir_path = t.path(self.dir);
            for (name, size) in &here.big {
                rows.push((
                    *size,
                    DiskItem {
                        kind: 2,
                        key: Self::file_key(self.dir, name).into(),
                        name: ltr(name).into(),
                        detail: "".into(),
                        size: size_ar(*size).into(),
                        share: 0.0,
                        percent: "".into(),
                        protected: rwm_win::files::is_protected(&dir_path.join(&**name)),
                    },
                ));
            }
            let (big_bytes, big_n) = here.big.iter().fold((0u64, 0u64), |a, b| (a.0 + b.1, a.1 + 1));
            let rest = here.own_bytes.saturating_sub(big_bytes);
            let rest_n = here.own_files.saturating_sub(big_n);
            if rest_n > 0 {
                rows.push((
                    rest,
                    DiskItem {
                        kind: 3,
                        key: "".into(),
                        name: if big_n > 0 { "ملفات أصغر في هذا المجلد".into() } else { "ملفات هذا المجلد".into() },
                        detail: files_ar(rest_n).into(),
                        size: size_ar(rest).into(),
                        share: 0.0,
                        percent: "".into(),
                        protected: true,
                    },
                ));
            }
            rows.sort_by_key(|r| std::cmp::Reverse(r.0));
            let max = rows.first().map(|r| r.0).unwrap_or(1).max(1);
            for (bytes, mut item) in rows {
                item.share = bytes as f32 / max as f32;
                let pct = bytes as f64 * 100.0 / total as f64;
                item.percent = if pct >= 1.0 { format!("{pct:.0}٪") } else if bytes > 0 { "أقل من 1٪".into() } else { "".into() }.into();
                out.push(item);
            }
        }
        if !out.is_empty() {
            out.push(DiskItem { kind: 4, ..Default::default() });
        }
        out
    }

    /// Path and display name behind a row key.
    pub fn resolve(&self, key: &str) -> Option<(PathBuf, String)> {
        let t = self.tree.as_ref()?;
        if let Some(d) = key.strip_prefix("d:") {
            let d: u32 = d.parse().ok()?;
            return Some((t.path(d), t.dirs.get(d as usize)?.name.to_string()));
        }
        let (d, name) = key.strip_prefix("f:")?.split_once(':')?;
        let d: u32 = d.parse().ok()?;
        Some((t.path(d).join(name), name.to_string()))
    }

    pub fn size_of(&self, key: &str) -> u64 {
        let Some(t) = &self.tree else { return 0 };
        if let Some(d) = key.strip_prefix("d:").and_then(|d| d.parse::<usize>().ok()) {
            return t.dirs.get(d).map(|d| d.bytes).unwrap_or(0);
        }
        key.strip_prefix("f:")
            .and_then(|r| r.split_once(':'))
            .and_then(|(d, name)| {
                let d: usize = d.parse().ok()?;
                t.dirs.get(d)?.big.iter().find(|b| &*b.0 == name).map(|b| b.1)
            })
            .unwrap_or(0)
    }

    /// Forget a row's item after it went to the Recycle Bin.
    pub fn forget(&mut self, key: &str) {
        let Some(t) = &mut self.tree else { return };
        if let Some(d) = key.strip_prefix("d:").and_then(|d| d.parse::<u32>().ok()) {
            t.remove_dir(d);
            if t.chain(self.dir).contains(&d) {
                self.dir = t.dirs[d as usize].parent;
            }
        } else if let Some((d, name)) = key.strip_prefix("f:").and_then(|r| r.split_once(':'))
            && let Ok(d) = d.parse::<u32>()
        {
            t.remove_file(d, name);
        }
    }

    // ---------------------------------------------------------------- duplicates

    pub fn dup_roots(&self) -> Vec<PathBuf> {
        if self.dup_where.is_empty() {
            rwm_win::dupes::user_folders()
        } else {
            vec![PathBuf::from(format!("{}\\", self.dup_where))]
        }
    }

    pub fn dup_places(&self) -> Vec<CategoryItem> {
        // right to left: your folders first, then the drives
        let mut v: Vec<CategoryItem> = self
            .drives
            .iter()
            .rev()
            .map(|d| CategoryItem { id: d.letter.clone().into(), label: format!("القرص {}", ltr(&d.letter)).into(), ..Default::default() })
            .collect();
        v.push(CategoryItem { id: "".into(), label: "مجلداتك".into(), ..Default::default() });
        v
    }

    /// The copy kept by default: the oldest, then the one with the shortest path.
    fn default_keep(g: &rwm_win::dupes::Group) -> usize {
        (0..g.files.len()).min_by_key(|&i| (g.files[i].modified, g.files[i].path.as_os_str().len())).unwrap_or(0)
    }

    pub fn set_dups(&mut self, groups: Vec<rwm_win::dupes::Group>) {
        self.dup_keep = groups.iter().enumerate().map(|(i, g)| (i, Self::default_keep(g))).collect();
        self.dups = Some(groups);
    }

    pub fn keep(&mut self, key: &str) {
        if let Some((g, f)) = key.strip_prefix("f:").and_then(|r| r.split_once(':'))
            && let (Ok(g), Ok(f)) = (g.parse::<usize>(), f.parse::<usize>())
        {
            self.dup_keep.insert(g, f);
        }
    }

    pub fn dup_path(&self, key: &str) -> Option<PathBuf> {
        let (g, f) = key.strip_prefix("f:")?.split_once(':')?;
        Some(self.dups.as_ref()?.get(g.parse::<usize>().ok()?)?.files.get(f.parse::<usize>().ok()?)?.path.clone())
    }

    /// Every copy except the kept one, in the groups shown.
    pub fn extra_copies(&self) -> Vec<PathBuf> {
        let Some(groups) = &self.dups else { return Vec::new() };
        groups
            .iter()
            .enumerate()
            .take(DUP_GROUPS)
            .flat_map(|(i, g)| {
                let keep = self.dup_keep.get(&i).copied().unwrap_or(0);
                g.files.iter().enumerate().filter(move |(j, _)| *j != keep).map(|(_, f)| f.path.clone())
            })
            .collect()
    }

    pub fn extra_bytes(&self) -> u64 {
        self.dups.iter().flatten().take(DUP_GROUPS).map(|g| g.wasted()).sum()
    }

    /// Forget copies that went to the Recycle Bin.
    pub fn forget_copies(&mut self, gone: &[PathBuf]) {
        let Some(groups) = self.dups.take() else { return };
        let left: Vec<_> = groups
            .into_iter()
            .map(|mut g| {
                g.files.retain(|f| !gone.contains(&f.path));
                g
            })
            .filter(|g| g.files.len() > 1)
            .collect();
        self.set_dups(left);
    }

    pub fn dup_text(&self) -> String {
        if let Some(p) = &self.dup_scan {
            use std::sync::atomic::Ordering::Relaxed;
            let files = p.files.load(Relaxed);
            return if p.stage.load(Relaxed) == 0 {
                format!("جارٍ جمع الملفات… {}", files_ar(files))
            } else {
                let total = p.to_compare.load(Relaxed).max(1);
                let pct = (p.compared.load(Relaxed) as f64 * 100.0 / total as f64).min(100.0);
                format!("جارٍ مقارنة المحتوى… {:.0}٪ من الملفات المتشابهة في الحجم", pct)
            };
        }
        let Some(groups) = &self.dups else { return String::new() };
        if groups.is_empty() {
            return "لا توجد ملفات مكررة هنا.".into();
        }
        let shown = groups.len().min(DUP_GROUPS);
        let mut s = format!(
            "{}، ونقل النسخ الزائدة يوفّر {}",
            count_ar(groups.len(), "ملف له نسخ", "ملفان لهما نسخ", "ملفات لها نسخ", "ملفًا لها نسخ"),
            size_ar(self.extra_bytes())
        );
        if shown < groups.len() {
            s.push_str(&format!(". تظهر أكبر {shown} الآن"));
        }
        s
    }

    pub fn dup_items(&self) -> Vec<DupItem> {
        let Some(groups) = &self.dups else { return Vec::new() };
        let mut out = Vec::new();
        for (i, g) in groups.iter().enumerate().take(DUP_GROUPS) {
            let name = g.files[0].path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
            out.push(DupItem {
                kind: 0,
                key: format!("g:{i}").into(),
                title: ltr(&name).into(),
                detail: format!("{} من {}، ونقل الزائد يوفّر {}", count_ar(g.files.len(), "نسخة واحدة", "نسختان", "نسخ", "نسخة"), size_ar(g.size), size_ar(g.wasted())).into(),
                keep: false,
            });
            let keep = self.dup_keep.get(&i).copied().unwrap_or(0);
            for (j, f) in g.files.iter().enumerate() {
                let folder = f.path.parent().map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
                let file = f.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                out.push(DupItem {
                    kind: 1,
                    key: format!("f:{i}:{j}").into(),
                    title: ltr(&file).into(),
                    detail: ltr(&folder).into(),
                    keep: j == keep,
                });
            }
        }
        if !out.is_empty() {
            out.push(DupItem { kind: 2, ..Default::default() });
        }
        out
    }

    // ---------------------------------------------------------------- home

    pub fn tool_cards(&self) -> Vec<CategoryItem> {
        let junk = if self.sizes.is_empty() {
            "ملفات مؤقتة وذاكرات تخزين".to_string()
        } else {
            format!("يمكن تحرير {}", size_ar(self.selected_bytes()))
        };
        let disk = self
            .drives
            .iter()
            .find(|d| d.letter == self.drive)
            .map(|d| format!("{} فارغة على {}", size_ar(d.free), ltr(&d.letter)))
            .unwrap_or_else(|| "ما يشغل مساحة أقراصك".into());
        let dups = match &self.dups {
            Some(g) if !g.is_empty() => format!("يمكن توفير {}", size_ar(self.extra_bytes())),
            Some(_) => "لا توجد ملفات مكررة".into(),
            None => "نسخ مكررة في مجلداتك".into(),
        };
        [("cleaner", "التنظيف", "\u{E74D}", junk), ("disk", "مساحة القرص", "\u{EDA2}", disk), ("duplicates", "الملفات المكررة", "\u{E8C8}", dups)]
            .into_iter()
            .map(|(id, label, icon, status)| CategoryItem {
                id: id.into(),
                label: label.into(),
                icon: icon.into(),
                status: status.into(),
                progress: -1.0,
                ..Default::default()
            })
            .collect()
    }
}
