//! Local-network (LAN) discovery for `goattyd` using standard mDNS / DNS-SD
//! (RFC 6762 / RFC 6763) under `_goatty._tcp.local.` on `224.0.0.251:5353`.
//!
//! Why standard mDNS / DNS-SD?
//! * Interoperates natively with iOS (`NWBrowser` / Bonjour), Android
//!   (`NsdManager`), macOS (`dns-sd`), Linux (`avahi`), and Windows without
//!   any daemon or C dependency.
//! * Clients query from an ephemeral UDP port with the QU (unicast response)
//!   bit set, so client discovery needs no privileges and never collides with
//!   a system mDNS daemon on port 5353.
//! * Hosts bind UDP port 5353 with `SO_REUSEADDR` (and `SO_REUSEPORT` on Unix)
//!   so they coexist with Avahi, mDNSResponder, and systemd-resolved, and reply
//!   unicast to ephemeral-port queries and multicast to port-5353 queries.
//! * Pure Rust (`std` + `libc` / `windows-sys`), zero extra crates, works in
//!   static musl builds and on Android/iOS.

use std::collections::BTreeMap;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, SocketAddrV4, UdpSocket};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

/// Standard mDNS IPv4 multicast address.
pub const MDNS_ADDR: Ipv4Addr = Ipv4Addr::new(224, 0, 0, 251);
/// Standard mDNS UDP port.
pub const MDNS_PORT: u16 = 5353;
/// DNS-SD service type advertised by `goattyd` on the LAN.
pub const SERVICE_TYPE: &str = "_goatty._tcp.local.";
/// DNS-SD service enumeration meta-query name.
const DNS_SD_SERVICES: &str = "_services._dns-sd._udp.local.";
/// Default client discovery window (long enough for two queries over Wi-Fi).
pub const DISCOVER_TIMEOUT: Duration = Duration::from_millis(1200);
/// Record TTL in seconds (RFC 6762 recommends 120s for host/SRV records).
const RECORD_TTL: u32 = 120;

const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;
const TYPE_TXT: u16 = 16;
const TYPE_SRV: u16 = 33;
const TYPE_ANY: u16 = 255;
const CLASS_IN: u16 = 1;
const CLASS_IN_FLUSH: u16 = 0x8001;
const QU_BIT: u16 = 0x8000;

/// Metadata a host advertises over mDNS while LAN sharing is enabled.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LanAdvertisement {
    pub name: String,
    pub key: String,
    pub os: String,
    pub goatty: String,
    pub port: u16,
    pub pairing: bool,
    pub tailnet_dns: Option<String>,
    pub addrs: Vec<Ipv4Addr>,
}

impl LanAdvertisement {
    /// Unique DNS-SD instance label (`<sanitized-name>-<key8>`).
    pub fn instance_name(&self) -> String {
        let mut clean: String = self.name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' { c } else { '-' }).collect();
        clean = clean.trim_matches('-').to_string();
        if clean.is_empty() {
            clean = "goatty".into();
        }
        clean.truncate(40);
        let suffix: String = self.key.chars().take(8).collect();
        if suffix.is_empty() { format!("{clean}.{SERVICE_TYPE}") } else { format!("{clean}-{suffix}.{SERVICE_TYPE}") }
    }

    /// Hostname for SRV target and A records (`<sanitized>-<key8>.local.`).
    pub fn host_fqdn(&self) -> String {
        let instance = self.instance_name();
        let label = instance.strip_suffix(&format!(".{SERVICE_TYPE}")).unwrap_or("goatty");
        format!("{label}.local.")
    }
}

/// A goatty host discovered on the local network via mDNS.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanPeer {
    pub name: String,
    pub key: String,
    pub os: String,
    pub goatty: String,
    pub addr: String,
    pub port: u16,
    pub pairing: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailnet_dns: Option<String>,
}

