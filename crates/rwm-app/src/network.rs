//! State and wording of the Network page: adapters with live traffic and their DNS servers,
//! the HOSTS file, saved Wi-Fi networks, and the programs that use the network now.
//! DNS, HOSTS and Wi-Fi changes are staged, reviewed and journaled like every other change.

use crate::lang::{comma, count};
use crate::manage::size_ar;
use crate::ui::{ConnItem, InfoLine, MenuItem, NetItem, ltr};
use rwm_core::journal::Change;
use rwm_core::{Hive, RegData, RegTarget};
use rwm_win::net::{Adapter, Conn, Kind, TCP_ESTABLISHED, TCP_LISTEN};
use rwm_win::wifi::Profile;
use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::time::{Duration, Instant};

/// Journal tag of these changes.
pub const TAG: &str = "network";

pub const TAB_ADAPTERS: i32 = 0;
pub const TAB_HOSTS: i32 = 1;
pub const TAB_WIFI: i32 = 2;
pub const TAB_CONNS: i32 = 3;

/// How long a revealed Wi-Fi password stays on screen.
const REVEAL_FOR: Duration = Duration::from_secs(30);

pub struct Preset {
    pub name: &'static str,
    pub v4: &'static str,
    pub v6: &'static str,
}

/// The DNS choices, in the order of the chips. The first is "from the router (DHCP)".
pub const PRESETS: [Preset; 5] = [
    Preset { name: "تلقائي", v4: "", v6: "" },
    Preset { name: "Cloudflare", v4: "1.1.1.1,1.0.0.1", v6: "2606:4700:4700::1111,2606:4700:4700::1001" },
    Preset { name: "Google", v4: "8.8.8.8,8.8.4.4", v6: "2001:4860:4860::8888,2001:4860:4860::8844" },
    Preset { name: "Quad9", v4: "9.9.9.9,149.112.112.112", v6: "2620:fe::fe,2620:fe::9" },
    Preset { name: "AdGuard", v4: "94.140.14.14,94.140.15.15", v6: "2a10:50c0::ad1:ff,2a10:50c0::ad2:ff" },
];

impl Preset {
    /// The name shown: the first ("from the router") in the interface language, the others as named.
    pub fn label(&self) -> &'static str {
        if self.v4.is_empty() { l!(self.name, "Automatic") } else { self.name }
    }
}

fn same_list(a: &str, b: &str) -> bool {
    let split = |s: &str| s.split([',', ' ']).filter(|x| !x.is_empty()).map(str::to_lowercase).collect::<Vec<_>>();
    split(a) == split(b)
}

pub struct AdapterInfo {
    pub a: Adapter,
    /// The servers typed for it (empty = automatic).
    pub typed: String,
    pub ipv6: bool,
}

impl AdapterInfo {
    /// Index into PRESETS, or None for servers typed by hand.
    pub fn preset(&self) -> Option<usize> {
        PRESETS.iter().position(|p| same_list(p.v4, &self.typed))
    }
}

/// The DNS choice a settings file carries: the named one a connected adapter uses, if any.
pub fn exported_dns(s: &Snapshot) -> Option<String> {
    s.adapters.iter().filter(|a| !a.a.virtual_ && a.a.up).filter_map(|a| a.preset()).find(|p| *p > 0).map(|p| PRESETS[p].name.to_string())
}

/// What the page reads on a worker thread.
pub struct Snapshot {
    pub adapters: Vec<AdapterInfo>,
    pub hosts: Vec<u8>,
    pub wifi: Vec<Profile>,
}

pub fn load() -> Snapshot {
    let adapters = rwm_win::net::adapters()
        .unwrap_or_default()
        .into_iter()
        .map(|a| {
            let typed = match rwm_win::setting::read(&rwm_core::policy::dns_target(&a.guid, false)) {
                Ok(Some(RegData::Sz(s))) => s,
                _ => String::new(),
            };
            let ipv6 = rwm_win::net::has_ipv6(&a.guid);
            AdapterInfo { a, typed, ipv6 }
        })
        .collect();
    Snapshot { adapters, hosts: std::fs::read(rwm_win::hosts::path()).unwrap_or_default(), wifi: rwm_win::wifi::list().unwrap_or_default() }
}

