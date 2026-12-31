//! Availability on this host: Tailscale Serve and/or local-network (LAN)
//! encrypted TCP gateway with mDNS (`_goatty._tcp.local.`) autodiscovery.
//!
//! goattyd owns one [`Host`].
//! * **Tailscale**: on Unix, listens on the gateway Unix socket (0600, next to
//!   the daemon socket in its 0700 directory) while `available` is on, and
//!   tailscaled forwards the tailnet port into it. On Windows, listens on a
//!   loopback port (`127.0.0.1:<port>`) because Serve only forwards to TCP.
//! * **LAN**: when `lan` is enabled, listens on `0.0.0.0:<lan_port>` (default
//!   `7422`) and advertises `_goatty._tcp.local.` over mDNS. Every LAN
//!   connection **must** pass the Ed25519 device-key handshake AND negotiate
//!   ephemeral X25519 + ChaCha20-Poly1305 end-to-end encryption before any
//!   goatty protocol frame is exchanged.

use std::cell::Cell;
use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{IpAddr, Ipv4Addr, TcpListener, TcpStream};
#[cfg(unix)]
use std::os::unix::fs::{MetadataExt, PermissionsExt};
#[cfg(unix)]
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::api::{Access, Caller, NetStatus, Reply, Request, RouteStatus};
use crate::crypto::SessionCipher;
use crate::gateway::{Accepted, ClientStream, Gateway, HostInfo, PAIRING_WINDOW};
use crate::lan::{self, Advertiser, LanAdvertisement};
use crate::pairing::{Device, KnownHost, KnownHosts, PairToken};
use crate::tailscale::{Route, ServeError, Tailscale, Target};
use crate::{DEFAULT_PORT, Paths};

/// Total wall-clock time a connection may take to finish the gateway handshake.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(10);
/// The longest pairing window a request can open.
const MAX_PAIRING: Duration = Duration::from_secs(15 * 60);
/// Maximum concurrent unauthenticated handshakes on the LAN TCP listener.
const MAX_CONCURRENT_HANDSHAKES: usize = 32;
/// Maximum concurrent unauthenticated handshakes from a single source IP.
const MAX_HANDSHAKES_PER_IP: usize = 4;

fn default_port() -> u16 {
    DEFAULT_PORT
}

/// What the user chose for this host (`state.json`). State, not a setting:
/// it mirrors the Serve route goatty added to the user's Tailscale and/or the
/// LAN gateway listener.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HostState {
    pub available: bool,
    pub port: u16,
    /// Whether this host is discoverable and reachable on the LAN.
    pub lan: bool,
    /// LAN gateway TCP port (default `DEFAULT_PORT`, 7422).
    #[serde(default = "default_port")]
    pub lan_port: u16,
    /// Windows: the loopback port the Tailscale gateway listens on (Serve's target).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub local_port: Option<u16>,
    /// Windows: the loopback ports the gateway had to leave (something else
    /// took them) while goatty's route may still forward there. A route to
    /// one counts as goatty's until no route forwards there any more
    /// ([`Host::prune_moved`]), across restarts and further moves too.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub moved_from: Vec<u16>,
}

impl Default for HostState {
    fn default() -> Self {
        Self { available: false, port: DEFAULT_PORT, lan: false, lan_port: DEFAULT_PORT, local_port: None, moved_from: Vec::new() }
    }
}

/// A connection accepted by the Tailscale gateway: Unix socket on Unix, or
/// loopback TCP on Windows.
#[cfg(unix)]
pub type GatewayStream = UnixStream;
#[cfg(not(unix))]
pub type GatewayStream = TcpStream;

/// An authenticated stream handed to the daemon: either a Unix socket (from
/// Tailscale Serve on Unix) or a TCP stream (LAN gateway, or Tailscale on
/// Windows).
pub enum AcceptedStream {
    #[cfg(unix)]
    Unix(UnixStream),
    Tcp(TcpStream),
}

impl AcceptedStream {
    fn try_clone(&self) -> std::io::Result<Self> {
        match self {
            #[cfg(unix)]
            Self::Unix(s) => s.try_clone().map(Self::Unix),
            Self::Tcp(s) => s.try_clone().map(Self::Tcp),
        }
    }

    fn shutdown(&self) {
        match self {
            #[cfg(unix)]
            Self::Unix(s) => {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
            Self::Tcp(s) => crate::link::shutdown(s),
        }
    }
}

/// Called with each connection that authenticated as a paired device.
/// `cipher` is `Some` whenever end-to-end ChaCha20-Poly1305 encryption was
/// negotiated (always `Some` on LAN TCP).
pub type Handler = Box<dyn Fn(AcceptedStream, Option<SessionCipher>, Device) + Send + Sync>;

struct Listening {
    stop: Arc<AtomicBool>,
    /// The socket file's inode, to notice it was removed.
    #[cfg(unix)]
    ino: u64,
    /// The loopback port.
    #[cfg(not(unix))]
    port: u16,
    /// The accept loop, which holds the listener until it ends.
    #[cfg(not(unix))]
    thread: std::thread::JoinHandle<()>,
}

struct LanListening {
    stop: Arc<AtomicBool>,
    port: u16,
    addrs: Vec<Ipv4Addr>,
    threads: Vec<std::thread::JoinHandle<()>>,
    advertiser: Option<Advertiser>,
}

/// Bounded in-flight LAN handshake tracker (total + per-IP) with RAII permits
/// so panics or thread-spawn failures can never leak slots.
#[derive(Default)]
struct HandshakePool {
    total: usize,
    per_ip: HashMap<IpAddr, usize>,
}

struct HandshakePermit {
    pool: Arc<Mutex<HandshakePool>>,
    ip: IpAddr,
}

impl HandshakePermit {
    fn try_acquire(pool: &Arc<Mutex<HandshakePool>>, ip: IpAddr) -> Option<Self> {
        let mut g = pool.lock();
        if g.total >= MAX_CONCURRENT_HANDSHAKES {
            return None;
        }
        let per = g.per_ip.entry(ip).or_insert(0);
        if *per >= MAX_HANDSHAKES_PER_IP {
            return None;
        }
        *per += 1;
        g.total += 1;
        Some(Self { pool: pool.clone(), ip })
    }
}

impl Drop for HandshakePermit {
    fn drop(&mut self) {
        let mut g = self.pool.lock();
        g.total = g.total.saturating_sub(1);
        if let Some(count) = g.per_ip.get_mut(&self.ip) {
            *count = count.saturating_sub(1);
            if *count == 0 {
                g.per_ip.remove(&self.ip);
            }
        }
    }
}

/// Enforces an absolute wall-clock deadline across every `read`/`write` of a
/// handshake so a slow trickle (1 byte per second) cannot hold a slot open.
/// Shares its deadline via `Rc<Cell<Instant>>` so a human approval wait in
/// 6-digit pairing can grant a fresh I/O window for the final response.
struct DeadlineStream<'a> {
    inner: &'a mut TcpStream,
    deadline: Rc<Cell<Instant>>,
}

impl<'a> DeadlineStream<'a> {
    fn new(inner: &'a mut TcpStream, deadline: Rc<Cell<Instant>>) -> Self {
        Self { inner, deadline }
    }

    fn remaining(&self) -> io::Result<Duration> {
        self.deadline
            .get()
            .checked_duration_since(Instant::now())
            .filter(|d| !d.is_zero())
            .ok_or_else(|| io::Error::new(io::ErrorKind::TimedOut, "gateway handshake timed out"))
    }
}

impl Read for DeadlineStream<'_> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let rem = self.remaining()?;
        let _ = self.inner.set_read_timeout(Some(rem));
        self.inner.read(buf)
    }
}

impl Write for DeadlineStream<'_> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let rem = self.remaining()?;
        let _ = self.inner.set_write_timeout(Some(rem));
        self.inner.write(buf)
    }

    fn flush(&mut self) -> io::Result<()> {
        let rem = self.remaining()?;
        let _ = self.inner.set_write_timeout(Some(rem));
        self.inner.flush()
    }
}

impl ClientStream for DeadlineStream<'_> {
    /// Not subject to the deadline, which a human approval wait outlives.
    fn hung_up(&mut self) -> bool {
        self.inner.hung_up()
    }
}

/// The connections of paired devices being served (Tailscale or LAN): number,
/// the device's key, whether it came in over LAN, and the stream to close it.
/// Also owns `active_lan_gen` under the same lock so LAN registration and
/// `disable_lan` / listener replacement are strictly serialized.
#[derive(Default)]
struct Open {
    next: u64,
    lan_gen_seq: u64,
    active_lan_gen: Option<u64>,
    streams: Vec<(u64, String, bool, AcceptedStream)>,
}