/// Active non-loopback IPv4 addresses of this machine suitable for LAN
/// discovery, with RFC 1918 private LAN addresses sorted first and Tailscale
/// CGNAT (`100.64.0.0/10`) excluded.
pub fn local_ipv4_addrs() -> Vec<Ipv4Addr> {
    let mut addrs = enumerate_ipv4_addrs();
    if addrs.is_empty()
        && let Some(primary) = primary_route_ipv4()
        && is_lan_ipv4(primary)
    {
        addrs.push(primary);
    }
    addrs.sort_by_key(|ip| (!is_rfc1918(*ip), ip.octets()));
    addrs.dedup();
    addrs
}

fn is_rfc1918(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

fn is_tailscale_cgnat(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 100 && (64..=127).contains(&o[1])
}

fn is_lan_ipv4(ip: Ipv4Addr) -> bool {
    !ip.is_loopback() && !ip.is_unspecified() && !ip.is_multicast() && !ip.is_broadcast() && !ip.is_link_local() && !is_tailscale_cgnat(ip)
}

/// Ask the OS routing table which local IPv4 address would be used to reach an
/// external address (sends no packets).
fn primary_route_ipv4() -> Option<Ipv4Addr> {
    let s = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
    // RFC 5737 TEST-NET-1: connect() on UDP only selects a route and sends nothing.
    s.connect(SocketAddrV4::new(Ipv4Addr::new(192, 0, 2, 1), 80)).ok()?;
    match s.local_addr().ok()?.ip() {
        IpAddr::V4(ip) => Some(ip),
        IpAddr::V6(_) => None,
    }
}

#[cfg(all(unix, not(target_os = "android")))]
fn enumerate_ipv4_addrs() -> Vec<Ipv4Addr> {
    let mut out = Vec::new();
    let mut ifap: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `getifaddrs` writes a newly allocated linked list pointer into `ifap`,
    // freed unconditionally by `freeifaddrs` below.
    if unsafe { libc::getifaddrs(&raw mut ifap) } != 0 {
        return out;
    }
    let mut cur = ifap;
    while !cur.is_null() {
        // SAFETY: `cur` is a valid node in the list returned by `getifaddrs`.
        let ifa = unsafe { &*cur };
        let flags = ifa.ifa_flags as i32;
        let up = (flags & libc::IFF_UP) != 0 && (flags & libc::IFF_LOOPBACK) == 0 && (flags & libc::IFF_POINTOPOINT) == 0;
        if up && !ifa.ifa_addr.is_null() {
            // SAFETY: `ifa_addr` is a non-null `sockaddr` belonging to this node.
            let family = i32::from(unsafe { (*ifa.ifa_addr).sa_family });
            if family == libc::AF_INET {
                // SAFETY: `sa_family == AF_INET`, so `ifa_addr` points to a `sockaddr_in`.
                let sin = unsafe { &*(ifa.ifa_addr.cast::<libc::sockaddr_in>()) };
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                if is_lan_ipv4(ip) {
                    out.push(ip);
                }
            }
        }
        cur = ifa.ifa_next;
    }
    // SAFETY: `ifap` was returned by `getifaddrs`.
    unsafe { libc::freeifaddrs(ifap) };
    out
}

#[cfg(any(not(unix), target_os = "android"))]
fn enumerate_ipv4_addrs() -> Vec<Ipv4Addr> {
    primary_route_ipv4().filter(|ip| is_lan_ipv4(*ip)).into_iter().collect()
}

/// Bind a UDP socket on `addr` with `SO_REUSEADDR` (and `SO_REUSEPORT` on Unix)
/// so multiple mDNS responders can share port 5353 cleanly.
fn bind_reusable_udp(addr: SocketAddrV4) -> io::Result<UdpSocket> {
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        // SAFETY: creating a standard IPv4 datagram socket.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: wrap `fd` immediately so any error closes it.
        let sock = unsafe { UdpSocket::from_raw_fd(fd) };
        let one: libc::c_int = 1;
        // SAFETY: `fd` is a valid open socket and `one` is a valid `c_int`.
        unsafe {
            let _ = libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_REUSEADDR,
                (&raw const one).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
            #[cfg(not(target_os = "solaris"))]
            let _ = libc::setsockopt(
                fd,
                libc::SOL_SOCKET,
                libc::SO_REUSEPORT,
                (&raw const one).cast(),
                std::mem::size_of::<libc::c_int>() as libc::socklen_t,
            );
        }
        // SAFETY: `libc::sockaddr_in` is plain C data; all-zeros is a valid bit pattern.
        let mut sin: libc::sockaddr_in = unsafe { std::mem::zeroed() };
        sin.sin_family = libc::AF_INET as libc::sa_family_t;
        sin.sin_port = addr.port().to_be();
        sin.sin_addr = libc::in_addr { s_addr: u32::from_ne_bytes(addr.ip().octets()) };
        // SAFETY: `sin` is a properly initialized `sockaddr_in` for `bind`.
        if unsafe { libc::bind(fd, (&raw const sin).cast::<libc::sockaddr>(), std::mem::size_of::<libc::sockaddr_in>() as libc::socklen_t) }
            != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(sock)
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::FromRawSocket;
        use windows_sys::Win32::Networking::WinSock::{
            AF_INET, IN_ADDR, IN_ADDR_0, INVALID_SOCKET, SO_REUSEADDR, SOCK_DGRAM, SOCKADDR, SOCKADDR_IN, SOL_SOCKET, WSAGetLastError,
            bind, setsockopt, socket,
        };
        // Ensure Winsock is initialized via std before calling raw WinSock APIs.
        let _ = UdpSocket::bind((Ipv4Addr::LOCALHOST, 0));
        // SAFETY: creating a standard IPv4 datagram socket.
        let raw = unsafe { socket(AF_INET as i32, SOCK_DGRAM, 0) };
        if raw == INVALID_SOCKET {
            // SAFETY: WSAGetLastError has no preconditions.
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
        // SAFETY: wrap `raw` immediately so any error closes it.
        let sock = unsafe { UdpSocket::from_raw_socket(raw as u64) };
        let one: i32 = 1;
        // SAFETY: `raw` is a valid socket and `one` is a valid i32.
        unsafe {
            let _ = setsockopt(raw, SOL_SOCKET, SO_REUSEADDR, (&raw const one).cast(), std::mem::size_of::<i32>() as i32);
        }
        let sin = SOCKADDR_IN {
            sin_family: AF_INET,
            sin_port: addr.port().to_be(),
            sin_addr: IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes(addr.ip().octets()) } },
            sin_zero: [0; 8],
        };
        // SAFETY: `sin` is a properly initialized `SOCKADDR_IN`.
        if unsafe { bind(raw, (&raw const sin).cast::<SOCKADDR>(), std::mem::size_of::<SOCKADDR_IN>() as i32) } != 0 {
            // SAFETY: WSAGetLastError has no preconditions.
            return Err(io::Error::from_raw_os_error(unsafe { WSAGetLastError() }));
        }
        Ok(sock)
    }
    #[cfg(not(any(unix, windows)))]
    {
        UdpSocket::bind(addr)
    }
}

