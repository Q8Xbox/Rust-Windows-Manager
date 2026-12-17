//! Network adapters, their traffic counters and DNS servers, and the connections open now.
//! Everything is read through the IP Helper API (no WMI, no `netsh`). DNS servers are
//! changed with `SetInterfaceDnsSettings`, which writes the same `NameServer` value the
//! adapter properties dialog writes and tells the DNS client at once.

use std::collections::HashMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use windows::Win32::Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_INSUFFICIENT_BUFFER, NO_ERROR, WIN32_ERROR};
use windows::Win32::NetworkManagement::IpHelper::{
    DNS_INTERFACE_SETTINGS, DNS_INTERFACE_SETTINGS_VERSION1, DNS_SETTING_IPV6, DNS_SETTING_NAMESERVER, FreeMibTable, GAA_FLAG_INCLUDE_GATEWAYS,
    GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, GetExtendedTcpTable, GetExtendedUdpTable, GetIfTable2, IP_ADAPTER_ADDRESSES_LH,
    MIB_IF_TABLE2, SetInterfaceDnsSettings, TCP_TABLE_OWNER_PID_ALL, UDP_TABLE_OWNER_PID,
};
use windows::Win32::NetworkManagement::Ndis::IfOperStatusUp;
use windows::Win32::Networking::WinSock::SOCKET_ADDRESS;
use windows::core::{GUID, PCWSTR, PWSTR};

const AF_UNSPEC: u32 = 0;
const AF_INET: u32 = 2;
const AF_INET6: u32 = 23;
const IF_TYPE_ETHERNET: u32 = 6;
const IF_TYPE_IEEE80211: u32 = 71;
const IF_TYPE_LOOPBACK: u32 = 24;
const IF_TYPE_TUNNEL: u32 = 131;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    Ethernet,
    Wifi,
    Other,
}

#[derive(Debug, Clone)]
pub struct Adapter {
    /// `{XXXXXXXX-…}`, upper case: the key of its Tcpip settings.
    pub guid: String,
    /// "Ethernet", "Wi-Fi": the name in Network Connections.
    pub name: String,
    pub description: String,
    pub kind: Kind,
    pub up: bool,
    /// Made by software (Hyper-V, VPN, WSL) rather than a network card.
    pub virtual_: bool,
    pub ipv4: Vec<String>,
    /// Global IPv6 addresses (link-local ones are left out).
    pub ipv6: Vec<String>,
    pub gateways: Vec<String>,
    /// The servers in use now, typed or from DHCP.
    pub dns: Vec<String>,
    pub dhcp: bool,
    pub mac: String,
    /// Bits per second (receive).
    pub speed: u64,
}

fn wide(p: PWSTR) -> String {
    if p.is_null() { String::new() } else { unsafe { p.to_string().unwrap_or_default() } }
}

fn sockaddr(a: &SOCKET_ADDRESS) -> Option<IpAddr> {
    if a.lpSockaddr.is_null() || a.iSockaddrLength < 8 {
        return None;
    }
    let b = unsafe { std::slice::from_raw_parts(a.lpSockaddr as *const u8, a.iSockaddrLength as usize) };
    match u16::from_le_bytes([b[0], b[1]]) as u32 {
        AF_INET => Some(IpAddr::V4(Ipv4Addr::new(b[4], b[5], b[6], b[7]))),
        AF_INET6 if b.len() >= 24 => Some(IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(&b[8..24]).ok()?))),
        _ => None,
    }
}

pub fn guid_string(g: &GUID) -> String {
    format!("{{{g:?}}}").to_uppercase()
}

fn parse_guid(s: &str) -> io::Result<GUID> {
    let hex: String = s.trim_matches(['{', '}']).chars().filter(|c| *c != '-').collect();
    u128::from_str_radix(&hex, 16)
        .ok()
        .filter(|_| hex.len() == 32)
        .map(GUID::from_u128)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, format!("not an interface GUID: {s}")))
}

fn check(e: WIN32_ERROR) -> io::Result<()> {
    if e == NO_ERROR { Ok(()) } else { Err(io::Error::from_raw_os_error(e.0 as i32)) }
}

