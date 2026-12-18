//! Disk health and boot time: what Windows reports about each physical disk (any user may read
//! its health status; the counters behind it need an administrator) and how long the last
//! boots took, with what slowed them down (Diagnostics-Performance log, administrators only).

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Media {
    Hdd,
    Ssd,
    Unknown,
}

/// The health Windows reports (MSFT_PhysicalDisk.HealthStatus).
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
pub enum Health {
    Healthy,
    Unknown,
    Warning,
    Unhealthy,
}

impl Health {
    pub fn from_status(v: u32) -> Health {
        match v {
            0 => Health::Healthy,
            1 => Health::Warning,
            2 => Health::Unhealthy,
            _ => Health::Unknown,
        }
    }
}

/// A physical disk, as any user may read it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Disk {
    /// Windows' disk number (as a string, as WMI gives it).
    pub id: String,
    pub name: String,
    pub media: Media,
    /// "NVMe", "SATA", "USB", …
    pub bus: String,
    pub size: u64,
    pub health: Health,
}

/// What the disk itself reports (SMART and NVMe health counters). Any of them may be missing:
/// many disks, USB enclosures and virtual disks report only some.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Counters {
    pub temperature: Option<u32>,
    pub temperature_max: Option<u32>,
    /// Percent of the rated life used (SSDs).
    pub wear: Option<u32>,
    pub power_on_hours: Option<u32>,
    pub read_errors: Option<u64>,
    pub write_errors: Option<u64>,
    pub uncorrected_errors: Option<u64>,
}

impl Counters {
    pub fn is_empty(&self) -> bool {
        *self == Counters::default()
    }
}

/// One boot (event 100): when, and how long until the desktop was ready.
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
pub struct Boot {
    /// Unix seconds (UTC).
    pub at: i64,
    pub total_ms: u32,
    /// Until the desktop showed.
    pub main_ms: u32,
    /// From the desktop until programs that start with Windows settled.
    pub post_ms: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub enum SlowKind {
    App,
    Driver,
    Service,
    Device,
    Other,
}

impl SlowKind {
    /// The Diagnostics-Performance event that reports this kind of slowdown at boot.
    pub fn from_event(id: u32) -> Option<SlowKind> {
        match id {
            101 => Some(SlowKind::App),
            102 => Some(SlowKind::Driver),
            103 => Some(SlowKind::Service),
            109 => Some(SlowKind::Device),
            104..=108 | 110 => Some(SlowKind::Other),
            _ => None,
        }
    }
}

/// Something Windows found slowed a boot down.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Slow {
    pub kind: SlowKind,
    pub name: String,
    /// How much longer than usual it took (ms).
    pub extra_ms: u32,
    pub at: i64,
}

/// What only an administrator may read: the counters of each disk (by `Disk::id`) and the
/// boot history, newest first.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct Details {
    pub counters: Vec<(String, Counters)>,
    pub boots: Vec<Boot>,
    pub slow: Vec<Slow>,
}

/// Wear at or above this is a warning; at or above `WEAR_RISK` a risk.
pub const WEAR_ADVICE: u32 = 80;
pub const WEAR_RISK: u32 = 95;
/// Degrees Celsius: above this a disk runs hot.
pub const HOT: u32 = 60;

/// How serious one disk looks, from its health and (when read) its counters.
pub fn assess(d: &Disk, c: Option<&Counters>) -> Health {
    let mut h = match d.health {
        Health::Unknown => Health::Healthy,
        other => other,
    };
    if let Some(c) = c {
        if c.wear.is_some_and(|w| w >= WEAR_RISK) || c.uncorrected_errors.is_some_and(|e| e > 0) {
            h = h.max(Health::Unhealthy);
        } else if c.wear.is_some_and(|w| w >= WEAR_ADVICE) || c.temperature.is_some_and(|t| t > HOT) {
            h = h.max(Health::Warning);
        }
    }
    h
}