/// Running mDNS responder advertising this `goattyd` on the LAN.
pub struct Advertiser {
    stop: Arc<AtomicBool>,
    ad: Arc<Mutex<LanAdvertisement>>,
    target: SocketAddrV4,
    socket: UdpSocket,
    thread: Option<std::thread::JoinHandle<()>>,
}

impl Advertiser {
    /// Start advertising `ad` on standard mDNS (`224.0.0.251:5353`).
    pub fn start(ad: LanAdvertisement) -> Result<Self> {
        let sock = bind_reusable_udp(SocketAddrV4::new(Ipv4Addr::UNSPECIFIED, MDNS_PORT)).context("bind mDNS UDP socket")?;
        let _ = sock.set_multicast_loop_v4(true);
        let _ = sock.set_multicast_ttl_v4(255);
        // Join the mDNS multicast group on every active LAN interface (falling
        // back to UNSPECIFIED so at least the default interface joins).
        let mut joined = false;
        for iface in &ad.addrs {
            if sock.join_multicast_v4(&MDNS_ADDR, iface).is_ok() {
                joined = true;
            }
        }
        if !joined {
            let _ = sock.join_multicast_v4(&MDNS_ADDR, &Ipv4Addr::UNSPECIFIED);
        }
        Self::start_with_socket(sock, SocketAddrV4::new(MDNS_ADDR, MDNS_PORT), ad)
    }