/// What a device says about itself, reduced to what an entry in `hosts.json`
/// may be: a computer on the tailnet or the local network, under its own id.
fn checked_introduction(h: KnownHost) -> Result<KnownHost> {
    if !crate::identity::is_public_key(&h.key) {
        bail!("invalid device public key");
    }
    let name: String = h.name.chars().filter(|c| !c.is_control()).take(64).collect();
    let lan = match (&h.lan_addr, h.lan_port) {
        (Some(a), Some(p)) if p > 0 && a.parse::<IpAddr>().is_ok_and(lan::is_private_lan_ip) => Some((a.clone(), p)),
        (None, _) | (_, None) => None,
        _ => bail!("not an address in a local network"),
    };
    let dns = h.dns.trim_end_matches('.').to_ascii_lowercase();
    let is_name =
        !dns.is_empty() && dns.len() <= 253 && dns.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ':'));
    let tailnet = !dns.starts_with("lan:") && h.port > 0 && is_name && (h.addr.is_empty() || h.addr.parse::<IpAddr>().is_ok());
    if !tailnet && lan.is_none() {
        bail!("no address to reach that computer at");
    }
    let (lan_addr, lan_port) = lan.unzip();
    Ok(KnownHost {
        dns: if tailnet { dns } else { crate::pairing::lan_host_id(&h.key) },
        name: if name.is_empty() { "goatty".into() } else { name },
        addr: if tailnet { h.addr } else { String::new() },
        addr6: if tailnet && h.addr6.parse::<IpAddr>().is_ok() { h.addr6 } else { String::new() },
        port: if tailnet { h.port } else { 0 },
        key: h.key,
        paired_unix: crate::now_unix(),
        lan_addr,
        lan_port,
        encrypted: true,
        aliases: Vec::new(),
    })
}

pub struct Host {
    ts: Tailscale,
    paths: Paths,
    socket: PathBuf,
    info: HostInfo,
    pub gateway: Gateway,
    state: Mutex<HostState>,
    route: Mutex<RouteStatus>,
    listening: Mutex<Option<Listening>>,
    lan_listening: Mutex<Option<LanListening>>,
    lan_error: Mutex<Option<String>>,
    /// Explicit bind IP override for isolated loopback tests (`None` in
    /// production, which binds only active private LAN IPv4 interfaces).
    lan_bind_ip: Option<Ipv4Addr>,
    lan_mdns: bool,
    handshake_timeout: Duration,
    handshakes: Arc<Mutex<HandshakePool>>,
    handler: OnceLock<Handler>,
    open: Mutex<Open>,
    /// Serializes changes (enable, disable, repairs) to the routes/listeners.
    changing: Mutex<()>,
}

impl Host {
    /// `socket`: the gateway socket's path ([`crate::gateway_socket`]).
    pub fn new(ts: Tailscale, paths: Paths, socket: PathBuf, info: HostInfo) -> Result<Self> {
        let state: HostState = crate::read_json(&paths.state())?;
        let gateway = Gateway::new(paths.clone(), info.clone())?;
        Ok(Self {
            ts,
            paths,
            socket,
            info,
            gateway,
            state: Mutex::new(state),
            route: Mutex::new(RouteStatus::Off),
            listening: Mutex::new(None),
            lan_listening: Mutex::new(None),
            lan_error: Mutex::new(None),
            lan_bind_ip: None,
            lan_mdns: true,
            handshake_timeout: HANDSHAKE_TIMEOUT,
            handshakes: Arc::new(Mutex::new(HandshakePool::default())),
            handler: OnceLock::new(),
            open: Mutex::default(),
            changing: Mutex::new(()),
        })
    }

    /// Override the LAN TCP bind address and whether mDNS runs on port 5353
    /// (for isolated loopback tests that must not touch real interfaces or multicast).
    pub fn with_lan_test_config(mut self, bind_ip: Ipv4Addr, mdns: bool) -> Self {
        self.lan_bind_ip = Some(bind_ip);
        self.lan_mdns = mdns;
        self
    }

    #[cfg(test)]
    fn with_handshake_timeout(mut self, timeout: Duration) -> Self {
        self.handshake_timeout = timeout;
        self
    }

    pub fn state(&self) -> HostState {
        self.state.lock().clone()
    }

    pub fn socket(&self) -> &Path {
        &self.socket
    }

    /// The bound LAN TCP port, if the LAN gateway is listening.
    pub fn lan_bound_port(&self) -> Option<u16> {
        self.lan_listening.lock().as_ref().map(|l| l.port)
    }

    /// Where the Tailscale gateway listens now, as a Serve target (`None` on
    /// Windows before it has a port).
    #[cfg(unix)]
    fn target(&self) -> Option<Target> {
        Some(Target::Unix(self.socket.clone()))
    }

    #[cfg(not(unix))]
    fn target(&self) -> Option<Target> {
        let listening = self.listening.lock().as_ref().map(|l| l.port);
        listening.or(self.state().local_port).map(Target::Loopback)
    }

    /// Every target a route of goatty's may have: [`Self::target`], and on
    /// Windows the port the gateway moved away from while a route still goes
    /// there ([`HostState::moved_from`]).
    fn targets(&self) -> Vec<Target> {
        let targets = self.target().into_iter();
        #[cfg(not(unix))]
        let targets = targets.chain(self.state().moved_from.into_iter().map(Target::Loopback));
        targets.collect()
    }

    /// Forget the ports the gateway moved away from once no route forwards
    /// there (goatty's was repointed or removed): from then on a route to one
    /// is someone else's. Without a Serve config to check, nothing is
    /// forgotten.
    fn prune_moved(&self) {
        let state = self.state();
        if state.moved_from.is_empty() {
            return;
        }
        let Ok(cfg) = self.ts.serve_config() else { return };
        let used = |p: &u16| cfg.tcp.values().any(|h| Target::Loopback(*p).matches(&h.tcp_forward));
        let moved_from: Vec<u16> = state.moved_from.iter().copied().filter(used).collect();
        if moved_from != state.moved_from
            && let Err(e) = self.save_state(HostState { moved_from, ..state })
        {
            log::warn!("tailnet: {e:#}");
        }
    }

    fn save_state(&self, state: HostState) -> Result<()> {
        let json = serde_json::to_vec_pretty(&state)?;
        *self.state.lock() = state;
        crate::write_atomic(&self.paths.state(), &json, 0o600)
    }

    /// Start serving: restore Tailscale Serve if `available` (or clean up a
    /// leftover route), and restore the LAN encrypted gateway + mDNS if `lan`.
    /// Talks to Tailscale, so call it off any hot path.
    pub fn start(self: &Arc<Self>, handler: Handler) {
        let _ = self.handler.set(handler);
        let _guard = self.changing.lock();
        let state = self.state();
        if state.lan
            && self.lan_listening.lock().is_none()
            && let Err(e) = self.start_lan_listener(state.lan_port, false)
        {
            log::error!("lan: gateway couldn't listen on port {}: {e:#}", state.lan_port);
            *self.lan_error.lock() = Some(format!("{e:#}"));
        }
        if state.available {
            if let Err(e) = self.listen() {
                log::error!("tailnet: the gateway couldn't listen: {e:#}");
                *self.route.lock() = RouteStatus::Failed { message: format!("{e:#}") };
                return;
            }
            self.ensure_route(state.port);
        } else if self.ts.serve_config().is_ok_and(|c| !c.our_ports(&self.targets()).is_empty()) {
            self.remove_routes(None);
        }
        self.prune_moved();
    }

    /// Reconcile the LAN listener with current private LAN interfaces (re-binds
    /// if the listener wasn't running yet, or if Wi-Fi/DHCP changed addresses).
    /// Caller must hold `self.changing`.
    fn reconcile_lan(self: &Arc<Self>, state: &HostState) {
        if !state.lan {
            return;
        }
        let needs_rebind = match self.lan_listening.lock().as_ref() {
            None => true,
            Some(l) if self.lan_bind_ip.is_none() => {
                let current = lan::local_ipv4_addrs();
                !current.is_empty() && l.addrs != current
            }
            Some(_) => false,
        };
        if !needs_rebind {
            return;
        }
        self.stop_lan_listener(false);
        match self.start_lan_listener(state.lan_port, false) {
            Ok(()) => {
                *self.lan_error.lock() = None;
                if let Some(actual) = self.lan_bound_port()
                    && actual != state.lan_port
                {
                    let _ = self.save_state(HostState { lan_port: actual, ..self.state() });
                }
            }
            Err(e) => *self.lan_error.lock() = Some(format!("{e:#}")),
        }
    }

    /// Re-listen when the gateway socket vanished (logind removing
    /// `/run/user/$UID`; the daemon's socket watchdog calls this), and reconcile
    /// the LAN listener when network interfaces come up or change IP.
    #[cfg(unix)]
    pub fn check(self: &Arc<Self>) {
        let Some(_guard) = self.changing.try_lock() else {
            return;
        };
        let state = self.state();
        self.reconcile_lan(&state);
        if !state.available {
            return;
        }
        let ino = self.listening.lock().as_ref().map(|l| l.ino);
        let current = std::fs::metadata(&self.socket).ok().map(|m| m.ino());
        if ino.is_some() && current == ino {
            return;
        }
        log::warn!("tailnet: gateway socket {} disappeared; listening again", self.socket.display());
        self.stop_listening();
        if let Err(e) = self.listen() {
            log::error!("tailnet: couldn't listen again: {e:#}");
        }
    }

    #[cfg(not(unix))]
    pub fn check(self: &Arc<Self>) {
        let Some(_guard) = self.changing.try_lock() else {
            return;
        };
        let state = self.state();
        self.reconcile_lan(&state);
    }

    /// Answer a request of this host's user.
    pub fn request(self: &Arc<Self>, req: Request) -> Reply {
        self.request_from(Caller::User, req)
    }

