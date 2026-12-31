//! After pairing (docs/pairing.md): pair in the other direction, and get a
//! host's code for another device.

use anyhow::{Context, Result, bail};
use goatty_net::api::{NetStatus, Request, RouteStatus};
use goatty_net::pairing::{KnownHost, lan_host_id};

use super::{my_name, now_unix};

/// Pair in the other direction too: let the paired host `host` open this
/// computer. `local` asks this computer's goattyd, `remote` the host's, over a
/// connection to it. Makes this computer reachable the way the host is, if it
/// isn't yet; when anything fails, what was changed here is undone.
pub fn open_both_ways(
    host: &KnownHost,
    mut local: impl FnMut(&Request) -> Result<NetStatus>,
    mut remote: impl FnMut(&Request) -> Result<NetStatus>,
) -> Result<()> {
    let there = remote(&Request::Status)?;
    if there.access.is_none() {
        bail!("goatty on {} is too old for this: update it there first", host.name);
    }
    let before = local(&Request::Status)?;
    let by_tailnet = |s: &NetStatus| host.has_tailnet() && s.available && s.route == RouteStatus::Active;
    let by_lan = |s: &NetStatus| s.lan_listening && !s.lan_addrs.is_empty() && (host.has_lan() || there.lan_available);
    let mut here = before.clone();
    if !by_tailnet(&here) && !by_lan(&here) {
        let tailscale = (host.has_tailnet() && here.tailscale.running().is_some()).then(|| local(&Request::Enable { port: None }));
        here = match tailscale {
            Some(Ok(s)) => s,
            Some(Err(e)) if !host.has_lan() => return Err(e),
            _ => local(&Request::EnableLan { port: None })?,
        };
    }
    let known_before = before.devices.iter().any(|d| d.key == host.key);
    let result = own_address(&here, by_tailnet(&here)).and_then(|me| {
        local(&Request::AuthorizeDevice { key: host.key.clone(), name: host.name.clone() })?;
        remote(&Request::Introduce { host: Box::new(me) }).map(drop)
    });
    if result.is_err() {
        if !known_before {
            let _ = local(&Request::Revoke { key: host.key.clone() });
        }
        if here.available && !before.available {
            let _ = local(&Request::Disable);
        }
        if here.lan_available && !before.lan_available {
            let _ = local(&Request::DisableLan);
        }
    }
    result
}

/// How others reach the computer with this status.
fn own_address(s: &NetStatus, tailnet: bool) -> Result<KnownHost> {
    let ts = s.tailscale.running().filter(|_| tailnet);
    let lan_addr = s.lan_addrs.first().filter(|_| s.lan_listening).cloned();
    if ts.is_none() && lan_addr.is_none() {
        bail!("this computer has no address in your network that the other one could reach");
    }
    Ok(KnownHost {
        dns: ts.map(|r| r.me.host_id().to_string()).unwrap_or_else(|| lan_host_id(&s.key)),
        name: ts.map(|r| r.me.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(my_name),
        addr: ts.and_then(|r| r.me.addr()).unwrap_or_default().to_string(),
        addr6: ts.and_then(|r| r.me.addr6()).unwrap_or_default().to_string(),
        port: if ts.is_some() { s.port } else { 0 },
        key: s.key.clone(),
        paired_unix: now_unix(),
        lan_port: lan_addr.is_some().then_some(s.lan_port),
        lan_addr,
        encrypted: true,
        aliases: Vec::new(),
    })
}

/// The most hosts whose codes go into one QR code: with more it's hard to scan.
pub const MAX_SHARED_CODES: usize = 6;

/// Open pairing on the host behind `conn` and get its one-time code, for
/// another device (needs the host's permission, [`NetStatus::may_share`]).
/// Blocks: call off the UI thread.
pub fn code_for_another(conn: &crate::Connection) -> Result<String> {
    let status = conn.net_status(&Request::OpenPairing { secs: None })?;
    status.pairing.and_then(|w| w.token).with_context(|| format!("{} gave no pairing code", conn.endpoint().label()))
}
