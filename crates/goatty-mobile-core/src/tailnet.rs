//! goattyd without SSH: over Tailscale and in the same network. Pairing,
//! connecting, and what a host says about who may open it.
//!
//! Over Tailscale, an older goatty's gateway checks keys but doesn't encrypt,
//! because the tunnel does. So nothing here speaks to a tailnet address
//! outside of the tunnel: the address alone proves nothing, since cellular
//! networks use `100.64.0.0/10` for themselves. The platform finds the VPN's
//! network and whether its routes lead to the host ([`TailnetWay`]), the
//! socket is bound to it, and the finished connection has to come from a
//! tailnet address.
//!
//! In the same network, goatty always encrypts with keys that only the paired
//! host can agree on. Whoever answers at a private address, a stranger in a
//! café with the same one for example, gets nowhere.

use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use goatty_client::tailnet::embedded;
use goatty_client::{Connection, TailnetDialer, VersionMismatch};
use goatty_net::api;
use goatty_net::gateway::{GatewayError, Refusal};
use goatty_net::identity::Identity;
use goatty_net::lan::is_private_lan_ip;
use goatty_net::link::DialTarget;
use goatty_net::pairing::{KnownHost, PairToken, lan_host_id, looks_like_short_code, normalize_short_code, spaced};
use goatty_net::ssh_code::SshCode;
use goatty_net::tailscale::{State, is_tailnet_ip};
use parking_lot::Mutex;

use crate::conn::FailureKind;
use crate::hosts::{Address, Host, SSH_PORT, TailnetPeer, Way};
use crate::network::Network;
use crate::platform::Platform;
use crate::{App, CoreError, Ctx};

/// The device key's name in the vault.
const DEVICE_KEY: &str = "tailnet-device";

/// Whether, and how, a tailnet address is reached through the tunnel.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum TailnetWay {
    /// No VPN with a tailnet address is on.
    Off,
    /// One is on, but its routes don't lead to this address.
    Elsewhere,
    /// Bind the socket to this network. 0: the system's routes lead there
    /// already (not on Android).
    Through { network: u64 },
}

/// Why there's no connection through the tunnel.
#[derive(Debug, Clone, thiserror::Error)]
pub(crate) enum DialError {
    #[error("Tailscale is off on this phone.")]
    Off,
    #[error("Tailscale is on, but it doesn't lead to this host. Is the phone in the same tailnet?")]
    Elsewhere,
    #[error("Tailscale doesn't know {0}.")]
    Unknown(String),
    #[error("{0} doesn't answer. Is it on, and is goatty available there?")]
    NoAnswer(String),
    #[error("This phone isn't in the host's network. Is it in the same Wi-Fi?")]
    OtherNetwork,
    #[error("Something else answers at the host's address. Is the phone in the same Wi-Fi as the host?")]
    SomeoneElse,
    /// The system says there's no way, though it's the same network: the host
    /// is gone, or iOS doesn't let the app in. It looks the same.
    #[error("{0} isn't reached in this network. Is it on, and is Local Network on for goatty in the phone's settings?")]
    NoWay(String),
    /// Neither over Tailscale nor in the host's own network.
    #[error("{tunnel} {}", .near.as_well())]
    Both { tunnel: Box<DialError>, near: Box<DialError> },
}

/// The ways that were tried one after the other for one connection.
#[derive(Default)]
struct Round {
    /// Why it wasn't the tunnel.
    tunnel: Option<DialError>,
    /// The last one was in the same network.
    lan: bool,
}

type NowAt = Box<dyn Fn() -> Option<(String, u16)> + Send + Sync>;

/// Opens connections: to addresses of a tailnet through the tunnel, and only
/// there, and to private ones in the network they belong to.
pub(crate) struct Dialer {
    platform: Arc<dyn Platform>,
    /// Asks for the address the host has in its network by now.
    address: Option<NowAt>,
    round: Mutex<Round>,
    /// Wait for the phone to have one, until nobody wants it anymore.
    network: Option<Arc<Network>>,
    over: AtomicBool,
    /// Why the last try failed; the connection retries by itself and doesn't
    /// say.
    trouble: Mutex<Option<DialError>>,
    /// When a connection last reached the host.
    reached: Mutex<Option<Instant>>,
    /// The host doesn't want this phone, or isn't the one it was.
    refused: Mutex<Option<(String, FailureKind)>>,
}

impl DialError {
    /// Turning Tailscale on fixes it.
    pub fn is_off(&self) -> bool {
        match self {
            DialError::Off => true,
            DialError::Both { tunnel, .. } => tunnel.is_off(),
            _ => false,
        }
    }

    /// Why it wasn't the host's own network, said after what's wrong with
    /// Tailscale.
    fn as_well(&self) -> String {
        match self {
            DialError::OtherNetwork => "The phone isn't in the host's own network either.".into(),
            DialError::NoAnswer(at) => format!("In this network, {at} doesn't answer either."),
            DialError::SomeoneElse => "In this network, something else answers at the host's address.".into(),
            other => other.to_string(),
        }
    }

    /// Both ways were tried. `tunnel`: what was wrong with Tailscale, if it was
    /// tried at all.
    fn and(tunnel: Option<Self>, near: Self) -> Self {
        match tunnel {
            Some(tunnel) => DialError::Both { tunnel: tunnel.into(), near: near.into() },
            None => near,
        }
    }
}

/// What a connection that failed in the same network says about `address`.
/// iOS turns connections down at once until the user lets the app into the
/// local network, as if nothing led there.
fn near_trouble(e: &anyhow::Error, address: String, ios: bool) -> DialError {
    let kind = e.downcast_ref::<std::io::Error>().map(std::io::Error::kind);
    match kind {
        Some(std::io::ErrorKind::HostUnreachable) if ios => DialError::NoWay(address),
        _ => DialError::NoAnswer(address),
    }
}

/// goatty-client tries again at least this often while it tries.
const QUIET: Duration = Duration::from_secs(8);

impl std::fmt::Debug for Dialer {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Dialer")
    }
}

impl Dialer {
    pub fn new(ctx: &Ctx) -> Arc<Self> {
        Arc::new(Self::with(ctx, None))
    }

    /// For a connection to the saved `host` that's meant to last.
    pub fn lasting(ctx: &Arc<Ctx>, host: &str) -> Arc<Self> {
        let mut d = Self::with(ctx, Some(ctx.network.clone()));
        let (ctx, host) = (ctx.clone(), host.to_string());
        d.address = Some(Box::new(move || {
            let hosts = ctx.hosts.lock();
            let peer = hosts.get(&host)?.tailnet.as_ref()?;
            peer.on_lan().then(|| (peer.lan.clone(), peer.lan_port))
        }));
        Arc::new(d)
    }