    /// Start an isolated responder bound to `bind` (for deterministic loopback
    /// tests without touching port 5353 or real LAN multicast).
    pub fn start_unicast(bind: SocketAddrV4, ad: LanAdvertisement) -> Result<(Self, SocketAddrV4)> {
        let sock = UdpSocket::bind(bind).context("bind test discovery socket")?;
        let local = match sock.local_addr()? {
            SocketAddr::V4(v4) => v4,
            SocketAddr::V6(_) => anyhow::bail!("expected IPv4 socket"),
        };
        let adv = Self::start_with_socket(sock, local, ad)?;
        Ok((adv, local))
    }

    fn start_with_socket(socket: UdpSocket, target: SocketAddrV4, ad: LanAdvertisement) -> Result<Self> {
        socket.set_read_timeout(Some(Duration::from_millis(250)))?;
        let stop = Arc::new(AtomicBool::new(false));
        let ad = Arc::new(Mutex::new(ad));
        let rx_sock = socket.try_clone()?;
        let stop_flag = stop.clone();
        let ad_ref = ad.clone();
        let thread = std::thread::Builder::new().name("mdns-advertiser".into()).spawn(move || {
            // Send an initial unsolicited announcement (RFC 6762 §8.3).
            if target.ip().is_multicast() {
                let pkt = encode_response(&ad_ref.lock(), RECORD_TTL);
                let _ = rx_sock.send_to(&pkt, target);
            }
            let mut buf = [0u8; 4096];
            while !stop_flag.load(Ordering::Relaxed) {
                match rx_sock.recv_from(&mut buf) {
                    Ok((n, src)) => {
                        let ad_snap = ad_ref.lock().clone();
                        if let Some((reply_service, unicast)) = match_query(&buf[..n], &ad_snap) {
                            let pkt = if reply_service {
                                encode_service_enum_response(&ad_snap, RECORD_TTL)
                            } else {
                                encode_response(&ad_snap, RECORD_TTL)
                            };
                            let dest = if unicast || src.port() != MDNS_PORT || !target.ip().is_multicast() {
                                src
                            } else {
                                SocketAddr::V4(target)
                            };
                            let _ = rx_sock.send_to(&pkt, dest);
                        }
                    }
                    Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
                    Err(e) => {
                        log::debug!("mdns recv error: {e}");
                        std::thread::sleep(Duration::from_millis(100));
                    }
                }
            }
        })?;
        Ok(Self { stop, ad, target, socket, thread: Some(thread) })
    }

    /// Update the advertised metadata (e.g. pairing window opened/closed) and
    /// immediately announce the change on multicast.
    pub fn update(&self, ad: LanAdvertisement) {
        let pkt = encode_response(&ad, RECORD_TTL);
        *self.ad.lock() = ad;
        if self.target.ip().is_multicast() {
            let _ = self.socket.send_to(&pkt, self.target);
        }
    }

