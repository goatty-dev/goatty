//! goattyd over Tailscale: pairing, connecting, and what a host says about
//! its own Tailscale.
//!
//! goatty's gateway checks keys but doesn't encrypt, because the tunnel does.
//! So nothing here opens a connection that doesn't go through the tunnel: an
//! address alone proves nothing, since cellular networks use `100.64.0.0/10`
//! for themselves. The platform finds the VPN's network and whether its
//! routes lead to the host ([`TailnetWay`]), the socket is bound to it, and
//! the finished connection has to come from a tailnet address.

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
use goatty_net::link::DialTarget;
use goatty_net::pairing::{KnownHost, PairToken, spaced};
use goatty_net::ssh_code::SshCode;
use goatty_net::tailscale::{State, is_tailnet_ip};
use parking_lot::Mutex;

use crate::conn::FailureKind;
use crate::hosts::{Address, Host, TailnetPeer, Way};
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
}

/// Opens connections through the tunnel, and only there.
pub(crate) struct Dialer {
    platform: Arc<dyn Platform>,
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
        matches!(self, DialError::Off)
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

    /// For a connection that's meant to last.
    pub fn lasting(ctx: &Ctx) -> Arc<Self> {
        Arc::new(Self::with(ctx, Some(ctx.network.clone())))
    }

    fn with(ctx: &Ctx, network: Option<Arc<Network>>) -> Self {
        Self {
            platform: ctx.platform.clone(),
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
        let r = self.connect(target, timeout);
        *self.trouble.lock() = r.as_ref().err().cloned();
        *self.reached.lock() = r.is_ok().then(Instant::now);
        Ok(r?)
    }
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

/// Connect to `to` over `network`.
fn through(network: u64, to: SocketAddr, timeout: Duration) -> Result<TcpStream> {
    let socket = socket2::Socket::new(socket2::Domain::for_address(to), socket2::Type::STREAM, Some(socket2::Protocol::TCP))?;
    bind(&socket, network)?;
    socket.connect_timeout(&to.into(), timeout)?;
    let stream = TcpStream::from(socket);
    // The tunnel could have closed since it was looked at.
    let own = stream.local_addr()?.ip().to_canonical();
    anyhow::ensure!(is_tailnet_ip(&own), "the connection left from {own}, not through the tunnel");
    Ok(stream)
}

#[cfg(target_os = "android")]
fn bind(socket: &socket2::Socket, network: u64) -> Result<()> {
    use std::os::fd::AsRawFd;
    #[link(name = "android")]
    unsafe extern "C" {
        fn android_setsocknetwork(network: u64, fd: std::ffi::c_int) -> std::ffi::c_int;
    }
    anyhow::ensure!(network != 0, "no network to bind to");
    // SAFETY: plain values, and `socket` keeps its descriptor open.
    let r = unsafe { android_setsocknetwork(network, socket.as_raw_fd()) };
    if r != 0 {
        return Err(std::io::Error::last_os_error()).context("binding to the tunnel");
    }
    Ok(())
}

#[cfg(not(target_os = "android"))]
fn bind(_: &socket2::Socket, network: u64) -> Result<()> {
    anyhow::ensure!(network == 0, "only Android has networks to bind to");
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
            dns: p.dns.clone(),
            name: p.name.clone(),
            addr: p.address.clone(),
            addr6: p.address6.clone(),
            port: p.port,
            key: p.key.clone(),
            paired_unix: p.paired,
        }
    }
}

impl From<KnownHost> for TailnetPeer {
    fn from(h: KnownHost) -> Self {
        Self { dns: h.dns, address: h.addr, address6: h.addr6, port: h.port, name: h.name, key: h.key, paired: h.paired_unix }
    }
}