    fn with(ctx: &Ctx, network: Option<Arc<Network>>) -> Self {
        Self {
            platform: ctx.platform.clone(),
            address: None,
            round: Mutex::default(),
            network,
            over: AtomicBool::new(false),
            trouble: Mutex::default(),
            reached: Mutex::default(),
            refused: Mutex::default(),
        }
    }

    /// The user disconnected: don't wait for a network.
    pub fn end(&self) {
        self.over.store(true, Ordering::Release);
    }

    pub fn trouble(&self) -> Option<DialError> {
        self.trouble.lock().clone()
    }

    /// When it last got through to the host.
    pub fn reached(&self) -> Option<Instant> {
        *self.reached.lock()
    }

    pub fn refused(&self) -> Option<(String, FailureKind)> {
        self.refused.lock().clone()
    }

    pub fn refuse(&self, why: String, kind: FailureKind) {
        *self.refused.lock() = Some((why, kind));
    }

    pub fn try_again(&self) {
        *self.refused.lock() = None;
        *self.reached.lock() = None;
    }

    /// The host was reached, yet nothing came of it, and nobody tried again:
    /// it refused. `up`: when the link last was. True once.
    pub fn went_quiet(&self, up: Instant) -> bool {
        let mut reached = self.reached.lock();
        let quiet = self.trouble.lock().is_none() && reached.is_some_and(|t| t.max(up).elapsed() > QUIET);
        if quiet {
            *reached = None;
        }
        quiet
    }

    /// The last connection was made in the same network, not over Tailscale.
    pub fn is_near(&self) -> bool {
        self.round.lock().lan
    }

    /// What to say about a connection that failed.
    pub fn explain(&self, e: &anyhow::Error) -> Option<(String, FailureKind)> {
        let round = self.round.lock();
        let stranger = || {
            let other = e.chain().find_map(|c| c.downcast_ref::<GatewayError>());
            matches!(other, Some(GatewayError::HostKeyChanged { .. } | GatewayError::NotGoatty))
        };
        // Private addresses are the same everywhere: it says nothing about
        // the host.
        if round.lan && stranger() {
            let why = DialError::and(round.tunnel.clone(), DialError::SomeoneElse);
            *self.trouble.lock() = Some(why.clone());
            return explain(&why.into());
        }
        explain(e)
    }

    fn connect_near(&self, target: &DialTarget, timeout: Duration) -> Result<TcpStream, DialError> {
        let (address, port) = self.address.as_ref().and_then(|a| a()).unwrap_or_else(|| (target.addr.clone(), target.port));
        let Some(ip) = address.parse::<IpAddr>().ok().filter(|ip| is_private_lan_ip(*ip)) else { return Err(DialError::OtherNetwork) };
        let network = self.platform.lan_way(address.clone()).ok_or(DialError::OtherNetwork)?;
        near(network, SocketAddr::new(ip, port), timeout.min(NEAR)).map_err(|e| {
            log::info!("{ip}: {e:#}");
            near_trouble(&e, address, cfg!(target_os = "ios"))
        })
    }

    fn connect(&self, target: &DialTarget, timeout: Duration) -> Result<TcpStream, DialError> {
        let name = target.host_id().to_string();
        let mut ips = target.ips();
        if ips.is_empty() {
            // Only Tailscale's own DNS knows the name. While it's off, others
            // would hear of it.
            if way_to_any(&*self.platform) == TailnetWay::Off {
                return Err(DialError::Off);
            }
            ips = (target.dns.as_str(), target.port).to_socket_addrs().map(|a| a.map(|a| a.ip()).collect()).unwrap_or_default();
            ips.retain(is_tailnet_ip);
            if ips.is_empty() {
                return Err(DialError::Unknown(name));
            }
        }
        // No carrier uses Tailscale's IPv6 range for itself.
        ips.sort_by_key(|ip| !ip.is_ipv6());
        let mut why = DialError::Unknown(name.clone());
        for ip in ips {
            if !is_tailnet_ip(&ip) {
                log::warn!("{ip} isn't a tailnet address");
                continue;
            }
            why = match self.platform.tailnet_way(ip.to_string()) {
                TailnetWay::Off => return Err(DialError::Off),
                TailnetWay::Elsewhere => DialError::Elsewhere,
                TailnetWay::Through { network } => match through(network, SocketAddr::new(ip, target.port), timeout) {
                    Ok(stream) => return Ok(stream),
                    Err(e) => {
                        log::info!("{ip}: {e:#}");
                        DialError::NoAnswer(name.clone())
                    }
                },
            };
        }
        Err(why)
    }
}

impl TailnetDialer for Dialer {
    fn dial(&self, target: &DialTarget, timeout: Duration) -> Result<TcpStream> {
        if let Some(network) = &self.network {
            network.wait(|| self.over.load(Ordering::Acquire));
            anyhow::ensure!(!self.over.load(Ordering::Acquire), "disconnected");
        }
        let near = is_near(target);
        let r = if near { self.connect_near(target, timeout) } else { self.connect(target, timeout) };
        // Tailscale comes first. What was wrong with it is said too: either
        // way would do.
        let r = {
            let mut round = self.round.lock();
            if !near {
                round.tunnel = r.as_ref().err().cloned();
            }
            round.lan = near;
            r.map_err(|e| DialError::and(round.tunnel.clone().filter(|_| near), e))
        };
        *self.trouble.lock() = r.as_ref().err().cloned();
        *self.reached.lock() = r.is_ok().then(Instant::now);
        Ok(r?)
    }
}

/// A connection to the SSH server of a paired computer, the way goattyd there
/// is reached. Blocks.
pub(crate) fn dial_ssh(ctx: &Ctx, peer: &TailnetPeer) -> Option<TcpStream> {
    let dialer = Dialer::new(ctx);
    let tailnet = DialTarget { dns: peer.dns.clone(), addr: peer.address.clone(), addr6: peer.address6.clone(), port: SSH_PORT };
    let lan = DialTarget { dns: String::new(), addr: peer.lan.clone(), addr6: String::new(), port: SSH_PORT };
    let ways = [(peer.on_tailnet() && !peer.dns.starts_with("lan:"), tailnet), (peer.on_lan(), lan)];
    ways.into_iter().filter(|(there, _)| *there).find_map(|(_, to)| dialer.dial(&to, NEAR).ok())
}

