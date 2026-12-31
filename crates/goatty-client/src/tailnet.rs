//! The client side of goatty over the local network (LAN) and the user's
//! tailnet: connect to a paired host ([`connect`], behind
//! [`crate::Endpoint::Tailnet`]), discover peers running `goattyd` on LAN
//! and/or Tailscale ([`discover_all`], [`discover`], [`discover_lan`]), and
//! pair with one ([`pair_with_short_code`], [`pair_with_token`], [`Pairing`]).
//!
//! * **Tailscale**: plain TCP when Tailscale has a TUN device, else
//!   `tailscale nc` (`goatty_net::link`). Negotiates end-to-end
//!   ChaCha20-Poly1305 encryption automatically with daemons that support it,
//!   staying backward-compatible with older daemons over WireGuard.
//! * **LAN**: direct TCP with mandatory end-to-end ChaCha20-Poly1305
//!   encryption (ephemeral X25519 bound into the Ed25519 handshake). Works
//!   without SSH or Tailscale — including from mobile apps (Android/iOS).
//! * **Embedded clients** (mobile apps without the `tailscale` command that
//!   open connections themselves and keep keys/hosts in app storage):
//!   [`embedded`].

use std::io::{BufReader, Read, Write};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use goatty_net::api::{NetStatus, Request, RouteStatus};
use goatty_net::crypto::SessionCipher;
use goatty_net::discovery::{DiscoveredDevice, LanEndpoint};
use goatty_net::gateway::{self, GatewayError, Refusal};
use goatty_net::identity::Identity;
use goatty_net::link::{self, Deadline, DialTarget, Link, Mode};
use goatty_net::pairing::{KnownHost, KnownHosts, PairToken, lan_host_id};
use goatty_net::tailscale::{Node, Permission, State, Status, Tailscale, parse_host_port};
use goatty_net::{DEFAULT_PORT, Paths};
use parking_lot::Mutex;

use crate::transport::{CloseHandle, Closer, StderrTail, TailnetTarget, Transport};

pub mod embedded;
mod share;

pub use share::{MAX_SHARED_CODES, code_for_another, open_both_ways};

/// How long connecting plus the gateway handshake may take.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
/// Shorter timeout when trying a cached LAN IP before falling back to mDNS/Tailscale.
const LAN_CONNECT_TIMEOUT: Duration = Duration::from_secs(3);

/// Finish authenticating an open [`Link`] and wrap it in a [`Transport`]
/// (applying ChaCha20-Poly1305 E2E encryption whenever negotiated). Returns the
/// transport and whether E2E encryption was negotiated.
fn finish_connect(l: Link, identity: &Identity, pinned_key: &str, require_encryption: bool) -> Result<(Transport, bool)> {
    let stderr = l.stderr.clone();
    let closer = l.closer.clone();
    let mut reader = BufReader::with_capacity(256 << 10, l.reader);
    let mut writer = l.writer;
    let cipher: Option<SessionCipher> = {
        let _deadline = Deadline::start(&closer, CONNECT_TIMEOUT);
        match gateway::authenticate_encrypted(&mut reader, &mut writer, identity, pinned_key, require_encryption) {
            Ok((_greeting, cipher)) => cipher,
            Err(e) => {
                closer.close();
                let said = stderr.lock().last().cloned();
                return Err(match said {
                    Some(line) if e.downcast_ref::<GatewayError>().is_none() => e.context(format!("tailscale nc: {line}")),
                    _ => e,
                });
            }
        }
    };
    let encrypted = cipher.is_some();
    let (reader, writer): (BufReader<Box<dyn Read + Send>>, Box<dyn Write + Send>) = match cipher {
        Some(c) => {
            // Wrap `reader` directly (not `into_inner`) so any bytes buffered
            // right after `Answer::Welcome\n` are decrypted in order.
            let (er, ew) = c.wrap(reader, writer);
            (BufReader::with_capacity(256 << 10, Box::new(er)), Box::new(ew))
        }
        None => (reader, writer),
    };
    Ok((
        Transport {
            reader,
            writer,
            closer: Closer(std::sync::Arc::new(Mutex::new(Some(CloseHandle::Net(closer))))),
            stderr: StderrTail::default(),
        },
        encrypted,
    ))
}

/// Whether `e` is an explicit refusal from the host itself (such as `NotPaired`
/// or `TooMany`), as opposed to a transport failure, `NotGoatty`, or a
/// `HostKeyChanged` caused by DHCP reassigning a cached IP to another machine.
fn is_host_refusal(e: &anyhow::Error) -> bool {
    GatewayError::refusal(e).is_some()
}

/// Try connecting to `host` over the local network (encrypted TCP). If the
/// cached LAN IP fails (including DHCP reassignment to another host or service),
/// queries mDNS for all candidates matching `host.key`, authenticates FIRST,
/// and updates `hosts.json` only after authentication succeeds.
fn connect_lan(paths: &Paths, host: &KnownHost, identity: &Identity) -> Result<Transport> {
    let cached = host.lan_addr.as_deref().zip(host.lan_port).filter(|(a, p)| !a.is_empty() && *p > 0);
    let mut last_err = None;
    if let Some((addr, port)) = cached {
        match link::open(&Tailscale::system(), Mode::Direct, addr, port, LAN_CONNECT_TIMEOUT)
            .and_then(|l| finish_connect(l, identity, &host.key, true))
        {
            Ok((tr, encrypted)) => {
                if encrypted && !host.encrypted {
                    let mut updated = host.clone();
                    updated.encrypted = true;
                    let _ = pin_host(paths, updated);
                }
                return Ok(tr);
            }
            Err(e) => {
                // Only abort immediately on an explicit refusal from the pinned host.
                if is_host_refusal(&e) {
                    return Err(e);
                }
                last_err = Some(e);
            }
        }
    }
    // Cached IP unreachable or reassigned: check mDNS and try every candidate for this key.
    let found = goatty_net::lan::discover_lan(Duration::from_millis(1200), Some(&identity.public()));
    for peer in found.into_iter().filter(|p| p.key == host.key) {
        match link::open(&Tailscale::system(), Mode::Direct, &peer.addr, peer.port, CONNECT_TIMEOUT)
            .and_then(|l| finish_connect(l, identity, &host.key, true))
        {
            Ok((tr, _)) => {
                // Persist the newly discovered LAN address ONLY after the pinned key authenticated.
                let mut updated = host.clone();
                updated.lan_addr = Some(peer.addr);
                updated.lan_port = Some(peer.port);
                updated.encrypted = true;
                let _ = pin_host(paths, updated);
                return Ok(tr);
            }
            Err(e) => {
                if is_host_refusal(&e) {
                    return Err(e);
                }
                last_err = Some(e);
            }
        }
    }
    Err(last_err.unwrap_or_else(|| anyhow::anyhow!("{} isn't reachable on the local network right now", host.name)))
}