    /// Stop advertising and send an mDNS goodbye packet (`TTL=0`).
    pub fn stop(&mut self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        if self.target.ip().is_multicast() {
            let pkt = encode_response(&self.ad.lock(), 0);
            let _ = self.socket.send_to(&pkt, self.target);
        }
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

impl Drop for Advertiser {
    fn drop(&mut self) {
        self.stop();
    }
}

/// Discover `goattyd` hosts on the local network via mDNS (`_goatty._tcp.local.`).
/// Skips any host matching `my_key` (so this computer never discovers itself).
pub fn discover_lan(timeout: Duration, my_key: Option<&str>) -> Vec<LanPeer> {
    discover_lan_at(SocketAddrV4::new(MDNS_ADDR, MDNS_PORT), timeout, my_key)
}

/// Discover `goattyd` hosts by sending an mDNS PTR query to `target` (used by
/// [`discover_lan`] and by isolated loopback tests).
pub fn discover_lan_at(target: SocketAddrV4, timeout: Duration, my_key: Option<&str>) -> Vec<LanPeer> {
    let Ok(sock) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return Vec::new();
    };
    let _ = sock.set_multicast_ttl_v4(255);
    let _ = sock.set_multicast_loop_v4(true);
    let query = encode_query(SERVICE_TYPE, TYPE_PTR, true);
    if sock.send_to(&query, target).is_err() {
        return Vec::new();
    }
    let start = Instant::now();
    let deadline = start + timeout;
    let mut resent = false;
    let mut by_key: BTreeMap<String, LanPeer> = BTreeMap::new();
    let mut buf = [0u8; 4096];
    loop {
        let now = Instant::now();
        if now >= deadline {
            break;
        }
        // Re-send once after 350ms to tolerate a dropped UDP multicast packet on Wi-Fi.
        if !resent && now.duration_since(start) >= Duration::from_millis(350) {
            resent = true;
            let _ = sock.send_to(&query, target);
        }
        let wait = (deadline - now).min(Duration::from_millis(100));
        let _ = sock.set_read_timeout(Some(wait));
        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                for peer in parse_response(&buf[..n], src.ip()) {
                    if my_key.is_some_and(|k| !k.is_empty() && k == peer.key) {
                        continue;
                    }
                    by_key.insert(peer.key.clone(), peer);
                }
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
            Err(_) => break,
        }
    }
    let mut peers: Vec<LanPeer> = by_key.into_values().collect();
    peers.sort_by_key(|p| p.name.to_lowercase());
    peers
}

// ---- Minimal RFC 6762 / RFC 6763 DNS wire encoding & decoding ------------------

fn write_name(buf: &mut Vec<u8>, fqdn: &str) {
    for label in fqdn.trim_end_matches('.').split('.').filter(|l| !l.is_empty()) {
        let bytes = label.as_bytes();
        let len = bytes.len().min(63);
        buf.push(len as u8);
        buf.extend_from_slice(&bytes[..len]);
    }
    buf.push(0);
}

fn read_name(pkt: &[u8], offset: &mut usize) -> Option<String> {
    let mut labels = Vec::new();
    let mut pos = *offset;
    let mut jumped = false;
    let mut jumps = 0;
    loop {
        let &len = pkt.get(pos)?;
        if len == 0 {
            if !jumped {
                *offset = pos + 1;
            }
            break;
        }
        if (len & 0xc0) == 0xc0 {
            let &b2 = pkt.get(pos + 1)?;
            let ptr = (usize::from(len & 0x3f) << 8) | usize::from(b2);
            if !jumped {
                *offset = pos + 2;
                jumped = true;
            }
            jumps += 1;
            if jumps > 16 || ptr >= pkt.len() {
                return None;
            }
            pos = ptr;
            continue;
        }
        if (len & 0xc0) != 0 {
            return None;
        }
        pos += 1;
        let end = pos + usize::from(len);
        let slice = pkt.get(pos..end)?;
        labels.push(std::str::from_utf8(slice).ok()?.to_string());
        pos = end;
    }
    let mut out = labels.join(".");
    if !out.is_empty() {
        out.push('.');
    }
    Some(out)
}

fn encode_query(qname: &str, qtype: u16, unicast_response: bool) -> Vec<u8> {
    let mut buf = Vec::with_capacity(64);
    // Header: ID=0, Flags=0 (standard query), QDCOUNT=1, AN/NS/AR=0.
    buf.extend_from_slice(&[0, 0, 0, 0, 0, 1, 0, 0, 0, 0, 0, 0]);
    write_name(&mut buf, qname);
    buf.extend_from_slice(&qtype.to_be_bytes());
    let qclass = if unicast_response { CLASS_IN | QU_BIT } else { CLASS_IN };
    buf.extend_from_slice(&qclass.to_be_bytes());
    buf
}

fn write_rr(buf: &mut Vec<u8>, name: &str, rtype: u16, rclass: u16, ttl: u32, rdata: &[u8]) {
    write_name(buf, name);
    buf.extend_from_slice(&rtype.to_be_bytes());
    buf.extend_from_slice(&rclass.to_be_bytes());
    buf.extend_from_slice(&ttl.to_be_bytes());
    buf.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    buf.extend_from_slice(rdata);
}