/// In a network nearby everything answers at once.
const NEAR: Duration = Duration::from_secs(4);

/// It's an address of a network at home, not one of a tailnet.
fn is_near(target: &DialTarget) -> bool {
    target.dns.is_empty() && target.addr.parse().is_ok_and(is_private_lan_ip)
}

fn way_to_any(platform: &dyn Platform) -> TailnetWay {
    let any = goatty_net::tailscale::TAILNET_V6_PREFIX | 1;
    platform.tailnet_way(IpAddr::from(any.to_be_bytes()).to_string())
}

pub(crate) fn is_off(ctx: &Ctx) -> bool {
    way_to_any(&*ctx.platform) == TailnetWay::Off
}

/// Only Tailscale leads to `address`, as far as its look tells.
pub(crate) fn is_tailnet_name(address: &str) -> bool {
    match address.parse::<IpAddr>() {
        Ok(ip) => is_tailnet_ip(&ip),
        Err(_) => address.trim_end_matches('.').to_lowercase().ends_with(".ts.net"),
    }
}

/// Connect to `to`, which `network` leads to directly.
fn near(network: u64, to: SocketAddr, timeout: Duration) -> Result<TcpStream> {
    let new = || socket2::Socket::new(socket2::Domain::for_address(to), socket2::Type::STREAM, Some(socket2::Protocol::TCP));
    let mut socket = new()?;
    // A VPN may forbid to go around it. Then the system still knows the way,
    // unless everything has to go through the VPN.
    if network != 0
        && let Err(e) = bind(&socket, network, &to)
    {
        log::info!("{e:#}");
        socket = new()?;
    }
    socket.connect_timeout(&to.into(), timeout)?;
    Ok(socket.into())
}

/// Connect to `to` over `network`, the tunnel.
fn through(network: u64, to: SocketAddr, timeout: Duration) -> Result<TcpStream> {
    let socket = socket2::Socket::new(socket2::Domain::for_address(to), socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
    bind(&socket, network, &to)?;
    socket.connect_timeout(&to.into(), timeout)?;
    let stream = TcpStream::from(socket);
    // The tunnel could have closed since it was looked at.
    let own = stream.local_addr()?.ip().to_canonical();
    anyhow::ensure!(is_tailnet_ip(&own), "the connection left from {own}, not through the tunnel");
    Ok(stream)
}

#[cfg(target_os = "android")]
fn bind(socket: &socket2::Socket, network: u64, _: &SocketAddr) -> Result<()> {
    use std::os::fd::AsRawFd;
    #[link(name = "android")]
    unsafe extern "C" {
        fn android_setsocknetwork(network: u64, fd: std::ffi::c_int) -> std::ffi::c_int;
    }
    anyhow::ensure!(network != 0, "no network to bind to");
    // SAFETY: plain values, and `socket` keeps its descriptor open.
    let r = unsafe { android_setsocknetwork(network, socket.as_raw_fd()) };
    if r != 0 {
        return Err(std::io::Error::last_os_error()).context("binding to a network");
    }
    Ok(())
}

/// `network` is the index of the interface that leads there.
#[cfg(target_vendor = "apple")]
fn bind(socket: &socket2::Socket, network: u64, to: &SocketAddr) -> Result<()> {
    let index = u32::try_from(network).ok().and_then(std::num::NonZeroU32::new).context("no network to bind to")?;
    let bound = if to.is_ipv6() { socket.bind_device_by_index_v6(Some(index)) } else { socket.bind_device_by_index_v4(Some(index)) };
    bound.context("binding to a network")
}

#[cfg(not(any(target_os = "android", target_vendor = "apple")))]
fn bind(_: &socket2::Socket, network: u64, _: &SocketAddr) -> Result<()> {
    anyhow::ensure!(network == 0, "only phones have networks to bind to");
    Ok(())
}

/// The key hosts know this phone by, made the first time.
pub(crate) fn identity(ctx: &Ctx) -> Result<Arc<Identity>> {
    // Two at once would make two keys.
    let mut known = ctx.device.lock();
    if let Some(i) = &*known {
        return Ok(i.clone());
    }
    let saved = ctx.platform.secret_get(DEVICE_KEY.into(), true)?.map(zeroize::Zeroizing::new);
    let identity = match saved {
        Some(bytes) => Identity::from_secret(bytes.as_slice().try_into().context("this phone's goatty key is damaged")?),
        None => {
            let new = Identity::generate()?;
            ctx.platform.secret_put(DEVICE_KEY.into(), new.secret().to_vec())?;
            new
        }
    };
    Ok(known.insert(Arc::new(identity)).clone())
}

impl From<&TailnetPeer> for KnownHost {
    fn from(p: &TailnetPeer) -> Self {
        Self {
            dns: if p.on_tailnet() { p.dns.clone() } else { lan_host_id(&p.key) },
            name: p.name.clone(),
            addr: p.address.clone(),
            addr6: p.address6.clone(),
            port: p.port,
            key: p.key.clone(),
            paired_unix: p.paired,
            lan_addr: p.on_lan().then(|| p.lan.clone()),
            lan_port: p.on_lan().then_some(p.lan_port),
            encrypted: p.encrypted,
            aliases: vec![],
        }
    }
}

impl From<KnownHost> for TailnetPeer {
    fn from(h: KnownHost) -> Self {
        let on_tailnet = h.has_tailnet();
        Self {
            dns: if on_tailnet { h.dns } else { String::new() },
            address: h.addr,
            address6: h.addr6,
            port: h.port,
            name: h.name,
            key: h.key,
            paired: h.paired_unix,
            lan: h.lan_addr.unwrap_or_default(),
            lan_port: h.lan_port.unwrap_or_default(),
            encrypted: h.encrypted,
        }
    }
}

/// What to say about a failed connection without SSH, if it's about that.
pub(crate) fn explain(e: &anyhow::Error) -> Option<(String, FailureKind)> {
    if let Some(d) = e.downcast_ref::<DialError>() {
        let kind = if d.is_off() { FailureKind::Tailscale } else { FailureKind::Network };
        return Some((d.to_string(), kind));
    }
    if let Some(m) = e.downcast_ref::<VersionMismatch>() {
        let why = if m.daemon_is_newer {
            "This app is too old for goatty on the host. Update the app."
        } else {
            "goatty on the host is too old for this app. Update it there."
        };
        return Some((why.into(), FailureKind::Other));
    }
    if stopped_encrypting(e) {
        return Some(("goatty on the host is older than before and doesn't encrypt anymore. Update it there.".into(), FailureKind::Other));
    }
    let gateway = e.chain().find_map(|c| c.downcast_ref::<GatewayError>())?;
    Some(match gateway {
        GatewayError::Refused { code: Refusal::NotPaired, .. } => {
            ("This phone isn't paired with the host anymore.".into(), FailureKind::NotPaired)
        }
        GatewayError::Refused { code: Refusal::PairingClosed, .. } => {
            ("Pairing isn't open on the host. Open it there, then try again.".into(), FailureKind::Other)
        }
        GatewayError::Refused { code: Refusal::Rejected, .. } => ("The host didn't confirm the pairing.".into(), FailureKind::Other),
        GatewayError::Refused { code: Refusal::TooMany, .. } => {
            ("Too many tries. Wait a few minutes, then open pairing again.".into(), FailureKind::Other)
        }
        GatewayError::HostKeyChanged { .. } => {
            ("The host shows another key than when you paired. If it was set up anew, pair again.".into(), FailureKind::HostKeyChanged)
        }
        GatewayError::NotGoatty => ("Something else than goatty answers there.".into(), FailureKind::Other),
        GatewayError::Refused { reason, .. } => (reason.clone(), FailureKind::Other),
    })
}

/// The host encrypted before and doesn't anymore: somebody put an older
/// goattyd there. goatty has only words for it.
pub(crate) fn stopped_encrypting(e: &anyhow::Error) -> bool {
    e.chain().any(|c| c.to_string().contains("doesn't support encrypted"))
}

fn core_error(e: anyhow::Error) -> CoreError {
    match e.downcast_ref::<DialError>() {
        Some(DialError::Off) => return CoreError::TailscaleOff { near: None },
        Some(DialError::Both { tunnel, near }) if tunnel.is_off() => return CoreError::TailscaleOff { near: Some(near.as_well()) },
        Some(d) => return CoreError::NotReached { why: d.to_string() },
        None => {}
    }
    match explain(&e) {
        Some((why, _)) => CoreError::Failed { why },
        None => CoreError::failed(e),
    }
}

/// A code that was scanned or pasted.
// A record in a box means nothing to the UI's languages.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FoundCode {
    /// Pairs with a host ([`crate::App::pair_with_code`]), once.
    Pair {
        name: String,
        address: String,
        /// The host is saved already, and is paired anew.
        known: bool,
        /// The saved host that has this one's name, but another key: it would
        /// take its place.
        replaces: Option<String>,
        /// It's only reached in its own network, not over Tailscale.
        near: bool,
        /// The code pairs with these too ([`crate::App::pair_with_codes`]).
        #[uniffi(default = [])]
        others: Vec<String>,
        /// The code has an address for the host's own network, next to the
        /// one in the tailnet or alone.
        #[uniffi(default = false)]
        local: bool,
    },
    /// How to reach a host over SSH: ready to save, after a look at it.
    Ssh {
        host: Host,
        /// It's saved already, as this one.
        known: Option<String>,
    },
}