/// A HOSTS line typed in the form: "name" (blocked) or "address name" (either order).
pub fn parse_host_input(s: &str) -> Result<(String, String), String> {
    let parts: Vec<&str> = s.split_whitespace().collect();
    let (addr, host) = match parts.as_slice() {
        [h] => ("0.0.0.0".to_string(), h.to_string()),
        [a, h] if a.parse::<IpAddr>().is_ok() => (a.to_string(), h.to_string()),
        [h, a] if a.parse::<IpAddr>().is_ok() => (a.to_string(), h.to_string()),
        [] => return Err(l!("اكتب اسم الموقع، مثل ads.example.com", "Type a site name, like ads.example.com").into()),
        _ => return Err(l!("اكتب اسم الموقع وحده لحظره، أو عنوانًا ثم اسمًا", "Type a site name alone to block it, or an address and then a name").into()),
    };
    // a pasted address: keep the host part only
    let host = host.trim_start_matches("https://").trim_start_matches("http://").split('/').next().unwrap_or("").to_lowercase();
    if !rwm_core::policy::valid_host(&host) {
        return Err(lf!("«{}» ليس اسم موقع صالحًا", "“{}” isn't a valid site name", ltr(&host)));
    }
    if host == "localhost" {
        return Err(l!("localhost يشير دائمًا إلى هذا الجهاز", "localhost always points to this PC").into());
    }
    Ok((host, addr))
}

fn rate_ar(bytes_per_sec: f64) -> String {
    lf!("{}/ث", "{}/s", size_ar(bytes_per_sec.max(0.0) as u64))
}

fn speed_ar(bps: u64) -> String {
    match bps {
        0 => String::new(),
        b if b >= 1_000_000_000 => {
            let g = format!("{:.1}", b as f64 / 1e9);
            let g = g.trim_end_matches(".0");
            lf!("{} جيجابت/ث", "{} Gbps", g)
        }
        b => lf!("{} ميجابت/ث", "{} Mbps", b / 1_000_000),
    }
}

fn wifi_id(p: &Profile) -> String {
    format!("w:{}|{}", p.interface, p.name)
}

/// Bytes received and sent per adapter GUID.
type Counters = HashMap<String, (u64, u64)>;

pub struct Network {
    pub snap: Option<Snapshot>,
    pub loading: bool,
    pub tab: i32,
    /// adapter GUID → preset index
    pub dns: BTreeMap<String, usize>,
    /// host → wanted on (active) / off (commented out)
    pub hosts: BTreeMap<String, bool>,
    /// New HOSTS lines: (host, address), staged on.
    pub added: Vec<(String, String)>,
    /// Wi-Fi ids to delete.
    pub forget: BTreeSet<String>,
    pub input: String,
    pub form_error: String,
    last: Option<(Instant, Counters)>,
    rates: HashMap<String, (f64, f64)>,
    pub conns: Option<Vec<Conn>>,
    names: HashMap<u32, String>,
    /// A Wi-Fi password on screen: (id, password or None for an open network, shown at).
    pub revealed: Option<(String, Option<String>, Instant)>,
    pub copied: bool,
}

impl Network {
    pub fn new() -> Self {
        Self {
            snap: None,
            loading: false,
            tab: TAB_ADAPTERS,
            dns: BTreeMap::new(),
            hosts: BTreeMap::new(),
            added: Vec::new(),
            forget: BTreeSet::new(),
            input: String::new(),
            form_error: String::new(),
            last: None,
            rates: HashMap::new(),
            conns: None,
            names: HashMap::new(),
            revealed: None,
            copied: false,
        }
    }

    fn adapter(&self, guid: &str) -> Option<&AdapterInfo> {
        self.snap.as_ref()?.adapters.iter().find(|a| a.a.guid == guid)
    }

    fn host_entries(&self) -> Vec<rwm_win::hosts::Entry> {
        self.snap.as_ref().map(|s| rwm_win::hosts::entries(&s.hosts)).unwrap_or_default()
    }

    fn profile(&self, id: &str) -> Option<&Profile> {
        self.snap.as_ref()?.wifi.iter().find(|p| wifi_id(p) == id)
    }

    // ------------------------------------------------------------------ live

    /// Traffic rates (every tick) and, on the connections tab, the connections.
    pub fn tick(&mut self) {
        let now = Instant::now();
        let counters = rwm_win::net::counters();
        if let Some((t, prev)) = &self.last {
            let secs = now.duration_since(*t).as_secs_f64().max(0.1);
            self.rates = counters
                .iter()
                .map(|(g, (rx, tx))| {
                    let (prx, ptx) = prev.get(g).copied().unwrap_or((*rx, *tx));
                    (g.clone(), (rx.saturating_sub(prx) as f64 / secs, tx.saturating_sub(ptx) as f64 / secs))
                })
                .collect();
        }
        self.last = Some((now, counters));
        if self.tab == TAB_CONNS {
            self.read_connections();
        }
        if self.revealed.as_ref().is_some_and(|r| r.2.elapsed() > REVEAL_FOR) {
            self.revealed = None;
            self.copied = false;
        }
    }

    pub fn read_connections(&mut self) {
        self.conns = rwm_win::net::connections().ok();
        if let Ok(list) = rwm_win::procs::list() {
            self.names = list.into_iter().map(|p| (p.pid, p.name)).collect();
        }
    }

    // ------------------------------------------------------------------ adapters

