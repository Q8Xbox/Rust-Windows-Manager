//! Duplicate files: same size, then same first 64 KB, then same whole content, and
//! finally a byte-by-byte comparison, so a hash collision can never pass for a copy.
//! Hard links (one file under two names) are not duplicates and are left out, as are
//! cloud files not on this disk (reading them would download them) and system folders.

use std::collections::HashMap;
use std::fs::File;
use std::hash::Hasher;
use std::io::{self, Read};
use std::os::windows::fs::MetadataExt;
use std::os::windows::io::AsRawHandle;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU64, Ordering};
use windows::Win32::Foundation::HANDLE;
use windows::Win32::Storage::FileSystem::{BY_HANDLE_FILE_INFORMATION, GetFileInformationByHandle};

const ATTR_SYSTEM: u32 = 0x4;
const ATTR_REPARSE: u32 = 0x400;
const ATTR_OFFLINE: u32 = 0x1000;
const ATTR_RECALL_ON_OPEN: u32 = 0x4_0000;
const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
const HEAD: usize = 64 * 1024;

#[derive(Debug, Clone, PartialEq)]
pub struct DupFile {
    pub path: PathBuf,
    /// Last change, Unix seconds.
    pub modified: i64,
}

#[derive(Debug, Clone)]
pub struct Group {
    pub size: u64,
    pub files: Vec<DupFile>,
}

impl Group {
    /// Space freed by keeping one copy.
    pub fn wasted(&self) -> u64 {
        self.size * (self.files.len() as u64).saturating_sub(1)
    }
}

/// 0 listing files, 1 comparing contents.
#[derive(Default)]
pub struct Progress {
    pub stage: AtomicU8,
    pub files: AtomicU64,
    pub compared: AtomicU64,
    pub to_compare: AtomicU64,
    pub cancel: AtomicBool,
}

fn cancelled(p: &Progress) -> io::Result<()> {
    if p.cancel.load(Ordering::Relaxed) { Err(io::Error::new(io::ErrorKind::Interrupted, "search cancelled")) } else { Ok(()) }
}

/// `guard`: skip Windows, program and AppData folders met on the way (when the walk
/// starts outside them, e.g. at a drive root): those are not the user's copies to tidy.
fn walk(dir: &Path, guard: bool, min: u64, out: &mut Vec<(u64, DupFile)>, p: &Progress) -> io::Result<()> {
    cancelled(p)?;
    let Ok(rd) = std::fs::read_dir(dir) else { return Ok(()) };
    for e in rd.flatten() {
        let Ok(md) = e.metadata() else { continue };
        let a = md.file_attributes();
        if a & ATTR_REPARSE != 0 {
            continue;
        }
        if md.is_dir() {
            let sub = e.path();
            if !(guard && crate::files::is_protected(&sub)) {
                walk(&sub, guard, min, out, p)?;
            }
            continue;
        }
        p.files.fetch_add(1, Ordering::Relaxed);
        if md.len() < min || a & (ATTR_SYSTEM | ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0 {
            continue;
        }
        let modified = md.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_secs() as i64).unwrap_or(0);
        out.push((md.len(), DupFile { path: e.path(), modified }));
    }
    Ok(())
}

/// (volume serial, file index): the same for every hard link of one file.
fn file_id(f: &File) -> Option<(u32, u64)> {
    let mut info = BY_HANDLE_FILE_INFORMATION::default();
    unsafe { GetFileInformationByHandle(HANDLE(f.as_raw_handle()), &mut info) }.ok()?;
    Some((info.dwVolumeSerialNumber, ((info.nFileIndexHigh as u64) << 32) | info.nFileIndexLow as u64))
}

fn hash_head(path: &Path) -> Option<((u32, u64), u64)> {
    let mut f = File::open(path).ok()?;
    let id = file_id(&f)?;
    let mut buf = vec![0u8; HEAD];
    let mut n = 0;
    while n < HEAD {
        match f.read(&mut buf[n..]) {
            Ok(0) => break,
            Ok(k) => n += k,
            Err(_) => return None,
        }
    }
    let mut h = std::hash::DefaultHasher::new();
    h.write(&buf[..n]);
    Some((id, h.finish()))
}

fn hash_all(path: &Path, p: &Progress) -> Option<u64> {
    let mut f = File::open(path).ok()?;
    let mut buf = vec![0u8; 1 << 20];
    let mut h = std::hash::DefaultHasher::new();
    loop {
        if p.cancel.load(Ordering::Relaxed) {
            return None;
        }
        match f.read(&mut buf) {
            Ok(0) => return Some(h.finish()),
            Ok(k) => {
                h.write(&buf[..k]);
                p.compared.fetch_add(k as u64, Ordering::Relaxed);
            }
            Err(_) => return None,
        }
    }
}

/// True when both files hold exactly the same bytes.
pub fn same_content(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut fa, mut fb) = (File::open(a)?, File::open(b)?);
    if fa.metadata()?.len() != fb.metadata()?.len() {
        return Ok(false);
    }
    let (mut ba, mut bb) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let na = fa.read(&mut ba)?;
        if na == 0 {
            return Ok(fb.read(&mut bb[..1])? == 0);
        }
        fb.read_exact(&mut bb[..na])?;
        if ba[..na] != bb[..na] {
            return Ok(false);
        }
    }
}