    /// Answer a request of `caller`, within what it may do (docs/pairing.md).
    pub fn request_from(self: &Arc<Self>, caller: Caller<'_>, req: Request) -> Reply {
        let access = self.access(caller);
        // The name of the device that lets others in.
        let sharer = match caller {
            Caller::User => None,
            Caller::Device(key) => {
                let name = self.gateway.devices().ok().and_then(|d| d.into_iter().find(|d| d.key == key).map(|d| d.name));
                Some(name.unwrap_or_else(|| "a device".into()))
            }
        };
        let lets_in =
            matches!(req, Request::OpenPairing { .. } | Request::ClosePairing | Request::Decide { .. } | Request::AuthorizeDevice { .. });
        if lets_in && !access.share {
            let me = &self.info.name;
            return Reply::Error {
                message: format!("this device may not add others to {me}: allow it on {me}, in goatty's settings under Network"),
            };
        }
        let done = match req {
            Request::Status => Ok(()),
            Request::Enable { port } => self.enable(port),
            Request::Disable => self.disable(),
            Request::EnableLan { port } => self.enable_lan(port),
            Request::DisableLan => self.disable_lan(),
            Request::OpenPairing { secs } => {
                let state = self.state();
                if state.available || state.lan {
                    let d = secs.map(Duration::from_secs).unwrap_or(PAIRING_WINDOW).min(MAX_PAIRING);
                    self.gateway.open_pairing_for(d, sharer);
                    self.refresh_lan_ad();
                    Ok(())
                } else {
                    Err(anyhow::anyhow!("enable Local network (LAN) or Tailscale sharing first"))
                }
            }
            Request::ClosePairing => {
                self.gateway.close_pairing();
                self.refresh_lan_ad();
                Ok(())
            }
            Request::Decide { id, accept } => {
                let r = self.gateway.decide(id, accept);
                self.refresh_lan_ad();
                r
            }
            Request::AuthorizeDevice { key, name } => self.gateway.authorize_device(&key, &name, sharer).map(|_| ()),
            Request::Revoke { key } => self.gateway.revoke(&key).and_then(|gone| {
                if gone.is_empty() {
                    bail!("no paired device has a key starting with {key}");
                }
                self.close_unpaired();
                Ok(())
            }),
            Request::Leave => {
                // Forget devices and stop LAN even if the Tailscale route couldn't be removed.
                let disabled_lan = self.disable_lan();
                let disabled_ts = self.disable();
                let forgotten = self.gateway.forget_all();
                self.close_unpaired();
                forgotten.and(disabled_lan).and(disabled_ts)
            }
            Request::SetAccess { key, share } => match caller {
                Caller::User => self.gateway.set_share(&key, share),
                Caller::Device(me) if me != key => {
                    Err(anyhow::anyhow!("only {} itself can change what other devices may do", self.info.name))
                }
                Caller::Device(_) if share && !access.share && !access.setup => {
                    let me = &self.info.name;
                    Err(anyhow::anyhow!("allow it on {me}, in goatty's settings under Network"))
                }
                Caller::Device(_) => self.gateway.set_share(&key, share),
            },
            Request::Introduce { host } => match caller {
                Caller::Device(me) if me != host.key => Err(anyhow::anyhow!("a device can only add itself")),
                _ => self.introduce(*host),
            },
            Request::SetLook { look } => match crate::look::set_own(&self.paths, look) {
                Ok((look, _)) => return Reply::Look(crate::look::LookMsg { key: self.gateway.public_key(), look }),
                Err(e) => Err(e),
            },
        };
        match done {
            Ok(()) => Reply::Status(Box::new(self.status_for(caller))),
            Err(e) => Reply::Error { message: format!("{e:#}") },
        }
    }

    fn access(&self, caller: Caller<'_>) -> Access {
        match caller {
            Caller::User => Access { device: None, share: true, setup: true },
            Caller::Device(key) => {
                let device = self.gateway.devices().ok().and_then(|d| d.into_iter().find(|d| d.key == key));
                Access {
                    device: Some(key.into()),
                    share: device.as_ref().is_some_and(|d| d.share),
                    setup: device.is_some_and(|d| d.in_setup(crate::now_unix())),
                }
            }
        }
    }

    /// [`Self::status`] as `caller` may see it: pairing codes, and the six
    /// digits of waiting requests, only if it may let others in.
    pub fn status_for(&self, caller: Caller<'_>) -> NetStatus {
        let access = self.access(caller);
        let mut status = self.status();
        if !access.share {
            status.pairing = None;
        }
        status.access = Some(access);
        status
    }

    /// Add a computer to those this host can open.
    fn introduce(&self, host: KnownHost) -> Result<()> {
        static WRITING: Mutex<()> = Mutex::new(());
        let host = checked_introduction(host)?;
        if host.key == self.gateway.public_key() {
            bail!("that's this host itself");
        }
        let _writing = WRITING.lock();
        let mut known = KnownHosts::load(&self.paths.hosts())?;
        let taken = |h: &KnownHost| {
            h.key != host.key && (h.dns.eq_ignore_ascii_case(&host.dns) || h.aliases.iter().any(|a| a.eq_ignore_ascii_case(&host.dns)))
        };
        if known.hosts.iter().any(taken) {
            bail!("{} already knows another computer as {}: unpair that one there first", self.info.name, host.dns);
        }
        log::info!("net: {} can be opened from here now", host.name);
        known.add(host);
        known.save(&self.paths.hosts())
    }

    /// The current status across Tailscale and LAN. Reads Tailscale's status (no changes).
    pub fn status(&self) -> NetStatus {
        let state = self.state();
        let tailscale = self.ts.detect();
        let mut route = self.route.lock().clone();
        if state.available && tailscale.running().is_some() {
            let target = self.target();
            match self.ts.serve_config().map(|c| (c.route(state.port, &self.targets()), c)) {
                Ok((Route::Ours, c)) if target.is_some_and(|t| c.forwards_to(state.port, &t)) => route = RouteStatus::Active,
                Ok((Route::Ours, _)) => {
                    route = RouteStatus::Failed {
                        message: "goatty's Serve route goes to the gateway's old address: turn availability off and on".into(),
                    }
                }
                Ok((Route::Other { what }, _)) => route = RouteStatus::PortTaken { what },
                Ok((Route::Free, _)) if route == RouteStatus::Active => {
                    route = RouteStatus::Failed {
                        message: "goatty's Serve route is gone (was Serve reset?): turn availability off and on".into(),
                    }
                }
                _ => {}
            }
        } else if state.available {
            route = RouteStatus::NoTailscale;
        }
        let (lan_listening_port, lan_addrs) = {
            let guard = self.lan_listening.lock();
            match guard.as_ref() {
                Some(l) => (Some(l.port), l.addrs.iter().map(|ip| ip.to_string()).collect::<Vec<_>>()),
                None => (None, Vec::new()),
            }
        };
        let lan_listening = lan_listening_port.is_some();
        let lan_port = lan_listening_port.unwrap_or(state.lan_port);
        let lan_error = self.lan_error.lock().clone();

        let key = self.gateway.public_key();
        let pairing = self.gateway.pairing().map(|mut w| {
            if let Some(secret) = self.gateway.pairing_secret() {
                let ts = tailscale.running();
                let lan_addr = lan_addrs.first().cloned().unwrap_or_default();
                let has_ts = ts.is_some() && state.available;
                let has_lan = lan_listening && !lan_addr.is_empty();
                if has_ts || has_lan {
                    let tok = PairToken {
                        // Keep v1 whenever Tailscale is present so released v1 clients
                        // can still decode tokens from dual Tailscale + LAN hosts.
                        version: if has_ts { 1 } else { 2 },
                        dns: if has_ts { ts.map(|r| r.me.dns.clone()).unwrap_or_default() } else { String::new() },
                        addr: if has_ts { ts.and_then(|r| r.me.addr()).unwrap_or_default().to_string() } else { String::new() },
                        addr6: if has_ts { ts.and_then(|r| r.me.addr6()).unwrap_or_default().to_string() } else { String::new() },
                        name: ts.map(|r| r.me.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.info.name.clone()),
                        port: if has_ts { state.port } else { 0 },
                        key: key.clone(),
                        secret,
                        lan_addr: if has_lan { lan_addr } else { String::new() },
                        lan_port: if has_lan { lan_port } else { 0 },
                    };
                    w.token = tok.encode().ok();
                }
            }
            w
        });
        NetStatus {
            tailscale,
            available: state.available,
            port: state.port,
            route,
            listening: self.listening.lock().is_some(),
            pairing,
            devices: self.gateway.devices().unwrap_or_default(),
            key,
            lan_available: state.lan,
            lan_port,
            lan_listening,
            lan_addrs,
            lan_error,
            access: None,
        }
    }

    fn enable(self: &Arc<Self>, port: Option<u16>) -> Result<()> {
        let _guard = self.changing.lock();
        let old = self.state();
        let port = port.unwrap_or(old.port);
        if port == 0 {
            bail!("port 0 isn't a port");
        }
        let tailscale = self.ts.detect();
        if tailscale.running().is_none() {
            bail!("{}", tailscale.describe());
        }
        self.listen()?;
        match self.ensure_route(port) {
            RouteStatus::Active => {
                if old.available && old.port != port {
                    self.remove_routes(Some(port));
                }
                self.save_state(HostState { available: true, port, ..self.state() })?;
                self.prune_moved();
                Ok(())
            }
            problem => {
                if old.available {
                    self.ensure_route(old.port);
                } else {
                    self.stop_listening();
                    *self.route.lock() = problem.clone();
                }
                bail!("{}", problem.describe(port))
            }
        }
    }

    fn disable(&self) -> Result<()> {
        let _guard = self.changing.lock();
        if !self.state().lan {
            self.gateway.close_pairing();
        }
        self.stop_listening();
        let problem = self.remove_routes(None);
        self.prune_moved();
        *self.route.lock() = RouteStatus::Off;
        let state = self.state();
        self.save_state(HostState { available: false, ..state })?;
        if let Some(e) = problem {
            bail!("availability is off, but goatty's Serve route is still there: {e}");
        }
        Ok(())
    }

