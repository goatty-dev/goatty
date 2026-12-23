//! Host autodiscovery across Tailscale and the local network (LAN):
//!
//! * **Tailscale**: online peers (of the same Tailscale user unless asked
//!   otherwise) on desktop/server OSes (`linux`, `macos`, `windows`, BSDs),
//!   probed in parallel on goatty's port.
//! * **LAN**: standard mDNS / DNS-SD (`_goatty._tcp.local.`) queries, verified
//!   with a fast gateway probe.
//! * **Unified**: [`discover_all`] runs both in parallel and deduplicates hosts
//!   reachable on both LAN and Tailscale by their Ed25519 public key.
//!
//! Nothing polls in the background: callers run discovery when a switcher,
//! palette, or Network page opens.

use std::collections::BTreeMap;
use std::time::Duration;

use anyhow::Result;
use serde::{Deserialize, Serialize};

use crate::gateway::{self, Probe};
use crate::lan::{self, LanPeer};
use crate::link::{self, Deadline, Mode};
use crate::tailscale::{Node, State, Status, Tailscale};

/// How long a Tailscale probe may take: connect, greeting and answer.
pub const PROBE_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a LAN TCP probe may take.
pub const LAN_PROBE_TIMEOUT: Duration = Duration::from_millis(800);

/// A Tailscale peer that answered as a goatty gateway.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Peer {
    pub node: Node,
    pub probe: Probe,
}

/// How a discovered device can be reached on the local network (LAN).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LanEndpoint {
    pub addr: String,
    pub port: u16,
}

/// How a discovered device can be reached over Tailscale.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TailscaleEndpoint {
    pub node: Node,
    pub port: u16,
}

/// A goatty host discovered on the LAN, on Tailscale, or on both — merged by
/// its Ed25519 public key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct DiscoveredDevice {
    /// Host's Ed25519 public key (64 hex chars).
    pub key: String,
    /// Friendly host name.
    pub name: String,
    /// Host OS (`linux`, `macos`, `windows`, ...).
    pub os: String,
    /// Host goatty version.
    pub goatty: String,
    /// Whether the host's pairing window is currently open.
    pub pairing: bool,
    /// Reachable directly on the LAN (encrypted TCP).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan: Option<LanEndpoint>,
    /// Reachable over Tailscale.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub tailscale: Option<TailscaleEndpoint>,
}

impl DiscoveredDevice {
    /// Stable identifier for this device: Tailscale MagicDNS/IP if known,
    /// else `lan:<key-prefix>`.
    pub fn host_id(&self) -> String {
        if let Some(ts) = &self.tailscale {
            let id = ts.node.host_id();
            if !id.is_empty() {
                return id.to_string();
            }
        }
        crate::pairing::lan_host_id(&self.key)
    }
}

/// Whether discovery can tell this user's own devices from others'.
/// A tagged node belongs to the tailnet, not to a person, so from one
/// every peer counts.
pub fn owner_known(status: &Status) -> bool {
    !status.me.tagged
}

/// The Tailscale peers worth probing: online, on an OS goattyd runs on, and
/// the same Tailscale user's (when that can be told) unless `all_users`.
pub fn candidates(status: &Status, all_users: bool) -> Vec<&Node> {
    let mine_only = !all_users && owner_known(status);
    status
        .peers
        .iter()
        .filter(|p| p.online && p.addr().is_some())
        .filter(|p| !matches!(p.os.as_str(), "android" | "iOS" | "tvOS"))
        .filter(|p| !mine_only || (p.user_id == status.me.user_id && !p.tagged))
        .collect()
}

/// Probe `addr:port` over Tailscale (`Mode::Direct` or `Mode::Nc`), using a
/// single wall-clock deadline across connection establishment and the probe.
pub fn probe(ts: &Tailscale, mode: Mode, addr: &str, port: u16) -> Result<Probe> {
    let deadline = std::time::Instant::now() + PROBE_TIMEOUT;
    let l = link::open(ts, mode, addr, port, PROBE_TIMEOUT)?;
    let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()).filter(|d| !d.is_zero()) else {
        l.closer.close();
        anyhow::bail!("probe timed out");
    };
    let _deadline = Deadline::start(&l.closer, remaining);
    let mut r = std::io::BufReader::new(l.reader);
    let mut w = l.writer;
    let p = gateway::probe(&mut r, &mut w);
    l.closer.close();
    p
}