/// The code in `text`, which may have more in it.
pub(crate) fn read_code(text: &str, saved: &[Host]) -> Result<FoundCode, CoreError> {
    let codes = PairToken::find_all(text);
    if let Some(code) = codes.first() {
        let t = PairToken::decode(code).map_err(|_| CoreError::from("This code is damaged. Make a new one on the host.".to_string()))?;
        let peers = || saved.iter().filter_map(|h| h.tailnet.as_ref().map(|p| (h, p)));
        let known = peers().any(|(_, p)| p.key == t.key);
        let same = peers().find(|(_, p)| !p.dns.is_empty() && p.dns == t.dns);
        return Ok(FoundCode::Pair {
            name: t.display_name().to_string(),
            // The name is only what the code says; the address is where it leads.
            address: if !t.has_tailnet() {
                t.lan_addr.clone()
            } else if t.addr.is_empty() || t.addr == t.host_id() {
                t.host_id()
            } else {
                format!("{} ({})", t.host_id(), t.addr)
            },
            known,
            replaces: same.filter(|_| !known).map(|(h, _)| h.label().to_string()),
            near: !t.has_tailnet(),
            others: codes[1..].iter().filter_map(|c| PairToken::decode(c).ok()).map(|t| t.display_name().to_string()).collect(),
            local: t.has_lan(),
        });
    }
    if let Some(code) = SshCode::find(text) {
        let c = SshCode::decode(&code).map_err(|_| CoreError::from("This code is damaged. Make a new one on the host.".to_string()))?;
        let mut addresses = c.addrs.into_iter();
        let mut host = Host::new(&addresses.next().unwrap_or_default(), c.port, &c.user);
        host.name = c.name;
        host.routes = addresses.map(|address| Address { address, port: c.port }).collect();
        host.expected_keys = c.fingerprints;
        let same = |h: &&Host| h.way != Way::Tailscale && (&h.address, h.port, &h.user) == (&host.address, host.port, &host.user);
        let known = saved.iter().find(same).map(|h| h.id.clone());
        return Ok(FoundCode::Ssh { host, known });
    }
    if looks_like_short_code(text) {
        return Err("This code belongs to a computer in your network. Choose it under Add a host, then enter the code there."
            .to_string()
            .into());
    }
    Err("There's no goatty code in this.".to_string().into())
}

/// Pair with the one-time code in `text`. Blocks.
pub(crate) fn pair_with_code(ctx: &Ctx, text: &str) -> Result<TailnetPeer, CoreError> {
    let pair = || embedded::pair_with_token(&*identity(ctx)?, &*Dialer::new(ctx), text, &ctx.device_name);
    pair().map(Into::into).map_err(core_error)
}

/// A pairing with six digits, waiting for the host's user.
#[derive(uniffi::Object)]
pub struct Pairing {
    code: String,
    name: String,
    inner: Mutex<Option<embedded::Pairing>>,
    cancel: Box<dyn Fn() + Send + Sync>,
    cancelled: AtomicBool,
    app: Arc<App>,
}

impl Pairing {
    /// Blocks until the host shows the digits too.
    pub(crate) fn start(app: Arc<App>, ctx: &Ctx, address: &str) -> Result<Arc<Self>, CoreError> {
        let target = DialTarget::parse(address.trim()).map_err(|_| {
            CoreError::from(
                "Enter the host's name in Tailscale or its address, box.tail1234.ts.net or 192.168.1.20 for example.".to_string(),
            )
        })?;
        let start = || embedded::Pairing::start(&*identity(ctx)?, &*Dialer::new(ctx), &target, &ctx.device_name);
        let p = start().map_err(core_error)?;
        Ok(Arc::new(Self {
            code: spaced(&p.code),
            name: p.greeting.name.chars().filter(|c| !c.is_control()).take(64).collect(),
            cancel: Box::new(p.canceller()),
            inner: Mutex::new(Some(p)),
            cancelled: AtomicBool::new(false),
            app,
        }))
    }
}