    fn enable_lan(self: &Arc<Self>, port: Option<u16>) -> Result<()> {
        let _guard = self.changing.lock();
        let old = self.state();
        let explicit_port = port.is_some();
        let port = port.unwrap_or(old.lan_port);
        let desired_addrs = self.lan_bind_ip.map(|ip| vec![ip]).unwrap_or_else(lan::local_ipv4_addrs);
        let already_same = self
            .lan_listening
            .lock()
            .as_ref()
            .is_some_and(|l| l.port == port && port != 0 && (desired_addrs.is_empty() || l.addrs == desired_addrs));
        if !already_same {
            self.stop_lan_listener(false);
            if let Err(e) = self.start_lan_listener(port, explicit_port) {
                *self.lan_error.lock() = Some(format!("{e:#}"));
                // If LAN was running on a different port before, try restoring it.
                if old.lan && old.lan_port != port {
                    let _ = self.start_lan_listener(old.lan_port, false);
                }
                return Err(e);
            }
        }
        let actual_port = self.lan_listening.lock().as_ref().map(|l| l.port).unwrap_or(port);
        *self.lan_error.lock() = None;
        self.save_state(HostState { lan: true, lan_port: actual_port, ..self.state() })?;
        Ok(())
    }

    fn disable_lan(&self) -> Result<()> {
        let _guard = self.changing.lock();
        if !self.state().available {
            self.gateway.close_pairing();
        }
        self.stop_lan_listener(true);
        *self.lan_error.lock() = None;
        let state = self.state();
        self.save_state(HostState { lan: false, ..state })?;
        Ok(())
    }

    fn build_lan_ad(&self, port: u16, addrs: Vec<Ipv4Addr>) -> LanAdvertisement {
        LanAdvertisement {
            name: self.info.name.clone(),
            key: self.gateway.public_key(),
            os: std::env::consts::OS.into(),
            goatty: self.info.goatty.clone(),
            port,
            pairing_until: self.gateway.pairing_open_until(),
            addrs,
        }
    }

    fn refresh_lan_ad(&self) {
        let info = match self.lan_listening.lock().as_ref() {
            Some(l) if l.advertiser.is_some() => (l.port, l.addrs.clone()),
            _ => return,
        };
        let ad = self.build_lan_ad(info.0, info.1);
        if let Some(l) = self.lan_listening.lock().as_ref()
            && let Some(adv) = &l.advertiser
        {
            adv.update(ad);
        }
    }

    fn start_lan_listener(self: &Arc<Self>, port: u16, explicit_port: bool) -> Result<()> {
        let bind_addrs = match self.lan_bind_ip {
            Some(ip) => vec![ip],
            None => {
                let addrs = lan::local_ipv4_addrs();
                if addrs.is_empty() {
                    bail!("no private local-network (LAN) interface found on this machine; use Tailscale or SSH for public servers");
                }
                addrs
            }
        };
        let primary_ip = bind_addrs[0];
        let primary_listener = match TcpListener::bind((primary_ip, port)) {
            Ok(l) => l,
            Err(e) if !explicit_port && port != 0 && e.kind() == io::ErrorKind::AddrInUse => {
                log::info!("lan: port {port} is busy on {primary_ip}; falling back to a free port");
                TcpListener::bind((primary_ip, 0)).with_context(|| format!("couldn't bind a free LAN port on {primary_ip}"))?
            }
            Err(e) => {
                return Err(e).with_context(|| format!("port {port} is already in use on {primary_ip}; pick another LAN port"));
            }
        };
        let actual_port = primary_listener.local_addr()?.port();
        let mut listeners = vec![(primary_ip, primary_listener)];
        // Bind any additional private LAN interfaces on the same port (best-effort).
        for &ip in bind_addrs.iter().skip(1) {
            match TcpListener::bind((ip, actual_port)) {
                Ok(l) => listeners.push((ip, l)),
                Err(e) => log::debug!("lan: skipping secondary interface {ip}:{actual_port}: {e}"),
            }
        }
        // Non-blocking listeners guarantee accept loops observe `stop` promptly
        // and release their ports even if a loopback/LAN wake-up connect fails.
        for (_, l) in &listeners {
            l.set_nonblocking(true).context("set LAN listener nonblocking")?;
        }
        let active_addrs: Vec<Ipv4Addr> = listeners.iter().map(|(ip, _)| *ip).collect();
        let lan_gen = {
            let mut open = self.open.lock();
            open.lan_gen_seq += 1;
            let g = open.lan_gen_seq;
            open.active_lan_gen = Some(g);
            g
        };
        let stop = Arc::new(AtomicBool::new(false));
        let threads = self
            .spawn_lan_accept_threads(listeners, actual_port, lan_gen, &stop, |name, f| std::thread::Builder::new().name(name).spawn(f))?;
        let advertiser = if self.lan_mdns {
            let ad = self.build_lan_ad(actual_port, active_addrs.clone());
            match Advertiser::start(ad) {
                Ok(adv) => Some(adv),
                Err(e) => {
                    log::warn!("lan: mDNS advertisement unavailable ({e:#}); direct LAN connections still work on port {actual_port}");
                    None
                }
            }
        } else {
            None
        };
        log::info!(
            "lan: encrypted gateway listening on port {actual_port} ({})",
            active_addrs.iter().map(|ip| ip.to_string()).collect::<Vec<_>>().join(", ")
        );
        *self.lan_listening.lock() = Some(LanListening { stop, port: actual_port, addrs: active_addrs, threads, advertiser });
        Ok(())
    }