/// Open a transport to a paired host (Tailscale, LAN, or both): performs the
/// gateway handshake with this device's key (pinning the host's key) and wraps
/// the stream in ChaCha20-Poly1305 encryption when negotiated.
pub(crate) fn connect(t: &TailnetTarget) -> Result<Transport> {
    if let Some(e) = &t.embedded {
        let candidates = DialTarget::candidates_for_host(&e.host);
        let mut last_err = None;
        for (target, is_lan) in candidates {
            let require_enc = is_lan || e.host.encrypted;
            match e
                .dialer
                .dial(&target, CONNECT_TIMEOUT)
                .and_then(Link::tcp)
                .and_then(|l| finish_connect(l, &e.identity, &e.host.key, require_enc))
            {
                Ok((tr, _)) => return Ok(tr),
                Err(err) => {
                    if is_host_refusal(&err) || matches!(err.downcast_ref(), Some(GatewayError::HostKeyChanged { .. })) && !is_lan {
                        return Err(err);
                    }
                    last_err = Some(err);
                }
            }
        }
        return Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no reachable address for {}", e.host.name)));
    }
    let paths = t.paths.as_ref().context("no $HOME: goatty keeps this computer's device key there")?;
    let hosts = KnownHosts::load(&paths.hosts())?;
    let Some(host) = hosts.get(&t.dns).or_else(|| hosts.find(&t.dns)).cloned() else {
        bail!(GatewayError::Refused {
            code: Refusal::NotPaired,
            reason: format!("this computer isn't paired with {}: pair it first", t.name),
        });
    };
    let identity = Identity::load_or_create(&paths.key())?;

    // 1. LAN-only host: connect directly over encrypted LAN TCP (no Tailscale needed).
    if host.is_lan_only() {
        return connect_lan(paths, &host, &identity);
    }

    // 2. Host has Tailscale info: check Tailscale CLI state.
    let ts_state = t.tailscale.detect();
    if let State::Running(status) = &ts_state {
        let peer = status.peer(&host.dns).or_else(|| status.find_peer(&host.dns));
        let peer_online = peer.is_none_or(|p| p.online);
        if peer_online {
            let addr = peer.and_then(Node::addr).map(String::from).or_else(|| (!host.addr.is_empty()).then(|| host.addr.clone()));
            if let Some(addr) = addr {
                let port = if host.port > 0 { host.port } else { DEFAULT_PORT };
                match link::open(&t.tailscale, Mode::for_tun(status.tun), &addr, port, CONNECT_TIMEOUT)
                    .and_then(|l| finish_connect(l, &identity, &host.key, host.encrypted))
                {
                    Ok((tr, encrypted)) => {
                        if encrypted && !host.encrypted {
                            let mut updated = host.clone();
                            updated.encrypted = true;
                            let _ = pin_host(paths, updated);
                        }
                        return Ok(tr);
                    }
                    Err(e) => {
                        if is_host_refusal(&e) || matches!(e.downcast_ref(), Some(GatewayError::HostKeyChanged { .. })) || !host.has_lan() {
                            return Err(e);
                        }
                        log::info!("tailnet connect to {} failed ({e:#}); falling back to LAN", host.name);
                        return connect_lan(paths, &host, &identity);
                    }
                }
            }
        } else if host.has_lan() {
            return connect_lan(paths, &host, &identity);
        } else if let Some(p) = peer {
            bail!("{} is offline on your tailnet", p.name);
        }
    }

    // 3. Tailscale isn't running: if the host also has a LAN address, try LAN.
    //    When the Tailscale CLI isn't installed (e.g. mobile VPN TUN), keep
    //    falling through to step 4 (direct Tailscale IP) on LAN transport error.
    let mut lan_err = None;
    if host.has_lan() {
        match connect_lan(paths, &host, &identity) {
            Ok(tr) => return Ok(tr),
            Err(e) => {
                if is_host_refusal(&e) || !matches!(ts_state, State::NotInstalled) || host.addr.is_empty() {
                    return Err(e);
                }
                lan_err = Some(e);
            }
        }
    }

    // 4. Mobile / no-CLI fallback: when `tailscale` CLI isn't installed (e.g.
    //    Android/iOS VPN TUN) but the pinned host has a direct IP address, try
    //    direct TCP to that address before failing.
    if matches!(ts_state, State::NotInstalled) && !host.addr.is_empty() {
        let port = if host.port > 0 { host.port } else { DEFAULT_PORT };
        let l = link::open(&t.tailscale, Mode::Direct, &host.addr, port, CONNECT_TIMEOUT)?;
        let (tr, encrypted) = finish_connect(l, &identity, &host.key, host.encrypted)?;
        if encrypted && !host.encrypted {
            let mut updated = host.clone();
            updated.encrypted = true;
            let _ = pin_host(paths, updated);
        }
        return Ok(tr);
    }

    if let Some(e) = lan_err {
        return Err(e);
    }

    bail!("{}", ts_state.describe())
}