#[uniffi::export]
impl Pairing {
    /// The six digits. The host shows them too, if nobody is in between.
    pub fn code(&self) -> String {
        self.code.clone()
    }

    /// What the host calls itself. Anyone can claim a name.
    pub fn name(&self) -> String {
        self.name.clone()
    }

    /// Wait until the host's user confirms, then save the host. Call it once
    /// this phone's user said that the digits are the same. Returns the
    /// host's id. Blocks.
    pub fn wait(&self) -> Result<String, CoreError> {
        let Some(mut p) = self.inner.lock().take() else { return Err(CoreError::Cancelled) };
        let peer = p.wait().map_err(|e| {
            let why = explain(&e).map_or_else(|| "The connection ended before the host confirmed. Try again.".into(), |(why, _)| why);
            CoreError::Failed { why }
        })?;
        // The host may have confirmed in the same moment.
        if self.cancelled.load(Ordering::Acquire) {
            return Err(CoreError::Cancelled);
        }
        self.app.paired(peer.into())
    }

    pub fn cancel(&self) {
        self.cancelled.store(true, Ordering::Release);
        (self.cancel)();
    }
}

/// What's known of a host after it was paired with again: every way that led
/// to it.
fn merged(old: TailnetPeer, mut peer: TailnetPeer) -> TailnetPeer {
    if old.key != peer.key {
        return peer;
    }
    peer.encrypted |= old.encrypted;
    if !peer.on_lan() {
        (peer.lan, peer.lan_port) = (old.lan, old.lan_port);
    }
    if !peer.on_tailnet() {
        (peer.dns, peer.address, peer.address6, peer.port) = (old.dns, old.address, old.address6, old.port);
    } else if old.dns.parse::<IpAddr>().is_err() && !old.dns.is_empty() && peer.dns.parse::<IpAddr>().is_ok() {
        // Found by its address this time: its name is worth more, that
        // stays.
        peer.dns = old.dns;
    }
    peer
}

/// Save a paired host, or its new key if it was saved before.
pub(crate) fn save(ctx: &Ctx, peer: TailnetPeer) -> Result<String, CoreError> {
    let mut hosts = ctx.hosts.lock();

    let same = |h: &&Host| h.tailnet.as_ref().is_some_and(|p| p.key == peer.key || (!p.dns.is_empty() && p.dns == peer.dns));
    let mut host = hosts.all().iter().find(same).cloned().unwrap_or_else(|| Host::new("", crate::hosts::SSH_PORT, ""));
    host.way = Way::Tailscale;
    let peer = match host.tailnet.take() {
        Some(old) => merged(old, peer),
        None => peer,
    };
    if host.name.is_empty() {
        host.name = peer.name.clone();
    }
    host.tailnet = Some(peer);
    let id = hosts.put(host)?;
    drop(hosts);
    ctx.changed(crate::Topic::Hosts);
    Ok(id)
}

/// How Tailscale is on a host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum TailscaleState {
    NotInstalled,
    NotRunning,
    LoggedOut,
    TurnedOff,
    /// The tailnet's admin has to let the host in.
    NeedsApproval,
    TooOld {
        version: String,
    },
    Running {
        /// The host's name in the tailnet.
        name: String,
    },
}

/// A device that may open a host without SSH.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairedDevice {
    pub key: String,
    pub name: String,
    pub paired: u64,
    pub this_phone: bool,
    /// It may add other devices.
    #[uniffi(default = false)]
    pub may_share: bool,
    /// The device that added it, if it wasn't the host's user.
    #[uniffi(default = None)]
    pub shared_by: Option<String>,
}

/// A device that wants to be paired. Its screen shows `code` too.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairRequest {
    pub id: u32,
    pub name: String,
    pub code: String,
}

/// An open pairing window of a host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairingWindow {
    pub seconds_left: u64,
    /// For another device to scan or paste.
    pub code: Option<String>,
    pub requests: Vec<PairRequest>,
    /// To type on another device in the same network.
    #[uniffi(default = None)]
    pub short_code: Option<String>,
}

/// Whether a host is open to others in its network.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostLan {
    /// The user wants it to be.
    pub on: bool,
    /// And it is.
    pub works: bool,
    /// Why it isn't, for people.
    pub problem: Option<String>,
    /// Where it is found there.
    pub addresses: Vec<String>,
    pub port: u16,
}

/// How a host is available without SSH: over Tailscale and in its network.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostTailscale {
    pub tailscale: TailscaleState,
    /// The user wants it available.
    pub on: bool,
    /// And it is.
    pub works: bool,
    /// Why it isn't, for people.
    pub problem: Option<String>,
    /// Running this once on the host fixes it.
    pub command: Option<String>,
    pub port: u16,
    pub devices: Vec<PairedDevice>,
    pub pairing: Option<PairingWindow>,
    /// Missing if goattyd there is too old for it.
    #[uniffi(default = None)]
    pub lan: Option<HostLan>,
    /// This phone may add other devices to it. goatty there from before it
    /// could forbid that lets everyone.
    #[uniffi(default = true)]
    pub may_share: bool,
    /// Who may do that can be changed from here: goattyd there knows of it.
    #[uniffi(default = false)]
    pub knows_access: bool,
    /// This phone may allow it to itself: it was paired just now, or is
    /// logged in over SSH.
    #[uniffi(default = false)]
    pub may_allow_itself: bool,
    /// This phone may change that for other devices, logged in over SSH.
    #[uniffi(default = false)]
    pub may_allow_others: bool,
}

/// Ask a host's goattyd who may open it. Blocks.
pub(crate) fn ask(ctx: &Ctx, conn: &Connection, request: &api::Request) -> Result<HostTailscale, CoreError> {
    let (status, knows_lan) = raw(conn, request)?;
    // Without a key, no device is this phone.
    let me = identity(ctx).map(|i| i.public()).unwrap_or_default();
    Ok(describe(status, knows_lan, &me))
}

