//! This host on the local network (LAN) and/or the user's tailnet (#15):
//! goattyd's `goatty_net::host::Host`.
//!
//! The host is made only when networking is used: on start when the user made
//! this host available before (`tailnet/state.json` exists), else on the first
//! `Net` request. Connections that authenticated at the gateway as a paired
//! device are served like any other connection (`client::handle`).
//!
//! * Unencrypted Unix Tailscale Serve connections (legacy clients) are passed
//!   straight to `client::handle` as a `LocalStream`.
//! * Encrypted connections (LAN TCP, and new Tailscale clients with E2E
//!   ChaCha20-Poly1305) and Windows loopback connections are bridged into a
//!   `LocalStream::pair()` so `client::handle` sees a plain local stream.

use std::io::{Read, Write};
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context, Result};
use goatty_net::Paths;
use goatty_net::api::{Caller, Reply, Request};
use goatty_net::crypto::SessionCipher;
use goatty_net::gateway::HostInfo;
use goatty_net::host::{AcceptedStream, Host};
use goatty_net::identity::Identity;
use goatty_net::look::{self, HostLook, LookMsg};
use goatty_net::tailscale::Tailscale;
use goatty_proto::{MIN_PROTOCOL_VERSION, PROTOCOL_VERSION, ReqId, ServerMsg};
use parking_lot::{Condvar, Mutex};

use crate::server::Daemon;

/// Stalled write timeout for bridged gateway connections (both TCP and
/// encrypted Unix) so an unresponsive peer cannot wedge relay threads.
const STALLED_WRITE: Duration = Duration::from_secs(60);

fn paths() -> Option<Paths> {
    goatty_shell::Dirs::from_env().map(|d| Paths::new(d.tailnet_dir()))
}

fn make(daemon: &Arc<Daemon>) -> Result<Arc<Host>> {
    let paths = paths().context("no $HOME: nowhere to keep the device key")?;
    let info = HostInfo {
        name: crate::server::host_info().hostname,
        goatty: env!("CARGO_PKG_VERSION").into(),
        protocol: (MIN_PROTOCOL_VERSION, PROTOCOL_VERSION),
    };
    let host = Arc::new(Host::new(Tailscale::system(), paths, goatty_net::gateway_socket(&daemon.socket), info)?);
    let weak: Weak<Daemon> = Arc::downgrade(daemon);
    let h = host.clone();
    // `start` talks to tailscale and binds listeners: never on the request's or accept path.
    std::thread::Builder::new().name("tailnet-start".into()).spawn(move || {
        h.start(Box::new(move |stream, cipher, device| {
            let Some(daemon) = weak.upgrade() else { return };
            log::info!("net: serving {}", device.name);
            let (stream, drain) = match to_local_stream(stream, cipher) {
                Ok(s) => s,
                Err(e) => {
                    log::warn!("net: couldn't serve {}: {e:#}", device.name);
                    return;
                }
            };
            if let Err(e) = crate::client::serve(daemon, stream, drain, Some(device.key)) {
                log::debug!("net client error: {e:#}");
            }
        }));
    })?;
    Ok(host)
}

type DrainFn = Box<dyn Fn() + Send>;

fn to_local_stream(stream: AcceptedStream, cipher: Option<SessionCipher>) -> Result<(goatty_client::LocalStream, Option<DrainFn>)> {
    match (stream, cipher) {
        #[cfg(unix)]
        (AcceptedStream::Unix(u), None) => Ok((goatty_client::LocalStream::from(u), None)),
        #[cfg(unix)]
        (AcceptedStream::Unix(u), Some(cipher)) => {
            u.set_write_timeout(Some(STALLED_WRITE))?;
            let r = u.try_clone()?;
            let w = u.try_clone()?;
            let shutdown = move || {
                let _ = u.shutdown(std::net::Shutdown::Both);
            };
            let (er, ew) = cipher.wrap(r, w);
            let (local, drain) = bridge_rw(er, ew, shutdown)?;
            Ok((local, Some(drain)))
        }
        (AcceptedStream::Tcp(tcp), cipher) => {
            tcp.set_write_timeout(Some(STALLED_WRITE))?;
            let r = tcp.try_clone()?;
            let w = tcp.try_clone()?;
            let shutdown = move || {
                let _ = tcp.shutdown(std::net::Shutdown::Both);
            };
            let (local, drain) = match cipher {
                Some(c) => {
                    let (er, ew) = c.wrap(r, w);
                    bridge_rw(er, ew, shutdown)?
                }
                None => bridge_rw(r, w, shutdown)?,
            };
            Ok((local, Some(drain)))
        }
    }
}