/// Direct TCP connect to a paired host by explicit `addr:port` and pinned
/// `host_key` (for mobile apps that manage discovery or Tailscale VPN TUN
/// directly without invoking the `tailscale` CLI).
pub fn connect_direct(paths: &Paths, addr: &str, port: u16, pinned_key: &str, require_encryption: bool) -> Result<Transport> {
    let identity = Identity::load_or_create(&paths.key())?;
    let l = link::open(&Tailscale::system(), Mode::Direct, addr, port, CONNECT_TIMEOUT)?;
    let (tr, _) = finish_connect(l, &identity, pinned_key, require_encryption)?;
    Ok(tr)
}

/// The pinned hosts (hosts this computer paired with).
pub fn known_hosts(paths: &Paths) -> Vec<KnownHost> {
    KnownHosts::load(&paths.hosts()).map(|h| h.hosts).unwrap_or_default()
}

/// Look up a paired host by MagicDNS name, friendly host name, Tailscale IP,
/// or LAN IP.
pub fn find_known_host(paths: &Paths, query: &str) -> Option<KnownHost> {
    KnownHosts::load(&paths.hosts()).ok()?.find(query).cloned()
}

/// Forget a paired host on this computer (the host keeps this device until
/// it's revoked there). Accepts MagicDNS name, friendly name, Tailscale IP,
/// or LAN IP.
pub fn forget(paths: &Paths, target: &str) -> Result<bool> {
    let mut hosts = KnownHosts::load(&paths.hosts())?;
    let key = hosts.find(target).map(|h| h.dns.clone()).unwrap_or_else(|| target.to_string());
    let removed = hosts.remove(&key);
    if removed {
        hosts.save(&paths.hosts())?;
    }
    Ok(removed)
}

/// A peer found on the tailnet that runs goatty.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Found {
    pub node: Node,
    pub probe: gateway::Probe,
    /// This computer paired with it (and the key still matches).
    pub paired: bool,
    /// It shows another key than the one pinned: reinstalled, or not the
    /// same host.
    pub key_changed: bool,
}

/// A host discovered on the LAN, on Tailscale, or on both, enriched with this
/// computer's pairing status.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FoundDevice {
    pub device: DiscoveredDevice,
    /// This computer paired with it (and the key still matches).
    pub paired: bool,
    /// It shows another key than the one pinned: reinstalled, or not the same host.
    pub key_changed: bool,
    /// The pinned `KnownHost::dns` identifier if paired.
    pub known_dns: Option<String>,
}

/// What discovery saw across Tailscale and the local network (LAN).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Discovery {
    pub tailscale: State,
    /// Tailscale-discovered peers (kept for compatibility with existing callers).
    pub found: Vec<Found>,
    /// Unified discovered devices across LAN and Tailscale (deduplicated by key).
    pub devices: Vec<FoundDevice>,
    /// Discovery could tell the user's own devices from others' (it can't
    /// from a tagged node, and then lists everyone's).
    pub owner_known: bool,
}

/// Read this computer's existing public key if `device.key` already exists
/// (without creating a new key file on a read-only discovery scan).
fn existing_public_key(paths: &Paths) -> Option<String> {
    paths.key().exists().then(|| Identity::load_or_create(&paths.key()).ok().map(|i| i.public())).flatten()
}

/// The online Tailscale peers that answer as a goatty gateway on `port`
/// (the user's own unless `all_users`). Probes in parallel; takes up to a few
/// seconds. Does not run LAN mDNS discovery; use [`discover_all`] for both.
pub fn discover(ts: &Tailscale, paths: &Paths, port: u16, all_users: bool) -> Discovery {
    discover_all(Some(ts), paths, port, all_users, true, false)
}

/// Run Tailscale discovery and/or LAN mDNS discovery in parallel, returning
/// unified deduplicated [`FoundDevice`]s. Works even when Tailscale is not
/// installed (`ts = None` or `State::NotInstalled`).
pub fn discover_all(
    ts: Option<&Tailscale>,
    paths: &Paths,
    port: u16,
    all_users: bool,
    discover_tailscale: bool,
    discover_lan: bool,
) -> Discovery {
    let hosts = known_hosts(paths);
    let my_key = existing_public_key(paths);
    let unified = goatty_net::discovery::discover_all(ts, my_key.as_deref(), port, all_users, discover_tailscale, discover_lan);
    let found: Vec<Found> = unified
        .ts_peers
        .into_iter()
        .map(|p| {
            let pinned = hosts.iter().find(|h| h.dns == p.node.dns || h.key == p.probe.greeting.key);
            Found {
                paired: pinned.is_some_and(|h| h.key == p.probe.greeting.key),
                key_changed: pinned.is_some_and(|h| h.key != p.probe.greeting.key),
                node: p.node,
                probe: p.probe,
            }
        })
        .collect();
    let devices: Vec<FoundDevice> = unified
        .devices
        .into_iter()
        .map(|d| {
            let id = d.host_id();
            let pinned = hosts.iter().find(|h| h.key == d.key || h.dns == id);
            let paired = pinned.is_some_and(|h| h.key == d.key);
            let key_changed = pinned.is_some_and(|h| h.key != d.key);
            let known_dns = pinned.map(|h| h.dns.clone());
            FoundDevice { device: d, paired, key_changed, known_dns }
        })
        .collect();
    Discovery { tailscale: unified.tailscale, found, devices, owner_known: unified.owner_known }
}

/// Discover `goattyd` hosts on the local network (LAN) via mDNS only (no
/// `tailscale` CLI required — suitable for mobile apps and LAN-only setups).
pub fn discover_lan(paths: &Paths, timeout: Duration) -> Vec<FoundDevice> {
    let hosts = known_hosts(paths);
    let my_key = existing_public_key(paths);
    let lan_peers = goatty_net::discovery::discover_lan_verified(timeout, my_key.as_deref());
    let devices = goatty_net::discovery::merge_discovered(Vec::new(), DEFAULT_PORT, lan_peers);
    devices
        .into_iter()
        .map(|d| {
            let id = d.host_id();
            let pinned = hosts.iter().find(|h| h.key == d.key || h.dns == id);
            FoundDevice {
                paired: pinned.is_some_and(|h| h.key == d.key),
                key_changed: pinned.is_some_and(|h| h.key != d.key),
                known_dns: pinned.map(|h| h.dns.clone()),
                device: d,
            }
        })
        .collect()
}