fn encode_service_enum_response(ad: &LanAdvertisement, ttl: u32) -> Vec<u8> {
    let mut buf = Vec::with_capacity(128);
    // QR=1, AA=1 (0x8400), ANCOUNT=1
    buf.extend_from_slice(&[0, 0, 0x84, 0x00, 0, 0, 0, 1, 0, 0, 0, 0]);
    let mut rdata = Vec::new();
    write_name(&mut rdata, SERVICE_TYPE);
    write_rr(&mut buf, DNS_SD_SERVICES, TYPE_PTR, CLASS_IN, ttl, &rdata);
    let _ = ad;
    buf
}

pub(crate) fn encode_response(ad: &LanAdvertisement, ttl: u32) -> Vec<u8> {
    let instance = ad.instance_name();
    let host = ad.host_fqdn();
    let a_count = ad.addrs.len().min(8);
    let ancount = 1u16; // PTR
    let arcount = (2 + a_count) as u16; // SRV + TXT + A records
    let mut buf = Vec::with_capacity(512);
    // Header: ID=0, QR=1 | AA=1 (0x8400), QD=0, AN=1, NS=0, AR=2+a_count
    buf.extend_from_slice(&[0, 0, 0x84, 0x00, 0, 0]);
    buf.extend_from_slice(&ancount.to_be_bytes());
    buf.extend_from_slice(&[0, 0]);
    buf.extend_from_slice(&arcount.to_be_bytes());

    // PTR: _goatty._tcp.local. -> <instance>
    let mut ptr_data = Vec::new();
    write_name(&mut ptr_data, &instance);
    write_rr(&mut buf, SERVICE_TYPE, TYPE_PTR, CLASS_IN, ttl, &ptr_data);

    // SRV: <instance> -> 0 0 <port> <host>
    let mut srv_data = Vec::new();
    srv_data.extend_from_slice(&0u16.to_be_bytes()); // priority
    srv_data.extend_from_slice(&0u16.to_be_bytes()); // weight
    srv_data.extend_from_slice(&ad.port.to_be_bytes());
    write_name(&mut srv_data, &host);
    write_rr(&mut buf, &instance, TYPE_SRV, CLASS_IN_FLUSH, ttl, &srv_data);

    // TXT: key=value pairs
    let mut txt_data = Vec::new();
    let pairs = [
        format!("v={}", crate::gateway::VERSION),
        format!("k={}", ad.key),
        format!("n={}", ad.name),
        format!("os={}", ad.os),
        format!("ver={}", ad.goatty),
        format!("p={}", if ad.pairing { "1" } else { "0" }),
    ];
    for entry in &pairs {
        push_txt_entry(&mut txt_data, entry);
    }
    if let Some(ts) = ad.tailnet_dns.as_deref().filter(|s| !s.is_empty()) {
        push_txt_entry(&mut txt_data, &format!("ts={ts}"));
    }
    write_rr(&mut buf, &instance, TYPE_TXT, CLASS_IN_FLUSH, ttl, &txt_data);

    // A records
    for ip in ad.addrs.iter().take(8) {
        write_rr(&mut buf, &host, TYPE_A, CLASS_IN_FLUSH, ttl, &ip.octets());
    }
    buf
}

fn push_txt_entry(buf: &mut Vec<u8>, entry: &str) {
    let bytes = entry.as_bytes();
    let len = bytes.len().min(255);
    buf.push(len as u8);
    buf.extend_from_slice(&bytes[..len]);
}