    fn spawn_lan_accept_threads<S>(
        self: &Arc<Self>,
        listeners: Vec<(Ipv4Addr, TcpListener)>,
        _port: u16,
        lan_gen: u64,
        stop: &Arc<AtomicBool>,
        mut spawn: S,
    ) -> Result<Vec<std::thread::JoinHandle<()>>>
    where
        S: FnMut(String, Box<dyn FnOnce() + Send>) -> io::Result<std::thread::JoinHandle<()>>,
    {
        let mut threads: Vec<std::thread::JoinHandle<()>> = Vec::with_capacity(listeners.len());
        for (bind_ip, listener) in listeners {
            let (host, flag) = (Arc::downgrade(self), stop.clone());
            let spawned = spawn(
                format!("lan-gateway-accept-{bind_ip}"),
                Box::new(move || {
                    while !flag.load(Ordering::SeqCst) {
                        let accepted = listener.accept();
                        if flag.load(Ordering::SeqCst) {
                            break;
                        }
                        let Some(host) = host.upgrade() else { break };
                        match accepted {
                            Ok((stream, peer)) => {
                                let _ = stream.set_nonblocking(false);
                                if host.lan_bind_ip.is_none() && !lan::is_private_lan_ip(peer.ip()) && !peer.ip().is_loopback() {
                                    log::warn!("lan: rejected non-LAN peer {}", peer.ip());
                                    continue;
                                }
                                let _ = stream.set_nodelay(true);
                                let Some(permit) = HandshakePermit::try_acquire(&host.handshakes, peer.ip()) else {
                                    log::warn!("lan: too many concurrent handshakes (peer {}); dropping connection", peer.ip());
                                    continue;
                                };
                                let _ = std::thread::Builder::new().name("lan-gateway-conn".into()).spawn(move || {
                                    host.serve_lan(stream, permit, lan_gen);
                                });
                            }
                            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                                std::thread::sleep(Duration::from_millis(25));
                            }
                            Err(e) => {
                                log::warn!("lan gateway accept ({bind_ip}): {e}");
                                std::thread::sleep(Duration::from_millis(50));
                            }
                        }
                    }
                }),
            );
            match spawned {
                Ok(t) => threads.push(t),
                Err(e) => {
                    // Roll back any already-spawned accept threads unconditionally
                    // (non-blocking listeners exit without relying on a wake-up connect).
                    stop.store(true, Ordering::SeqCst);
                    self.open.lock().active_lan_gen = None;
                    for t in threads {
                        if t.thread().id() != std::thread::current().id() {
                            let _ = t.join();
                        }
                    }
                    return Err(e.into());
                }
            }
        }
        Ok(threads)
    }

    fn stop_lan_listener(&self, close_existing: bool) {
        // Atomically invalidate the active LAN generation (and close existing
        // LAN streams when disabling) under `self.open` so no in-flight
        // handshake can register after DisableLan succeeds.
        {
            let mut open = self.open.lock();
            open.active_lan_gen = None;
            if close_existing {
                for (_, key, is_lan, stream) in &open.streams {
                    if *is_lan {
                        log::info!("lan: closing connection of {} because LAN sharing was disabled", crate::identity::short(key));
                        stream.shutdown();
                    }
                }
            }
        }
        let Some(mut l) = self.lan_listening.lock().take() else { return };
        if let Some(mut adv) = l.advertiser.take() {
            adv.stop();
        }
        l.stop.store(true, Ordering::SeqCst);
        for t in l.threads {
            if t.thread().id() != std::thread::current().id() {
                let _ = t.join();
            }
        }
    }

    fn serve_lan(&self, mut stream: TcpStream, permit: HandshakePermit, lan_gen: u64) {
        let was_open = self.gateway.is_pairing_open();
        let timeout = self.handshake_timeout;
        let deadline = Rc::new(Cell::new(Instant::now() + timeout));
        let deadline_reset = deadline.clone();
        let result = {
            let mut timed = DeadlineStream::new(&mut stream, deadline);
            self.gateway.accept_with_io(&mut timed, true, move || {
                // The wait for a human and the save are over: a fresh I/O deadline for the final answer.
                deadline_reset.set(Instant::now() + timeout);
            })
        };
        // Release the handshake slot as soon as the handshake finishes (before serving the session).
        drop(permit);
        // Only update mDNS if pairing actually closed during this handshake.
        if was_open && !self.gateway.is_pairing_open() {
            self.refresh_lan_ad();
        }
        match result {
            Ok(Accepted::EncryptedDevice(device, cipher)) => {
                let _ = stream.set_read_timeout(None);
                let _ = stream.set_write_timeout(None);
                let accepted = AcceptedStream::Tcp(stream);
                let _open = match self.register(&accepted, &device, Some(lan_gen)) {
                    Ok(o) => o,
                    Err(e) => return log::info!("lan: not serving {} ({e})", device.name),
                };
                log::info!("lan: {} connected (E2E encrypted)", device.name);
                if let Some(handler) = self.handler.get() {
                    handler(accepted, Some(cipher), device);
                }
            }
            Ok(Accepted::Device(_)) => {
                log::error!("lan: refused unencrypted device connection");
            }
            Ok(Accepted::Done) => {}
            Err(e) => log::info!("lan: gateway handshake failed: {e:#}"),
        }
    }

    /// Put goatty's route on `port` in place, unless the port serves
    /// something else. Records and returns the outcome.
    fn ensure_route(&self, port: u16) -> RouteStatus {
        let serve = |target: &Target| match self.ts.serve_tcp(port, target) {
            Ok(()) => {
                log::info!("tailnet: serving port {port} into {target}");
                RouteStatus::Active
            }
            Err(ServeError::Permission(p)) => RouteStatus::Permission(p),
            Err(ServeError::Failed(message)) => RouteStatus::Failed { message },
        };
        let status = match (self.ts.serve_config(), self.target()) {
            (Err(e), _) if self.ts.detect().running().is_none() => {
                log::info!("tailnet: Tailscale isn't usable: {e:#}");
                RouteStatus::NoTailscale
            }
            (Err(e), _) => RouteStatus::Failed { message: format!("{e:#}") },
            (Ok(_), None) => RouteStatus::Failed { message: "the gateway isn't listening".into() },
            (Ok(cfg), Some(target)) => match cfg.route(port, &self.targets()) {
                Route::Ours if cfg.forwards_to(port, &target) => RouteStatus::Active,
                Route::Ours => match self.ts.serve_tcp_off(port) {
                    Ok(()) => serve(&target),
                    Err(ServeError::Permission(p)) => RouteStatus::Permission(p),
                    Err(ServeError::Failed(message)) => RouteStatus::Failed { message },
                },
                Route::Other { what } => RouteStatus::PortTaken { what },
                Route::Free => serve(&target),
            },
        };
        *self.route.lock() = status.clone();
        status
    }

    /// Remove goatty's routes (except on `keep`). Returns what went wrong.
    fn remove_routes(&self, keep: Option<u16>) -> Option<String> {
        let ports = match self.ts.serve_config() {
            Ok(cfg) => cfg.our_ports(&self.targets()),
            Err(e) => return self.ts.detect().running().map(|_| format!("{e:#}")),
        };
        let mut problem = None;
        for port in ports.into_iter().filter(|p| Some(*p) != keep) {
            match self.ts.serve_tcp_off(port) {
                Ok(()) => log::info!("tailnet: removed goatty's route on port {port}"),
                Err(e) => {
                    log::warn!("tailnet: couldn't remove goatty's route on port {port}: {e}");
                    problem = Some(e.to_string());
                }
            }
        }
        problem
    }

    #[cfg(unix)]
    fn listen(self: &Arc<Self>) -> Result<()> {
        let mut listening = self.listening.lock();
        if listening.is_some() {
            return Ok(());
        }
        let dir = self.socket.parent().context("gateway socket path has no parent")?;
        if !dir.exists() {
            std::fs::create_dir_all(dir)?;
            std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
        }
        if self.socket.exists() {
            if UnixStream::connect(&self.socket).is_ok() {
                bail!("another goattyd serves {}", self.socket.display());
            }
            std::fs::remove_file(&self.socket)?;
        }
        let listener = UnixListener::bind(&self.socket).with_context(|| format!("bind {}", self.socket.display()))?;
        std::fs::set_permissions(&self.socket, std::fs::Permissions::from_mode(0o600))?;
        let ino = std::fs::metadata(&self.socket)?.ino();
        let (stop, _) = self.accept_loop(move || listener.accept().map(|(s, _)| s))?;
        log::info!("tailnet: gateway listening on {}", self.socket.display());
        *listening = Some(Listening { stop, ino });
        Ok(())
    }

    /// Windows: listen on the saved loopback port, or a new one when there
    /// is none or it's taken (then the route moves along, see
    /// [`Self::ensure_route`]).
    #[cfg(not(unix))]
    fn listen(self: &Arc<Self>) -> Result<()> {
        let mut listening = self.listening.lock();
        if listening.is_some() {
            return Ok(());
        }
        let saved = self.state().local_port;
        let listener = match saved.map(|p| (p, TcpListener::bind((Ipv4Addr::LOCALHOST, p)))) {
            Some((_, Ok(l))) => l,
            Some((p, Err(_))) if self.gateway_answers(p) => bail!("another goattyd serves this computer's tailnet gateway (127.0.0.1:{p})"),
            _ => TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).context("bind a loopback port for the tailnet gateway")?,
        };
        let port = listener.local_addr()?.port();
        if saved != Some(port) {
            let state = self.state();
            let mut moved_from = state.moved_from.clone();
            moved_from.extend(saved.filter(|p| !moved_from.contains(p)));
            moved_from.retain(|&p| p != port);
            if let Some(old) = saved {
                log::warn!("tailnet: gateway port {old} is taken; moving to {port}");
            }
            self.save_state(HostState { local_port: Some(port), moved_from, ..state })?;
        }
        let (stop, thread) = self.accept_loop(move || {
            let (s, _) = listener.accept()?;
            let _ = s.set_nodelay(true);
            Ok(s)
        })?;
        log::info!("tailnet: gateway listening on 127.0.0.1:{port}");
        *listening = Some(Listening { stop, port, thread });
        Ok(())
    }

    /// Windows: whether a gateway with this install's key (another goattyd
    /// of this user) listens on loopback `port`.
    #[cfg(not(unix))]
    fn gateway_answers(&self, port: u16) -> bool {
        let addr = (Ipv4Addr::LOCALHOST, port).into();
        let Ok(s) = TcpStream::connect_timeout(&addr, Duration::from_secs(1)) else { return false };
        let _ = s.set_read_timeout(Some(Duration::from_secs(2)));
        crate::gateway::read_greeting(&mut std::io::BufReader::new(s)).is_ok_and(|g| g.key == self.gateway.public_key())
    }

    /// Accept connections with `accept` on a thread of their own, each served
    /// on its own thread, until the returned flag is set (and one more
    /// connection wakes the loop).
    fn accept_loop(
        self: &Arc<Self>,
        accept: impl Fn() -> std::io::Result<GatewayStream> + Send + 'static,
    ) -> Result<(Arc<AtomicBool>, std::thread::JoinHandle<()>)> {
        let stop = Arc::new(AtomicBool::new(false));
        let (host, flag) = (Arc::downgrade(self), stop.clone());
        let thread = std::thread::Builder::new().name("gateway-accept".into()).spawn(move || {
            loop {
                let stream = accept();
                if flag.load(Ordering::SeqCst) {
                    break;
                }
                let Some(host) = host.upgrade() else { break };
                match stream {
                    Ok(s) => {
                        let _ = std::thread::Builder::new().name("gateway-conn".into()).spawn(move || host.serve(s));
                    }
                    Err(e) => {
                        log::warn!("gateway accept: {e}");
                        std::thread::sleep(Duration::from_millis(50));
                    }
                }
            }
        })?;
        Ok((stop, thread))
    }

    #[cfg(unix)]
    fn stop_listening(&self) {
        let Some(l) = self.listening.lock().take() else { return };
        l.stop.store(true, Ordering::SeqCst);
        let _ = UnixStream::connect(&self.socket);
        if std::fs::metadata(&self.socket).is_ok_and(|m| m.ino() == l.ino) {
            let _ = std::fs::remove_file(&self.socket);
        }
    }

    #[cfg(not(unix))]
    fn stop_listening(&self) {
        let Some(l) = self.listening.lock().take() else { return };
        l.stop.store(true, Ordering::SeqCst);
        let woke = TcpStream::connect_timeout(&(Ipv4Addr::LOCALHOST, l.port).into(), Duration::from_secs(1));
        if woke.is_ok() && l.thread.thread().id() != std::thread::current().id() {
            let _ = l.thread.join();
        }
    }

    /// Remember `stream` as `device`'s until the guard is dropped, so revoking
    /// the device (or disabling LAN) can close it. For LAN streams (`Some(gen)`),
    /// verifies atomically under `self.open` that `gen` is still the active LAN
    /// listener generation, rejecting handshakes that finished after `DisableLan`.
    fn register(&self, stream: &AcceptedStream, device: &Device, lan_gen: Option<u64>) -> std::io::Result<Registered<'_>> {
        let cloned = stream.try_clone()?;
        let id = {
            let mut open = self.open.lock();
            if let Some(lg) = lan_gen
                && open.active_lan_gen != Some(lg)
            {
                stream.shutdown();
                return Err(io::Error::new(io::ErrorKind::PermissionDenied, "LAN listener was disabled or replaced"));
            }
            open.next += 1;
            let id = open.next;
            open.streams.push((id, device.key.clone(), lan_gen.is_some(), cloned));
            id
        };
        // Revoked between its handshake and now: nobody else would close it.
        self.close_unpaired();
        Ok(Registered { host: self, id })
    }

    /// Close the connections of devices that aren't paired any more. Their
    /// sessions keep running, as after any lost connection.
    fn close_unpaired(&self) {
        // Read under the lock: a device that pairs and connects meanwhile
        // registers after this.
        let open = self.open.lock();
        let paired = match self.gateway.devices() {
            Ok(d) => d,
            Err(e) => return log::warn!("tailnet: couldn't check which connections to close: {e:#}"),
        };
        for (_, key, _, stream) in open.streams.iter().filter(|(_, key, _, _)| !paired.iter().any(|d| d.key == *key)) {
            log::info!("tailnet: closing a connection of {}, which isn't paired any more", crate::identity::short(key));
            stream.shutdown();
        }
    }

    fn serve(&self, mut stream: GatewayStream) {
        let _ = stream.set_read_timeout(Some(HANDSHAKE_TIMEOUT));
        let _ = stream.set_write_timeout(Some(HANDSHAKE_TIMEOUT));
        let was_open = self.gateway.is_pairing_open();
        match self.gateway.accept(&mut stream) {
            Ok(Accepted::Device(device)) => {
                let _ = stream.set_read_timeout(None);
                let _ = stream.set_write_timeout(None);
                log::info!("tailnet: {} connected", device.name);
                #[cfg(unix)]
                let accepted = AcceptedStream::Unix(stream);
                #[cfg(not(unix))]
                let accepted = AcceptedStream::Tcp(stream);
                let _open = match self.register(&accepted, &device, None) {
                    Ok(o) => o,
                    Err(e) => return log::warn!("tailnet: couldn't serve {}: {e}", device.name),
                };
                if let Some(handler) = self.handler.get() {
                    handler(accepted, None, device);
                }
            }
            Ok(Accepted::EncryptedDevice(device, cipher)) => {
                let _ = stream.set_read_timeout(None);
                let _ = stream.set_write_timeout(None);
                log::info!("tailnet: {} connected (E2E encrypted)", device.name);
                #[cfg(unix)]
                let accepted = AcceptedStream::Unix(stream);
                #[cfg(not(unix))]
                let accepted = AcceptedStream::Tcp(stream);
                let _open = match self.register(&accepted, &device, None) {
                    Ok(o) => o,
                    Err(e) => return log::warn!("tailnet: couldn't serve {}: {e}", device.name),
                };
                if let Some(handler) = self.handler.get() {
                    handler(accepted, Some(cipher), device);
                }
            }
            Ok(Accepted::Done) => {
                if was_open && !self.gateway.is_pairing_open() {
                    self.refresh_lan_ad();
                }
            }
            Err(e) => log::info!("tailnet: gateway handshake failed: {e:#}"),
        }
    }
}