/// Which interfaces are network cards (the `HardwareInterface` flag), by GUID.
fn hardware_interfaces() -> HashMap<String, bool> {
    let mut out = HashMap::new();
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != NO_ERROR || table.is_null() {
        return out;
    }
    unsafe {
        let n = (*table).NumEntries as usize;
        let rows = std::slice::from_raw_parts((*table).Table.as_ptr(), n);
        for r in rows {
            out.insert(guid_string(&r.InterfaceGuid), r.InterfaceAndOperStatusFlags._bitfield & 1 != 0);
        }
        FreeMibTable(table as *const _);
    }
    out
}

/// Every adapter except loopback and tunnels, cards first, connected first.
pub fn adapters() -> io::Result<Vec<Adapter>> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut size: u32 = 16 * 1024;
    let mut buf: Vec<u64>;
    loop {
        buf = vec![0u64; (size as usize).div_ceil(8)];
        let r = unsafe { GetAdaptersAddresses(AF_UNSPEC, flags, None, Some(buf.as_mut_ptr() as *mut IP_ADAPTER_ADDRESSES_LH), &mut size) };
        if r == ERROR_BUFFER_OVERFLOW.0 {
            continue;
        }
        check(WIN32_ERROR(r))?;
        break;
    }
    let hardware = hardware_interfaces();
    let mut out = Vec::new();
    let mut p = buf.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    while !p.is_null() {
        let a = unsafe { &*p };
        p = a.Next;
        if a.IfType == IF_TYPE_LOOPBACK || a.IfType == IF_TYPE_TUNNEL {
            continue;
        }
        let name_raw = unsafe { a.AdapterName.to_string().unwrap_or_default() };
        let guid = name_raw.to_uppercase();
        let (mut ipv4, mut ipv6) = (Vec::new(), Vec::new());
        let mut u = a.FirstUnicastAddress;
        while !u.is_null() {
            let ua = unsafe { &*u };
            match sockaddr(&ua.Address) {
                Some(IpAddr::V4(v)) => ipv4.push(format!("{v}/{}", ua.OnLinkPrefixLength)),
                Some(IpAddr::V6(v)) if v.segments()[0] & 0xffc0 != 0xfe80 => ipv6.push(v.to_string()),
                _ => {}
            }
            u = ua.Next;
        }
        let mut gateways = Vec::new();
        let mut g = a.FirstGatewayAddress;
        while !g.is_null() {
            let ga = unsafe { &*g };
            if let Some(ip) = sockaddr(&ga.Address) {
                gateways.push(ip.to_string());
            }
            g = ga.Next;
        }
        let mut dns = Vec::new();
        let mut d = a.FirstDnsServerAddress;
        while !d.is_null() {
            let da = unsafe { &*d };
            // fec0:0:0:ffff::1..3 are the placeholders Windows lists when IPv6 has no server
            if let Some(ip) = sockaddr(&da.Address).filter(|ip| !matches!(ip, IpAddr::V6(v) if v.segments()[0] == 0xfec0)) {
                dns.push(ip.to_string());
            }
            d = da.Next;
        }
        let mac = a.PhysicalAddress[..(a.PhysicalAddressLength as usize).min(8)].iter().map(|b| format!("{b:02X}")).collect::<Vec<_>>().join("-");
        let flags = unsafe { a.Anonymous2.Flags };
        out.push(Adapter {
            name: wide(a.FriendlyName),
            description: wide(a.Description),
            kind: match a.IfType {
                IF_TYPE_ETHERNET => Kind::Ethernet,
                IF_TYPE_IEEE80211 => Kind::Wifi,
                _ => Kind::Other,
            },
            up: a.OperStatus == IfOperStatusUp,
            virtual_: !hardware.get(&guid).copied().unwrap_or(false),
            ipv4,
            ipv6,
            gateways,
            dns,
            dhcp: flags & 0x4 != 0,
            mac,
            // u64::MAX = unknown (disconnected)
            speed: if a.ReceiveLinkSpeed == u64::MAX { 0 } else { a.ReceiveLinkSpeed },
            guid,
        });
    }
    out.sort_by_key(|a| (a.virtual_, !a.up, a.kind != Kind::Ethernet && a.kind != Kind::Wifi, a.name.to_lowercase()));
    Ok(out)
}