/// The answer, and whether goattyd there is new enough to be open to its
/// network: an older one doesn't mention it.
fn raw(conn: &Connection, request: &api::Request) -> Result<(api::NetStatus, bool), CoreError> {
    let text = serde_json::to_string(request).map_err(CoreError::failed)?;
    let answer = conn.net(text)?;
    let reply: api::Reply = serde_json::from_str(&answer).map_err(CoreError::failed)?;
    Ok((reply.into_result()?, answer.contains("\"lan_available\"")))
}

/// goattyd's own key, the one that pairing pins.
pub(crate) fn key_of(conn: &Connection) -> Option<String> {
    raw(conn, &api::Request::Status).ok().map(|(s, _)| s.key)
}

/// Where a paired host is found in its network, as it says itself. Blocks.
pub(crate) fn learn_lan(ctx: &Ctx, id: &str, conn: &Connection) {
    let Ok((s, true)) = raw(conn, &api::Request::Status) else { return };
    let mut hosts = ctx.hosts.lock();
    let Some(old) = hosts.get(id).and_then(|h| h.tailnet.clone()).filter(|p| p.key == s.key) else { return };
    let mut new = TailnetPeer { encrypted: true, ..old.clone() };
    let first = s.lan_addrs.first().filter(|_| s.lan_listening);
    if let Some(first) = first {
        // It has more than one maybe, and this one worked.
        if !s.lan_addrs.contains(&new.lan) {
            new.lan = first.clone();
        }
        new.lan_port = s.lan_port;
    } else if new.on_tailnet() && !s.lan_available {
        (new.lan, new.lan_port) = (String::new(), 0);
    }
    if new != old {
        hosts.edit(id, |h| h.tailnet = Some(new));
        drop(hosts);
        ctx.changed(crate::Topic::Hosts);
    }
}

fn describe(s: api::NetStatus, knows_lan: bool, me: &str) -> HostTailscale {
    let tailscale = match &s.tailscale {
        State::NotInstalled => TailscaleState::NotInstalled,
        State::NotRunning { .. } => TailscaleState::NotRunning,
        State::NotConnected { backend } => match backend.as_str() {
            "Stopped" => TailscaleState::TurnedOff,
            "NeedsMachineAuth" => TailscaleState::NeedsApproval,
            "NeedsLogin" | "NoState" => TailscaleState::LoggedOut,
            _ => TailscaleState::NotRunning,
        },
        State::TooOld { version } => TailscaleState::TooOld { version: version.clone() },
        State::Running(r) => TailscaleState::Running { name: r.me.host_id().to_string() },
    };
    let (problem, command) = match &s.route {
        api::RouteStatus::Off | api::RouteStatus::Active | api::RouteStatus::NoTailscale => (None, None),
        api::RouteStatus::PortTaken { what } => (Some(format!("Port {} already serves {what} there.", s.port)), None),
        api::RouteStatus::Permission(p) => (Some(p.advice().to_string()), Some(p.direct.clone())),
        api::RouteStatus::Failed { message } => (Some(message.clone()), None),
    };
    let access = s.access.clone();
    let as_user = access.as_ref().is_some_and(|a| a.device.is_none());
    HostTailscale {
        may_share: s.may_share(),
        knows_access: access.is_some(),
        may_allow_itself: as_user || access.as_ref().is_some_and(|a| a.share || a.setup),
        may_allow_others: as_user,
        tailscale,
        on: s.available,
        works: s.available && s.listening && s.route == api::RouteStatus::Active,
        problem: problem.filter(|_| s.available),
        command: command.filter(|_| s.available),
        port: s.port,
        devices: s
            .devices
            .into_iter()
            .map(|d| PairedDevice {
                this_phone: d.key == me,
                key: d.key,
                name: d.name,
                paired: d.paired_unix,
                may_share: d.share,
                shared_by: d.shared_by,
            })
            .collect(),
        pairing: s.pairing.map(|w| PairingWindow {
            seconds_left: w.secs_left,
            code: w.token,
            short_code: w.short_code.filter(|_| s.lan_listening),
            requests: w.pending.into_iter().map(|p| PairRequest { id: p.id, name: p.name, code: spaced(&p.code) }).collect(),
        }),
        lan: knows_lan.then(|| HostLan {
            on: s.lan_available,
            works: s.lan_available && s.lan_listening,
            problem: s.lan_error.filter(|_| s.lan_available),
            addresses: s.lan_addrs,
            port: s.lan_port,
        }),
    }
}

/// Pair with a host that is connected over SSH: that login already proves
/// both sides, so nobody compares anything. Makes it available over Tailscale
/// first, unless it's open to its network only. Blocks.
pub(crate) fn pair_over(ctx: &Ctx, conn: &Connection) -> Result<TailnetPeer, CoreError> {
    let (now, _) = raw(conn, &api::Request::Status)?;
    if now.available || !now.lan_listening {
        let (status, knows_lan) = raw(conn, &api::Request::Enable { port: None })?;
        let shown = describe(status, knows_lan, "");
        if !shown.works && !shown.lan.is_some_and(|l| l.works) {
            let why = shown.problem.unwrap_or_else(|| "Tailscale isn't on there.".into());
            return Err(CoreError::Failed { why });
        }
    }
    let me = identity(ctx)?;
    let (status, knows_lan) = raw(conn, &api::Request::AuthorizeDevice { key: me.public(), name: ctx.device_name.clone() })?;
    let shown = describe(status.clone(), knows_lan, "");
    let mut peer = TailnetPeer { key: status.key, paired: crate::now_unix(), encrypted: knows_lan, ..TailnetPeer::default() };
    if let State::Running(t) = &status.tailscale {
        peer.name = t.me.name.clone();
        if shown.works {
            peer.dns = t.me.host_id().to_string();
            peer.address = t.me.addr().unwrap_or_default().to_string();
            peer.address6 = t.me.addr6().unwrap_or_default().to_string();
            peer.port = status.port;
        }
    }
    if let Some(lan) = shown.lan.filter(|l| l.works) {
        (peer.lan, peer.lan_port) = (lan.addresses.first().cloned().unwrap_or_default(), lan.port);
    }
    if !peer.on_tailnet() && !peer.on_lan() {
        return Err("The host isn't available without SSH.".to_string().into());
    }
    Ok(peer)
}

// ---- computers nearby ----

/// What a computer with goatty says about itself in the network. The platform
/// hears it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Advert {
    pub address: String,
    pub port: u16,
    /// Its goatty key.
    pub key: String,
}

