//! The HOSTS file, one host name at a time. Lines the app does not touch stay byte for
//! byte, comments and order included; a name is moved in place when it changes address or
//! is switched on or off (commented out), so undo puts it back where it was.
//!
//! The setting for a name (the virtual `Hosts` root) is its address, with `#` in front when
//! its line is commented out; absent when the file does not mention it.

use rwm_core::policy::{hosts_address, valid_host};
use rwm_core::{RegData, RegTarget};
use std::io;
use std::path::PathBuf;

pub fn path() -> PathBuf {
    let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    root.join(r"System32\drivers\etc\hosts")
}

/// One host name as the file has it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub host: String,
    pub addr: String,
    pub active: bool,
    pub comment: String,
}

impl Entry {
    /// Sends the name nowhere (0.0.0.0, 127.0.0.1, ::, ::1).
    pub fn blocks(&self) -> bool {
        matches!(self.addr.as_str(), "0.0.0.0" | "127.0.0.1" | "::" | "::1")
    }
}

struct Line<'a> {
    active: bool,
    addr: &'a str,
    hosts: Vec<&'a str>,
    comment: &'a str,
}

/// An entry line, active or commented out. A commented line counts only when it reads
/// exactly like an entry, so prose comments are never taken for one.
fn parse_line(line: &str) -> Option<Line<'_>> {
    let t = line.trim();
    let (active, body) = match t.strip_prefix('#') {
        Some(r) => (false, r.trim_start()),
        None => (true, t),
    };
    let (body, comment) = match body.find('#') {
        Some(i) => (&body[..i], body[i + 1..].trim()),
        None => (body, ""),
    };
    let mut parts = body.split_whitespace();
    let addr = parts.next()?;
    addr.parse::<std::net::IpAddr>().ok()?;
    let hosts: Vec<&str> = parts.collect();
    if hosts.is_empty() || (!active && !hosts.iter().all(|h| valid_host(&h.to_lowercase()))) {
        return None;
    }
    Some(Line { active, addr, hosts, comment })
}

/// The lines of the file with their line breaks.
fn lines(bytes: &[u8]) -> Vec<&[u8]> {
    bytes.split_inclusive(|b| *b == b'\n').collect()
}

/// The examples in the file Windows ships (`rhino.acme.com`, a commented `localhost`).
fn is_template(host: &str, active: bool) -> bool {
    !active && (host.ends_with(".acme.com") || host == "localhost")
}

/// Every host name in the file, in file order; for a name listed twice, the line in effect.
pub fn entries(bytes: &[u8]) -> Vec<Entry> {
    let mut out: Vec<Entry> = Vec::new();
    for raw in lines(bytes) {
        let text = String::from_utf8_lossy(raw);
        let Some(l) = parse_line(&text) else { continue };
        for h in &l.hosts {
            let host = h.to_lowercase();
            if is_template(&host, l.active) {
                continue;
            }
            let e = Entry { host: host.clone(), addr: l.addr.to_string(), active: l.active, comment: l.comment.to_string() };
            match out.iter_mut().find(|x| x.host == host) {
                // the first active line wins; a later active one replaces a commented one
                Some(x) if !x.active && e.active => *x = e,
                Some(_) => {}
                None => out.push(e),
            }
        }
    }
    out
}

/// The setting for `host`: its address (with `#` when commented out), or None.
pub fn lookup(bytes: &[u8], host: &str) -> Option<RegData> {
    entries(bytes).into_iter().find(|e| e.host == host).map(|e| RegData::Sz(if e.active { e.addr } else { format!("#{}", e.addr) }))
}

/// The file with `host` removed from every line it is on, then written as `entry` (address
/// and active) where it first was, or at the end. Other lines are untouched.
pub fn apply(bytes: &[u8], host: &str, entry: Option<(&str, bool)>) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len() + 64);
    let mut slot: Option<usize> = None;
    let mut eol: &[u8] = b"\r\n";
    for raw in lines(bytes) {
        let text = String::from_utf8_lossy(raw);
        let parsed = parse_line(&text).filter(|l| l.hosts.iter().any(|h| h.eq_ignore_ascii_case(host)) && !is_template(host, l.active));
        let Some(l) = parsed else {
            out.extend_from_slice(raw);
            continue;
        };
        let end: &[u8] = if raw.ends_with(b"\r\n") {
            b"\r\n"
        } else if raw.ends_with(b"\n") {
            b"\n"
        } else {
            b""
        };
        if !end.is_empty() {
            eol = end;
        }
        slot.get_or_insert(out.len());
        let rest: Vec<&str> = l.hosts.iter().copied().filter(|h| !h.eq_ignore_ascii_case(host)).collect();
        if !rest.is_empty() {
            let mut line = format!("{}{}\t{}", if l.active { "" } else { "# " }, l.addr, rest.join(" "));
            if !l.comment.is_empty() {
                line.push_str(&format!("\t# {}", l.comment));
            }
            out.extend_from_slice(line.as_bytes());
            out.extend_from_slice(if end.is_empty() { eol } else { end });
        }
    }
    if let Some((addr, active)) = entry {
        let line = format!("{}{}\t{}", if active { "" } else { "# " }, addr, host);
        let mut add = line.into_bytes();
        add.extend_from_slice(eol);
        match slot {
            Some(at) => {
                out.splice(at..at, add);
            }
            None => {
                if !out.is_empty() && !out.ends_with(b"\n") {
                    out.extend_from_slice(eol);
                }
                out.extend(add);
            }
        }
    }
    out
}