/// A pairing in progress: show [`Self::code`], let the host's user confirm
/// it there ([`Self::wait`]), and once this computer's user confirmed the
/// same code here, [`Self::pin`] the host.
pub struct Pairing {
    pub code: String,
    /// The host's name as it introduced itself.
    pub host_name: String,
    node: Option<Node>,
    port: u16,
    lan: Option<LanEndpoint>,
    key: String,
    paths: Paths,
    reader: BufReader<Box<dyn Read + Send>>,
    _writer: Box<dyn Write + Send>,
    closer: link::Closer,
    inner: gateway::Pairing,
}

impl Pairing {
    /// Ask Tailscale `node` to pair (its pairing window must be open),
    /// introducing this computer as `my_name`. Returns once both sides know
    /// the 6-digit confirmation code.
    pub fn start(ts: &Tailscale, paths: &Paths, status: &Status, node: &Node, port: u16, my_name: &str) -> Result<Self> {
        let identity = Identity::load_or_create(&paths.key())?;
        let addr = node.addr().with_context(|| format!("{} has no tailnet address", node.name))?;
        let l = link::open(ts, Mode::for_tun(status.tun), addr, port, CONNECT_TIMEOUT)?;
        Self::from_link(l, paths, &identity, my_name, Some(node.clone()), port, None)
    }

    /// Ask a direct LAN host (`addr:port`) to pair using the interactive
    /// 6-digit confirmation code (no Tailscale needed).
    pub fn start_direct(paths: &Paths, addr: &str, port: u16, my_name: &str) -> Result<Self> {
        let identity = Identity::load_or_create(&paths.key())?;
        let l = link::open(&Tailscale::system(), Mode::Direct, addr, port, CONNECT_TIMEOUT)?;
        Self::from_link(l, paths, &identity, my_name, None, 0, Some(LanEndpoint { addr: addr.to_string(), port }))
    }

    /// Ask a discovered device (LAN, Tailscale, or both) to pair using the
    /// interactive 6-digit confirmation code. Prefers LAN when available,
    /// completing the gateway handshake on each route before falling back so
    /// userspace `tailscale nc` failures still fall back cleanly.
    pub fn start_device(
        ts: Option<&Tailscale>,
        paths: &Paths,
        status: Option<&Status>,
        device: &DiscoveredDevice,
        my_name: &str,
    ) -> Result<Self> {
        let identity = Identity::load_or_create(&paths.key())?;
        let (ts_node, ts_port) = match &device.tailscale {
            Some(te) => (Some(te.node.clone()), te.port),
            None => (None, 0),
        };
        let mut last_err = None;
        if let Some(lan) = &device.lan {
            match link::open(&Tailscale::system(), Mode::Direct, &lan.addr, lan.port, LAN_CONNECT_TIMEOUT)
                .and_then(|l| Self::from_link(l, paths, &identity, my_name, ts_node.clone(), ts_port, Some(lan.clone())))
            {
                Ok(p) => return Ok(p),
                Err(e) => {
                    if is_host_refusal(&e) {
                        return Err(e);
                    }
                    last_err = Some(e);
                }
            }
        }
        if let (Some(ts), Some(status), Some(te)) = (ts, status, &device.tailscale)
            && let Some(addr) = te.node.addr()
        {
            match link::open(ts, Mode::for_tun(status.tun), addr, te.port, CONNECT_TIMEOUT)
                .and_then(|l| Self::from_link(l, paths, &identity, my_name, Some(te.node.clone()), te.port, device.lan.clone()))
            {
                Ok(p) => return Ok(p),
                Err(e) => {
                    if is_host_refusal(&e) {
                        return Err(e);
                    }
                    last_err = Some(e);
                }
            }
        } else if let Some(te) = &device.tailscale
            && let Some(addr) = te.node.addr()
        {
            // Mobile / no-CLI Tailscale fallback: direct TCP to the Tailscale IP.
            match link::open(&Tailscale::system(), Mode::Direct, addr, te.port, CONNECT_TIMEOUT)
                .and_then(|l| Self::from_link(l, paths, &identity, my_name, Some(te.node.clone()), te.port, device.lan.clone()))
            {
                Ok(p) => return Ok(p),
                Err(e) => {
                    if is_host_refusal(&e) {
                        return Err(e);
                    }
                    last_err = Some(e);
                }
            }
        }
        Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no reachable LAN or Tailscale address for {}", device.name)))
    }

    fn from_link(
        l: Link,
        paths: &Paths,
        identity: &Identity,
        my_name: &str,
        node: Option<Node>,
        port: u16,
        lan: Option<LanEndpoint>,
    ) -> Result<Self> {
        let mut reader = BufReader::new(l.reader);
        let mut writer = l.writer;
        let inner = {
            let _deadline = Deadline::start(&l.closer, CONNECT_TIMEOUT);
            gateway::start_pairing(&mut reader, &mut writer, identity, my_name)
        };
        let inner = match inner {
            Ok(p) => p,
            Err(e) => {
                l.closer.close();
                return Err(e);
            }
        };
        Ok(Self {
            code: inner.code.clone(),
            host_name: inner.greeting.name.clone(),
            key: inner.greeting.key.clone(),
            node,
            port,
            lan,
            paths: paths.clone(),
            reader,
            _writer: writer,
            closer: l.closer,
            inner,
        })
    }