    /// Stages a DNS choice from a settings file (by its name) on every connected adapter that
    /// isn't virtual. Returns how many were staged.
    pub fn stage_dns_named(&mut self, name: &str) -> usize {
        let Some(p) = PRESETS.iter().skip(1).position(|p| p.name.eq_ignore_ascii_case(name)).map(|i| i + 1) else { return 0 };
        let guids: Vec<String> = self.snap.iter().flat_map(|s| &s.adapters).filter(|a| !a.a.virtual_ && a.a.up && a.preset() != Some(p)).map(|a| a.a.guid.clone()).collect();
        for g in &guids {
            self.pick_dns(g, p);
        }
        guids.len()
    }

    pub fn pick_dns(&mut self, guid: &str, preset: usize) {
        let Some(a) = self.adapter(guid) else { return };
        if a.preset() == Some(preset) {
            self.dns.remove(guid);
        } else if preset < PRESETS.len() {
            self.dns.insert(guid.to_string(), preset);
        }
    }

    pub fn adapter_items(&self) -> Vec<NetItem> {
        let Some(s) = &self.snap else { return Vec::new() };
        let mut out = Vec::new();
        let mut last_virtual = None;
        for info in &s.adapters {
            let a = &info.a;
            if last_virtual != Some(a.virtual_) {
                let n = s.adapters.iter().filter(|x| x.a.virtual_ == a.virtual_).count();
                out.push(NetItem {
                    kind: 0,
                    title: if a.virtual_ { l!("محوّلات افتراضية", "Virtual adapters") } else { l!("بطاقات الشبكة", "Network adapters") }.into(),
                    sub: if a.virtual_ {
                        count(
                            n,
                            [
                                "محوّل واحد تنشئه برامج مثل Hyper-V وWSL",
                                "محوّلان تنشئهما برامج مثل Hyper-V وWSL",
                                "محوّلات تنشئها برامج مثل Hyper-V وWSL",
                                "محوّلًا تنشئه برامج مثل Hyper-V وWSL",
                            ],
                            ["adapter created by apps like Hyper-V and WSL", "adapters created by apps like Hyper-V and WSL"],
                        )
                    } else {
                        String::new()
                    }
                    .into(),
                    ..Default::default()
                });
                last_virtual = Some(a.virtual_);
            }
            let mut lines = Vec::new();
            let line = |label: &str, value: String| InfoLine { label: label.into(), value: ltr(&value).into() };
            if a.up {
                let ip: Vec<String> = a.ipv4.iter().map(|x| x.split('/').next().unwrap_or("").to_string()).collect();
                if !ip.is_empty() {
                    lines.push(line(l!("العنوان", "IPv4 address"), ip.join(comma())));
                }
                let mut gw: Vec<&String> = a.gateways.iter().filter(|g| !g.contains(':')).collect();
                if gw.is_empty() {
                    gw = a.gateways.iter().collect();
                }
                if !gw.is_empty() {
                    lines.push(line(l!("الموجّه", "Default gateway"), gw.iter().map(|g| g.as_str()).collect::<Vec<_>>().join(comma())));
                }
                if !a.dns.is_empty() {
                    lines.push(line(l!("خوادم DNS المستعملة", "DNS servers in use"), a.dns.iter().take(4).cloned().collect::<Vec<_>>().join(comma())));
                }
            }
            if !a.mac.is_empty() {
                lines.push(line(l!("العنوان الفعلي (MAC)", "Physical address (MAC)"), a.mac.clone()));
            }
            let (rx, tx) = self.rates.get(&a.guid).copied().unwrap_or((0.0, 0.0));
            let totals = self.last.as_ref().and_then(|(_, c)| c.get(&a.guid).copied());
            let staged = self.dns.get(&a.guid).copied();
            let preset = staged.or(info.preset());
            let can_dns = !a.virtual_;
            let dns_text = match info.preset() {
                Some(0) => l!("تأتي الخوادم من الموجّه تلقائيًا.", "Servers come from your router automatically.").to_string(),
                Some(i) => format!("{}: {}", PRESETS[i].label(), ltr(&PRESETS[i].v4.replace(',', comma()))),
                None => lf!("خوادم مكتوبة يدويًا: {}", "Custom servers: {}", ltr(&info.typed.replace(',', comma()))),
            };
            let mut status = if a.up { l!("متصل", "Connected").to_string() } else { l!("غير متصل", "Not connected").to_string() };
            let speed = speed_ar(a.speed);
            if a.up && !speed.is_empty() {
                status = lf!("متصل بسرعة {speed}", "Connected at {speed}");
            }
            out.push(NetItem {
                kind: 1,
                id: a.guid.clone().into(),
                icon: match a.kind {
                    Kind::Wifi => "\u{E701}",
                    Kind::Ethernet => "\u{E839}",
                    Kind::Other => "\u{E968}",
                }
                .into(),
                title: ltr(&a.name).into(),
                sub: ltr(&a.description).into(),
                status: status.into(),
                up: a.up,
                rx: if a.up { format!("↓ {}", rate_ar(rx)) } else { String::new() }.into(),
                tx: if a.up { format!("↑ {}", rate_ar(tx)) } else { String::new() }.into(),
                total: match totals {
                    Some((r, t)) if r + t > 0 => lf!("منذ بدء التشغيل: استقبل {} وأرسل {}", "Since Windows started: {} received, {} sent", size_ar(r), size_ar(t)),
                    _ => String::new(),
                }
                .into(),
                lines: slint::ModelRc::new(slint::VecModel::from(lines)),
                can_dns,
                dns: preset.map(|p| p as i32).unwrap_or(-1),
                dns_staged: staged.is_some(),
                dns_text: if can_dns { dns_text } else { String::new() }.into(),
                note: match staged {
                    Some(0) => l!("سيعود إلى خوادم الموجّه بعد التطبيق", "Goes back to your router's servers after you apply").into(),
                    Some(p) => lf!("سيستعمل خوادم {} بعد التطبيق", "Uses {} servers after you apply", PRESETS[p].label()).into(),
                    None => "".into(),
                },
            });
        }
        if !out.is_empty() {
            out.push(NetItem { kind: 2, ..Default::default() });
        }
        out
    }

