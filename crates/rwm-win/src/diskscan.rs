//! Disk space analyzer: a parallel walk of one folder tree into a compact arena.
//!
//! Folders are kept as nodes. Files are not, to keep memory small on a drive with
//! millions of them: each folder keeps its totals, and the names of its own files of
//! 1 MB or more (at most a dozen); the whole tree keeps its 100 largest files.
//! Junctions and symbolic links are not followed, so nothing is counted twice through
//! them; cloud files that are not on this disk count as zero.

use std::cmp::Reverse;
use std::collections::BinaryHeap;
use std::io;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Condvar, Mutex};
use std::time::{Duration, Instant};
use windows::Win32::Foundation::ERROR_FILE_NOT_FOUND;
use windows::Win32::Storage::FileSystem::{
    FIND_FIRST_EX_LARGE_FETCH, FindClose, FindExInfoBasic, FindExSearchNameMatch, FindFirstFileExW, FindNextFileW, WIN32_FIND_DATAW,
};
use windows::core::PCWSTR;

pub const NONE: u32 = u32::MAX;
const BIG: u64 = 1 << 20;
const BIG_PER_DIR: usize = 12;
const LARGEST: usize = 100;

const ATTR_DIRECTORY: u32 = 0x10;
const ATTR_REPARSE: u32 = 0x400;
const ATTR_OFFLINE: u32 = 0x1000;
const ATTR_RECALL_ON_OPEN: u32 = 0x4_0000;
const ATTR_RECALL_ON_DATA_ACCESS: u32 = 0x40_0000;
/// Junctions, symbolic links and mount points carry this bit in their reparse tag.
const TAG_NAME_SURROGATE: u32 = 0x2000_0000;

#[derive(Debug, Clone)]
pub struct Dir {
    pub name: Box<str>,
    pub parent: u32,
    pub first_child: u32,
    pub next_sibling: u32,
    /// Whole subtree.
    pub bytes: u64,
    pub files: u64,
    /// This folder's own files.
    pub own_bytes: u64,
    pub own_files: u64,
    /// The folder could not be listed.
    pub denied: bool,
    /// Own files of 1 MB or more, largest first.
    pub big: Vec<(Box<str>, u64)>,
}

#[derive(Debug, Clone)]
pub struct Tree {
    pub root: PathBuf,
    pub dirs: Vec<Dir>,
    /// (folder, file name, size), largest first.
    pub largest: Vec<(u32, Box<str>, u64)>,
    pub denied: u32,
    pub took: Duration,
}

#[derive(Default)]
pub struct Progress {
    pub files: AtomicU64,
    pub bytes: AtomicU64,
    pub cancel: AtomicBool,
}

struct Listing {
    dirs: Vec<Box<str>>,
    files: u64,
    bytes: u64,
    big: Vec<(Box<str>, u64)>,
}