    /// Start interactive 6-digit code pairing with `target` — a Tailscale host
    /// name, MagicDNS name, or LAN/Tailscale IP, with optional `:port`. Works
    /// even when Tailscale isn't installed (direct LAN IP/hostname).
    pub fn start_target(ts: &Tailscale, paths: &Paths, target: &str, my_name: &str) -> Result<Self> {
        let (host, port_override) = parse_host_port(target);
        if host.is_empty() {
            bail!("enter a pairing code, host name, or IP address");
        }
        let state = ts.detect();
        if let Some(status) = state.running()
            && let Some(peer) = status.find_peer(&host)
        {
            if !peer.online {
                bail!("{} is offline on your tailnet", peer.name);
            }
            let port = port_override.unwrap_or_else(|| port_of(paths, peer.host_id()));
            return Self::start(ts, paths, status, peer, port, my_name);
        }
        // Not a known Tailscale peer (or Tailscale isn't running): connect directly over TCP (LAN / IP).
        let port = port_override.unwrap_or(DEFAULT_PORT);
        if let Some(status) = state.running()
            && !status.tun
        {
            // Userspace Tailscale with an unlisted Tailscale host/IP: try `tailscale nc` if it looks like ts.net or 100.x.
            if host.ends_with(".ts.net") || host.starts_with("100.") {
                let node = Node {
                    name: host.split('.').next().unwrap_or(&host).to_string(),
                    dns: host.clone(),
                    addrs: vec![host.clone()],
                    os: String::new(),
                    user_id: 0,
                    user: None,
                    online: true,
                    tagged: false,
                    direct: false,
                    relay: String::new(),
                };
                return Self::start(ts, paths, status, &node, port, my_name);
            }
        }
        Self::start_direct(paths, &host, port, my_name)
    }

    /// Until the host's user confirms the code (`Ok`) or rejects it, or the
    /// host's pairing window closes.
    pub fn wait(&mut self) -> Result<()> {
        self.inner.wait(&mut self.reader)
    }

    /// A handle that ends the pairing from another thread (the user cancelled).
    pub fn canceller(&self) -> impl Fn() + Send + Sync + 'static {
        let closer = self.closer.clone();
        move || closer.close()
    }

    /// Remember the host and its key (after both users confirmed).
    pub fn pin(&self) -> Result<KnownHost> {
        let (dns, name, addr, port) = if let Some(node) = &self.node {
            let dns = node.host_id().to_string();
            let name = if node.name.is_empty() || (node.addrs.first().is_some_and(|a| *a == node.name) && !self.host_name.is_empty()) {
                self.host_name.clone()
            } else {
                node.name.clone()
            };
            (dns, name, node.addr().unwrap_or_default().to_string(), self.port)
        } else {
            let name = if !self.host_name.is_empty() {
                self.host_name.clone()
            } else {
                self.lan.as_ref().map(|l| l.addr.clone()).unwrap_or_else(|| "goatty".into())
            };
            (lan_host_id(&self.key), name, String::new(), 0)
        };
        pin_host(
            &self.paths,
            KnownHost {
                dns,
                name,
                addr,
                addr6: self.node.as_ref().and_then(Node::addr6).unwrap_or_default().to_string(),
                port,
                key: self.key.clone(),
                paired_unix: now_unix(),
                lan_addr: self.lan.as_ref().map(|l| l.addr.clone()),
                lan_port: self.lan.as_ref().map(|l| l.port),
                encrypted: self.inner.greeting.eph.is_some(),
                aliases: Vec::new(),
            },
        )
    }
}

impl Drop for Pairing {
    fn drop(&mut self) {
        self.closer.close();
    }
}

fn now_unix() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

fn pin_host(paths: &Paths, host: KnownHost) -> Result<KnownHost> {
    let mut hosts = KnownHosts::load(&paths.hosts())?;
    hosts.add(host.clone());
    hosts.save(&paths.hosts())?;
    // Return the merged record (preserves both LAN and Tailscale endpoints).
    Ok(hosts.get_by_key(&host.key).cloned().unwrap_or(host))
}

fn run_short_code_on_link(
    l: Link,
    identity: &Identity,
    my_name: &str,
    expected_key: Option<&str>,
    code: &str,
) -> Result<gateway::Greeting> {
    let stderr = l.stderr.clone();
    let mut reader = BufReader::new(l.reader);
    let mut writer = l.writer;
    let greeting = {
        let _deadline = Deadline::start(&l.closer, CONNECT_TIMEOUT);
        gateway::pair_with_short_code(&mut reader, &mut writer, identity, my_name, expected_key, code)
    };
    l.closer.close();
    greeting.map_err(|e| {
        let said = stderr.lock().last().cloned();
        match said {
            Some(line) if e.downcast_ref::<GatewayError>().is_none() => e.context(format!("tailscale nc: {line}")),
            _ => e,
        }
    })
}

/// Pair with a discovered device in one step using the host's single-use
/// short pairing code (`XXXX-XXXX`). Prefers LAN when available, falling back
/// to Tailscale after completing each gateway attempt cleanly. Works without
/// Tailscale CLI on mobile apps.
pub fn pair_with_short_code(
    ts: Option<&Tailscale>,
    paths: &Paths,
    device: &DiscoveredDevice,
    code: &str,
    my_name: &str,
) -> Result<KnownHost> {
    let identity = Identity::load_or_create(&paths.key())?;
    let mut greeting = None;
    let mut last_err = None;
    if let Some(lan) = &device.lan {
        match link::open(&Tailscale::system(), Mode::Direct, &lan.addr, lan.port, LAN_CONNECT_TIMEOUT)
            .and_then(|l| run_short_code_on_link(l, &identity, my_name, Some(&device.key), code))
        {
            Ok(g) => greeting = Some(g),
            Err(e) => {
                if is_host_refusal(&e) || matches!(e.downcast_ref(), Some(GatewayError::HostKeyChanged { .. })) {
                    return Err(e);
                }
                last_err = Some(e);
            }
        }
    }
    if greeting.is_none()
        && let Some(te) = &device.tailscale
        && let Some(addr) = te.node.addr()
    {
        let mode = match ts.map(Tailscale::detect) {
            Some(State::Running(s)) => Mode::for_tun(s.tun),
            _ => Mode::Direct,
        };
        let owned_ts;
        let ts_use = match ts {
            Some(t) => t,
            None => {
                owned_ts = Tailscale::system();
                &owned_ts
            }
        };
        match link::open(ts_use, mode, addr, te.port, CONNECT_TIMEOUT)
            .and_then(|l| run_short_code_on_link(l, &identity, my_name, Some(&device.key), code))
        {
            Ok(g) => greeting = Some(g),
            Err(e) => last_err = Some(e),
        }
    }
    let greeting = greeting.ok_or_else(|| last_err.unwrap_or_else(|| anyhow::anyhow!("no reachable address for {}", device.name)))?;
    let (dns, addr, port) = match &device.tailscale {
        Some(te) => (te.node.host_id().to_string(), te.node.addr().unwrap_or_default().to_string(), te.port),
        None => (lan_host_id(&greeting.key), String::new(), 0),
    };
    let name = if !device.name.is_empty() { device.name.clone() } else { greeting.name };
    pin_host(
        paths,
        KnownHost {
            dns,
            name,
            addr,
            addr6: device.tailscale.as_ref().and_then(|te| te.node.addr6()).unwrap_or_default().to_string(),
            port,
            key: greeting.key,
            paired_unix: now_unix(),
            lan_addr: device.lan.as_ref().map(|l| l.addr.clone()),
            lan_port: device.lan.as_ref().map(|l| l.port),
            encrypted: greeting.eph.is_some(),
            aliases: Vec::new(),
        },
    )
}