    // ------------------------------------------------------------------ HOSTS

    pub fn toggle_host(&mut self, id: &str) {
        if let Some(host) = id.strip_prefix("h+:") {
            self.added.retain(|(h, _)| h != host);
            return;
        }
        let Some(host) = id.strip_prefix("h:") else { return };
        let Some(e) = self.host_entries().into_iter().find(|e| e.host == host) else { return };
        let wanted = !self.hosts.get(host).copied().unwrap_or(e.active);
        if wanted == e.active {
            self.hosts.remove(host);
        } else {
            self.hosts.insert(host.to_string(), wanted);
        }
    }

    /// Stage the line typed in the form.
    pub fn add_host(&mut self) -> Result<(), String> {
        let (host, addr) = parse_host_input(&self.input)?;
        if self.host_entries().iter().any(|e| e.host == host) || self.added.iter().any(|(h, _)| *h == host) {
            return Err(lf!("{} موجود في القائمة بالفعل", "{} is already in the list", ltr(&host)));
        }
        self.added.push((host, addr));
        self.input.clear();
        Ok(())
    }

    pub fn hosts_items(&self, query: &str) -> Vec<MenuItem> {
        let q = query.trim().to_lowercase();
        let entries = self.host_entries();
        let mut out = Vec::new();
        let heading = |title: &str, n: usize| MenuItem {
            kind: 0,
            title: title.into(),
            detail: if n > 1 { count(n, ["اسم واحد", "اسمان", "أسماء", "اسمًا"], ["name", "names"]).into() } else { "".into() },
            ..Default::default()
        };
        let added: Vec<&(String, String)> = self.added.iter().filter(|(h, _)| h.contains(&q)).collect();
        if !added.is_empty() {
            out.push(heading(l!("أسماء جديدة", "New names"), added.len()));
            for (h, a) in added {
                out.push(MenuItem {
                    kind: 1,
                    id: format!("h+:{h}").into(),
                    title: ltr(h).into(),
                    places: if a == "0.0.0.0" {
                        l!("سيُحظر، فلا يفتح من أي برنامج", "Will be blocked, so no app can open it").into()
                    } else {
                        lf!("سيفتح العنوان {}", "Will point to {}", ltr(a)).into()
                    },
                    on: true,
                    staged: true,
                    on_text: l!("يعمل", "On").into(),
                    off_text: l!("معطّل", "Off").into(),
                    note: l!("سيُضاف إلى ملف HOSTS بعد التطبيق", "Added to the HOSTS file after you apply").into(),
                    ..Default::default()
                });
            }
        }
        for (blocks, title) in [(true, l!("مواقع محظورة", "Blocked sites")), (false, l!("أسماء موجّهة إلى عنوان آخر", "Names pointed to another address"))] {
            let list: Vec<&rwm_win::hosts::Entry> = entries.iter().filter(|e| e.blocks() == blocks && (e.host.contains(&q) || e.addr.contains(&q))).collect();
            if list.is_empty() {
                continue;
            }
            out.push(heading(title, list.len()));
            for e in list {
                let staged = self.hosts.get(&e.host).copied();
                let on = staged.unwrap_or(e.active);
                out.push(MenuItem {
                    kind: 1,
                    id: format!("h:{}", e.host).into(),
                    title: ltr(&e.host).into(),
                    places: if blocks {
                        l!("لا يفتح من أي برنامج على هذا الجهاز", "No app on this PC can open it").into()
                    } else {
                        lf!("يفتح العنوان {} بدل عنوانه الحقيقي", "Points to {} instead of its real address", ltr(&e.addr)).into()
                    },
                    detail: ltr(&e.comment).into(),
                    on,
                    staged: staged.is_some(),
                    on_text: l!("يعمل", "On").into(),
                    off_text: l!("معطّل", "Off").into(),
                    note: match staged {
                        Some(true) => l!("سيعمل بعد التطبيق", "Turns on after you apply").into(),
                        Some(false) => l!("سيُعطَّل بعد التطبيق، ويبقى في الملف بعلامة تعليق", "Turns off after you apply and stays in the file as a comment").into(),
                        None => "".into(),
                    },
                    ..Default::default()
                });
            }
        }
        if !out.is_empty() {
            out.push(MenuItem { kind: 2, ..Default::default() });
        }
        out
    }