/// Probe a host directly over TCP (LAN or mobile VPN TUN, without needing the
/// `tailscale` CLI), using a single wall-clock deadline across connect + probe.
pub fn probe_direct(addr: &str, port: u16, timeout: Duration) -> Result<Probe> {
    let deadline = std::time::Instant::now() + timeout;
    let l = link::open(&Tailscale::system(), Mode::Direct, addr, port, timeout)?;
    let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()).filter(|d| !d.is_zero()) else {
        l.closer.close();
        anyhow::bail!("probe timed out");
    };
    let _deadline = Deadline::start(&l.closer, remaining);
    let mut r = std::io::BufReader::new(l.reader);
    let mut w = l.writer;
    let p = gateway::probe(&mut r, &mut w);
    l.closer.close();
    p
}

/// Probes running at once: a tagged node (or `all_users`) on a big
/// tailnet can have hundreds of candidates, each a thread (and with
/// `tailscale nc` a process).
const MAX_PROBES: usize = 16;

/// Probe the Tailscale candidates on `port`, up to [`MAX_PROBES`] at a time;
/// the ones that answered, in the status's order.
pub fn discover(ts: &Tailscale, status: &Status, port: u16, all_users: bool) -> Vec<Peer> {
    let mode = Mode::for_tun(status.tun);
    let nodes: Vec<Node> = candidates(status, all_users).into_iter().cloned().collect();
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<parking_lot::Mutex<Option<Peer>>> = nodes.iter().map(|_| parking_lot::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..MAX_PROBES.min(nodes.len()) {
            scope.spawn(|| {
                loop {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(node) = nodes.get(i) else { break };
                    let Some(addr) = node.addr() else { continue };
                    match probe(ts, mode, addr, port) {
                        Ok(probe) => *results[i].lock() = Some(Peer { node: node.clone(), probe }),
                        Err(e) => log::debug!("tailnet: {} doesn't answer on {port}: {e:#}", node.name),
                    }
                }
            });
        }
    });
    results.into_iter().filter_map(parking_lot::Mutex::into_inner).collect()
}

/// Discover `goattyd` hosts on the LAN via mDNS, verifying each responder with
/// a quick TCP gateway probe so stale or unreachable entries are filtered out
/// and `pairing` reflects live state.
pub fn discover_lan_verified(timeout: Duration, my_key: Option<&str>) -> Vec<LanPeer> {
    let raw = lan::discover_lan(timeout, my_key);
    verify_lan_peers(raw)
}

/// Maximum LAN candidates probed during a single discovery scan.
const MAX_LAN_PROBES: usize = 32;
/// Overall wall-clock budget for verifying LAN candidates.
const LAN_VERIFY_BUDGET: Duration = Duration::from_millis(2500);

/// Verify raw mDNS peers with parallel TCP gateway probes (bounded by
/// [`MAX_LAN_PROBES`] and [`LAN_VERIFY_BUDGET`]). Deduplicates by host public
/// key *after* verifying that the answering gateway actually owns the key, so
/// a spoofed mDNS reply cannot hide a real host.
pub fn verify_lan_peers(mut peers: Vec<LanPeer>) -> Vec<LanPeer> {
    if peers.is_empty() {
        return Vec::new();
    }
    peers.truncate(MAX_LAN_PROBES);
    let deadline = std::time::Instant::now() + LAN_VERIFY_BUDGET;
    let next = std::sync::atomic::AtomicUsize::new(0);
    let results: Vec<parking_lot::Mutex<Option<LanPeer>>> = peers.iter().map(|_| parking_lot::Mutex::new(None)).collect();
    std::thread::scope(|scope| {
        for _ in 0..MAX_PROBES.min(peers.len()) {
            scope.spawn(|| {
                while let Some(remaining) = deadline.checked_duration_since(std::time::Instant::now()) {
                    let i = next.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
                    let Some(peer) = peers.get(i) else { break };
                    let timeout = LAN_PROBE_TIMEOUT.min(remaining);
                    match probe_direct(&peer.addr, peer.port, timeout) {
                        Ok(p) if p.greeting.key == peer.key => {
                            let mut verified = peer.clone();
                            verified.pairing = p.pairing;
                            if !p.greeting.name.is_empty() {
                                verified.name = p.greeting.name;
                            }
                            if !p.greeting.goatty.is_empty() {
                                verified.goatty = p.greeting.goatty;
                            }
                            if let Some(os) = p.greeting.os.filter(|s| !s.is_empty()) {
                                verified.os = os;
                            }
                            *results[i].lock() = Some(verified);
                        }
                        Ok(_) => log::debug!("lan: {} answered with mismatched key", peer.name),
                        Err(e) => log::debug!("lan: {} ({}:{}) didn't answer probe: {e:#}", peer.name, peer.addr, peer.port),
                    }
                }
            });
        }
    });
    let mut by_key: BTreeMap<String, LanPeer> = BTreeMap::new();
    for peer in results.into_iter().filter_map(parking_lot::Mutex::into_inner) {
        by_key.entry(peer.key.clone()).or_insert(peer);
    }
    let mut out: Vec<LanPeer> = by_key.into_values().collect();
    out.sort_by_key(|p| p.name.to_lowercase());
    out
}