/// Is IPv6 bound to the adapter (so it has IPv6 DNS settings to change)?
pub fn has_ipv6(guid: &str) -> bool {
    winreg::RegKey::predef(winreg::enums::HKEY_LOCAL_MACHINE).open_subkey(format!(r"{}\{guid}", rwm_core::policy::TCPIP6_INTERFACES)).is_ok()
}

/// Bytes received and sent by each interface since it came up, by GUID.
pub fn counters() -> HashMap<String, (u64, u64)> {
    let mut out = HashMap::new();
    let mut table: *mut MIB_IF_TABLE2 = std::ptr::null_mut();
    if unsafe { GetIfTable2(&mut table) } != NO_ERROR || table.is_null() {
        return out;
    }
    unsafe {
        let n = (*table).NumEntries as usize;
        for r in std::slice::from_raw_parts((*table).Table.as_ptr(), n) {
            // filter drivers repeat the GUID with their own counters: keep the largest
            let e = out.entry(guid_string(&r.InterfaceGuid)).or_insert((0, 0));
            if r.InOctets + r.OutOctets > e.0 + e.1 {
                *e = (r.InOctets, r.OutOctets);
            }
        }
        FreeMibTable(table as *const _);
    }
    out
}

/// Set the DNS servers typed for an adapter: a comma-separated list, or "" to take them
/// from DHCP again. Needs administrator rights.
pub fn set_dns(guid: &str, v6: bool, servers: &str) -> io::Result<()> {
    let mut list: Vec<u16> = servers.split([',', ' ']).filter(|s| !s.is_empty()).collect::<Vec<_>>().join(",").encode_utf16().collect();
    list.push(0);
    let settings = DNS_INTERFACE_SETTINGS {
        Version: DNS_INTERFACE_SETTINGS_VERSION1,
        Flags: (DNS_SETTING_NAMESERVER | if v6 { DNS_SETTING_IPV6 } else { 0 }) as u64,
        NameServer: PWSTR(list.as_mut_ptr()),
        ..Default::default()
    };
    check(unsafe { SetInterfaceDnsSettings(parse_guid(guid)?, &settings) })?;
    flush_dns_cache();
    Ok(())
}

/// Forget cached lookups, as `ipconfig /flushdns` does.
pub fn flush_dns_cache() {
    use windows::Win32::System::LibraryLoader::{GetProcAddress, LoadLibraryW};
    unsafe {
        let Ok(dll) = LoadLibraryW(PCWSTR(windows::core::w!("dnsapi.dll").as_ptr())) else { return };
        if let Some(f) = GetProcAddress(dll, windows::core::s!("DnsFlushResolverCache")) {
            let flush: extern "system" fn() -> i32 = std::mem::transmute(f);
            flush();
        }
    }
}

// ------------------------------------------------------------------ connections

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Conn {
    pub tcp: bool,
    pub local: SocketAddr,
    /// None for a listening socket (and for UDP, which has no peer).
    pub remote: Option<SocketAddr>,
    /// TCP state (MIB_TCP_STATE): 2 listening, 5 established, …; 0 for UDP.
    pub state: u32,
    pub pid: u32,
}

pub const TCP_LISTEN: u32 = 2;
pub const TCP_ESTABLISHED: u32 = 5;

fn table(tcp: bool, family: u32) -> io::Result<Vec<u8>> {
    let mut size: u32 = 0;
    let mut buf: Vec<u8> = Vec::new();
    for _ in 0..5 {
        let p = if buf.is_empty() { None } else { Some(buf.as_mut_ptr() as *mut core::ffi::c_void) };
        let r = unsafe {
            if tcp {
                GetExtendedTcpTable(p, &mut size, false, family, TCP_TABLE_OWNER_PID_ALL, 0)
            } else {
                GetExtendedUdpTable(p, &mut size, false, family, UDP_TABLE_OWNER_PID, 0)
            }
        };
        if r == ERROR_INSUFFICIENT_BUFFER.0 || (r == NO_ERROR.0 && buf.is_empty()) {
            buf = vec![0u8; size as usize + 1024];
            continue;
        }
        check(WIN32_ERROR(r))?;
        return Ok(buf);
    }
    Err(io::Error::other("the connection table keeps growing"))
}

fn u32_at(b: &[u8], o: usize) -> u32 {
    u32::from_le_bytes(b[o..o + 4].try_into().unwrap())
}