fn wide(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// `\\?\` form, so paths longer than 260 characters still work.
fn long(path: &Path) -> String {
    let s = path.to_string_lossy().replace('/', "\\");
    if s.starts_with(r"\\") { s } else { format!(r"\\?\{s}") }
}

fn list(path: &Path) -> io::Result<Listing> {
    let pattern = wide(&format!("{}\\*", long(path).trim_end_matches('\\')));
    let mut data = WIN32_FIND_DATAW::default();
    let mut out = Listing { dirs: Vec::new(), files: 0, bytes: 0, big: Vec::new() };
    let handle = match unsafe {
        FindFirstFileExW(
            PCWSTR(pattern.as_ptr()),
            FindExInfoBasic,
            &mut data as *mut _ as *mut _,
            FindExSearchNameMatch,
            None,
            FIND_FIRST_EX_LARGE_FETCH,
        )
    } {
        Ok(h) => h,
        Err(e) if e.code() == ERROR_FILE_NOT_FOUND.to_hresult() => return Ok(out),
        Err(e) => return Err(io::Error::from_raw_os_error(e.code().0 & 0xFFFF)),
    };
    loop {
        let len = data.cFileName.iter().position(|&c| c == 0).unwrap_or(data.cFileName.len());
        let name = String::from_utf16_lossy(&data.cFileName[..len]);
        let attrs = data.dwFileAttributes;
        let surrogate = attrs & ATTR_REPARSE != 0 && data.dwReserved0 & TAG_NAME_SURROGATE != 0;
        if name != "." && name != ".." && !surrogate {
            if attrs & ATTR_DIRECTORY != 0 {
                out.dirs.push(name.into());
            } else {
                let size = if attrs & (ATTR_OFFLINE | ATTR_RECALL_ON_OPEN | ATTR_RECALL_ON_DATA_ACCESS) != 0 {
                    0
                } else {
                    ((data.nFileSizeHigh as u64) << 32) | data.nFileSizeLow as u64
                };
                out.files += 1;
                out.bytes += size;
                if size >= BIG {
                    out.big.push((name.into(), size));
                }
            }
        }
        if unsafe { FindNextFileW(handle, &mut data) }.is_err() {
            break;
        }
    }
    let _ = unsafe { FindClose(handle) };
    Ok(out)
}

struct Shared {
    dirs: Vec<Dir>,
    queue: Vec<(u32, PathBuf)>,
    active: usize,
    largest: BinaryHeap<Reverse<(u64, u32, Box<str>)>>,
    denied: u32,
}

fn new_dir(name: Box<str>, parent: u32) -> Dir {
    Dir { name, parent, first_child: NONE, next_sibling: NONE, bytes: 0, files: 0, own_bytes: 0, own_files: 0, denied: false, big: Vec::new() }
}

fn worker(state: &Mutex<Shared>, cv: &Condvar, progress: &Progress) {
    loop {
        let (idx, path) = {
            let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
            loop {
                if progress.cancel.load(Ordering::Relaxed) {
                    cv.notify_all();
                    return;
                }
                if let Some(job) = s.queue.pop() {
                    s.active += 1;
                    break job;
                }
                if s.active == 0 {
                    cv.notify_all();
                    return;
                }
                s = cv.wait(s).unwrap_or_else(|p| p.into_inner());
            }
        };
        let listing = list(&path);
        let mut s = state.lock().unwrap_or_else(|p| p.into_inner());
        match listing {
            Err(_) => {
                s.dirs[idx as usize].denied = true;
                s.denied += 1;
            }
            Ok(mut l) => {
                progress.files.fetch_add(l.files, Ordering::Relaxed);
                progress.bytes.fetch_add(l.bytes, Ordering::Relaxed);
                for (name, size) in &l.big {
                    if s.largest.len() < LARGEST {
                        s.largest.push(Reverse((*size, idx, name.clone())));
                    } else if s.largest.peek().is_some_and(|Reverse(m)| m.0 < *size) {
                        s.largest.pop();
                        s.largest.push(Reverse((*size, idx, name.clone())));
                    }
                }
                l.big.sort_by_key(|b| Reverse(b.1));
                l.big.truncate(BIG_PER_DIR);
                let d = &mut s.dirs[idx as usize];
                (d.own_files, d.own_bytes, d.files, d.bytes, d.big) = (l.files, l.bytes, l.files, l.bytes, l.big);
                for name in l.dirs {
                    let child = s.dirs.len() as u32;
                    let mut node = new_dir(name, idx);
                    node.next_sibling = s.dirs[idx as usize].first_child;
                    let child_path = path.join(&*node.name);
                    s.dirs.push(node);
                    s.dirs[idx as usize].first_child = child;
                    s.queue.push((child, child_path));
                }
            }
        }
        s.active -= 1;
        cv.notify_all();
    }
}

/// Walk `root`. Cancelled walks return `ErrorKind::Interrupted`.
pub fn scan(root: &Path, progress: &Progress) -> io::Result<Tree> {
    let start = Instant::now();
    if !root.is_dir() {
        return Err(io::Error::new(io::ErrorKind::NotFound, format!("{} is not a folder", root.display())));
    }
    let name: Box<str> = root.to_string_lossy().trim_end_matches('\\').into();
    let state = Mutex::new(Shared {
        dirs: vec![new_dir(name, NONE)],
        queue: vec![(0, root.to_path_buf())],
        active: 0,
        largest: BinaryHeap::new(),
        denied: 0,
    });
    let cv = Condvar::new();
    let threads = std::thread::available_parallelism().map(|n| n.get()).unwrap_or(4).clamp(4, 8);
    std::thread::scope(|sc| {
        for _ in 0..threads {
            sc.spawn(|| worker(&state, &cv, progress));
        }
    });
    if progress.cancel.load(Ordering::Relaxed) {
        return Err(io::Error::new(io::ErrorKind::Interrupted, "scan cancelled"));
    }
    let s = state.into_inner().unwrap_or_else(|p| p.into_inner());
    let mut dirs = s.dirs;
    // Children always come after their parent, so one backward pass sums every subtree.
    for i in (1..dirs.len()).rev() {
        let (b, f, p) = (dirs[i].bytes, dirs[i].files, dirs[i].parent as usize);
        dirs[p].bytes += b;
        dirs[p].files += f;
    }
    let mut largest: Vec<_> = s.largest.into_iter().map(|Reverse((size, dir, name))| (dir, name, size)).collect();
    largest.sort_by_key(|l| Reverse(l.2));
    Ok(Tree { root: root.to_path_buf(), dirs, largest, denied: s.denied, took: start.elapsed() })
}

impl Tree {
    pub fn children(&self, i: u32) -> impl Iterator<Item = u32> + '_ {
        let mut next = self.dirs[i as usize].first_child;
        std::iter::from_fn(move || {
            (next != NONE).then(|| {
                let c = next;
                next = self.dirs[c as usize].next_sibling;
                c
            })
        })
    }

    /// Folders from the root down to `i`, both included.
    pub fn chain(&self, i: u32) -> Vec<u32> {
        let mut out = vec![i];
        let mut p = self.dirs[i as usize].parent;
        while p != NONE {
            out.push(p);
            p = self.dirs[p as usize].parent;
        }
        out.reverse();
        out
    }

    pub fn path(&self, i: u32) -> PathBuf {
        let mut p = self.root.clone();
        for d in self.chain(i).into_iter().skip(1) {
            p.push(&*self.dirs[d as usize].name);
        }
        p
    }

    fn is_within(&self, mut d: u32, ancestor: u32) -> bool {
        while d != NONE {
            if d == ancestor {
                return true;
            }
            d = self.dirs[d as usize].parent;
        }
        false
    }

    fn subtract(&mut self, from: u32, bytes: u64, files: u64) {
        let mut p = from;
        while p != NONE {
            let d = &mut self.dirs[p as usize];
            d.bytes = d.bytes.saturating_sub(bytes);
            d.files = d.files.saturating_sub(files);
            p = d.parent;
        }
    }

    /// Forget a folder that was deleted.
    pub fn remove_dir(&mut self, i: u32) {
        let parent = self.dirs[i as usize].parent;
        if parent == NONE {
            return;
        }
        let (bytes, files) = (self.dirs[i as usize].bytes, self.dirs[i as usize].files);
        self.subtract(parent, bytes, files);
        // unlink from the parent's list
        let next = self.dirs[i as usize].next_sibling;
        if self.dirs[parent as usize].first_child == i {
            self.dirs[parent as usize].first_child = next;
        } else {
            let mut c = self.dirs[parent as usize].first_child;
            while c != NONE {
                if self.dirs[c as usize].next_sibling == i {
                    self.dirs[c as usize].next_sibling = next;
                    break;
                }
                c = self.dirs[c as usize].next_sibling;
            }
        }
        let gone: Vec<bool> = self.largest.iter().map(|l| self.is_within(l.0, i)).collect();
        let mut it = gone.into_iter();
        self.largest.retain(|_| !it.next().unwrap_or(false));
    }

    /// Forget a file that was deleted.
    pub fn remove_file(&mut self, dir: u32, name: &str) {
        let d = &mut self.dirs[dir as usize];
        let Some(pos) = d.big.iter().position(|b| &*b.0 == name) else { return };
        let (_, size) = d.big.remove(pos);
        d.own_bytes = d.own_bytes.saturating_sub(size);
        d.own_files = d.own_files.saturating_sub(1);
        self.subtract(dir, size, 1);
        self.largest.retain(|l| !(l.0 == dir && &*l.1 == name));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scans_a_small_tree() {
        let base = std::env::temp_dir().join(format!("rwm-scan-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);
        std::fs::create_dir_all(base.join("a").join("deep")).unwrap();
        std::fs::create_dir_all(base.join("b")).unwrap();
        std::fs::write(base.join("a").join("deep").join("big.bin"), vec![0u8; 2 << 20]).unwrap();
        std::fs::write(base.join("b").join("small.txt"), b"hello").unwrap();
        std::fs::write(base.join("top.txt"), b"123").unwrap();
        let _ = std::process::Command::new("cmd").args(["/C", "mklink", "/J"]).arg(base.join("loop")).arg(&base).output();

        let mut t = scan(&base, &Progress::default()).unwrap();
        assert_eq!(t.dirs[0].files, 3, "the junction back to the root is not followed");
        assert_eq!(t.dirs[0].bytes, (2 << 20) + 5 + 3);
        assert_eq!(t.largest.len(), 1);
        let (dir, name, _) = t.largest[0].clone();
        assert_eq!(&*name, "big.bin");
        assert_eq!(t.path(dir), base.join("a").join("deep"));
        let a = t.children(0).find(|&c| &*t.dirs[c as usize].name == "a").unwrap();
        t.remove_dir(a);
        assert_eq!(t.dirs[0].bytes, 8);
        assert!(t.largest.is_empty());
        assert_eq!(t.children(0).count(), 1);
        let _ = std::fs::remove_dir(base.join("loop"));
        let _ = std::fs::remove_dir_all(&base);
    }
}