/// Merge Tailscale peers and LAN peers into deduplicated [`DiscoveredDevice`]s
/// keyed by each host's Ed25519 public key.
pub fn merge_discovered(ts_peers: Vec<Peer>, ts_port: u16, lan_peers: Vec<LanPeer>) -> Vec<DiscoveredDevice> {
    let mut by_key: BTreeMap<String, DiscoveredDevice> = BTreeMap::new();
    for p in ts_peers {
        let key = p.probe.greeting.key.clone();
        let name = if !p.node.name.is_empty() { p.node.name.clone() } else { p.probe.greeting.name.clone() };
        let os = if !p.node.os.is_empty() { p.node.os.clone() } else { p.probe.greeting.os.clone().unwrap_or_default() };
        by_key.insert(
            key.clone(),
            DiscoveredDevice {
                key,
                name,
                os,
                goatty: p.probe.greeting.goatty,
                pairing: p.probe.pairing,
                lan: None,
                tailscale: Some(TailscaleEndpoint { node: p.node, port: ts_port }),
            },
        );
    }
    for lp in lan_peers {
        match by_key.get_mut(&lp.key) {
            Some(existing) => {
                existing.lan = Some(LanEndpoint { addr: lp.addr, port: lp.port });
                existing.pairing |= lp.pairing;
                if existing.os.is_empty() {
                    existing.os = lp.os;
                }
                if existing.goatty.is_empty() {
                    existing.goatty = lp.goatty;
                }
            }
            None => {
                by_key.insert(
                    lp.key.clone(),
                    DiscoveredDevice {
                        key: lp.key,
                        name: lp.name,
                        os: lp.os,
                        goatty: lp.goatty,
                        pairing: lp.pairing,
                        lan: Some(LanEndpoint { addr: lp.addr, port: lp.port }),
                        tailscale: None,
                    },
                );
            }
        }
    }
    let mut out: Vec<DiscoveredDevice> = by_key.into_values().collect();
    out.sort_by_key(|d| d.name.to_lowercase());
    out
}

/// Result of running unified LAN + Tailscale autodiscovery.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnifiedDiscovery {
    pub tailscale: State,
    pub owner_known: bool,
    pub ts_peers: Vec<Peer>,
    pub devices: Vec<DiscoveredDevice>,
}