/// Pair with an explicit `host[:port]` target using a short pairing code
/// (`XXXX-XXXX`), routing through Tailscale (`Mode::for_tun`, including
/// userspace `tailscale nc`) when `target` resolves to a Tailscale peer or
/// `.ts.net` / `100.x` address, and direct LAN TCP otherwise.
pub fn pair_with_short_code_target(ts: &Tailscale, paths: &Paths, target: &str, code: &str, my_name: &str) -> Result<KnownHost> {
    let (host, port_override) = parse_host_port(target);
    if host.is_empty() {
        bail!("enter a host name or IP address");
    }
    let identity = Identity::load_or_create(&paths.key())?;
    let ts_state = ts.detect();
    if let Some(status) = ts_state.running() {
        if let Some(peer) = status.find_peer(&host) {
            if !peer.online {
                bail!("{} is offline on your tailnet", peer.name);
            }
            let addr = peer.addr().with_context(|| format!("{} has no tailnet address", peer.name))?;
            let port = port_override.unwrap_or_else(|| port_of(paths, peer.host_id()));
            let l = link::open(ts, Mode::for_tun(status.tun), addr, port, CONNECT_TIMEOUT)?;
            let greeting = run_short_code_on_link(l, &identity, my_name, None, code)?;
            let name = if !peer.name.is_empty() { peer.name.clone() } else { greeting.name };
            return pin_host(
                paths,
                KnownHost {
                    dns: peer.host_id().to_string(),
                    name,
                    addr: addr.to_string(),
                    addr6: peer.addr6().unwrap_or_default().to_string(),
                    port,
                    key: greeting.key,
                    paired_unix: now_unix(),
                    lan_addr: None,
                    lan_port: None,
                    encrypted: greeting.eph.is_some(),
                    aliases: Vec::new(),
                },
            );
        }
        if !status.tun && (host.ends_with(".ts.net") || host.starts_with("100.")) {
            let port = port_override.unwrap_or(DEFAULT_PORT);
            let l = link::open(ts, Mode::Nc, &host, port, CONNECT_TIMEOUT)?;
            let greeting = run_short_code_on_link(l, &identity, my_name, None, code)?;
            let name = if !greeting.name.is_empty() { greeting.name } else { host.split('.').next().unwrap_or(&host).to_string() };
            return pin_host(
                paths,
                KnownHost {
                    dns: host.clone(),
                    name,
                    addr: if host.parse::<std::net::IpAddr>().is_ok() { host } else { String::new() },
                    addr6: String::new(),
                    port,
                    key: greeting.key,
                    paired_unix: now_unix(),
                    lan_addr: None,
                    lan_port: None,
                    encrypted: greeting.eph.is_some(),
                    aliases: Vec::new(),
                },
            );
        }
    }
    let port = port_override.unwrap_or(DEFAULT_PORT);
    pair_with_short_code_direct(paths, &host, port, None, code, my_name)
}

/// Pair directly with `addr:port` using a short pairing code (`XXXX-XXXX`),
/// with no Tailscale CLI required (for direct LAN IPs and mobile apps).
pub fn pair_with_short_code_direct(
    paths: &Paths,
    addr: &str,
    port: u16,
    expected_key: Option<&str>,
    code: &str,
    my_name: &str,
) -> Result<KnownHost> {
    let identity = Identity::load_or_create(&paths.key())?;
    let l = link::open(&Tailscale::system(), Mode::Direct, addr, port, CONNECT_TIMEOUT)?;
    let greeting = run_short_code_on_link(l, &identity, my_name, expected_key, code)?;
    let name = if !greeting.name.is_empty() { greeting.name } else { addr.to_string() };
    pin_host(
        paths,
        KnownHost {
            dns: lan_host_id(&greeting.key),
            name,
            addr: String::new(),
            addr6: String::new(),
            port: 0,
            key: greeting.key,
            paired_unix: now_unix(),
            lan_addr: Some(addr.to_string()),
            lan_port: Some(port),
            encrypted: greeting.eph.is_some(),
            aliases: Vec::new(),
        },
    )
}

fn run_token_on_link(l: Link, identity: &Identity, my_name: &str, token: &PairToken) -> Result<gateway::Greeting> {
    let stderr = l.stderr.clone();
    let mut reader = BufReader::new(l.reader);
    let mut writer = l.writer;
    let greeting = {
        let _deadline = Deadline::start(&l.closer, CONNECT_TIMEOUT);
        gateway::pair_with_token(&mut reader, &mut writer, identity, my_name, token)
    };
    l.closer.close();
    greeting.map_err(|e| {
        let said = stderr.lock().last().cloned();
        match said {
            Some(line) if e.downcast_ref::<GatewayError>().is_none() => e.context(format!("tailscale nc: {line}")),
            _ => e,
        }
    })
}