    // ------------------------------------------------------------------ Wi-Fi

    pub fn toggle_wifi(&mut self, id: &str) {
        if self.profile(id).is_none() {
            return;
        }
        if !self.forget.remove(id) {
            self.forget.insert(id.to_string());
        }
    }

    pub fn wifi_items(&self, query: &str) -> Vec<MenuItem> {
        let Some(s) = &self.snap else { return Vec::new() };
        let q = query.trim().to_lowercase();
        let mut list: Vec<&Profile> = s.wifi.iter().filter(|p| p.name.to_lowercase().contains(&q) || p.ssid.to_lowercase().contains(&q)).collect();
        list.sort_by_key(|p| (!p.connected, p.name.to_lowercase()));
        let mut out = Vec::new();
        for p in list {
            let id = wifi_id(p);
            let staged = self.forget.contains(&id);
            let mut places = Vec::new();
            let security = if p.is_open() { l!("مفتوحة دون كلمة مرور", "open, no password") } else { p.security() };
            if !security.is_empty() {
                places.push(lf!("الحماية {}", "Security: {}", security));
            }
            places.push(if p.auto {
                l!("يتصل تلقائيًا عندما تكون في نطاقها", "Connects automatically when in range").to_string()
            } else {
                l!("تتصل بها يدويًا", "You connect manually").to_string()
            });
            let shown = self.revealed.as_ref().filter(|r| r.0 == id);
            let detail = match shown {
                Some((_, Some(pw), _)) => lf!("كلمة المرور: {}", "Password: {}", ltr(pw)),
                Some((_, None, _)) => l!("شبكة مفتوحة دون كلمة مرور", "Open network, no password").into(),
                None if p.ssid != p.name => lf!("اسم الشبكة {}", "Network name: {}", ltr(&p.ssid)),
                None => String::new(),
            };
            out.push(MenuItem {
                kind: 1,
                id: id.clone().into(),
                title: ltr(&p.name).into(),
                places: places.join(comma()).into(),
                detail: detail.into(),
                tag: if p.connected { l!("متصل الآن", "Connected").into() } else { "".into() },
                on: !staged,
                staged,
                on_text: l!("محفوظة", "Saved").into(),
                off_text: l!("ستُحذف", "To delete").into(),
                note: if staged { l!("ستُحذف بعد التطبيق، ويمكن استعادتها من السجل", "Deleted after you apply. You can restore it from History.").into() } else { "".into() },
                action: match shown {
                    Some((_, Some(_), _)) if self.copied => l!("نُسخت", "Copied").into(),
                    Some((_, Some(_), _)) => l!("انسخ كلمة المرور", "Copy password").into(),
                    Some(_) => "".into(),
                    None if p.auth.eq_ignore_ascii_case("open") => "".into(),
                    None => l!("أظهر كلمة المرور", "Show password").into(),
                },
                ..Default::default()
            });
        }
        if !out.is_empty() {
            out.push(MenuItem { kind: 2, ..Default::default() });
        }
        out
    }

    /// Interface and profile name of a Wi-Fi id.
    pub fn wifi_of(&self, id: &str) -> Option<(String, String)> {
        self.profile(id).map(|p| (p.interface.clone(), p.name.clone()))
    }

    // ------------------------------------------------------------------ connections