/// Run Tailscale discovery and LAN mDNS discovery in parallel, returning
/// merged [`DiscoveredDevice`]s. Works even when Tailscale is not installed.
pub fn discover_all(
    ts: Option<&Tailscale>,
    my_key: Option<&str>,
    port: u16,
    all_users: bool,
    discover_tailscale: bool,
    discover_lan: bool,
) -> UnifiedDiscovery {
    let ((tailscale, owner_known, ts_peers), lan_peers) = std::thread::scope(|s| {
        let ts_job = s.spawn(|| {
            let Some(ts) = ts else {
                return (State::NotInstalled, true, Vec::new());
            };
            let state = ts.detect();
            if !discover_tailscale {
                let ok = state.running().is_none_or(owner_known);
                return (state, ok, Vec::new());
            }
            match state.running() {
                Some(status) => {
                    let ok = owner_known(status);
                    let peers = discover(ts, status, port, all_users);
                    (state, ok, peers)
                }
                None => (state, true, Vec::new()),
            }
        });
        let lan_job = s.spawn(|| if discover_lan { discover_lan_verified(lan::DISCOVER_TIMEOUT, my_key) } else { Vec::new() });
        (ts_job.join().unwrap_or((State::NotInstalled, true, Vec::new())), lan_job.join().unwrap_or_default())
    });
    let devices = merge_discovered(ts_peers.clone(), port, lan_peers);
    UnifiedDiscovery { tailscale, owner_known, ts_peers, devices }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gateway::Greeting;
    use crate::tailscale::{State, tests::STATUS};

    #[test]
    fn candidates_are_online_capable_and_mine() {
        let State::Running(mut s) = Status::parse(STATUS).unwrap() else { panic!() };
        let names = |s: &Status, all| candidates(s, all).iter().map(|n| n.name.clone()).collect::<Vec<_>>();
        // phone: android; server: offline and someone else's.
        assert_eq!(names(&s, false), ["Laptop"]);
        // Windows peers are included because goattyd runs on Windows.
        s.peers.push(Node {
            name: "WinBox".into(),
            dns: "winbox.tail1.ts.net".into(),
            addrs: vec!["100.64.0.9".into()],
            os: "windows".into(),
            user_id: 1,
            user: Some("me@github".into()),
            online: true,
            tagged: false,
            direct: true,
            relay: String::new(),
        });
        assert_eq!(names(&s, false), ["Laptop", "WinBox"]);
        s.peers.iter_mut().for_each(|p| p.online = true);
        assert_eq!(names(&s, false), ["Laptop", "WinBox"]);
        assert_eq!(names(&s, true), ["Laptop", "server", "WinBox"]);
        // From a tagged node, nobody's devices can be told apart.
        s.me.tagged = true;
        assert!(!owner_known(&s));
        assert_eq!(names(&s, false), ["Laptop", "server", "WinBox"]);
    }

    #[test]
    fn merge_deduplicates_dual_homed_host_by_public_key() {
        let key = "aa".repeat(32);
        let other_key = "bb".repeat(32);
        let ts = vec![Peer {
            node: Node {
                name: "Desk".into(),
                dns: "desk.tail1.ts.net".into(),
                addrs: vec!["100.64.0.1".into()],
                os: "linux".into(),
                user_id: 1,
                user: None,
                online: true,
                tagged: false,
                direct: true,
                relay: String::new(),
            },
            probe: Probe {
                greeting: Greeting {
                    gateway: 1,
                    goatty: "0.4.6".into(),
                    name: "Desk".into(),
                    key: key.clone(),
                    nonce: "00".repeat(32),
                    commit: "11".repeat(32),
                    protocol: (7, 20),
                    os: Some("linux".into()),
                    eph: None,
                },
                pairing: false,
            },
        }];
        let lan = vec![
            LanPeer {
                name: "Desk".into(),
                key: key.clone(),
                os: "linux".into(),
                goatty: "0.4.6".into(),
                addr: "192.168.1.20".into(),
                port: 7422,
                pairing: true,
            },
            LanPeer {
                name: "Pi".into(),
                key: other_key.clone(),
                os: "linux".into(),
                goatty: "0.4.6".into(),
                addr: "192.168.1.30".into(),
                port: 7422,
                pairing: false,
            },
        ];
        let merged = merge_discovered(ts, 7422, lan);
        assert_eq!(merged.len(), 2);
        assert_eq!(merged[0].name, "Desk");
        assert!(merged[0].lan.is_some() && merged[0].tailscale.is_some());
        assert!(merged[0].pairing);
        assert_eq!(merged[0].host_id(), "desk.tail1.ts.net");
        assert_eq!(merged[1].name, "Pi");
        assert!(merged[1].lan.is_some() && merged[1].tailscale.is_none());
        assert_eq!(merged[1].host_id(), crate::pairing::lan_host_id(&other_key));
    }
}