/// Forgets a connection of [`Host::open`] when it ends.
struct Registered<'a> {
    host: &'a Host,
    id: u64,
}

impl Drop for Registered<'_> {
    fn drop(&mut self) {
        self.host.open.lock().streams.retain(|(id, ..)| *id != self.id);
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.stop_lan_listener(true);
        self.stop_listening();
    }
}

#[cfg(test)]
mod lan_tests {
    use std::io::{BufReader, Read, Write};

    use super::*;
    use crate::identity::Identity;

    #[test]
    fn lan_gateway_pairs_with_short_code_and_requires_encryption() {
        let dir = tempfile::tempdir().unwrap();
        let info = HostInfo { name: "homelab".into(), goatty: "0.4.6".into(), protocol: (7, 20) };
        let ts = Tailscale::with_program(dir.path().join("no-tailscale"));
        let h = Arc::new(
            Host::new(ts, Paths::new(dir.path().join("tailnet")), dir.path().join("goattyd.gateway.sock"), info)
                .unwrap()
                .with_lan_test_config(Ipv4Addr::LOCALHOST, false),
        );
        h.start(Box::new(|stream, cipher, _device| {
            #[allow(irrefutable_let_patterns)]
            let AcceptedStream::Tcp(tcp) = stream else { panic!("expected TCP") };
            let cipher = cipher.expect("LAN must be encrypted");
            let (mut r, mut w) = cipher.wrap(tcp.try_clone().unwrap(), tcp);
            let mut buf = [0u8; 4];
            if r.read_exact(&mut buf).is_ok() {
                let _ = w.write_all(&buf);
                let _ = w.flush();
            }
        }));

        // Enable LAN on ephemeral port 0 (no Tailscale needed!).
        let s = h.request(Request::EnableLan { port: Some(0) }).into_result().unwrap();
        assert!(s.lan_available && s.lan_listening);
        assert!(s.lan_port > 0);
        assert!(!s.available);

        // Open pairing window: yields BOTH short_code and v2 PairToken with LAN info.
        let s = h.request(Request::OpenPairing { secs: Some(120) }).into_result().unwrap();
        let win = s.pairing.expect("pairing open");
        let short_code = win.short_code.expect("short code");
        let token_str = win.token.expect("v2 pair token");
        let tok = PairToken::decode(&token_str).unwrap();
        assert!(tok.has_lan() && !tok.has_tailnet());
        assert_eq!(tok.lan_port, s.lan_port);

        // Client pairs with the short code over LAN TCP.
        let me = Identity::generate().unwrap();
        let tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, s.lan_port)).unwrap();
        let mut r = BufReader::new(tcp.try_clone().unwrap());
        let mut w = tcp;
        let greeting = crate::gateway::pair_with_short_code(&mut r, &mut w, &me, "phone", Some(&s.key), &short_code).unwrap();
        assert_eq!(greeting.name, "homelab");

        // Plaintext auth over LAN is rejected.
        let tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, s.lan_port)).unwrap();
        let mut r = BufReader::new(tcp.try_clone().unwrap());
        let mut w = tcp;
        assert!(crate::gateway::authenticate(&mut r, &mut w, &me, &s.key).is_err());

        // Encrypted auth succeeds and exchanges encrypted bytes with the handler.
        let tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, s.lan_port)).unwrap();
        let mut r = BufReader::new(tcp.try_clone().unwrap());
        let mut w = tcp;
        let (_, cipher) = crate::gateway::authenticate_encrypted(&mut r, &mut w, &me, &s.key, true).unwrap();
        let (mut er, mut ew) = cipher.unwrap().wrap(r, w);
        ew.write_all(b"ping").unwrap();
        ew.flush().unwrap();
        let mut back = [0u8; 4];
        er.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"ping");

        // Disable LAN stops the listener cleanly.
        let s = h.request(Request::DisableLan).into_result().unwrap();
        assert!(!s.lan_available && !s.lan_listening);
    }

    /// Six digits over the encrypted LAN listener, whose reads and writes have
    /// a deadline: a human wait outlives it, and cancelling frees the slots.
    #[test]
    fn lan_pairing_with_six_digits_waits_and_notices_a_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let info = HostInfo { name: "homelab".into(), goatty: "0.4.6".into(), protocol: (7, 20) };
        let ts = Tailscale::with_program(dir.path().join("no-tailscale"));
        let timeout = Duration::from_millis(400);
        let h = Arc::new(
            Host::new(ts, Paths::new(dir.path().join("tailnet")), dir.path().join("goattyd.gateway.sock"), info)
                .unwrap()
                .with_lan_test_config(Ipv4Addr::LOCALHOST, false)
                .with_handshake_timeout(timeout),
        );
        h.start(Box::new(|_, _, _| {}));
        let s = h.request(Request::EnableLan { port: Some(0) }).into_result().unwrap();
        h.request(Request::OpenPairing { secs: None }).into_result().unwrap();
        let me = Identity::generate().unwrap();
        let start = || {
            let tcp = TcpStream::connect((Ipv4Addr::LOCALHOST, s.lan_port)).unwrap();
            let mut r = BufReader::new(tcp.try_clone().unwrap());
            let p = crate::gateway::start_pairing(&mut r, &mut &tcp, &me, "phone").unwrap();
            (p, r, tcp)
        };
        let window = || h.status().pairing.unwrap();

        let (_, r, tcp) = start();
        std::thread::sleep(timeout * 2);
        assert_eq!(window().pending.len(), 1, "a slow user isn't a hang-up");
        drop((r, tcp));
        let deadline = Instant::now() + Duration::from_secs(5);
        while !window().pending.is_empty() || h.handshakes.lock().total > 0 {
            assert!(Instant::now() < deadline, "still asking about a phone that cancelled");
            std::thread::sleep(Duration::from_millis(20));
        }
        assert_eq!(window().withdrawn.len(), 1);

        let (p, mut r, _tcp) = start();
        std::thread::sleep(timeout * 2);
        let id = window().pending[0].id;
        h.request(Request::Decide { id, accept: true }).into_result().unwrap();
        p.wait(&mut r).unwrap();
        assert_eq!(h.status().devices[0].key, me.public());
    }

    #[test]
    fn slow_trickle_handshake_hits_absolute_deadline_and_frees_slot() {
        let dir = tempfile::tempdir().unwrap();
        let info = HostInfo { name: "homelab".into(), goatty: "0.4.6".into(), protocol: (7, 20) };
        let ts = Tailscale::with_program(dir.path().join("no-tailscale"));
        let h = Arc::new(
            Host::new(ts, Paths::new(dir.path().join("tailnet")), dir.path().join("goattyd.gateway.sock"), info)
                .unwrap()
                .with_lan_test_config(Ipv4Addr::LOCALHOST, false)
                .with_handshake_timeout(Duration::from_millis(400)),
        );
        h.start(Box::new(|_, _, _| {}));
        let s = h.request(Request::EnableLan { port: Some(0) }).into_result().unwrap();
        let mut client = TcpStream::connect((Ipv4Addr::LOCALHOST, s.lan_port)).unwrap();
        client.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        // Consume greeting so we are in the Hello read phase.
        let mut greeting_buf = [0u8; 1024];
        let _ = client.read(&mut greeting_buf).unwrap();
        let started = Instant::now();
        // Trickle 1 byte every 100ms — previously this would keep resetting the per-read timeout forever.
        for _ in 0..15 {
            if client.write_all(b"{").is_err() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            if h.handshakes.lock().total == 0 {
                break;
            }
        }
        assert!(started.elapsed() < Duration::from_secs(2), "slow trickle outlived absolute deadline");
        let wait_deadline = Instant::now() + Duration::from_secs(1);
        while h.handshakes.lock().total > 0 {
            assert!(Instant::now() < wait_deadline, "handshake slot leaked");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    #[test]
    fn lan_falls_back_to_free_port_when_default_port_is_taken() {
        let dir = tempfile::tempdir().unwrap();
        let info = HostInfo { name: "homelab".into(), goatty: "0.4.6".into(), protocol: (7, 20) };
        let ts = Tailscale::with_program(dir.path().join("no-tailscale"));
        let squatter = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let busy_port = squatter.local_addr().unwrap().port();
        let paths = Paths::new(dir.path().join("tailnet"));
        // Seed state.json so the host's saved default LAN port is the busy one.
        let h = Arc::new(
            Host::new(ts, paths, dir.path().join("goattyd.gateway.sock"), info).unwrap().with_lan_test_config(Ipv4Addr::LOCALHOST, false),
        );
        h.save_state(HostState { lan_port: busy_port, ..h.state() }).unwrap();
        // Implicit port (None) falls back to an available port instead of failing EADDRINUSE.
        let s = h.request(Request::EnableLan { port: None }).into_result().unwrap();
        assert!(s.lan_available && s.lan_listening);
        assert_ne!(s.lan_port, busy_port);
        assert!(s.lan_port > 0);
        // Explicit --port on a busy port still returns an error.
        assert!(h.request(Request::EnableLan { port: Some(busy_port) }).into_result().is_err());
        drop(squatter);
    }

    #[test]
    fn lan_spawn_failure_rolls_back_and_releases_earlier_port_without_wakeup() {
        let dir = tempfile::tempdir().unwrap();
        let info = HostInfo { name: "homelab".into(), goatty: "0.4.6".into(), protocol: (7, 20) };
        let ts = Tailscale::with_program(dir.path().join("no-tailscale"));
        let h = Arc::new(
            Host::new(ts, Paths::new(dir.path().join("tailnet")), dir.path().join("goattyd.gateway.sock"), info)
                .unwrap()
                .with_lan_test_config(Ipv4Addr::LOCALHOST, false),
        );
        let l1 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port1 = l1.local_addr().unwrap().port();
        l1.set_nonblocking(true).unwrap();
        let l2 = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        l2.set_nonblocking(true).unwrap();

        let stop = Arc::new(AtomicBool::new(false));
        h.open.lock().active_lan_gen = Some(1);
        let mut calls = 0usize;
        let ended = Arc::new(AtomicBool::new(false));
        let err = h
            .spawn_lan_accept_threads(vec![(Ipv4Addr::LOCALHOST, l1), (Ipv4Addr::LOCALHOST, l2)], port1, 1, &stop, |name, f| {
                calls += 1;
                if calls == 2 {
                    Err(io::Error::other("simulated thread spawn failure"))
                } else {
                    let ended = ended.clone();
                    std::thread::Builder::new().name(name).spawn(move || {
                        f();
                        ended.store(true, Ordering::SeqCst);
                    })
                }
            })
            .unwrap_err();
        assert!(format!("{err:#}").contains("simulated thread spawn failure"), "{err:#}");
        assert!(stop.load(Ordering::SeqCst));
        assert!(h.open.lock().active_lan_gen.is_none());
        // The earlier listener is gone when the rollback returns, without any wake-up connect.
        assert!(ended.load(Ordering::SeqCst), "the rollback didn't wait for the earlier accept thread");
        // Its port may stay taken a little longer: a program another test is
        // starting holds a copy of the listener until its `exec`.
        let deadline = Instant::now() + Duration::from_secs(5);
        while let Err(e) = TcpListener::bind((Ipv4Addr::LOCALHOST, port1)) {
            assert!(Instant::now() < deadline, "earlier listener port {port1} was not released on rollback: {e}");
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

#[cfg(all(test, windows))]
mod tests {
    use std::io::BufReader;

    use super::*;

    fn host(root: &Path) -> Arc<Host> {
        let info = HostInfo { name: "desk".into(), goatty: "0.1.0".into(), protocol: (7, 12) };
        let ts = Tailscale::with_program(root.join("no-tailscale.exe"));
        Arc::new(Host::new(ts, Paths::new(root.join("tailnet")), root.join("goattyd.gateway.sock"), info).unwrap())
    }

    fn probe(port: u16) -> crate::gateway::Probe {
        let s = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        crate::gateway::probe(&mut BufReader::new(s.try_clone().unwrap()), &mut &s).unwrap()
    }

    #[test]
    fn the_gateway_listens_on_a_loopback_port_it_keeps() {
        let dir = tempfile::tempdir().unwrap();
        let h = host(dir.path());
        h.listen().unwrap();
        let port = h.state().local_port.expect("the port is saved");
        assert_eq!(h.target(), Some(Target::Loopback(port)));
        assert_eq!(probe(port).greeting.key, h.gateway.public_key());
        let other = host(dir.path());
        assert!(other.listen().is_err());
        h.stop_listening();
        drop(h);

        let h = host(dir.path());
        h.listen().unwrap();
        assert_eq!(h.state().local_port, Some(port));
        assert_eq!(probe(port).greeting.key, h.gateway.public_key());
        h.stop_listening();
        drop(h);

        let squatter = TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
        let h = host(dir.path());
        h.listen().unwrap();
        let moved = h.state().local_port.unwrap();
        assert_ne!(moved, port);
        assert_eq!(h.state().moved_from, [port]);
        assert_eq!(h.targets(), [Target::Loopback(moved), Target::Loopback(port)]);
        h.stop_listening();
        drop(h);

        let h = host(dir.path());
        h.listen().unwrap();
        assert_eq!(h.targets(), [Target::Loopback(moved), Target::Loopback(port)]);
        h.prune_moved();
        assert_eq!(h.state().moved_from, [port]);
        h.stop_listening();
        drop(h);

        let squatter2 = TcpListener::bind((Ipv4Addr::LOCALHOST, moved)).unwrap();
        let h = host(dir.path());
        h.listen().unwrap();
        let third = h.state().local_port.unwrap();
        assert!(third != moved && third != port);
        assert_eq!(h.targets(), [Target::Loopback(third), Target::Loopback(port), Target::Loopback(moved)]);
        drop((squatter, squatter2));
    }
}

#[cfg(all(test, unix))]
mod unix_tests {
    use super::*;

    fn host(root: &Path) -> Arc<Host> {
        let info = HostInfo { name: "desk".into(), goatty: "0.1.0".into(), protocol: (7, 12) };
        let ts = Tailscale::with_program(root.join("no-tailscale"));
        Arc::new(Host::new(ts, Paths::new(root.join("tailnet")), root.join("goattyd.gateway.sock"), info).unwrap())
    }

    #[test]
    fn check_skips_while_changing_and_rebinds_a_vanished_socket() {
        let dir = tempfile::tempdir().unwrap();
        let h = host(dir.path());
        h.listen().unwrap();
        h.save_state(HostState { available: true, ..h.state() }).unwrap();
        assert!(h.socket().exists());

        let guard = h.changing.lock();
        h.stop_listening();
        assert!(!h.socket().exists());

        let h2 = h.clone();
        std::thread::spawn(move || h2.check()).join().unwrap();
        assert!(!h.socket().exists());
        assert!(h.listening.lock().is_none());
        drop(guard);

        h.check();
        assert!(h.socket().exists());

        std::fs::remove_file(h.socket()).unwrap();
        h.check();
        assert!(h.socket().exists());
        assert_eq!(h.listening.lock().as_ref().map(|l| l.ino), std::fs::metadata(h.socket()).ok().map(|m| m.ino()));
        assert!(UnixStream::connect(h.socket()).is_ok());
    }
}

/// Revoking a device ends the connections it has.
#[cfg(test)]
mod revoke_tests {
    use std::io::{BufReader, Read, Write};

    use super::*;
    use crate::gateway::authenticate;
    use crate::identity::Identity;

    fn connect(h: &Host) -> GatewayStream {
        #[cfg(unix)]
        let s = UnixStream::connect(h.socket()).unwrap();
        #[cfg(not(unix))]
        let s = std::net::TcpStream::connect((std::net::Ipv4Addr::LOCALHOST, h.state().local_port.unwrap())).unwrap();
        s.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        s
    }

    fn login(h: &Host, me: &Identity) -> Result<GatewayStream> {
        let s = connect(h);
        authenticate(&mut BufReader::new(s.try_clone().unwrap()), &mut &s, me, &h.gateway.public_key())?;
        Ok(s)
    }

    /// The host still answers on `s` (its handler echoes).
    fn echoes(mut s: &GatewayStream) -> bool {
        let mut buf = [0u8; 2];
        s.write_all(b"hi").and_then(|()| s.read_exact(&mut buf)).is_ok() && &buf == b"hi"
    }

    /// The host closed `s` (rather than the read timing out), maybe after
    /// sending something, like its greeting.
    fn closed(mut s: &GatewayStream) -> bool {
        use std::io::ErrorKind::{TimedOut, WouldBlock};
        loop {
            match s.read(&mut [0u8; 64]) {
                Ok(0) => return true,
                Ok(_) => {}
                Err(e) => return !matches!(e.kind(), TimedOut | WouldBlock),
            }
        }
    }

    #[test]
    fn revoking_closes_open_connections() {
        let dir = tempfile::tempdir().unwrap();
        let info = HostInfo { name: "desk".into(), goatty: "0.1.0".into(), protocol: (7, 12) };
        let ts = Tailscale::with_program(dir.path().join("no-tailscale"));
        let h = Arc::new(Host::new(ts, Paths::new(dir.path().join("tailnet")), dir.path().join("gateway.sock"), info).unwrap());
        let _ = h.handler.set(Box::new(|s, _cipher, _| {
            let mut buf = [0u8; 16];
            match s {
                #[cfg(unix)]
                AcceptedStream::Unix(mut s) => {
                    while let Ok(n @ 1..) = s.read(&mut buf) {
                        let _ = s.write_all(&buf[..n]);
                    }
                }
                AcceptedStream::Tcp(mut s) => {
                    while let Ok(n @ 1..) = s.read(&mut buf) {
                        let _ = s.write_all(&buf[..n]);
                    }
                }
            }
        }));
        h.listen().unwrap();

        let (phone, laptop) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        h.gateway.authorize_device(&phone.public(), "phone", None).unwrap();
        h.gateway.authorize_device(&laptop.public(), "laptop", None).unwrap();
        let (p1, p2, l) = (login(&h, &phone).unwrap(), login(&h, &phone).unwrap(), login(&h, &laptop).unwrap());
        assert!(echoes(&p1) && echoes(&p2) && echoes(&l));

        h.request(Request::Revoke { key: phone.public()[..8].into() }).into_result().unwrap();
        assert!(closed(&p1) && closed(&p2), "every connection of the phone");
        assert!(echoes(&l), "nobody else's");
        assert!(login(&h, &phone).is_err());

        // `Leave` ends the rest, also when Tailscale can't be asked.
        let _ = h.request(Request::Leave);
        assert!(closed(&l));
        let deadline = std::time::Instant::now() + Duration::from_secs(5);
        while !h.open.lock().streams.is_empty() {
            assert!(std::time::Instant::now() < deadline, "ended connections are forgotten");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_device_revoked_while_it_connects_is_closed_too() {
        let dir = tempfile::tempdir().unwrap();
        let info = HostInfo { name: "desk".into(), goatty: "0.1.0".into(), protocol: (7, 12) };
        let ts = Tailscale::with_program(dir.path().join("no-tailscale"));
        let h = Arc::new(Host::new(ts, Paths::new(dir.path().join("tailnet")), dir.path().join("gateway.sock"), info).unwrap());
        h.listen().unwrap();
        // Its handshake went through, then it was revoked, then it registers.
        let gone = Device::new(&Identity::generate().unwrap().public(), "phone");
        let theirs = connect(&h);
        #[cfg(unix)]
        let accepted = AcceptedStream::Unix(theirs.try_clone().unwrap());
        #[cfg(not(unix))]
        let accepted = AcceptedStream::Tcp(theirs.try_clone().unwrap());
        let _open = h.register(&accepted, &gone, None).unwrap();
        assert!(closed(&theirs));
    }
}

#[cfg(test)]
mod access_tests {
    use super::*;
    use crate::identity::Identity;

    fn host(root: &Path) -> Arc<Host> {
        let info = HostInfo { name: "desk".into(), goatty: "0".into(), protocol: (1, 1) };
        let ts = Tailscale::with_program(root.join("no-tailscale"));
        let h = Host::new(ts, Paths::new(root.join("tailnet")), root.join("g.sock"), info).unwrap();
        // Pairing needs one of the two; the listener isn't what's tested.
        h.save_state(HostState { lan: true, ..HostState::default() }).unwrap();
        Arc::new(h)
    }

    fn known(key: &str, dns: &str) -> KnownHost {
        KnownHost {
            dns: dns.into(),
            name: "laptop".into(),
            addr: "100.64.0.7".into(),
            addr6: String::new(),
            port: 7422,
            key: key.into(),
            paired_unix: 0,
            lan_addr: Some("192.168.1.9".into()),
            lan_port: Some(7422),
            encrypted: true,
            aliases: vec!["other.ts.net".into()],
        }
    }

    fn status(r: Reply) -> NetStatus {
        r.into_result().unwrap()
    }

    #[test]
    fn only_a_device_that_may_share_lets_others_in() {
        let dir = tempfile::tempdir().unwrap();
        let h = host(dir.path());
        let (phone, tablet) = (Identity::generate().unwrap().public(), Identity::generate().unwrap().public());
        h.gateway.authorize_device(&phone, "phone", None).unwrap();
        h.gateway.authorize_device(&tablet, "tablet", Some("phone".into())).unwrap();
        let as_phone = Caller::Device(&phone);

        // The host's user opened pairing: the phone doesn't see the code.
        assert!(status(h.request(Request::OpenPairing { secs: None })).pairing.is_some());
        let seen = status(h.request_from(as_phone, Request::Status));
        assert!(seen.pairing.is_none() && !seen.may_share() && seen.access.unwrap().setup);
        for req in [
            Request::OpenPairing { secs: None },
            Request::ClosePairing,
            Request::Decide { id: 1, accept: true },
            Request::AuthorizeDevice { key: Identity::generate().unwrap().public(), name: "x".into() },
        ] {
            assert!(h.request_from(as_phone, req).into_result().unwrap_err().to_string().contains("allow it on desk"));
        }

        // It can't choose for others, and one let in by a device can't choose at all.
        assert!(h.request_from(as_phone, Request::SetAccess { key: tablet.clone(), share: true }).into_result().is_err());
        let own = Request::SetAccess { key: tablet.clone(), share: true };
        assert!(h.request_from(Caller::Device(&tablet), own.clone()).into_result().is_err());
        // The host's user can.
        assert!(status(h.request(own)).devices.iter().all(|d| d.share == (d.name == "tablet")));

        // Right after pairing the phone may choose for itself.
        let own = |share| Request::SetAccess { key: phone.clone(), share };
        assert!(status(h.request_from(as_phone, own(true))).may_share());
        assert!(status(h.request_from(as_phone, Request::OpenPairing { secs: None })).pairing.is_some());
        // Who pairs now was let in by the phone.
        let new = Request::AuthorizeDevice { key: Identity::generate().unwrap().public(), name: "x".into() };
        let devices = status(h.request_from(as_phone, new)).devices;
        assert_eq!(devices.iter().find(|d| d.name == "x").unwrap().shared_by.as_deref(), Some("phone"));

        // Later it can only give the right up.
        let path = h.paths.devices();
        let mut d = crate::pairing::Devices::load(&path).unwrap();
        d.devices.iter_mut().for_each(|d| d.paired_unix -= crate::pairing::SETUP_WINDOW_SECS);
        d.save(&path).unwrap();
        assert!(!status(h.request_from(as_phone, own(false))).may_share());
        assert!(h.request_from(as_phone, own(true)).into_result().is_err());
        // A device that isn't paired any more may do nothing of it.
        h.gateway.revoke(&phone).unwrap();
        assert!(!h.access(as_phone).share);
    }

    #[test]
    fn a_device_adds_only_itself_and_never_takes_a_known_computers_place() {
        let dir = tempfile::tempdir().unwrap();
        let h = host(dir.path());
        let (me, other) = (Identity::generate().unwrap().public(), Identity::generate().unwrap().public());
        let introduce = |key: &str, dns: &str| Request::Introduce { host: Box::new(known(key, dns)) };
        assert!(h.request_from(Caller::Device(&me), introduce(&other, "laptop.ts.net")).into_result().is_err());
        status(h.request_from(Caller::Device(&me), introduce(&me, "Laptop.ts.net.")));
        let list = || KnownHosts::load(&h.paths.hosts()).unwrap().hosts;
        assert_eq!((list()[0].dns.as_str(), list()[0].key == me, list()[0].aliases.len()), ("laptop.ts.net", true, 0));
        assert!(h.request_from(Caller::Device(&other), introduce(&other, "laptop.ts.net")).into_result().is_err());
        assert!(h.request(introduce(&h.gateway.public_key(), "desk.ts.net")).into_result().is_err());
        assert_eq!(list().len(), 1);

        // Another name for an id, or a public address, isn't taken.
        let lan = checked_introduction(KnownHost { dns: "lan:0000".into(), ..known(&other, "") }).unwrap();
        assert_eq!((lan.dns, lan.port, lan.addr.as_str()), (crate::pairing::lan_host_id(&other), 0, ""));
        assert!(checked_introduction(KnownHost { lan_addr: Some("8.8.8.8".into()), ..known(&other, "x.ts.net") }).is_err());
        assert!(checked_introduction(KnownHost { lan_addr: None, port: 0, ..known(&other, "x.ts.net") }).is_err());
    }
}