/// A computer with goatty in this network that answered.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Nearby {
    /// What it calls itself. Anyone can claim a name.
    pub name: String,
    /// The saved host's icon, else one for its system.
    pub icon: String,
    pub address: String,
    pub port: u16,
    pub key: String,
    /// It takes new devices right now.
    pub pairing: bool,
    /// The saved host that it is.
    pub host: Option<String>,
}

/// More than there are in anybody's network.
const MAX_ADVERTS: usize = 32;

/// Ask who told of itself, to leave out who isn't there anymore. A saved host
/// that moved to another address is found there from now on. Returns the ones
/// that answer, and the saved hosts that moved. Blocks.
pub(crate) fn look_nearby(ctx: &Ctx, mut adverts: Vec<Advert>) -> (Vec<Nearby>, Vec<String>) {
    adverts.sort_by(|a, b| (&a.address, a.port, &a.key).cmp(&(&b.address, b.port, &b.key)));
    adverts.dedup();
    adverts.truncate(MAX_ADVERTS);
    let ask = |a: &Advert| {
        let target = DialTarget { dns: String::new(), addr: a.address.clone(), addr6: String::new(), port: a.port };
        if !is_near(&target) {
            return None;
        }
        let p = embedded::probe(&*Dialer::new(ctx), &target).map_err(|e| log::info!("nearby: {e:#}")).ok()?;
        (p.greeting.key == a.key).then(|| Nearby {
            name: p.greeting.name.chars().filter(|c| !c.is_control()).take(64).collect(),
            icon: goatty_net::look::default_icon(p.greeting.os.as_deref().unwrap_or_default()).into(),
            address: a.address.clone(),
            port: a.port,
            key: p.greeting.key,
            pairing: p.pairing,
            host: None,
        })
    };
    let mut found: Vec<Nearby> = std::thread::scope(|s| {
        let asked: Vec<_> = adverts.iter().map(|a| s.spawn(|| ask(a))).collect();
        asked.into_iter().filter_map(|a| a.join().ok().flatten()).collect()
    });
    let mut moved = vec![];
    let answered: Vec<_> = found.iter().map(|n| (n.key.clone(), n.address.clone(), n.port)).collect();
    {
        let mut hosts = ctx.hosts.lock();
        for n in &mut found {
            let Some(host) = hosts.all().iter().find(|h| h.tailnet.as_ref().is_some_and(|p| p.key == n.key)) else { continue };
            let (id, peer) = (host.id.clone(), host.tailnet.clone());
            if let (icon, true) = ctx.looks.icon(host, None) {
                n.icon = icon;
            }
            n.host = Some(id.clone());
            // With more than one address, the one it has stays if it answers.
            let Some(mut peer) = peer.filter(|p| (&p.lan, p.lan_port) != (&n.address, n.port)) else { continue };
            if moved.contains(&id) || answered.contains(&(peer.key.clone(), peer.lan.clone(), peer.lan_port)) {
                continue;
            }
            // Anyone can say to have this key, only a connection proves it.
            // So nothing but the address is believed.
            (peer.lan, peer.lan_port) = (n.address.clone(), n.port);
            hosts.edit(&id, |h| h.tailnet = Some(peer));
            moved.push(id);
        }
    }
    if !moved.is_empty() {
        ctx.changed(crate::Topic::Hosts);
    }
    let mut seen = std::collections::HashSet::new();
    found.retain(|n| seen.insert(n.key.clone()));
    found.sort_by_key(|n| n.name.to_lowercase());
    (found, moved)
}