    pub fn conn_items(&self, query: &str) -> Vec<ConnItem> {
        let Some(conns) = &self.conns else { return Vec::new() };
        let q = query.trim().to_lowercase();
        struct Prog {
            name: String,
            remote: Vec<String>,
            ports: BTreeSet<u16>,
        }
        let mut by_pid: BTreeMap<u32, Prog> = BTreeMap::new();
        for c in conns.iter().filter(|c| c.tcp) {
            let name = match c.pid {
                0 => continue,
                4 => l!("النظام (System)", "System").to_string(),
                p => self.names.get(&p).cloned().unwrap_or_else(|| lf!("عملية {p}", "Process {p}")),
            };
            let p = by_pid.entry(c.pid).or_insert_with(|| Prog { name, remote: Vec::new(), ports: BTreeSet::new() });
            match (c.state, c.remote) {
                (TCP_ESTABLISHED, Some(r)) if !r.ip().is_loopback() => p.remote.push(r.to_string()),
                (TCP_LISTEN, _) if !c.local.ip().is_loopback() => {
                    p.ports.insert(c.local.port());
                }
                _ => {}
            }
        }
        let mut progs: Vec<Prog> = by_pid.into_values().filter(|p| !p.remote.is_empty() || !p.ports.is_empty()).collect();
        // one program may run as several processes
        progs.sort_by_key(|p| p.name.to_lowercase());
        let mut merged: Vec<Prog> = Vec::new();
        for p in progs {
            match merged.last_mut() {
                Some(m) if m.name.eq_ignore_ascii_case(&p.name) => {
                    m.remote.extend(p.remote);
                    m.ports.extend(p.ports);
                }
                _ => merged.push(p),
            }
        }
        merged.retain(|p| q.is_empty() || p.name.to_lowercase().contains(&q) || p.remote.iter().any(|r| r.contains(&q)));
        let (talking, listening): (Vec<Prog>, Vec<Prog>) = merged.into_iter().partition(|p| !p.remote.is_empty());
        let mut talking = talking;
        talking.sort_by_key(|p| std::cmp::Reverse(p.remote.len()));
        let mut out = Vec::new();
        for (list, title) in [
            (talking, l!("برامج متصلة الآن", "Apps connected now")),
            (listening, l!("برامج تنتظر اتصالات من الشبكة فقط", "Apps only listening for connections")),
        ] {
            if list.is_empty() {
                continue;
            }
            out.push(ConnItem {
                kind: 0,
                title: title.into(),
                tag: count(list.len(), ["برنامج واحد", "برنامجان", "برامج", "برنامجًا"], ["app", "apps"]).into(),
                ..Default::default()
            });
            for p in list {
                let mut remote = p.remote.clone();
                remote.sort();
                remote.dedup();
                let shown: Vec<String> = remote.iter().take(3).cloned().collect();
                let more = remote.len().saturating_sub(3);
                let mut detail = ltr(&shown.join(comma()));
                if more > 0 {
                    detail.push_str(&lf!(
                        " و{}",
                        " and {}",
                        count(more, ["عنوان آخر", "عنوانان آخران", "عناوين أخرى", "عنوانًا آخر"], ["other address", "other addresses"])
                    ));
                }
                let ports: Vec<String> = p.ports.iter().take(6).map(|x| x.to_string()).collect();
                out.push(ConnItem {
                    kind: 1,
                    title: ltr(&p.name).into(),
                    detail: if remote.is_empty() { String::new() } else { lf!("متصل بـ {detail}", "Connected to {detail}") }.into(),
                    sub: if ports.is_empty() {
                        String::new()
                    } else {
                        format!(
                            "{} {}{}",
                            if p.ports.len() == 1 { l!("ينتظر على المنفذ", "Listening on port") } else { l!("ينتظر على المنافذ", "Listening on ports") },
                            ports.join(comma()),
                            if p.ports.len() > 6 { "…" } else { "" }
                        )
                    }
                    .into(),
                    tag: if p.remote.is_empty() {
                        String::new()
                    } else {
                        count(p.remote.len(), ["اتصال واحد", "اتصالان", "اتصالات", "اتصالًا"], ["connection", "connections"])
                    }
                    .into(),
                });
            }
        }
        if !out.is_empty() {
            out.push(ConnItem { kind: 2, ..Default::default() });
        }
        out
    }

    // ------------------------------------------------------------------ staging

    pub fn staged_count(&self) -> usize {
        self.dns.len() + self.hosts.len() + self.added.len() + self.forget.len()
    }

    pub fn clear_staged(&mut self) {
        self.dns.clear();
        self.hosts.clear();
        self.added.clear();
        self.forget.clear();
    }

    /// DNS, HOSTS and saved Wi-Fi all belong to the whole machine.
    pub fn needs_admin(&self) -> bool {
        self.staged_count() > 0
    }

    pub fn changes(&self, read: &mut dyn FnMut(&RegTarget) -> Result<Option<RegData>, String>) -> Result<Vec<Change>, String> {
        let mut want: Vec<(RegTarget, Option<RegData>)> = Vec::new();
        for (guid, p) in &self.dns {
            let preset = &PRESETS[*p];
            want.push((rwm_core::policy::dns_target(guid, false), Some(RegData::Sz(preset.v4.into()))));
            if self.adapter(guid).is_some_and(|a| a.ipv6) {
                want.push((rwm_core::policy::dns_target(guid, true), Some(RegData::Sz(preset.v6.into()))));
            }
        }
        let entries = self.host_entries();
        let host = |h: &str| RegTarget { hive: Hive::Hosts, key: String::new(), value: h.to_string() };
        for (h, on) in &self.hosts {
            if let Some(e) = entries.iter().find(|e| e.host == *h) {
                want.push((host(h), Some(RegData::Sz(if *on { e.addr.clone() } else { format!("#{}", e.addr) }))));
            }
        }
        for (h, a) in &self.added {
            want.push((host(h), Some(RegData::Sz(a.clone()))));
        }
        for id in &self.forget {
            if let Some(p) = self.profile(id) {
                want.push((p.target(), None));
            }
        }
        let mut out = Vec::new();
        for (target, after) in want {
            let before = read(&target)?;
            if before != after {
                out.push(Change { tweak: TAG.into(), target, before, after });
            }
        }
        Ok(out)
    }