/// Pair with a host in one step using a one-time pairing code (`goatty-pair:…`)
/// printed by `goattyd net pair` or Settings → Network on that host.
/// Supports v1 (Tailscale or dual Tailscale + LAN) and v2 (LAN-only) tokens.
/// Completes the gateway handshake on each candidate route before falling back
/// so userspace `tailscale nc` connection failures still fall back to LAN.
pub fn pair_with_token(ts: &Tailscale, paths: &Paths, token_str: &str, my_name: &str) -> Result<KnownHost> {
    let token = PairToken::decode(token_str)?;
    let identity = Identity::load_or_create(&paths.key())?;
    let ts_state = ts.detect();

    // Resolve Tailscale peer (if Tailscale is running and token has Tailscale info).
    let ts_peer = ts_state.running().and_then(|status| {
        if !token.dns.is_empty() { status.find_peer(&token.dns) } else { None }
            .or_else(|| (!token.addr.is_empty()).then(|| status.find_peer(&token.addr)).flatten())
            .map(|p| (status, p))
    });

    let mut greeting: Option<gateway::Greeting> = None;
    let mut last_err: Option<anyhow::Error> = None;

    if token.has_tailnet()
        && let Some(status) = ts_state.running()
    {
        let peer = ts_peer.map(|(_, p)| p);
        if let Some(p) = peer.filter(|p| !p.online) {
            if !token.has_lan() {
                bail!("{} is offline on your tailnet", p.name);
            }
        } else {
            let addr = peer
                .and_then(Node::addr)
                .map(String::from)
                .or_else(|| (!token.addr.is_empty()).then(|| token.addr.clone()))
                .or_else(|| (!token.dns.is_empty()).then(|| token.dns.clone()));
            if let Some(addr) = addr {
                match link::open(ts, Mode::for_tun(status.tun), &addr, token.port, CONNECT_TIMEOUT)
                    .and_then(|l| run_token_on_link(l, &identity, my_name, &token))
                {
                    Ok(g) => greeting = Some(g),
                    Err(e) => {
                        if is_host_refusal(&e) || matches!(e.downcast_ref(), Some(GatewayError::HostKeyChanged { .. })) {
                            return Err(e);
                        }
                        last_err = Some(e);
                    }
                }
            }
        }
    }

    if greeting.is_none() && token.has_lan() {
        match link::open(ts, Mode::Direct, &token.lan_addr, token.lan_port, CONNECT_TIMEOUT)
            .and_then(|l| run_token_on_link(l, &identity, my_name, &token))
        {
            Ok(g) => greeting = Some(g),
            Err(e) => {
                if is_host_refusal(&e) || matches!(e.downcast_ref(), Some(GatewayError::HostKeyChanged { .. })) {
                    return Err(e);
                }
                if last_err.is_none() {
                    last_err = Some(e);
                }
            }
        }
    }

    if greeting.is_none() && token.has_tailnet() && matches!(ts_state, State::NotInstalled) && !token.addr.is_empty() {
        match link::open(ts, Mode::Direct, &token.addr, token.port, CONNECT_TIMEOUT)
            .and_then(|l| run_token_on_link(l, &identity, my_name, &token))
        {
            Ok(g) => greeting = Some(g),
            Err(e) => last_err = Some(e),
        }
    }

    let greeting = match greeting {
        Some(g) => g,
        None => {
            if let Some(e) = last_err {
                return Err(e);
            }
            bail!("{}", ts_state.describe());
        }
    };

    let peer = ts_peer.map(|(_, p)| p);
    let dns = peer.map(|p| p.host_id().to_string()).filter(|s| !s.is_empty()).unwrap_or_else(|| token.host_id());
    let addr =
        peer.and_then(Node::addr).map(String::from).or_else(|| (!token.addr.is_empty()).then(|| token.addr.clone())).unwrap_or_default();
    let name = peer
        .map(|p| p.name.clone())
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| if !greeting.name.is_empty() { greeting.name.clone() } else { token.display_name().to_string() });
    let addr6 = peer.and_then(Node::addr6).map(String::from).unwrap_or_else(|| token.addr6.clone());
    pin_host(
        paths,
        KnownHost {
            dns,
            name,
            addr,
            addr6,
            port: token.port,
            key: greeting.key,
            paired_unix: now_unix(),
            lan_addr: token.has_lan().then(|| token.lan_addr.clone()),
            lan_port: token.has_lan().then_some(token.lan_port),
            encrypted: greeting.eph.is_some(),
            aliases: Vec::new(),
        },
    )
}

/// Outcome of pairing a remote host through an already-authenticated control
/// channel (such as an SSH connection to its `goattyd`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DirectPairOutcome {
    /// Tailscale Serve is active on the remote host, this computer's device
    /// key is authorized there, and the host is pinned locally.
    Paired {
        host: KnownHost,
        /// `Ok(summary)` when this computer reached the host over Tailscale
        /// right now (e.g. `"direct"` or `"relay fra"`), or `Err(note)` when
        /// pairing succeeded but the tailnet link couldn't be verified yet.
        reachability: std::result::Result<String, String>,
    },
    /// Tailscale on the remote host denied adding the Serve route: the user
    /// adds it once with `sudo tailscale serve …` (`permission.direct`).
    NeedsPermission { host_name: String, permission: Permission },
}