/// Check if an incoming mDNS packet is a query asking for our service.
/// Returns `Some((is_service_enum, unicast_requested))`.
fn match_query(pkt: &[u8], ad: &LanAdvertisement) -> Option<(bool, bool)> {
    if pkt.len() < 12 {
        return None;
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    // QR bit == 0 means query.
    if (flags & 0x8000) != 0 {
        return None;
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]);
    let mut offset = 12;
    let instance = ad.instance_name();
    let host = ad.host_fqdn();
    for _ in 0..qdcount {
        let name = read_name(pkt, &mut offset)?;
        if offset + 4 > pkt.len() {
            return None;
        }
        let qtype = u16::from_be_bytes([pkt[offset], pkt[offset + 1]]);
        let qclass = u16::from_be_bytes([pkt[offset + 2], pkt[offset + 3]]);
        offset += 4;
        let unicast = (qclass & QU_BIT) != 0;
        if name.eq_ignore_ascii_case(SERVICE_TYPE) && matches!(qtype, TYPE_PTR | TYPE_ANY) {
            return Some((false, unicast));
        }
        if name.eq_ignore_ascii_case(&instance) && matches!(qtype, TYPE_SRV | TYPE_TXT | TYPE_ANY) {
            return Some((false, unicast));
        }
        if name.eq_ignore_ascii_case(&host) && matches!(qtype, TYPE_A | TYPE_ANY) {
            return Some((false, unicast));
        }
        if name.eq_ignore_ascii_case(DNS_SD_SERVICES) && matches!(qtype, TYPE_PTR | TYPE_ANY) {
            return Some((true, unicast));
        }
    }
    None
}