/// Run `f` over `items` on a few threads (disks like a little parallelism, not a lot).
fn parallel<T: Sync, R: Send>(items: &[T], f: impl Fn(&T) -> R + Sync) -> Vec<R> {
    let next = std::sync::atomic::AtomicUsize::new(0);
    let out: Mutex<Vec<(usize, R)>> = Mutex::new(Vec::with_capacity(items.len()));
    std::thread::scope(|s| {
        for _ in 0..4 {
            s.spawn(|| {
                loop {
                    let i = next.fetch_add(1, Ordering::Relaxed);
                    let Some(it) = items.get(i) else { break };
                    let r = f(it);
                    out.lock().unwrap_or_else(|e| e.into_inner()).push((i, r));
                }
            });
        }
    });
    let mut v = out.into_inner().unwrap_or_else(|e| e.into_inner());
    v.sort_by_key(|x| x.0);
    v.into_iter().map(|x| x.1).collect()
}

/// Duplicate groups under `roots` among files of at least `min` bytes, most space wasted first.
pub fn find(roots: &[PathBuf], min: u64, p: &Progress) -> io::Result<Vec<Group>> {
    let mut all = Vec::new();
    for r in roots {
        // a drive root counts as protected itself, but its user folders do not
        let root_is_drive = r.parent().is_none();
        walk(r, root_is_drive || !crate::files::is_protected(r), min.max(1), &mut all, p)?;
    }
    // 1. same size
    let mut by_size: HashMap<u64, Vec<DupFile>> = HashMap::new();
    for (size, f) in all {
        by_size.entry(size).or_default().push(f);
    }
    let candidates: Vec<(u64, DupFile)> =
        by_size.into_iter().filter(|(_, v)| v.len() > 1).flat_map(|(s, v)| v.into_iter().map(move |f| (s, f))).collect();
    p.stage.store(1, Ordering::Relaxed);
    p.to_compare.store(candidates.iter().map(|c| c.0).sum(), Ordering::Relaxed);
    cancelled(p)?;

    // 2. same first 64 KB, one name per physical file
    let heads = parallel(&candidates, |(_, f)| hash_head(&f.path));
    let mut seen = std::collections::HashSet::new();
    let mut by_head: HashMap<(u64, u64), Vec<DupFile>> = HashMap::new();
    for ((size, f), h) in candidates.into_iter().zip(heads) {
        let Some((id, head)) = h else { continue };
        if seen.insert(id) {
            by_head.entry((size, head)).or_default().push(f);
        }
    }
    cancelled(p)?;

    // 3. same whole content (files up to 64 KB were read whole already)
    let second: Vec<(u64, u64, DupFile)> = by_head
        .into_iter()
        .filter(|(_, v)| v.len() > 1)
        .flat_map(|((s, h), v)| v.into_iter().map(move |f| (s, h, f)))
        .collect();
    let full = parallel(&second, |(s, h, f)| if *s as usize <= HEAD { Some(*h) } else { hash_all(&f.path, p) });
    cancelled(p)?;
    let mut by_full: HashMap<(u64, u64), Vec<DupFile>> = HashMap::new();
    for ((s, _, f), h) in second.into_iter().zip(full) {
        if let Some(h) = h {
            by_full.entry((s, h)).or_default().push(f);
        }
    }

    // 4. byte for byte against the first of each group
    let mut groups = Vec::new();
    for ((size, _), mut files) in by_full.into_iter().filter(|(_, v)| v.len() > 1) {
        cancelled(p)?;
        files.sort_by(|a, b| a.path.cmp(&b.path));
        let first = files[0].path.clone();
        let mut same = vec![files[0].clone()];
        for f in files.into_iter().skip(1) {
            if same_content(&first, &f.path).unwrap_or(false) {
                same.push(f);
            }
        }
        if same.len() > 1 {
            groups.push(Group { size, files: same });
        }
    }
    groups.sort_by_key(|g| std::cmp::Reverse(g.wasted()));
    Ok(groups)
}

/// The user's own folders: Desktop, Documents, Downloads, Pictures, Music and Videos.
pub fn user_folders() -> Vec<PathBuf> {
    let Some(home) = std::env::var_os("USERPROFILE").map(PathBuf::from) else { return Vec::new() };
    ["Desktop", "Documents", "Downloads", "Pictures", "Music", "Videos"].iter().map(|d| home.join(d)).filter(|p| p.is_dir()).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_copies_not_links() {
        let base = std::env::temp_dir().join(format!("rwm-dupes-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("sub")).unwrap();
        let data: Vec<u8> = (0..200_000u32).map(|i| (i % 251) as u8).collect();
        let mut other = data.clone();
        *other.last_mut().unwrap() ^= 1; // same size, same head, different tail
        std::fs::write(base.join("a.bin"), &data).unwrap();
        std::fs::write(base.join("sub").join("b.bin"), &data).unwrap();
        std::fs::write(base.join("c.bin"), &other).unwrap();
        std::fs::hard_link(base.join("a.bin"), base.join("a-link.bin")).unwrap();
        std::fs::write(base.join("small1.txt"), b"same").unwrap();
        std::fs::write(base.join("small2.txt"), b"same").unwrap();

        let groups = find(std::slice::from_ref(&base), 1000, &Progress::default()).unwrap();
        assert_eq!(groups.len(), 1, "{groups:?}");
        let g = &groups[0];
        assert_eq!(g.size, data.len() as u64);
        assert_eq!(g.files.len(), 2, "the hard link is not a second copy: {:?}", g.files);
        assert!(g.files.iter().any(|f| f.path.ends_with("b.bin")));
        assert_eq!(g.wasted(), data.len() as u64);
        let small = find(std::slice::from_ref(&base), 1, &Progress::default()).unwrap();
        assert_eq!(small.len(), 2, "tiny files count when the limit allows");
        let _ = std::fs::remove_dir_all(&base);
    }
}