/// Pair a remote host over an already-authenticated `Net` RPC channel (for
/// example, an existing SSH connection to its `goattyd`):
///
/// 1. Check Tailscale on the remote host and enable its Serve route if off.
/// 2. Authorize this computer's device key on the remote host (falling back
///    to an SSH-verified pairing window for older remote `goattyd` builds).
/// 3. Pin the host locally in `hosts.json` and check tailnet reachability.
pub fn pair_via_remote(
    mut net_rpc: impl FnMut(&Request) -> Result<NetStatus>,
    ts: &Tailscale,
    paths: &Paths,
    my_name: &str,
) -> Result<DirectPairOutcome> {
    let mut status = net_rpc(&Request::Status)?;
    let Some(remote_ts) = status.tailscale.running().cloned() else {
        let extra = if matches!(status.tailscale, State::NotInstalled) {
            " (install Tailscale and log in on that host first: https://tailscale.com/download)"
        } else {
            ""
        };
        bail!("{} on the remote host{extra}", status.tailscale.describe());
    };
    let remote_name = if remote_ts.me.name.is_empty() { remote_ts.me.host_id().to_string() } else { remote_ts.me.name.clone() };
    if !status.available || status.route != RouteStatus::Active {
        match net_rpc(&Request::Enable { port: None }) {
            Ok(s) => status = s,
            Err(e) => {
                if let Ok(after) = net_rpc(&Request::Status)
                    && let RouteStatus::Permission(permission) = after.route
                {
                    return Ok(DirectPairOutcome::NeedsPermission { host_name: remote_name, permission });
                }
                return Err(e);
            }
        }
    }
    let remote_ts = status.tailscale.running().context("Tailscale stopped on the remote host")?;
    let remote_dns = remote_ts.me.host_id().to_string();
    let remote_addr = remote_ts.me.addr().unwrap_or_default().to_string();
    let remote_name = if remote_ts.me.name.is_empty() { remote_dns.clone() } else { remote_ts.me.name.clone() };
    let remote_port = status.port;
    let remote_key = status.key.clone();
    if remote_dns.is_empty() && remote_addr.is_empty() {
        bail!("{remote_name} has no Tailscale address yet");
    }

    let identity = Identity::load_or_create(&paths.key())?;
    let my_key = identity.public();
    if let Err(e) = net_rpc(&Request::AuthorizeDevice { key: my_key.clone(), name: my_name.to_string() }) {
        if format!("{e:#}").contains("bad tailnet request") {
            pair_via_window_fallback(&mut net_rpc, ts, paths, my_name, &remote_dns, &remote_addr, &remote_name, remote_port, &remote_key)?;
        } else {
            return Err(e);
        }
    }

    let lan_addr = status.lan_listening.then(|| status.lan_addrs.first().cloned()).flatten();
    let lan_port = lan_addr.is_some().then_some(status.lan_port);
    let host = pin_host(
        paths,
        KnownHost {
            dns: remote_dns.clone(),
            name: remote_name.clone(),
            addr: remote_addr.clone(),
            addr6: remote_ts.me.addr6().unwrap_or_default().to_string(),
            port: remote_port,
            key: remote_key.clone(),
            paired_unix: now_unix(),
            lan_addr,
            lan_port,
            encrypted: false,
            aliases: Vec::new(),
        },
    )?;

    let reachability = check_reachability(ts, &remote_dns, &remote_addr, remote_port, &remote_key);
    Ok(DirectPairOutcome::Paired { host, reachability })
}

#[allow(clippy::too_many_arguments)]
fn pair_via_window_fallback(
    net_rpc: &mut impl FnMut(&Request) -> Result<NetStatus>,
    ts: &Tailscale,
    paths: &Paths,
    my_name: &str,
    remote_dns: &str,
    remote_addr: &str,
    remote_name: &str,
    remote_port: u16,
    remote_key: &str,
) -> Result<()> {
    let local_state = ts.detect();
    let local_ts = local_state.running().ok_or_else(|| {
        anyhow::anyhow!("the remote goattyd is older and needs Tailscale running here to complete pairing ({})", local_state.describe())
    })?;
    let node = local_ts.find_peer(remote_dns).or_else(|| local_ts.find_peer(remote_addr)).cloned().unwrap_or_else(|| Node {
        name: remote_name.to_string(),
        dns: remote_dns.to_string(),
        addrs: if remote_addr.is_empty() { Vec::new() } else { vec![remote_addr.to_string()] },
        os: String::new(),
        user_id: 0,
        user: None,
        online: true,
        tagged: false,
        direct: false,
        relay: String::new(),
    });
    net_rpc(&Request::OpenPairing { secs: Some(60) })?;
    let result = (|| -> Result<()> {
        let mut pairing = Pairing::start(ts, paths, local_ts, &node, remote_port, my_name)?;
        if pairing.key != remote_key {
            bail!(GatewayError::HostKeyChanged { name: remote_name.to_string() });
        }
        let my_key = Identity::load_or_create(&paths.key())?.public();
        let pending = net_rpc(&Request::Status)?
            .pairing
            .and_then(|w| w.pending.into_iter().find(|p| p.key == my_key && p.code == pairing.code))
            .context("pairing request didn't appear on the remote host")?;
        net_rpc(&Request::Decide { id: pending.id, accept: true })?;
        pairing.wait()
    })();
    let _ = net_rpc(&Request::ClosePairing);
    result
}

fn check_reachability(ts: &Tailscale, dns: &str, addr: &str, port: u16, expected_key: &str) -> std::result::Result<String, String> {
    let state = ts.detect();
    let Some(status) = state.running() else {
        return Err(format!("paired, ready once Tailscale runs here ({})", state.describe()));
    };
    let peer = status.find_peer(dns).or_else(|| status.find_peer(addr));
    let Some(connect_addr) = peer.and_then(Node::addr).or((!addr.is_empty()).then_some(addr)) else {
        return Err("paired, but no tailnet address was found for it here".into());
    };
    match goatty_net::discovery::probe(ts, Mode::for_tun(status.tun), connect_addr, port) {
        Ok(p) if p.greeting.key == expected_key => {
            let via = match peer {
                Some(n) if n.direct => "direct".to_string(),
                Some(n) if !n.relay.is_empty() => format!("relay {}", n.relay),
                _ => "tailnet".to_string(),
            };
            Ok(via)
        }
        Ok(_) => Err("a different goatty key answered on that tailnet address".into()),
        Err(e) => Err(format!("paired, but couldn't reach it over Tailscale right now ({e:#})")),
    }
}

/// The port to use for `dns`: the one it paired on, else the default.
pub fn port_of(paths: &Paths, dns: &str) -> u16 {
    known_hosts(paths).into_iter().find(|h| h.dns == dns && h.port > 0).map_or(DEFAULT_PORT, |h| h.port)
}

/// This computer's name to introduce itself with when pairing.
pub fn my_name() -> String {
    Some(crate::hostname()).filter(|s| !s.is_empty()).or_else(|| std::env::var("HOSTNAME").ok()).unwrap_or_else(|| "goatty".into())
}