/// Parse an mDNS response packet into any valid `goattyd` [`LanPeer`]s it carries.
pub(crate) fn parse_response(pkt: &[u8], src_ip: IpAddr) -> Vec<LanPeer> {
    if pkt.len() < 12 {
        return Vec::new();
    }
    let flags = u16::from_be_bytes([pkt[2], pkt[3]]);
    if (flags & 0x8000) == 0 {
        return Vec::new();
    }
    let qdcount = u16::from_be_bytes([pkt[4], pkt[5]]);
    let ancount = u16::from_be_bytes([pkt[6], pkt[7]]);
    let nscount = u16::from_be_bytes([pkt[8], pkt[9]]);
    let arcount = u16::from_be_bytes([pkt[10], pkt[11]]);
    let mut offset = 12;
    for _ in 0..qdcount {
        if read_name(pkt, &mut offset).is_none() || offset + 4 > pkt.len() {
            return Vec::new();
        }
        offset += 4;
    }

    let mut srv: BTreeMap<String, (u16, String)> = BTreeMap::new();
    let mut txt: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    let mut a_recs: BTreeMap<String, Vec<Ipv4Addr>> = BTreeMap::new();
    let total = usize::from(ancount) + usize::from(nscount) + usize::from(arcount);

    for _ in 0..total {
        let Some(name) = read_name(pkt, &mut offset) else { break };
        if offset + 10 > pkt.len() {
            break;
        }
        let rtype = u16::from_be_bytes([pkt[offset], pkt[offset + 1]]);
        let ttl = u32::from_be_bytes([pkt[offset + 4], pkt[offset + 5], pkt[offset + 6], pkt[offset + 7]]);
        let rdlen = usize::from(u16::from_be_bytes([pkt[offset + 8], pkt[offset + 9]]));
        offset += 10;
        let rdata_start = offset;
        let Some(rdata) = pkt.get(offset..offset + rdlen) else { break };
        offset += rdlen;
        if ttl == 0 {
            continue; // Goodbye packet
        }
        let key_name = name.to_ascii_lowercase();
        match rtype {
            TYPE_SRV if rdata.len() >= 7 => {
                let port = u16::from_be_bytes([rdata[4], rdata[5]]);
                let mut target_off = rdata_start + 6;
                if let Some(target) = read_name(pkt, &mut target_off)
                    && port > 0
                {
                    srv.insert(key_name, (port, target.to_ascii_lowercase()));
                }
            }
            TYPE_TXT => {
                let mut fields = BTreeMap::new();
                let mut p = 0;
                while p < rdata.len() {
                    let len = usize::from(rdata[p]);
                    p += 1;
                    let Some(slice) = rdata.get(p..p + len) else { break };
                    p += len;
                    if let Ok(s) = std::str::from_utf8(slice)
                        && let Some((k, v)) = s.split_once('=')
                    {
                        fields.insert(k.to_string(), v.chars().filter(|c| !c.is_control()).collect());
                    }
                }
                txt.insert(key_name, fields);
            }
            TYPE_A if rdata.len() == 4 => {
                let ip = Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3]);
                a_recs.entry(key_name).or_default().push(ip);
            }
            _ => {}
        }
    }

    let mut out = Vec::new();
    for (instance, (port, target)) in srv {
        if !instance.ends_with(SERVICE_TYPE) {
            continue;
        }
        let Some(fields) = txt.get(&instance) else { continue };
        let Some(key) = fields.get("k").filter(|k| crate::identity::is_public_key(k)).cloned() else {
            continue;
        };
        let name = fields
            .get("n")
            .filter(|s| !s.is_empty())
            .cloned()
            .unwrap_or_else(|| instance.split('.').next().unwrap_or("goatty").to_string());
        let os = fields.get("os").cloned().unwrap_or_default();
        let goatty = fields.get("ver").cloned().unwrap_or_default();
        let pairing = fields.get("p").is_some_and(|v| v == "1" || v.eq_ignore_ascii_case("true"));
        let tailnet_dns = fields.get("ts").filter(|s| !s.is_empty()).cloned();
        // Prefer the source IP of the UDP reply (guaranteed reachable from us)
        // when it's a valid IPv4, falling back to the advertised A record.
        let addr = match src_ip {
            IpAddr::V4(ip) if !ip.is_unspecified() => ip.to_string(),
            _ => match a_recs.get(&target).and_then(|ips| ips.first()) {
                Some(ip) => ip.to_string(),
                None => continue,
            },
        };
        out.push(LanPeer { name, key, os, goatty, addr, port, pairing, tailnet_dns });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mdns_packet_encodes_and_decodes_cleanly() {
        let ad = LanAdvertisement {
            name: "workstation".into(),
            key: "ab".repeat(32),
            os: "linux".into(),
            goatty: "0.4.6".into(),
            port: 7422,
            pairing: true,
            tailnet_dns: Some("workstation.tail1.ts.net".into()),
            addrs: vec![Ipv4Addr::new(192, 168, 1, 42)],
        };
        let pkt = encode_response(&ad, RECORD_TTL);
        let peers = parse_response(&pkt, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)));
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].name, "workstation");
        assert_eq!(peers[0].key, ad.key);
        assert_eq!(peers[0].os, "linux");
        assert_eq!(peers[0].goatty, "0.4.6");
        assert_eq!(peers[0].addr, "192.168.1.42");
        assert_eq!(peers[0].port, 7422);
        assert!(peers[0].pairing);
        assert_eq!(peers[0].tailnet_dns.as_deref(), Some("workstation.tail1.ts.net"));

        // Goodbye packet (TTL=0) yields no peers.
        let bye = encode_response(&ad, 0);
        assert!(parse_response(&bye, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42))).is_empty());
    }

    #[test]
    fn advertiser_and_querier_round_trip_on_loopback() {
        let key_a = "11".repeat(32);
        let key_b = "22".repeat(32);
        let ad = LanAdvertisement {
            name: "devbox".into(),
            key: key_a.clone(),
            os: "linux".into(),
            goatty: "0.4.6".into(),
            port: 7422,
            pairing: false,
            tailnet_dns: None,
            addrs: vec![Ipv4Addr::LOCALHOST],
        };
        let (mut adv, addr) = Advertiser::start_unicast(SocketAddrV4::new(Ipv4Addr::LOCALHOST, 0), ad.clone()).unwrap();

        // Another client discovers devbox.
        let found = discover_lan_at(addr, Duration::from_millis(500), Some(&key_b));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].name, "devbox");
        assert_eq!(found[0].key, key_a);
        assert!(!found[0].pairing);

        // Self-filtering: a client with the same key ignores itself.
        let self_found = discover_lan_at(addr, Duration::from_millis(300), Some(&key_a));
        assert!(self_found.is_empty());

        // Updating pairing state is reflected immediately on the next query.
        adv.update(LanAdvertisement { pairing: true, ..ad });
        let found = discover_lan_at(addr, Duration::from_millis(500), Some(&key_b));
        assert_eq!(found.len(), 1);
        assert!(found[0].pairing);

        adv.stop();
        let after = discover_lan_at(addr, Duration::from_millis(250), Some(&key_b));
        assert!(after.is_empty());
    }
}
