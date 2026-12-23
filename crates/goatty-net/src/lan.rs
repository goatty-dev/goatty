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

use std::collections::{BTreeMap, BTreeSet};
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
/// How often the mDNS advertiser checks for added/changed LAN interfaces.
const IFACE_REFRESH_INTERVAL: Duration = Duration::from_secs(30);
/// Maximum distinct `(key, addr, port)` LAN candidates kept from one query.
const MAX_DISCOVERED_CANDIDATES: usize = 64;
/// Maximum candidate addresses kept for a single host public key.
const MAX_CANDIDATES_PER_KEY: usize = 4;
/// Maximum candidates accepted from a single source IP per query.
const MAX_CANDIDATES_PER_SOURCE: usize = 8;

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
    /// Deadline until which the pairing window stays open (evaluated live on
    /// every reply so `p=1` never lingers after the window expires).
    pub pairing_until: Option<Instant>,
    pub addrs: Vec<Ipv4Addr>,
}

impl LanAdvertisement {
    pub fn is_pairing(&self) -> bool {
        self.pairing_until.is_some_and(|t| Instant::now() < t)
    }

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
}

/// Active private local-network (LAN) IPv4 addresses of this machine suitable
/// for binding and mDNS advertisement.
///
/// * Only private RFC 1918 (`10/8`, `172.16/12`, `192.168/16`) and link-local
///   (`169.254/16`) addresses are ever returned — public internet IPs and
///   Tailscale CGNAT (`100.64/10`) are excluded.
/// * Virtual container/bridge/VPN interfaces (`docker*`, `br-*`, `veth*`,
///   `virbr*`, `podman*`, `tailscale*`, `wg*`, …) and interfaces without
///   `IFF_RUNNING` are excluded on Unix.
/// * The kernel's default-route source IPv4 is ranked first, followed by
///   RFC 1918 addresses, then link-local addresses.
pub fn local_ipv4_addrs() -> Vec<Ipv4Addr> {
    let primary = primary_route_ipv4().filter(|ip| is_private_lan_ipv4(*ip));
    let enumerated = enumerate_ipv4_addrs();
    // On platforms with interface enumeration (`getifaddrs`), use `primary`
    // ONLY to rank enumerated addresses so a full-tunnel VPN interface (`tun0`,
    // `wg0`) excluded by enumeration is never re-added.
    #[cfg(all(unix, not(target_os = "android")))]
    let include_primary = false;
    #[cfg(any(not(unix), target_os = "android"))]
    let include_primary = true;
    rank_lan_addrs(enumerated, primary, include_primary)
}

fn rank_lan_addrs(mut addrs: Vec<Ipv4Addr>, primary: Option<Ipv4Addr>, include_primary: bool) -> Vec<Ipv4Addr> {
    if include_primary
        && let Some(p) = primary
        && is_private_lan_ipv4(p)
        && !addrs.contains(&p)
    {
        addrs.push(p);
    }
    addrs.retain(|ip| is_private_lan_ipv4(*ip));
    addrs.sort_by_key(|ip| {
        let is_primary = primary == Some(*ip);
        (!is_primary, !is_rfc1918(*ip), ip.octets())
    });
    addrs.dedup();
    addrs
}

fn is_rfc1918(ip: Ipv4Addr) -> bool {
    let o = ip.octets();
    o[0] == 10 || (o[0] == 172 && (16..=31).contains(&o[1])) || (o[0] == 192 && o[1] == 168)
}

/// Whether `ip` is a private RFC 1918 or link-local IPv4 LAN address (never
/// public internet, loopback, multicast, broadcast, or Tailscale CGNAT).
pub fn is_private_lan_ipv4(ip: Ipv4Addr) -> bool {
    is_rfc1918(ip) || ip.is_link_local()
}

