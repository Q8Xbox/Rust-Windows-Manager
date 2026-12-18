//! Recent problems from the Windows event logs (System and Application), read with the
//! Windows Event Log API and grouped so a problem that repeats shows once, with its count.

use crate::process::wide;
use std::collections::HashMap;
use std::io;
use windows::Win32::System::EventLog::{
    EVT_HANDLE, EVT_VARIANT, EvtClose, EvtCreateRenderContext, EvtFormatMessage, EvtFormatMessageEvent, EvtNext,
    EvtOpenPublisherMetadata, EvtQuery, EvtQueryChannelPath, EvtQueryReverseDirection, EvtRender, EvtRenderContextSystem,
    EvtRenderEventValues, EvtSystemEventID, EvtSystemLevel, EvtSystemProviderName, EvtSystemTimeCreated,
    EvtVarTypeFileTime, EvtVarTypeString,
};
use windows::core::PCWSTR;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Level {
    Critical,
    Error,
    Warning,
}

/// One kind of problem: every event with the same source, ID and level.
#[derive(Debug, Clone)]
pub struct Group {
    pub provider: String,
    pub id: u32,
    pub level: Level,
    pub count: usize,
    /// Newest and oldest occurrence, Unix seconds (UTC).
    pub last: i64,
    pub first: i64,
    /// Text of the newest occurrence (empty when its source has no message table).
    pub message: String,
}

pub(crate) struct Handle(pub(crate) EVT_HANDLE);

impl Drop for Handle {
    fn drop(&mut self) {
        if !self.0.is_invalid() {
            unsafe {
                let _ = EvtClose(self.0);
            }
        }
    }
}

pub(crate) fn os_err(e: windows::core::Error) -> io::Error {
    let code = e.code().0 as u32;
    if code & 0xFFFF_0000 == 0x8007_0000 {
        return io::Error::from_raw_os_error((code & 0xFFFF) as i32);
    }
    io::Error::other(e.message())
}

pub(crate) fn filetime_to_unix(ft: u64) -> i64 {
    (ft / 10_000_000) as i64 - 11_644_473_600
}

unsafe fn pcwstr(p: PCWSTR) -> String {
    if p.is_null() { String::new() } else { unsafe { p.to_string().unwrap_or_default() } }
}

/// The message of one event, or empty.
fn message(publisher: Option<&Handle>, event: EVT_HANDLE) -> String {
    let mut used = 0u32;
    let meta = publisher.map(|h| h.0);
    let _ = unsafe { EvtFormatMessage(meta, Some(event), 0, None, EvtFormatMessageEvent.0, None, &mut used) };
    if used == 0 || used > 64 * 1024 {
        return String::new();
    }
    let mut buf = vec![0u16; used as usize];
    if unsafe { EvtFormatMessage(meta, Some(event), 0, None, EvtFormatMessageEvent.0, Some(&mut buf), &mut used) }.is_err() {
        return String::new();
    }
    let s = String::from_utf16_lossy(&buf[..buf.iter().position(|&c| c == 0).unwrap_or(buf.len())]);
    s.trim().to_string()
}

/// Critical, error and warning events of `log` ("System" or "Application") from the last
/// `days` days, newest first, grouped by source + ID + level. Reads at most `limit` events.
pub fn problems(log: &str, days: u32, limit: usize) -> io::Result<Vec<Group>> {
    let query = format!("*[System[(Level=1 or Level=2 or Level=3) and TimeCreated[timediff(@SystemTime) <= {}]]]", days as u64 * 86_400_000);
    let (wlog, wq) = (wide(log), wide(&query));
    let results = Handle(
        unsafe { EvtQuery(None, PCWSTR(wlog.as_ptr()), PCWSTR(wq.as_ptr()), EvtQueryChannelPath.0 | EvtQueryReverseDirection.0) }
            .map_err(os_err)?,
    );
    let context = Handle(unsafe { EvtCreateRenderContext(None, EvtRenderContextSystem.0) }.map_err(os_err)?);
    let mut publishers: HashMap<String, Option<Handle>> = HashMap::new();
    let mut groups: Vec<Group> = Vec::new();
    let mut index: HashMap<(String, u32, Level), usize> = HashMap::new();
    let mut seen = 0usize;
    let mut values: Vec<u64> = vec![0; 2048];
    'outer: loop {
        let mut batch = [0isize; 64];
        let mut got = 0u32;
        if unsafe { EvtNext(results.0, &mut batch, 2000, 0, &mut got) }.is_err() || got == 0 {
            break; // ERROR_NO_MORE_ITEMS
        }
        for &raw in &batch[..got as usize] {
            let event = Handle(EVT_HANDLE(raw));
            seen += 1;
            let (mut used, mut count) = (0u32, 0u32);
            let bytes = (values.len() * 8) as u32;
            if unsafe { EvtRender(Some(context.0), event.0, EvtRenderEventValues.0, bytes, Some(values.as_mut_ptr().cast()), &mut used, &mut count) }
                .is_err()
            {
                continue;
            }
            let props = unsafe { std::slice::from_raw_parts(values.as_ptr() as *const EVT_VARIANT, count as usize) };
            let get = |id: i32| props.get(id as usize);
            let provider = match get(EvtSystemProviderName.0) {
                Some(v) if v.Type == EvtVarTypeString.0 as u32 => unsafe { pcwstr(v.Anonymous.StringVal) },
                _ => continue,
            };
            let id = get(EvtSystemEventID.0).map(|v| unsafe { v.Anonymous.UInt16Val } as u32).unwrap_or(0);
            let level = match get(EvtSystemLevel.0).map(|v| unsafe { v.Anonymous.ByteVal }) {
                Some(1) => Level::Critical,
                Some(2) => Level::Error,
                _ => Level::Warning,
            };
            let time = match get(EvtSystemTimeCreated.0) {
                Some(v) if v.Type == EvtVarTypeFileTime.0 as u32 => filetime_to_unix(unsafe { v.Anonymous.FileTimeVal }),
                _ => 0,
            };
            let key = (provider.clone(), id, level);
            if let Some(&i) = index.get(&key) {
                let g = &mut groups[i];
                g.count += 1;
                g.first = g.first.min(time);
            } else {
                // Newest first: this is the latest occurrence, so its text describes the group.
                let publisher = publishers.entry(provider.clone()).or_insert_with(|| {
                    let w = wide(&provider);
                    unsafe { EvtOpenPublisherMetadata(None, PCWSTR(w.as_ptr()), PCWSTR::null(), 0, 0) }.ok().map(Handle)
                });
                let text = message(publisher.as_ref(), event.0);
                index.insert(key, groups.len());
                groups.push(Group { provider, id, level, count: 1, last: time, first: time, message: text });
            }
            if seen >= limit {
                break 'outer;
            }
        }
    }
    Ok(groups)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_system_problems() {
        let g = problems("System", 30, 500).unwrap();
        for w in g.windows(2) {
            assert!(w[0].last >= w[1].last, "newest first");
        }
        for x in &g {
            assert!(x.count >= 1 && x.first <= x.last && !x.provider.is_empty());
        }
        assert!(problems("NoSuchLogRwm", 1, 10).is_err());
        assert_eq!(filetime_to_unix(116_444_736_000_000_000), 0);
    }
}