/// Pair with a computer nearby by the short code on its screen. Blocks.
pub(crate) fn pair_nearby(ctx: &Ctx, address: &str, port: u16, key: &str, code: &str) -> Result<TailnetPeer, CoreError> {
    let Some(code) = normalize_short_code(code) else {
        return Err("The code has 8 letters and digits, H7K9-M2PR for example.".to_string().into());
    };
    let target = DialTarget { dns: String::new(), addr: address.into(), addr6: String::new(), port };
    let pair = || embedded::pair_with_short_code(&*identity(ctx)?, &*Dialer::new(ctx), &target, Some(key), &code, &ctx.device_name);
    let peer = pair().map_err(|e: anyhow::Error| match e.downcast_ref::<GatewayError>() {
        Some(GatewayError::Refused { code: Refusal::Rejected, .. }) => {
            CoreError::from("That isn't the code on the computer. After a few wrong ones it needs a new one.".to_string())
        }
        Some(GatewayError::HostKeyChanged { .. }) => {
            CoreError::from("Another computer answers there now. Go back and choose it anew.".to_string())
        }
        _ => core_error(e),
    })?;
    Ok(peer.into())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ssh_code() -> String {
        let fingerprint = goatty_net::ssh_code::fingerprint(b"key");
        SshCode {
            addrs: vec!["10.0.0.5".into(), "box.tail1.ts.net".into()],
            port: 2222,
            user: "me".into(),
            name: "Box".into(),
            fingerprints: vec![fingerprint],
        }
        .encode()
        .unwrap()
    }

    #[test]
    fn an_ssh_code_is_a_host_to_look_at() {
        let text = format!("scan this: {} thanks", ssh_code());
        let FoundCode::Ssh { host, known } = read_code(&text, &[]).unwrap() else { panic!() };
        assert_eq!((host.label(), host.address.as_str(), host.port, host.user.as_str()), ("Box", "10.0.0.5", 2222, "me"));
        assert_eq!(host.routes, [Address { address: "box.tail1.ts.net".into(), port: 2222 }]);
        assert!(host.expected_keys[0].starts_with("SHA256:") && known.is_none());
        let saved = Host { id: "7".into(), ..host };
        assert!(matches!(read_code(&ssh_code(), &[saved]).unwrap(), FoundCode::Ssh { known: Some(id), .. } if id == "7"));
    }

    #[test]
    fn a_code_cannot_take_a_hosts_place_in_silence() {
        let code = |key: &str| {
            let (dns, addr) = ("box.tail1.ts.net".to_string(), "100.64.0.9".to_string());
            let (key, secret) = (key.repeat(32), "ab".repeat(16));
            let (addr6, lan_addr) = (String::new(), String::new());
            PairToken { version: 1, dns, addr, addr6, name: "box".into(), port: 7432, key, secret, lan_addr, lan_port: 0 }.encode().unwrap()
        };
        let mut saved = Host { name: "My box".into(), way: Way::Tailscale, ..Host::new("", 22, "") };
        saved.tailnet = Some(TailnetPeer {
            dns: "box.tail1.ts.net".into(),
            address: "100.64.0.1".into(),
            address6: String::new(),
            port: 7432,
            name: "box".into(),
            key: "11".repeat(32),
            ..TailnetPeer::default()
        });
        let read = |key: &str| match read_code(&code(key), std::slice::from_ref(&saved)).unwrap() {
            FoundCode::Pair { address, known, replaces, .. } => (address, known, replaces),
            other => panic!("{other:?}"),
        };
        let address = "box.tail1.ts.net (100.64.0.9)".to_string();
        assert_eq!(read("11"), (address.clone(), true, None));
        assert_eq!(read("22"), (address, false, Some("My box".into())));
    }

    #[test]
    fn a_code_says_whether_it_works_without_tailscale() {
        let read = |dns: &str, lan: &str| {
            let port = |on: &str| if on.is_empty() { 0 } else { 7422 };
            let t = PairToken {
                version: if dns.is_empty() { 2 } else { 1 },
                dns: dns.into(),
                addr: if dns.is_empty() { String::new() } else { "100.64.0.9".into() },
                addr6: String::new(),
                name: "box".into(),
                port: port(dns),
                key: "11".repeat(32),
                secret: "ab".repeat(16),
                lan_addr: lan.into(),
                lan_port: port(lan),
            };
            let FoundCode::Pair { near, local, .. } = read_code(&t.encode().unwrap(), &[]).unwrap() else { panic!() };
            (near, local)
        };
        assert_eq!(read("box.tail1.ts.net", ""), (false, false));
        assert_eq!(read("box.tail1.ts.net", "192.168.1.5"), (false, true));
        assert_eq!(read("", "192.168.1.5"), (true, true));
    }

    #[test]
    fn other_text_is_no_code() {
        for text in ["", "https://example.com", "goatty-ssh:", "goatty-pair:AAAA", "goatty-ssh:AAAA"] {
            assert!(read_code(text, &[]).is_err(), "{text}");
        }
    }

    #[test]
    fn a_connection_from_elsewhere_is_refused() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let e = through(0, listener.local_addr().unwrap(), Duration::from_secs(2)).unwrap_err().to_string();
        assert!(e.contains("not through the tunnel"), "{e}");
    }

    #[test]
    fn failures_have_words() {
        let kind = |e: anyhow::Error| explain(&e.context("connecting")).map(|(_, k)| k);
        assert_eq!(kind(DialError::Off.into()), Some(FailureKind::Tailscale));
        let refused = GatewayError::Refused { code: Refusal::NotPaired, reason: "x".into() };
        assert_eq!(kind(refused.into()), Some(FailureKind::NotPaired));
        assert_eq!(kind(anyhow::anyhow!("x")), None);
        assert!(matches!(core_error(DialError::Off.into()), CoreError::TailscaleOff { near: None }));
    }

    #[test]
    fn both_ways_are_told() {
        let off = || DialError::and(Some(DialError::Off), DialError::OtherNetwork);
        assert_eq!(off().to_string(), "Tailscale is off on this phone. The phone isn't in the host's own network either.");
        // Turning Tailscale on still helps.
        assert!(off().is_off() && matches!(explain(&off().into()), Some((_, FailureKind::Tailscale))));
        let CoreError::TailscaleOff { near: Some(near) } = core_error(off().into()) else { panic!() };
        assert_eq!(near, "The phone isn't in the host's own network either.");
        let elsewhere = DialError::and(Some(DialError::Elsewhere), DialError::NoAnswer("192.168.1.5".into()));
        let CoreError::NotReached { why } = core_error(elsewhere.into()) else { panic!() };
        assert!(why.contains("Tailscale is on") && why.ends_with("In this network, 192.168.1.5 doesn't answer either."), "{why}");
        // One that only has its own network has nothing to say about Tailscale.
        let CoreError::NotReached { why } = core_error(DialError::and(None, DialError::OtherNetwork).into()) else { panic!() };
        assert!(!why.contains("Tailscale"), "{why}");
    }

    #[test]
    fn ios_may_keep_the_app_out_of_the_network() {
        let no_way = || anyhow::Error::from(std::io::Error::from(std::io::ErrorKind::HostUnreachable));
        assert!(near_trouble(&no_way(), "10.0.0.2".into(), true).to_string().contains("Local Network"));
        assert!(!near_trouble(&no_way(), "10.0.0.2".into(), false).to_string().contains("Local Network"));
        let refused = std::io::Error::from(std::io::ErrorKind::ConnectionRefused).into();
        assert!(matches!(near_trouble(&refused, "10.0.0.2".into(), true), DialError::NoAnswer(_)));
    }

    fn known(dns: &str, lan: &str) -> TailnetPeer {
        let port = |on: &str| if on.is_empty() { 0 } else { 7422 };
        TailnetPeer { dns: dns.into(), port: port(dns), lan: lan.into(), lan_port: port(lan), key: "11".repeat(32), ..Default::default() }
    }

    #[test]
    fn a_paired_host_keeps_the_ways_it_has() {
        // Paired again in the same network, then over Tailscale by address.
        let home = merged(TailnetPeer { encrypted: true, ..known("box.tail1.ts.net", "") }, known("", "192.168.1.5"));
        assert_eq!((home.dns.as_str(), home.port, home.lan.as_str(), home.encrypted), ("box.tail1.ts.net", 7422, "192.168.1.5", true));
        let away = merged(home.clone(), known("100.64.0.9", ""));
        assert_eq!((away.dns.as_str(), away.lan.as_str()), ("box.tail1.ts.net", "192.168.1.5"));
        // One with another key is another host.
        let other = TailnetPeer { key: "22".repeat(32), ..known("100.64.0.9", "") };
        assert_eq!(merged(home, other.clone()), other);
    }

    #[test]
    fn hosts_in_the_same_network() {
        let peer = known("", "192.168.1.5");
        let host = KnownHost::from(&peer);
        assert!(host.is_lan_only() && host.dns.starts_with("lan:"));
        assert_eq!(TailnetPeer::from(host), peer);
        let near = |a: &str| is_near(&DialTarget::parse(a).unwrap());
        assert!(near("192.168.1.5:7500") && near("10.0.0.1") && near("169.254.3.4"));
        for far in ["100.64.0.1", "8.8.8.8", "box.tail1.ts.net", "127.0.0.1", "[fd7a:115c:a1e0::1]:7422"] {
            assert!(!near(far), "{far}");
        }
    }

    #[test]
    fn a_short_code_says_where_it_belongs() {
        assert!(read_code("H7K9-M2PR", &[]).unwrap_err().to_string().contains("in your network"));
    }
}