/// Whether `ip` is a private local-network address (RFC 1918 / IPv4 link-local,
/// or IPv6 ULA / link-local excluding Tailscale `fd7a:115c:a1e0::/48`).
pub fn is_private_lan_ip(ip: IpAddr) -> bool {
    match ip.to_canonical() {
        IpAddr::V4(v4) => is_private_lan_ipv4(v4),
        IpAddr::V6(v6) => {
            if crate::tailscale::is_tailnet_v6(&v6) {
                return false;
            }
            let s0 = v6.segments()[0];
            (s0 & 0xfe00) == 0xfc00 || (s0 & 0xffc0) == 0xfe80
        }
    }
}

/// Whether `name` is a virtual container/bridge/VM/tunnel interface whose IP
/// shouldn't be advertised or bound as the host's LAN address.
#[cfg_attr(not(all(unix, not(target_os = "android"))), allow(dead_code))]
fn is_virtual_iface(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    const PREFIXES: &[&str] = &[
        "lo",
        "docker",
        "br-",
        "veth",
        "virbr",
        "cni",
        "flannel",
        "calico",
        "kube",
        "podman",
        "tailscale",
        "utun",
        "wg",
        "zt",
        "tun",
        "tap",
        "vmnet",
        "vboxnet",
        "lxc",
        "lxd",
        "incus",
        "dummy",
    ];
    PREFIXES.iter().any(|p| lower.starts_with(p))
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
        let active = (flags & libc::IFF_UP) != 0
            && (flags & libc::IFF_RUNNING) != 0
            && (flags & libc::IFF_LOOPBACK) == 0
            && (flags & libc::IFF_POINTOPOINT) == 0;
        let virtual_if = if !ifa.ifa_name.is_null() {
            // SAFETY: `ifa_name` is a NUL-terminated C string when non-null.
            unsafe { std::ffi::CStr::from_ptr(ifa.ifa_name) }.to_str().is_ok_and(is_virtual_iface)
        } else {
            false
        };
        if active && !virtual_if && !ifa.ifa_addr.is_null() {
            // SAFETY: `ifa_addr` is a non-null `sockaddr` belonging to this node.
            let family = i32::from(unsafe { (*ifa.ifa_addr).sa_family });
            if family == libc::AF_INET {
                // SAFETY: `sa_family == AF_INET`, so `ifa_addr` points to a `sockaddr_in`.
                let sin = unsafe { &*(ifa.ifa_addr.cast::<libc::sockaddr_in>()) };
                let ip = Ipv4Addr::from(u32::from_be(sin.sin_addr.s_addr));
                if is_private_lan_ipv4(ip) {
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
    primary_route_ipv4().filter(|ip| is_private_lan_ipv4(*ip)).into_iter().collect()
}

/// Select the outbound IPv4 multicast interface (`IP_MULTICAST_IF`) on `sock`.
fn set_multicast_if_v4(sock: &UdpSocket, iface: Ipv4Addr) {
    #[cfg(unix)]
    {
        use std::os::fd::AsRawFd;
        let addr = libc::in_addr { s_addr: u32::from_ne_bytes(iface.octets()) };
        // SAFETY: `sock` owns a valid IPv4 UDP fd and `addr` is a valid `in_addr`.
        unsafe {
            let _ = libc::setsockopt(
                sock.as_raw_fd(),
                libc::IPPROTO_IP,
                libc::IP_MULTICAST_IF,
                (&raw const addr).cast(),
                std::mem::size_of::<libc::in_addr>() as libc::socklen_t,
            );
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::Networking::WinSock::{IN_ADDR, IN_ADDR_0, IP_MULTICAST_IF, IPPROTO_IP, setsockopt};
        let addr = IN_ADDR { S_un: IN_ADDR_0 { S_addr: u32::from_ne_bytes(iface.octets()) } };
        // SAFETY: `sock` owns a valid IPv4 UDP socket and `addr` is a valid `IN_ADDR`.
        unsafe {
            let _ = setsockopt(
                sock.as_raw_socket() as _,
                IPPROTO_IP,
                IP_MULTICAST_IF,
                (&raw const addr).cast(),
                std::mem::size_of::<IN_ADDR>() as i32,
            );
        }
    }
    #[cfg(not(any(unix, windows)))]
    let _ = (sock, iface);
}

/// Send a multicast datagram on every active local LAN interface (falling back
/// to the OS default interface when none are enumerated).
fn send_multicast_all(sock: &UdpSocket, pkt: &[u8], target: SocketAddrV4, ifaces: &[Ipv4Addr]) {
    if !target.ip().is_multicast() || ifaces.is_empty() {
        let _ = sock.send_to(pkt, target);
        return;
    }
    for &iface in ifaces {
        set_multicast_if_v4(sock, iface);
        let _ = sock.send_to(pkt, target);
    }
    set_multicast_if_v4(sock, Ipv4Addr::UNSPECIFIED);
}

/// Bind a UDP socket on `addr` with `SO_REUSEADDR` (and `SO_REUSEPORT` on Unix)
/// so multiple mDNS responders can share port 5353 cleanly.
fn bind_reusable_udp(addr: SocketAddrV4) -> io::Result<UdpSocket> {
    #[cfg(unix)]
    {
        use std::os::fd::FromRawFd;
        #[cfg(any(
            target_os = "linux",
            target_os = "android",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        ))]
        // SAFETY: creating a standard IPv4 datagram socket with SOCK_CLOEXEC.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM | libc::SOCK_CLOEXEC, 0) };
        #[cfg(not(any(
            target_os = "linux",
            target_os = "android",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        )))]
        // SAFETY: creating a standard IPv4 datagram socket; FD_CLOEXEC set right below.
        let fd = unsafe { libc::socket(libc::AF_INET, libc::SOCK_DGRAM, 0) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        // SAFETY: wrap `fd` immediately so any error closes it.
        let sock = unsafe { UdpSocket::from_raw_fd(fd) };
        #[cfg(not(any(
            target_os = "linux",
            target_os = "android",
            target_os = "freebsd",
            target_os = "openbsd",
            target_os = "netbsd",
            target_os = "dragonfly"
        )))]
        // SAFETY: `fd` is a valid open socket owned by `sock`.
        unsafe {
            let _ = libc::fcntl(fd, libc::F_SETFD, libc::FD_CLOEXEC);
        }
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
        let joined_ifaces: BTreeSet<Ipv4Addr> = ad.addrs.iter().copied().collect();
        let ad = Arc::new(Mutex::new(ad));
        let rx_sock = socket.try_clone()?;
        let stop_flag = stop.clone();
        let ad_ref = ad.clone();
        let thread = std::thread::Builder::new().name("mdns-advertiser".into()).spawn(move || {
            let mut joined = joined_ifaces;
            let mut last_refresh = Instant::now();
            // Send an initial unsolicited announcement (RFC 6762 §8.3).
            if target.ip().is_multicast() {
                let snap = ad_ref.lock().clone();
                let pkt = encode_response(&snap, RECORD_TTL, 0, true, None);
                send_multicast_all(&rx_sock, &pkt, target, &snap.addrs);
            }
            let mut buf = [0u8; 4096];
            while !stop_flag.load(Ordering::Relaxed) {
                // Periodically ensure multicast membership on every bound address
                // (Host::check reconciles TCP listeners and updates `ad.addrs`).
                if target.ip().is_multicast() && last_refresh.elapsed() >= IFACE_REFRESH_INTERVAL {
                    last_refresh = Instant::now();
                    let snap = ad_ref.lock().clone();
                    let mut changed = false;
                    for &iface in &snap.addrs {
                        if joined.insert(iface) {
                            let _ = rx_sock.join_multicast_v4(&MDNS_ADDR, &iface);
                            changed = true;
                        }
                    }
                    if changed {
                        let pkt = encode_response(&snap, RECORD_TTL, 0, true, None);
                        send_multicast_all(&rx_sock, &pkt, target, &snap.addrs);
                    }
                }
                match rx_sock.recv_from(&mut buf) {
                    Ok((n, src)) => {
                        // Reject off-link/public sources to prevent info leaks and reflection.
                        if target.ip().is_multicast() && !is_private_lan_ip(src.ip()) && !src.ip().is_loopback() {
                            continue;
                        }
                        let ad_snap = ad_ref.lock().clone();
                        if let Some(matched) = match_query(&buf[..n], &ad_snap) {
                            let legacy_unicast = src.port() != MDNS_PORT;
                            let send_unicast = matched.unicast || legacy_unicast || !target.ip().is_multicast();
                            let reply_id = if legacy_unicast { matched.txid } else { 0 };
                            let cache_flush = !send_unicast;
                            let question = legacy_unicast.then_some((matched.qname.as_str(), matched.qtype, matched.qclass));
                            let pkt = if matched.service_enum {
                                encode_service_enum_response(&ad_snap, RECORD_TTL, reply_id, question)
                            } else {
                                encode_response(&ad_snap, RECORD_TTL, reply_id, cache_flush, question)
                            };
                            if send_unicast {
                                let _ = rx_sock.send_to(&pkt, src);
                            } else {
                                send_multicast_all(&rx_sock, &pkt, target, &ad_snap.addrs);
                            }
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
        let pkt = encode_response(&ad, RECORD_TTL, 0, true, None);
        let addrs = ad.addrs.clone();
        *self.ad.lock() = ad;
        if self.target.ip().is_multicast() {
            send_multicast_all(&self.socket, &pkt, self.target, &addrs);
        }
    }

    /// Stop advertising and send an mDNS goodbye packet (`TTL=0`).
    pub fn stop(&mut self) {
        if self.stop.swap(true, Ordering::SeqCst) {
            return;
        }
        if self.target.ip().is_multicast() {
            let snap = self.ad.lock().clone();
            let pkt = encode_response(&snap, 0, 0, true, None);
            send_multicast_all(&self.socket, &pkt, self.target, &snap.addrs);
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
/// [`discover_lan`] and by isolated loopback tests). Keeps multiple candidate
/// addresses per key (bounded) so a spoofer cannot overwrite a real host.
pub fn discover_lan_at(target: SocketAddrV4, timeout: Duration, my_key: Option<&str>) -> Vec<LanPeer> {
    let Ok(sock) = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)) else {
        return Vec::new();
    };
    let _ = sock.set_multicast_ttl_v4(255);
    let _ = sock.set_multicast_loop_v4(true);
    let ifaces = if target.ip().is_multicast() { local_ipv4_addrs() } else { Vec::new() };
    let query = encode_query(SERVICE_TYPE, TYPE_PTR, true);
    send_multicast_all(&sock, &query, target, &ifaces);
    let start = Instant::now();
    let deadline = start + timeout;
    let mut resent = false;
    let mut seen: BTreeMap<(String, String, u16), LanPeer> = BTreeMap::new();
    let mut per_key: BTreeMap<String, usize> = BTreeMap::new();
    let mut per_source: BTreeMap<IpAddr, usize> = BTreeMap::new();
    let mut buf = [0u8; 4096];
    loop {
        let now = Instant::now();
        if now >= deadline || seen.len() >= MAX_DISCOVERED_CANDIDATES {
            break;
        }
        // Re-send once after 350ms to tolerate a dropped UDP multicast packet on Wi-Fi.
        if !resent && now.duration_since(start) >= Duration::from_millis(350) {
            resent = true;
            send_multicast_all(&sock, &query, target, &ifaces);
        }
        let wait = (deadline - now).min(Duration::from_millis(100));
        let _ = sock.set_read_timeout(Some(wait));
        match sock.recv_from(&mut buf) {
            Ok((n, src)) => {
                if target.ip().is_multicast() && !is_private_lan_ip(src.ip()) && !src.ip().is_loopback() {
                    continue;
                }
                for peer in parse_response(&buf[..n], src.ip()) {
                    if my_key.is_some_and(|k| !k.is_empty() && k == peer.key) {
                        continue;
                    }
                    let id = (peer.key.clone(), peer.addr.clone(), peer.port);
                    if let Some(existing) = seen.get_mut(&id) {
                        *existing = peer;
                        continue;
                    }
                    if seen.len() >= MAX_DISCOVERED_CANDIDATES {
                        break;
                    }
                    let src_count = per_source.entry(src.ip()).or_insert(0);
                    if *src_count >= MAX_CANDIDATES_PER_SOURCE {
                        continue;
                    }
                    let key_count = per_key.entry(peer.key.clone()).or_insert(0);
                    if *key_count >= MAX_CANDIDATES_PER_KEY {
                        continue;
                    }
                    *src_count += 1;
                    *key_count += 1;
                    seen.insert(id, peer);
                }
            }
            Err(e) if matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut | io::ErrorKind::Interrupted) => {}
            Err(_) => break,
        }
    }
    let mut peers: Vec<LanPeer> = seen.into_values().collect();
    peers.sort_by_key(|p| (p.name.to_lowercase(), p.addr.clone(), p.port));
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

fn encode_service_enum_response(ad: &LanAdvertisement, ttl: u32, txid: u16, question: Option<(&str, u16, u16)>) -> Vec<u8> {
    let mut buf = Vec::with_capacity(128);
    let qdcount = u16::from(question.is_some());
    // Header: ID=txid, QR=1, AA=1 (0x8400), QDCOUNT=0|1, ANCOUNT=1
    buf.extend_from_slice(&txid.to_be_bytes());
    buf.extend_from_slice(&[0x84, 0x00]);
    buf.extend_from_slice(&qdcount.to_be_bytes());
    buf.extend_from_slice(&[0, 1, 0, 0, 0, 0]);
    if let Some((qname, qtype, qclass)) = question {
        write_name(&mut buf, qname);
        buf.extend_from_slice(&qtype.to_be_bytes());
        buf.extend_from_slice(&qclass.to_be_bytes());
    }
    let mut rdata = Vec::new();
    write_name(&mut rdata, SERVICE_TYPE);
    write_rr(&mut buf, DNS_SD_SERVICES, TYPE_PTR, CLASS_IN, ttl, &rdata);
    let _ = ad;
    buf
}

pub(crate) fn encode_response(
    ad: &LanAdvertisement,
    ttl: u32,
    txid: u16,
    cache_flush: bool,
    question: Option<(&str, u16, u16)>,
) -> Vec<u8> {
    let instance = ad.instance_name();
    let host = ad.host_fqdn();
    let a_count = ad.addrs.len().min(8);
    let qdcount = u16::from(question.is_some());
    let ancount = 1u16; // PTR
    let arcount = (2 + a_count) as u16; // SRV + TXT + A records
    let rr_class = if cache_flush { CLASS_IN_FLUSH } else { CLASS_IN };
    let mut buf = Vec::with_capacity(512);
    // Header: ID=txid, QR=1 | AA=1 (0x8400), QD=0|1, AN=1, NS=0, AR=2+a_count
    buf.extend_from_slice(&txid.to_be_bytes());
    buf.extend_from_slice(&[0x84, 0x00]);
    buf.extend_from_slice(&qdcount.to_be_bytes());
    buf.extend_from_slice(&ancount.to_be_bytes());
    buf.extend_from_slice(&[0, 0]);
    buf.extend_from_slice(&arcount.to_be_bytes());

    if let Some((qname, qtype, qclass)) = question {
        write_name(&mut buf, qname);
        buf.extend_from_slice(&qtype.to_be_bytes());
        buf.extend_from_slice(&qclass.to_be_bytes());
    }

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
    write_rr(&mut buf, &instance, TYPE_SRV, rr_class, ttl, &srv_data);

    // TXT: minimal key=value pairs (omit tailnet DNS to avoid leaking it on LAN)
    let mut txt_data = Vec::new();
    let pairs = [
        format!("v={}", crate::gateway::VERSION),
        format!("k={}", ad.key),
        format!("n={}", ad.name),
        format!("os={}", ad.os),
        format!("ver={}", ad.goatty),
        format!("p={}", if ad.is_pairing() { "1" } else { "0" }),
    ];
    for entry in &pairs {
        push_txt_entry(&mut txt_data, entry);
    }
    write_rr(&mut buf, &instance, TYPE_TXT, rr_class, ttl, &txt_data);

    // A records
    for ip in ad.addrs.iter().take(8) {
        write_rr(&mut buf, &host, TYPE_A, rr_class, ttl, &ip.octets());
    }
    buf
}

fn push_txt_entry(buf: &mut Vec<u8>, entry: &str) {
    let bytes = entry.as_bytes();
    let len = bytes.len().min(255);
    buf.push(len as u8);
    buf.extend_from_slice(&bytes[..len]);
}

struct MatchedQuery {
    service_enum: bool,
    unicast: bool,
    txid: u16,
    qname: String,
    qtype: u16,
    qclass: u16,
}

/// Check if an incoming mDNS packet is a query asking for our service.
fn match_query(pkt: &[u8], ad: &LanAdvertisement) -> Option<MatchedQuery> {
    if pkt.len() < 12 {
        return None;
    }
    let txid = u16::from_be_bytes([pkt[0], pkt[1]]);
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
            return Some(MatchedQuery { service_enum: false, unicast, txid, qname: name, qtype, qclass });
        }
        if name.eq_ignore_ascii_case(&instance) && matches!(qtype, TYPE_SRV | TYPE_TXT | TYPE_ANY) {
            return Some(MatchedQuery { service_enum: false, unicast, txid, qname: name, qtype, qclass });
        }
        if name.eq_ignore_ascii_case(&host) && matches!(qtype, TYPE_A | TYPE_ANY) {
            return Some(MatchedQuery { service_enum: false, unicast, txid, qname: name, qtype, qclass });
        }
        if name.eq_ignore_ascii_case(DNS_SD_SERVICES) && matches!(qtype, TYPE_PTR | TYPE_ANY) {
            return Some(MatchedQuery { service_enum: true, unicast, txid, qname: name, qtype, qclass });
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
        // Prefer the source IP of the UDP reply (guaranteed reachable from us)
        // when it's a valid IPv4, falling back to the advertised A record.
        let addr = match src_ip {
            IpAddr::V4(ip) if !ip.is_unspecified() => ip.to_string(),
            _ => match a_recs.get(&target).and_then(|ips| ips.first()) {
                Some(ip) => ip.to_string(),
                None => continue,
            },
        };
        out.push(LanPeer { name, key, os, goatty, addr, port, pairing });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rank_and_filter_lan_addrs_prefers_default_route_and_rejects_public_and_virtual() {
        let ranked = rank_lan_addrs(
            vec![
                Ipv4Addr::new(10, 250, 20, 1),   // container bridge / RFC 1918
                Ipv4Addr::new(203, 0, 113, 5),   // public internet -> rejected
                Ipv4Addr::new(100, 76, 72, 80),  // Tailscale CGNAT -> rejected
                Ipv4Addr::new(169, 254, 1, 2),   // link-local
                Ipv4Addr::new(192, 168, 2, 100), // real LAN (default route)
            ],
            Some(Ipv4Addr::new(192, 168, 2, 100)),
            false,
        );
        assert_eq!(ranked, vec![Ipv4Addr::new(192, 168, 2, 100), Ipv4Addr::new(10, 250, 20, 1), Ipv4Addr::new(169, 254, 1, 2)]);
        // Excluded VPN default-route IP must not be re-added when `include_primary = false`.
        let no_vpn_readd = rank_lan_addrs(vec![Ipv4Addr::new(192, 168, 2, 100)], Some(Ipv4Addr::new(10, 8, 0, 2)), false);
        assert_eq!(no_vpn_readd, vec![Ipv4Addr::new(192, 168, 2, 100)]);
        assert!(is_virtual_iface("docker0"));
        assert!(is_virtual_iface("br-abc123"));
        assert!(is_virtual_iface("veth1234"));
        assert!(is_virtual_iface("tailscale0"));
        assert!(!is_virtual_iface("eth0"));
        assert!(!is_virtual_iface("wlan0"));
        assert!(!is_virtual_iface("en0"));
        assert!(!is_private_lan_ipv4(Ipv4Addr::new(8, 8, 8, 8)));
        assert!(!is_private_lan_ipv4(Ipv4Addr::new(100, 64, 0, 1)));
        assert!(!is_private_lan_ipv4(Ipv4Addr::LOCALHOST));
        assert!(is_private_lan_ipv4(Ipv4Addr::new(192, 168, 1, 10)));
    }

    #[test]
    fn mdns_packet_encodes_and_decodes_cleanly() {
        let ad = LanAdvertisement {
            name: "workstation".into(),
            key: "ab".repeat(32),
            os: "linux".into(),
            goatty: "0.4.6".into(),
            port: 7422,
            pairing_until: Some(Instant::now() + Duration::from_secs(60)),
            addrs: vec![Ipv4Addr::new(192, 168, 1, 42)],
        };
        let mut query = encode_query(SERVICE_TYPE, TYPE_PTR, true);
        query[0..2].copy_from_slice(&0x1234u16.to_be_bytes());
        let matched = match_query(&query, &ad).expect("matches PTR query with QU_BIT");
        assert_eq!(matched.qclass, CLASS_IN | QU_BIT, "preserves received QCLASS including QU_BIT");
        let pkt = encode_response(&ad, RECORD_TTL, matched.txid, false, Some((&matched.qname, matched.qtype, matched.qclass)));
        assert_eq!(&pkt[0..2], &[0x12, 0x34], "legacy-unicast replies echo query txid");
        assert_eq!(&pkt[4..6], &[0, 1], "legacy-unicast replies repeat the question (QDCOUNT=1)");
        let mut q_off = 12;
        assert_eq!(read_name(&pkt, &mut q_off).as_deref(), Some(SERVICE_TYPE));
        assert_eq!(u16::from_be_bytes([pkt[q_off], pkt[q_off + 1]]), TYPE_PTR);
        assert_eq!(u16::from_be_bytes([pkt[q_off + 2], pkt[q_off + 3]]), CLASS_IN | QU_BIT);
        let peers = parse_response(&pkt, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)));
        assert_eq!(peers.len(), 1);
        assert_eq!(peers[0].name, "workstation");
        assert_eq!(peers[0].key, ad.key);
        assert_eq!(peers[0].os, "linux");
        assert_eq!(peers[0].goatty, "0.4.6");
        assert_eq!(peers[0].addr, "192.168.1.42");
        assert_eq!(peers[0].port, 7422);
        assert!(peers[0].pairing);

        // Expired pairing window automatically reports p=0 without needing an update.
        let expired = LanAdvertisement { pairing_until: Some(Instant::now() - Duration::from_secs(1)), ..ad.clone() };
        let exp_pkt = encode_response(&expired, RECORD_TTL, 0, true, None);
        let exp_peers = parse_response(&exp_pkt, IpAddr::V4(Ipv4Addr::new(192, 168, 1, 42)));
        assert!(!exp_peers[0].pairing);

        // Goodbye packet (TTL=0) yields no peers.
        let bye = encode_response(&ad, 0, 0, true, None);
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
            pairing_until: None,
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
        adv.update(LanAdvertisement { pairing_until: Some(Instant::now() + Duration::from_secs(60)), ..ad });
        let found = discover_lan_at(addr, Duration::from_millis(500), Some(&key_b));
        assert_eq!(found.len(), 1);
        assert!(found[0].pairing);

        adv.stop();
        let after = discover_lan_at(addr, Duration::from_millis(250), Some(&key_b));
        assert!(after.is_empty());
    }
}