    pub fn label_parts(&self) -> Vec<String> {
        let mut parts = Vec::new();
        for (guid, p) in &self.dns {
            let name = self.adapter(guid).map(|a| a.a.name.clone()).unwrap_or_default();
            parts.push(lf!("خوادم DNS لـ {}: {}", "DNS servers for {}: {}", name, PRESETS[*p].label()));
        }
        let blocked: Vec<String> = self.added.iter().map(|(h, _)| h.clone()).collect();
        if !blocked.is_empty() {
            parts.push(lf!("إضافة إلى HOSTS: {}", "Add to HOSTS: {}", blocked.join(comma())));
        }
        for (on, word) in [(true, l!("تشغيل في HOSTS", "Turn on in HOSTS")), (false, l!("تعطيل في HOSTS", "Turn off in HOSTS"))] {
            let names: Vec<String> = self.hosts.iter().filter(|(_, v)| **v == on).map(|(h, _)| h.clone()).collect();
            if !names.is_empty() {
                parts.push(format!("{word}: {}", names.join(comma())));
            }
        }
        let wifi: Vec<String> = self.forget.iter().filter_map(|id| self.profile(id)).map(|p| p.name.clone()).collect();
        if !wifi.is_empty() {
            parts.push(lf!("حذف شبكات Wi-Fi: {}", "Delete Wi-Fi networks: {}", wifi.join(comma())));
        }
        parts
    }

    pub fn preview(&self) -> Vec<(String, String, String, String)> {
        let mut out = Vec::new();
        for (guid, p) in &self.dns {
            if let Some(a) = self.adapter(guid) {
                let now = a.preset().map(|i| PRESETS[i].label().to_string()).unwrap_or_else(|| a.typed.clone());
                out.push((lf!("DNS لـ {}", "DNS for {}", a.a.name), rwm_core::policy::dns_target(guid, false).to_string(), now, PRESETS[*p].label().to_string()));
            }
        }
        let entries = self.host_entries();
        for (h, on) in &self.hosts {
            let was = entries.iter().find(|e| e.host == *h).map(|e| e.active).unwrap_or(!on);
            let word = |b: bool| if b { l!("يعمل", "On") } else { l!("معطّل", "Off") };
            out.push((h.clone(), format!("HOSTS → {h}"), word(was).into(), word(*on).into()));
        }
        for (h, a) in &self.added {
            out.push((h.clone(), format!("HOSTS → {h}"), "—".into(), a.clone()));
        }
        for id in &self.forget {
            if let Some(p) = self.profile(id) {
                out.push((p.name.clone(), p.target().to_string(), l!("محفوظة", "Saved").into(), l!("محذوفة", "Deleted").into()));
            }
        }
        out
    }

    pub fn summary(&self) -> String {
        let Some(s) = &self.snap else { return String::new() };
        match self.tab {
            TAB_ADAPTERS => l!(
                "حركة البيانات تتحدّث كل ثانية ونصف. اختر خوادم DNS لكل بطاقة: تلقائي يأخذها من الموجّه.",
                "Traffic updates every 1.5 seconds. Choose DNS servers for each adapter: Automatic gets them from your router."
            )
            .into(),
            TAB_HOSTS => {
                let n = rwm_win::hosts::entries(&s.hosts).len();
                let what = if n == 0 {
                    l!("لا أسماء في ملف HOSTS الآن.", "No names in the HOSTS file now.").to_string()
                } else {
                    lf!("{} في ملف HOSTS.", "{} in the HOSTS file.", count(n, ["اسم واحد", "اسمان", "أسماء", "اسمًا"], ["name", "names"]))
                };
                lf!(
                    "{what} الاسم المحظور لا يفتح من أي برنامج على هذا الجهاز. التعطيل يبقيه في الملف بعلامة تعليق.",
                    "{what} No app on this PC can open a blocked name. Turning one off keeps it in the file as a comment."
                )
            }
            TAB_WIFI => {
                if s.wifi.is_empty() {
                    l!("لا شبكات Wi-Fi محفوظة على هذا الجهاز.", "No saved Wi-Fi networks on this PC.").into()
                } else {
                    lf!(
                        "{} على هذا الجهاز. الحذف يمكن التراجع عنه من السجل، وكلمة المرور تُحفظ فيه مشفّرة كما يحفظها Windows.",
                        "{} on this PC. You can undo a delete from History, which keeps the password encrypted the way Windows does.",
                        count(s.wifi.len(), ["شبكة واحدة محفوظة", "شبكتان محفوظتان", "شبكات محفوظة", "شبكة محفوظة"], ["saved network", "saved networks"])
                    )
                }
            }
            _ => l!(
                "اتصالات TCP الخارجة من هذا الجهاز، والمنافذ التي تنتظر اتصالات من الشبكة. تتحدّث القائمة كل ثانية ونصف.",
                "Outgoing TCP connections from this PC, and the ports waiting for connections from the network. The list updates every 1.5 seconds."
            )
            .into(),
        }
    }