/// What to say about a failed connection over Tailscale, if it's about that.
pub(crate) fn explain(e: &anyhow::Error) -> Option<(String, FailureKind)> {
    if let Some(d) = e.downcast_ref::<DialError>() {
        let kind = match d {
            DialError::Off => FailureKind::Tailscale,
            _ => FailureKind::Network,
        };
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

fn core_error(e: anyhow::Error) -> CoreError {
    match explain(&e) {
        Some((_, FailureKind::Tailscale)) if e.downcast_ref().is_some_and(|d| matches!(d, DialError::Off)) => CoreError::TailscaleOff,
        Some((why, _)) => CoreError::Failed { why },
        None => CoreError::failed(e),
    }
}

/// A code that was scanned or pasted.
// A record in a box means nothing to the UI's languages.
#[allow(clippy::large_enum_variant)]
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum FoundCode {
    /// Pairs with a host on Tailscale ([`crate::App::pair_with_code`]), once.
    Pair {
        name: String,
        address: String,
        /// The host is saved already, and is paired anew.
        known: bool,
        /// The saved host that has this one's name, but another key: it would
        /// take its place.
        replaces: Option<String>,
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
    if let Some(code) = PairToken::find(text) {
        let t = PairToken::decode(&code).map_err(|_| CoreError::from("This code is damaged. Make a new one on the host.".to_string()))?;
        let peers = || saved.iter().filter_map(|h| h.tailnet.as_ref().map(|p| (h, p)));
        let known = peers().any(|(_, p)| p.key == t.key);
        let same = peers().find(|(_, p)| !p.dns.is_empty() && p.dns == t.dns);
        return Ok(FoundCode::Pair {
            name: t.display_name().to_string(),
            // The name is only what the code says; the address is where it leads.
            address: if t.addr.is_empty() || t.addr == t.host_id() {
                t.host_id().to_string()
            } else {
                format!("{} ({})", t.host_id(), t.addr)
            },
            known,
            replaces: same.filter(|_| !known).map(|(h, _)| h.label().to_string()),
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
            CoreError::from("Enter the host's name or address in Tailscale, box.tail1234.ts.net or 100.64.0.1 for example.".to_string())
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

/// Save a paired host, or its new key if it was saved before.
pub(crate) fn save(ctx: &Ctx, mut peer: TailnetPeer) -> Result<String, CoreError> {
    let mut hosts = ctx.hosts.lock();

    let same = |h: &&Host| h.tailnet.as_ref().is_some_and(|p| p.key == peer.key || (!p.dns.is_empty() && p.dns == peer.dns));
    let mut host = hosts.all().iter().find(same).cloned().unwrap_or_else(|| Host::new("", crate::hosts::SSH_PORT, ""));
    host.way = Way::Tailscale;
    // Found by its address this time: its name is worth more, that stays.
    if let Some(old) = host.tailnet.take()
        && old.key == peer.key
        && peer.dns.parse::<IpAddr>().is_ok()
        && old.dns.parse::<IpAddr>().is_err()
    {
        peer.dns = old.dns;
    }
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

/// A device that may connect to a host over Tailscale.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairedDevice {
    pub key: String,
    pub name: String,
    pub paired: u64,
    pub this_phone: bool,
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
}

/// A host's availability on Tailscale.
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
}

/// Ask a host's goattyd about its Tailscale. Blocks.
pub(crate) fn ask(ctx: &Ctx, conn: &Connection, request: &api::Request) -> Result<HostTailscale, CoreError> {
    let status = raw(conn, request)?;
    // Without a key, no device is this phone.
    let me = identity(ctx).map(|i| i.public()).unwrap_or_default();
    Ok(describe(status, &me))
}

fn raw(conn: &Connection, request: &api::Request) -> Result<api::NetStatus, CoreError> {
    let text = serde_json::to_string(request).map_err(CoreError::failed)?;
    let reply: api::Reply = serde_json::from_str(&conn.net(text)?).map_err(CoreError::failed)?;
    Ok(reply.into_result()?)
}

fn describe(s: api::NetStatus, me: &str) -> HostTailscale {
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
    HostTailscale {
        tailscale,
        on: s.available,
        works: s.available && s.listening && s.route == api::RouteStatus::Active,
        problem: problem.filter(|_| s.available),
        command: command.filter(|_| s.available),
        port: s.port,
        devices: s
            .devices
            .into_iter()
            .map(|d| PairedDevice { this_phone: d.key == me, key: d.key, name: d.name, paired: d.paired_unix })
            .collect(),
        pairing: s.pairing.map(|w| PairingWindow {
            seconds_left: w.secs_left,
            code: w.token,
            requests: w.pending.into_iter().map(|p| PairRequest { id: p.id, name: p.name, code: spaced(&p.code) }).collect(),
        }),
    }
}

/// Pair with a host that is connected over SSH: that login already proves
/// both sides, so nobody compares anything. Makes it available first.
/// Blocks.
pub(crate) fn pair_over(ctx: &Ctx, conn: &Connection) -> Result<TailnetPeer, CoreError> {
    let status = raw(conn, &api::Request::Enable { port: None })?;
    let shown = describe(status.clone(), "");
    if !shown.works {
        let why = shown.problem.unwrap_or_else(|| "Tailscale isn't on there.".into());
        return Err(CoreError::Failed { why });
    }
    let me = identity(ctx)?;
    let status = raw(conn, &api::Request::AuthorizeDevice { key: me.public(), name: ctx.device_name.clone() })?;
    let State::Running(t) = &status.tailscale else { return Err("Tailscale isn't on there.".to_string().into()) };
    Ok(TailnetPeer {
        dns: t.me.host_id().to_string(),
        address: t.me.addr().unwrap_or_default().to_string(),
        address6: t.me.addr6().unwrap_or_default().to_string(),
        port: status.port,
        name: t.me.name.clone(),
        key: status.key,
        paired: crate::now_unix(),
    })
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
            PairToken { version: 1, dns, addr, addr6: String::new(), name: "box".into(), port: 7432, key, secret }.encode().unwrap()
        };
        let mut saved = Host { name: "My box".into(), way: Way::Tailscale, ..Host::new("", 22, "") };
        saved.tailnet = Some(TailnetPeer {
            dns: "box.tail1.ts.net".into(),
            address: "100.64.0.1".into(),
            address6: String::new(),
            port: 7432,
            name: "box".into(),
            key: "11".repeat(32),
            paired: 0,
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
        assert!(matches!(core_error(DialError::Off.into()), CoreError::TailscaleOff));
    }
}