/// Relay a gateway stream (`reader` / `writer`) through a connected
/// `LocalStream::pair()` so `client::handle` serves it like any other
/// connection. Either side closing ends both. Also returns a drain hook that
/// shuts down the local pair's write half and waits (bounded) for `gateway-out`
/// to encrypt and flush all queued bytes before `Restart` calls `exec()`.
fn bridge_rw<R, W, F>(reader: R, writer: W, shutdown: F) -> Result<(goatty_client::LocalStream, DrainFn)>
where
    R: Read + Send + 'static,
    W: Write + Send + 'static,
    F: Fn() + Send + Sync + 'static,
{
    let (ours, theirs) = goatty_client::LocalStream::pair().context("local stream pair")?;
    let drain_end = theirs.try_clone()?;
    let out_done = Arc::new((Mutex::new(false), Condvar::new()));
    let shutdown = Arc::new(shutdown);
    fn pump(mut from: impl Read, mut to: impl Write) {
        let mut buf = vec![0u8; 64 << 10];
        loop {
            match from.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if to.write_all(&buf[..n]).and_then(|()| to.flush()).is_err() {
                        break;
                    }
                }
            }
        }
    }
    let pipe_w = ours.try_clone()?;
    let pipe_r = ours;
    let sd1 = shutdown.clone();
    std::thread::Builder::new().name("gateway-in".into()).spawn(move || {
        pump(reader, &pipe_w);
        let _ = pipe_w.shutdown(std::net::Shutdown::Both);
        sd1();
    })?;
    let sd2 = shutdown;
    let out_done_thread = out_done.clone();
    std::thread::Builder::new().name("gateway-out".into()).spawn(move || {
        pump(&pipe_r, writer);
        *out_done_thread.0.lock() = true;
        out_done_thread.1.notify_all();
        let _ = pipe_r.shutdown(std::net::Shutdown::Both);
        sd2();
    })?;
    let drain: DrainFn = Box::new(move || {
        let _ = drain_end.shutdown(std::net::Shutdown::Write);
        let mut done = out_done.0.lock();
        if !*done {
            let _ = out_done.1.wait_for(&mut done, Duration::from_secs(2));
        }
    });
    Ok((theirs, drain))
}

/// The host, made now if needed.
fn host(daemon: &Arc<Daemon>) -> Result<Arc<Host>> {
    let mut net = daemon.net.lock();
    if let Some(h) = net.as_ref() {
        return Ok(h.clone());
    }
    let h = make(daemon)?;
    *net = Some(h.clone());
    Ok(h)
}

/// On start: serve Tailscale / LAN again if the user made this host available
/// (or used it before, so a leftover route gets cleaned up).
pub(crate) fn start(daemon: &Arc<Daemon>) {
    if paths().is_some_and(|p| p.state().exists())
        && let Err(e) = host(daemon)
    {
        log::error!("tailnet: {e:#}");
    }
}

/// The socket watchdog's tick: listen again if the gateway socket vanished.
pub(crate) fn check(daemon: &Arc<Daemon>) {
    let h = daemon.net.lock().clone();
    if let Some(h) = h {
        h.check();
    }
}

fn look_message(msg: &LookMsg) -> Option<ServerMsg> {
    serde_json::to_string(msg).ok().map(|json| ServerMsg::HostLook { json })
}

/// How this host looks, for a client that just connected. `None` without
/// `$HOME`.
pub(crate) fn look() -> Option<ServerMsg> {
    let paths = paths()?;
    let key = Identity::load_or_create(&paths.key()).inspect_err(|e| log::warn!("no device key: {e:#}")).ok()?.public();
    look_message(&LookMsg { key, look: look::own(&paths) })
}

/// Doesn't need the [`Host`], which talks to Tailscale.
fn set_look(daemon: &Daemon, look: HostLook) -> Result<LookMsg> {
    let paths = paths().context("no $HOME: nowhere to keep the icon")?;
    let key = Identity::load_or_create(&paths.key())?.public();
    let (look, changed) = look::set_own(&paths, look)?;
    let msg = LookMsg { key, look };
    if changed && let Some(m) = look_message(&msg) {
        daemon.broadcast_look(&m);
    }
    Ok(msg)
}

/// Answer a `Net` request (`goatty_net::api::Request` as JSON) of the paired
/// device with the key `device` (`None`: this host's user).
pub(crate) fn request(daemon: &Arc<Daemon>, device: Option<&str>, req: ReqId, json: &str) -> ServerMsg {
    let caller = device.map_or(Caller::User, Caller::Device);
    let reply = match serde_json::from_str::<Request>(json) {
        Err(e) => Reply::Error { message: format!("bad tailnet request: {e}") },
        Ok(Request::SetLook { look }) => match set_look(daemon, look) {
            Ok(msg) => Reply::Look(msg),
            Err(e) => Reply::Error { message: format!("{e:#}") },
        },
        Ok(request) => match host(daemon) {
            Ok(h) => h.request_from(caller, request),
            Err(e) => Reply::Error { message: format!("{e:#}") },
        },
    };
    match serde_json::to_string(&reply) {
        Ok(reply) => ServerMsg::Net { req, reply },
        Err(e) => ServerMsg::Error { req: Some(req), message: e.to_string() },
    }
}