    pub fn tool_card_status(&self) -> String {
        let Some(s) = &self.snap else { return l!("المحوّلات وDNS وHOSTS وWi-Fi", "Adapters, DNS, HOSTS and Wi-Fi").into() };
        match s.adapters.iter().find(|a| a.a.up && !a.a.virtual_) {
            Some(a) => {
                let dns = a
                    .preset()
                    .map(|i| if i == 0 { l!("DNS تلقائي", "Automatic DNS").to_string() } else { format!("DNS {}", PRESETS[i].label()) })
                    .unwrap_or_else(|| l!("DNS مخصّص", "Custom DNS").into());
                lf!("متصل عبر {}، {dns}", "Connected via {}, {dns}", a.a.name)
            }
            None => l!("غير متصل بالشبكة", "Not connected to a network").into(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn snap(hosts: &[u8]) -> Snapshot {
        let a = Adapter {
            guid: "{E1992A07-9E58-4D79-A3D1-663E173B9921}".into(),
            name: "Ethernet".into(),
            description: "Card".into(),
            kind: Kind::Ethernet,
            up: true,
            virtual_: false,
            ipv4: vec!["192.168.0.2/24".into()],
            ipv6: Vec::new(),
            gateways: vec!["192.168.0.1".into()],
            dns: vec!["192.168.0.1".into()],
            dhcp: true,
            mac: "00-11".into(),
            speed: 1_000_000_000,
        };
        Snapshot { adapters: vec![AdapterInfo { a, typed: String::new(), ipv6: true }], hosts: hosts.to_vec(), wifi: Vec::new() }
    }

    #[test]
    fn typed_lines() {
        assert_eq!(parse_host_input("ads.example.com").unwrap(), ("ads.example.com".into(), "0.0.0.0".into()));
        assert_eq!(parse_host_input("10.0.0.5 NAS.lan").unwrap(), ("nas.lan".into(), "10.0.0.5".into()));
        assert_eq!(parse_host_input("nas.lan 10.0.0.5").unwrap(), ("nas.lan".into(), "10.0.0.5".into()));
        assert_eq!(parse_host_input("https://ads.example.com/x").unwrap().0, "ads.example.com");
        assert!(parse_host_input("localhost").is_err());
        assert!(parse_host_input("a b c").is_err());
        assert!(parse_host_input("bad_name!").is_err());
    }

    #[test]
    fn dns_presets_stage_both_families() {
        let mut n = Network::new();
        n.snap = Some(snap(b""));
        let guid = "{E1992A07-9E58-4D79-A3D1-663E173B9921}";
        n.pick_dns(guid, 0);
        assert!(n.dns.is_empty(), "already automatic");
        n.pick_dns(guid, 1);
        let ch = n.changes(&mut |_| Ok(Some(RegData::Sz(String::new())))).unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].after, Some(RegData::Sz("1.1.1.1,1.0.0.1".into())));
        assert!(ch[1].target.key.contains("Tcpip6"));
        assert!(same_list("1.1.1.1 1.0.0.1", "1.1.1.1,1.0.0.1"));
    }

    #[test]
    fn hosts_toggle_and_add() {
        let mut n = Network::new();
        n.snap = Some(snap(b"0.0.0.0 ads.example.com\r\n"));
        n.toggle_host("h:ads.example.com");
        n.input = "tracker.example.com".into();
        n.add_host().unwrap();
        n.input = "ads.example.com".into();
        assert!(n.add_host().is_err(), "already listed");
        let ch = n.changes(&mut |t| Ok(rwm_win::hosts::lookup(b"0.0.0.0 ads.example.com\r\n", &t.value))).unwrap();
        assert_eq!(ch.len(), 2);
        assert_eq!(ch[0].after, Some(RegData::Sz("#0.0.0.0".into())));
        assert_eq!(ch[1].after, Some(RegData::Sz("0.0.0.0".into())));
        n.toggle_host("h+:tracker.example.com");
        n.toggle_host("h:ads.example.com");
        assert_eq!(n.staged_count(), 0);
    }
}