fn current() -> io::Result<Vec<u8>> {
    match std::fs::read(path()) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Vec::new()),
        r => r,
    }
}

pub fn read(t: &RegTarget) -> io::Result<Option<RegData>> {
    Ok(lookup(&current()?, &t.value))
}

/// Write the new file next to the old one, then swap it in (ReplaceFileW keeps the file's
/// permissions and attributes).
fn replace(bytes: &[u8]) -> io::Result<()> {
    use windows::Win32::Storage::FileSystem::{REPLACEFILE_WRITE_THROUGH, ReplaceFileW};
    use windows::core::HSTRING;
    let target = path();
    let tmp = target.with_file_name("hosts.rwm-new");
    std::fs::write(&tmp, bytes)?;
    if !target.exists() {
        return std::fs::rename(&tmp, &target);
    }
    let r = unsafe { ReplaceFileW(&HSTRING::from(target.as_os_str()), &HSTRING::from(tmp.as_os_str()), None, REPLACEFILE_WRITE_THROUGH, None, None) };
    if let Err(e) = r {
        let _ = std::fs::remove_file(&tmp);
        return Err(io::Error::other(format!("could not replace the HOSTS file: {e}")));
    }
    Ok(())
}

/// Set (`Some`) or remove (`None`) one host name; returns what it was.
pub fn write(t: &RegTarget, data: Option<&RegData>) -> io::Result<Option<RegData>> {
    let entry = match data {
        None => None,
        Some(RegData::Sz(s)) => {
            let (addr, active) = hosts_address(s).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("not an address: {s}")))?;
            Some((addr.to_string(), active))
        }
        Some(_) => return Err(io::Error::new(io::ErrorKind::InvalidInput, "a HOSTS entry is an address")),
    };
    let bytes = current()?;
    let before = lookup(&bytes, &t.value);
    let after = apply(&bytes, &t.value, entry.as_ref().map(|(a, on)| (a.as_str(), *on)));
    if after != bytes {
        replace(&after)?;
        crate::net::flush_dns_cache();
    }
    Ok(before)
}

#[cfg(test)]
mod tests {
    use super::*;

    const FILE: &[u8] = b"# Copyright (c) 1993-2009 Microsoft Corp.\r\n#\r\n#      102.54.94.97     rhino.acme.com          # source server\r\n#\t127.0.0.1       localhost\r\n\r\n0.0.0.0 ads.example.com tracker.example.com # blocked\r\n# 0.0.0.0\told.example.com\r\n10.0.0.5\tnas.lan";

    #[test]
    fn lists_entries_but_not_the_examples() {
        let e = entries(FILE);
        let names: Vec<&str> = e.iter().map(|x| x.host.as_str()).collect();
        assert_eq!(names, ["ads.example.com", "tracker.example.com", "old.example.com", "nas.lan"]);
        assert!(e[0].active && e[0].blocks() && e[0].comment == "blocked");
        assert!(!e[2].active);
        assert_eq!(lookup(FILE, "old.example.com"), Some(RegData::Sz("#0.0.0.0".into())));
        assert_eq!(lookup(FILE, "nope.example.com"), None);
    }

    #[test]
    fn edits_one_name_in_place_and_undoes_exactly() {
        // switch one name of a shared line off: it leaves the line and is written where it was
        let off = apply(FILE, "ads.example.com", Some(("0.0.0.0", false)));
        let text = String::from_utf8(off.clone()).unwrap();
        assert!(text.contains("# 0.0.0.0\tads.example.com\r\n0.0.0.0\ttracker.example.com\t# blocked\r\n"), "{text}");
        assert!(text.starts_with("# Copyright"), "other lines untouched");
        assert_eq!(lookup(&off, "ads.example.com"), Some(RegData::Sz("#0.0.0.0".into())));
        assert_eq!(lookup(&off, "tracker.example.com"), Some(RegData::Sz("0.0.0.0".into())));
        // a name on its own line round-trips byte for byte
        let gone = apply(FILE, "nas.lan", None);
        assert!(!String::from_utf8_lossy(&gone).contains("nas.lan"));
        let back = apply(&gone, "new.example.com", Some(("0.0.0.0", true)));
        assert!(back.ends_with(b"0.0.0.0\tnew.example.com\r\n"), "appended after a fresh line break");
        let toggled = apply(FILE, "old.example.com", Some(("0.0.0.0", true)));
        assert_eq!(apply(&toggled, "old.example.com", Some(("0.0.0.0", false))), FILE, "on then off is the same file");
    }

    #[test]
    fn the_examples_are_never_touched() {
        assert_eq!(apply(FILE, "localhost", None), FILE);
        assert_eq!(apply(FILE, "rhino.acme.com", None), FILE);
    }
}