fn port_at(b: &[u8], o: usize) -> u16 {
    // network byte order in the low word
    u16::from_be_bytes([b[o], b[o + 1]])
}

fn v4_at(b: &[u8], o: usize) -> IpAddr {
    IpAddr::V4(Ipv4Addr::new(b[o], b[o + 1], b[o + 2], b[o + 3]))
}

fn v6_at(b: &[u8], o: usize) -> IpAddr {
    IpAddr::V6(Ipv6Addr::from(<[u8; 16]>::try_from(&b[o..o + 16]).unwrap()))
}

/// Parse a table returned by GetExtendedTcpTable/UdpTable (row layouts from iprtrmib.h).
fn parse(buf: &[u8], tcp: bool, v6: bool) -> Vec<Conn> {
    if buf.len() < 4 {
        return Vec::new();
    }
    let n = u32_at(buf, 0) as usize;
    let size = match (tcp, v6) {
        (true, false) => 24,
        (true, true) => 56,
        (false, false) => 12,
        (false, true) => 28,
    };
    let mut out = Vec::with_capacity(n);
    for i in 0..n {
        let o = 4 + i * size;
        if o + size > buf.len() {
            break;
        }
        let r = &buf[o..o + size];
        let c = match (tcp, v6) {
            (true, false) => {
                let state = u32_at(r, 0);
                Conn {
                    tcp,
                    local: SocketAddr::new(v4_at(r, 4), port_at(r, 8)),
                    remote: (state != TCP_LISTEN).then(|| SocketAddr::new(v4_at(r, 12), port_at(r, 16))),
                    state,
                    pid: u32_at(r, 20),
                }
            }
            (true, true) => {
                let state = u32_at(r, 48);
                Conn {
                    tcp,
                    local: SocketAddr::new(v6_at(r, 0), port_at(r, 20)),
                    remote: (state != TCP_LISTEN).then(|| SocketAddr::new(v6_at(r, 24), port_at(r, 44))),
                    state,
                    pid: u32_at(r, 52),
                }
            }
            (false, false) => Conn { tcp, local: SocketAddr::new(v4_at(r, 0), port_at(r, 4)), remote: None, state: 0, pid: u32_at(r, 8) },
            (false, true) => Conn { tcp, local: SocketAddr::new(v6_at(r, 0), port_at(r, 20)), remote: None, state: 0, pid: u32_at(r, 24) },
        };
        out.push(c);
    }
    out
}

/// TCP connections and listeners, and UDP endpoints, IPv4 and IPv6.
pub fn connections() -> io::Result<Vec<Conn>> {
    let mut out = Vec::new();
    for (tcp, v6) in [(true, false), (true, true), (false, false), (false, true)] {
        let buf = table(tcp, if v6 { AF_INET6 } else { AF_INET })?;
        out.extend(parse(&buf, tcp, v6));
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn guids_roundtrip() {
        let g = parse_guid("{E1992A07-9E58-4D79-A3D1-663E173B9921}").unwrap();
        assert_eq!(guid_string(&g), "{E1992A07-9E58-4D79-A3D1-663E173B9921}");
        assert!(parse_guid("{nope}").is_err());
    }

    #[test]
    fn parses_tcp_rows() {
        let mut b = 1u32.to_le_bytes().to_vec();
        b.extend(5u32.to_le_bytes()); // established
        b.extend([192, 168, 1, 2]);
        b.extend([0x01, 0xbb, 0, 0]); // 443
        b.extend([1, 1, 1, 1]);
        b.extend([0xc3, 0x50, 0, 0]); // 50000
        b.extend(1234u32.to_le_bytes());
        let c = parse(&b, true, false);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].local, "192.168.1.2:443".parse().unwrap());
        assert_eq!(c[0].remote, Some("1.1.1.1:50000".parse().unwrap()));
        assert_eq!(c[0].pid, 1234);
    }

    #[test]
    fn reads_this_machine() {
        let list = adapters().unwrap();
        assert!(list.iter().all(|a| a.guid.starts_with('{') && a.guid.len() == 38));
        let conns = connections().unwrap();
        assert!(conns.iter().any(|c| c.tcp && c.state == TCP_LISTEN), "something listens (RPC on 135)");
        let _ = counters();
    }
}