/// The same thing slowing several boots counts once, with its largest delay; worst first.
pub fn slowest(slow: &[Slow], limit: usize) -> Vec<Slow> {
    let mut by: Vec<Slow> = Vec::new();
    for s in slow {
        match by.iter_mut().find(|b| b.kind == s.kind && b.name.eq_ignore_ascii_case(&s.name)) {
            Some(b) if s.extra_ms > b.extra_ms => {
                b.extra_ms = s.extra_ms;
                b.at = s.at;
            }
            Some(_) => {}
            None => by.push(s.clone()),
        }
    }
    by.sort_by_key(|s| std::cmp::Reverse(s.extra_ms));
    by.truncate(limit);
    by
}

/// The middle boot time of the last few boots, so one slow boot after an update does not
/// stand for all of them.
pub fn typical_ms(boots: &[Boot]) -> Option<u32> {
    let mut t: Vec<u32> = boots.iter().take(10).map(|b| b.total_ms).filter(|&ms| ms > 0).collect();
    if t.is_empty() {
        return None;
    }
    t.sort_unstable();
    Some(t[t.len() / 2])
}

/// `<Data Name='X'>value</Data>` from an event's XML (either quote style).
pub fn event_data<'a>(xml: &'a str, name: &str) -> Option<&'a str> {
    for q in ['\'', '"'] {
        let open = format!("<Data Name={q}{name}{q}>");
        if let Some(i) = xml.find(&open) {
            let rest = &xml[i + open.len()..];
            return rest.find("</Data>").map(|j| &rest[..j]);
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    fn disk(h: Health) -> Disk {
        Disk { id: "0".into(), name: "D".into(), media: Media::Ssd, bus: "NVMe".into(), size: 1 << 40, health: h }
    }

    #[test]
    fn assessing_disks() {
        assert_eq!(assess(&disk(Health::Healthy), None), Health::Healthy);
        assert_eq!(assess(&disk(Health::Unknown), None), Health::Healthy);
        assert_eq!(assess(&disk(Health::Warning), None), Health::Warning);
        let worn = Counters { wear: Some(85), ..Default::default() };
        assert_eq!(assess(&disk(Health::Healthy), Some(&worn)), Health::Warning);
        let dying = Counters { wear: Some(97), ..Default::default() };
        assert_eq!(assess(&disk(Health::Healthy), Some(&dying)), Health::Unhealthy);
        let hot = Counters { temperature: Some(68), ..Default::default() };
        assert_eq!(assess(&disk(Health::Healthy), Some(&hot)), Health::Warning);
        let bad = Counters { uncorrected_errors: Some(3), ..Default::default() };
        assert_eq!(assess(&disk(Health::Warning), Some(&bad)), Health::Unhealthy);
        assert_eq!(assess(&disk(Health::Unhealthy), Some(&Counters::default())), Health::Unhealthy);
    }

    #[test]
    fn slow_things_count_once() {
        let s = |k, n: &str, ms| Slow { kind: k, name: n.into(), extra_ms: ms, at: 0 };
        let list = vec![s(SlowKind::App, "a.exe", 500), s(SlowKind::App, "A.EXE", 900), s(SlowKind::Driver, "x.sys", 700), s(SlowKind::App, "b.exe", 100)];
        let top = slowest(&list, 2);
        assert_eq!(top.len(), 2);
        assert_eq!((top[0].name.as_str(), top[0].extra_ms), ("a.exe", 900));
        assert_eq!(top[1].name, "x.sys");
    }

    #[test]
    fn typical_boot_is_the_median() {
        let b = |ms| Boot { at: 0, total_ms: ms, main_ms: 0, post_ms: 0 };
        assert_eq!(typical_ms(&[]), None);
        assert_eq!(typical_ms(&[b(90_000), b(30_000), b(31_000)]), Some(31_000));
    }

    #[test]
    fn reading_event_data() {
        let x = "<EventData><Data Name='BootTime'>31234</Data><Data Name=\"Name\">a.exe</Data></EventData>";
        assert_eq!(event_data(x, "BootTime"), Some("31234"));
        assert_eq!(event_data(x, "Name"), Some("a.exe"));
        assert_eq!(event_data(x, "Missing"), None);
    }
}
