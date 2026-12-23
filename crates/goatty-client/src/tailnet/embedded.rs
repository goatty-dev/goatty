//! Pairing and probing for clients that bring their own device key and open
//! their own connections: goatty's mobile apps, where there is no `tailscale`
//! command, the key lives in the system's vault and the hosts in the app's own
//! storage. Nothing here runs a program or touches a file.
//!
//! * [`pair_with_token`]: with the `goatty-pair:…` code from the host.
//! * [`Pairing`]: with six digits both users compare.
//! * [`probe`]: who answers at an address.
//!
//! Both ways of pairing give a [`KnownHost`] for the client to store.
//! [`TailnetTarget::embedded`](crate::TailnetTarget::embedded) connects to it.

use std::io::{BufReader, Read, Write};
use std::net::IpAddr;
use std::time::Duration;

use anyhow::Result;
use goatty_net::discovery::PROBE_TIMEOUT;
use goatty_net::gateway::{self, Greeting, Probe};
use goatty_net::identity::Identity;
use goatty_net::link::{Closer, Deadline, DialTarget, Link};
use goatty_net::pairing::{KnownHost, PairToken, lan_host_id};
use goatty_net::tailscale::is_tailnet_ip;

use super::{CONNECT_TIMEOUT, now_unix};
use crate::TailnetDialer;

type Reader = BufReader<Box<dyn Read + Send>>;
type Writer = Box<dyn Write + Send>;

/// An open link after its handshake.
struct Opened<T> {
    answer: T,
    reader: Reader,
    writer: Writer,
    closer: Closer,
    /// The tailnet address that answered, for targets known by name only.
    addr: Option<IpAddr>,
}

/// Dial and run `handshake`, each within `timeout`. The link is closed when
/// the handshake fails.
fn open<T>(
    dialer: &dyn TailnetDialer,
    target: &DialTarget,
    timeout: Duration,
    handshake: impl FnOnce(&mut Reader, &mut Writer) -> Result<T>,
) -> Result<Opened<T>> {
    let stream = dialer.dial(target, timeout)?;
    let addr = stream.peer_addr().ok().map(|a| a.ip().to_canonical()).filter(is_tailnet_ip);
    let l = Link::tcp(stream)?;
    let (mut reader, mut writer) = (BufReader::new(l.reader), l.writer);
    let answer = {
        let _deadline = Deadline::start(&l.closer, timeout);
        handshake(&mut reader, &mut writer)
    };
    match answer {
        Ok(answer) => Ok(Opened { answer, reader, writer, closer: l.closer, addr }),
        Err(e) => {
            l.closer.close();
            Err(e)
        }
    }
}

/// Ask whoever answers at `target` who it is: goatty's version and name there,
/// its key, and whether its pairing window is open. Not proof of anything:
/// only connecting to a paired host checks the key.
pub fn probe(dialer: &dyn TailnetDialer, target: &DialTarget) -> Result<Probe> {
    let o = open(dialer, target, PROBE_TIMEOUT, gateway::probe)?;
    o.closer.close();
    Ok(o.answer)
}

/// Whether `target` (and the peer IP that answered, if known) refers to a
/// Tailscale endpoint rather than a private LAN address.
fn is_tailnet_endpoint(target: &DialTarget, peer_addr: Option<IpAddr>) -> bool {
    if peer_addr.is_some() {
        return true;
    }
    if !target.addr6.is_empty() || target.dns.ends_with(".ts.net") {
        return true;
    }
    match target.addr.parse::<IpAddr>() {
        Ok(ip) => is_tailnet_ip(&ip),
        Err(_) => !target.dns.is_empty(),
    }
}

/// Pair with the host whose one-time code (`goatty-pair:…`) is in `text`,
/// introducing this device as `my_name`. `text` may hold more than the code
/// ([`PairToken::find`]). Tries Tailscale first when present and falls back to
/// the token's LAN address if Tailscale cannot be reached. The host must show
/// the key from the code, and no one has to confirm anything there.
pub fn pair_with_token(identity: &Identity, dialer: &dyn TailnetDialer, text: &str, my_name: &str) -> Result<KnownHost> {
    let token = PairToken::decode(PairToken::find(text).as_deref().unwrap_or(text))?;
    let candidates = DialTarget::candidates_for_token(&token);
    let mut opened = None;
    let mut last_err = None;
    for (target, _is_lan) in candidates {
        match open(dialer, &target, CONNECT_TIMEOUT, |r, w| gateway::pair_with_token(r, w, identity, my_name, &token)) {
            Ok(o) => {
                opened = Some(o);
                break;
            }
            Err(e) => {
                if gateway::GatewayError::refusal(&e).is_some()
                    || matches!(e.downcast_ref(), Some(gateway::GatewayError::HostKeyChanged { .. }))
                {
                    return Err(e);
                }
                last_err = Some(e);
            }
        }
    }
    let o = match opened {
        Some(o) => o,
        None => return Err(last_err.unwrap_or_else(|| anyhow::anyhow!("no reachable address in pairing code"))),
    };
    o.closer.close();
    let greeting = o.answer;
    let name = if token.name.is_empty() { shown_name(&greeting) } else { token.name.clone() };
    Ok(KnownHost {
        dns: token.host_id(),
        name: if name.is_empty() { token.display_name().to_string() } else { name },
        addr: token.addr,
        addr6: token.addr6,
        port: token.port,
        key: greeting.key,
        paired_unix: now_unix(),
        lan_addr: (!token.lan_addr.is_empty()).then_some(token.lan_addr),
        lan_port: (token.lan_port > 0).then_some(token.lan_port),
        encrypted: greeting.eph.is_some(),
        aliases: Vec::new(),
    })
}

/// Pair with a discovered host at `target` in one step using its single-use
/// short pairing code (`XXXX-XXXX`), introducing this device as `my_name`.
pub fn pair_with_short_code(
    identity: &Identity,
    dialer: &dyn TailnetDialer,
    target: &DialTarget,
    expected_key: Option<&str>,
    code: &str,
    my_name: &str,
) -> Result<KnownHost> {
    let o = open(dialer, target, CONNECT_TIMEOUT, |r, w| gateway::pair_with_short_code(r, w, identity, my_name, expected_key, code))?;
    o.closer.close();
    let greeting = o.answer;
    let name = shown_name(&greeting);
    let is_tailnet = is_tailnet_endpoint(target, o.addr);
    let (dns, addr, addr6, port, lan_addr, lan_port) = if is_tailnet {
        (
            target.host_id().to_string(),
            if target.addr.is_empty() { o.addr.map(|ip| ip.to_string()).unwrap_or_default() } else { target.addr.clone() },
            target.addr6.clone(),
            target.port,
            None,
            None,
        )
    } else {
        (lan_host_id(&greeting.key), String::new(), String::new(), 0, Some(target.host_id().to_string()), Some(target.port))
    };
    Ok(KnownHost {
        dns,
        name: if name.is_empty() { target.host_id().to_string() } else { name },
        addr,
        addr6,
        port,
        key: greeting.key,
        paired_unix: now_unix(),
        lan_addr,
        lan_port,
        encrypted: greeting.eph.is_some(),
        aliases: Vec::new(),
    })
}

/// A pairing with six digits: show [`Self::code`], let this device's user
/// compare it with the host's screen, and [`Self::wait`] for the host's user.
/// Store the host only once both said yes.
pub struct Pairing {
    /// The six digits (`goatty_net::pairing::spaced` for the screen).
    pub code: String,
    /// How the host introduced itself. Anyone can claim a name: only the code
    /// tells whether it's the host the user means.
    pub greeting: Greeting,
    host: KnownHost,
    reader: Reader,
    _writer: Writer,
    closer: Closer,
    inner: gateway::Pairing,
}

impl Pairing {
    /// Ask the host at `target` to pair (its pairing window must be open),
    /// introducing this device as `my_name`. Returns once the host shows the
    /// code too.
    pub fn start(identity: &Identity, dialer: &dyn TailnetDialer, target: &DialTarget, my_name: &str) -> Result<Self> {
        let o = open(dialer, target, CONNECT_TIMEOUT, |r, w| gateway::start_pairing(r, w, identity, my_name))?;
        let inner = o.answer;
        let name = shown_name(&inner.greeting);
        let is_tailnet = is_tailnet_endpoint(target, o.addr);
        let (dns, addr, addr6, port, lan_addr, lan_port) = if is_tailnet {
            (
                target.host_id().to_string(),
                if target.addr.is_empty() { o.addr.map(|ip| ip.to_string()).unwrap_or_default() } else { target.addr.clone() },
                target.addr6.clone(),
                target.port,
                None,
                None,
            )
        } else {
            (lan_host_id(&inner.greeting.key), String::new(), String::new(), 0, Some(target.host_id().to_string()), Some(target.port))
        };
        let host = KnownHost {
            dns,
            name: if name.is_empty() { target.host_id().to_string() } else { name },
            addr,
            addr6,
            port,
            key: inner.greeting.key.clone(),
            paired_unix: 0,
            lan_addr,
            lan_port,
            encrypted: inner.greeting.eph.is_some(),
            aliases: Vec::new(),
        };
        Ok(Self {
            code: inner.code.clone(),
            greeting: inner.greeting.clone(),
            host,
            reader: o.reader,
            _writer: o.writer,
            closer: o.closer,
            inner,
        })
    }

    /// Until the host's user confirms (the host to store), rejects, or the
    /// host's pairing window closes (a
    /// [`GatewayError::Refused`](gateway::GatewayError::Refused)), or the
    /// pairing is cancelled. A link that died without a word isn't noticed
    /// here: offer to cancel.
    pub fn wait(&mut self) -> Result<KnownHost> {
        self.inner.wait(&mut self.reader)?;
        Ok(KnownHost { paired_unix: now_unix(), ..self.host.clone() })
    }

    /// Ends the pairing from another thread, also before [`Self::wait`] is
    /// called, which then fails. Dropping the pairing ends it too.
    pub fn canceller(&self) -> impl Fn() + Send + Sync + 'static {
        let closer = self.closer.clone();
        move || closer.close()
    }
}

impl Drop for Pairing {
    fn drop(&mut self) {
        self.closer.close();
    }
}

/// The host's own name, fit to show and store: it comes from a host that
/// hasn't proven anything yet.
fn shown_name(g: &Greeting) -> String {
    g.name.chars().filter(|c| !c.is_control()).take(64).collect()
}

#[cfg(test)]
mod tests {
    use std::net::{SocketAddr, TcpListener, TcpStream};
    use std::sync::Arc;
    use std::time::Instant;

    use goatty_net::Paths;
    use goatty_net::gateway::{Accepted, Gateway, GatewayError, HostInfo, Refusal};
    use parking_lot::Mutex;

    use super::*;
    use crate::{Endpoint, TailnetTarget};

    /// A real gateway on a loopback port. After a paired device's handshake
    /// it echoes.
    struct Host {
        gateway: Arc<Gateway>,
        addr: SocketAddr,
        _dir: tempfile::TempDir,
    }

    fn host() -> Host {
        let dir = tempfile::tempdir().unwrap();
        // The bell: whatever a host calls itself, it must be fit to show.
        let info = HostInfo { name: "de\x07sk".into(), goatty: "0.4.6".into(), protocol: (7, 20) };
        let gateway = Arc::new(Gateway::new(Paths::new(dir.path().join("host")), info).unwrap());
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let g = gateway.clone();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let (g, mut stream) = (g.clone(), stream.unwrap());
                std::thread::spawn(move || match g.accept(&mut stream) {
                    Ok(Accepted::Device(_)) => {
                        let mut buf = [0u8; 64];
                        while let Ok(n @ 1..) = stream.read(&mut buf) {
                            let _ = stream.write_all(&buf[..n]);
                        }
                    }
                    Ok(Accepted::EncryptedDevice(_, cipher)) => {
                        let (mut r, mut w) = cipher.wrap(stream.try_clone().unwrap(), stream);
                        let mut buf = [0u8; 64];
                        while let Ok(n @ 1..) = r.read(&mut buf) {
                            let _ = w.write_all(&buf[..n]);
                            let _ = w.flush();
                        }
                    }
                    _ => {}
                });
            }
        });
        Host { gateway, addr, _dir: dir }
    }

    /// Stands in for the phone's: always connects to the test gateway.
    #[derive(Debug)]
    struct TestDialer {
        to: SocketAddr,
        dialed: Mutex<Vec<DialTarget>>,
    }

    impl TailnetDialer for TestDialer {
        fn dial(&self, target: &DialTarget, timeout: Duration) -> Result<TcpStream> {
            self.dialed.lock().push(target.clone());
            Ok(TcpStream::connect_timeout(&self.to, timeout)?)
        }
    }

    fn dialer(h: &Host) -> Arc<TestDialer> {
        Arc::new(TestDialer { to: h.addr, dialed: Mutex::default() })
    }

    fn token(h: &Host) -> PairToken {
        PairToken {
            version: 1,
            dns: "desk.tail1.ts.net".into(),
            addr: "100.64.0.1".into(),
            addr6: "fd7a:115c:a1e0::1".into(),
            name: "desk".into(),
            port: 7500,
            key: h.gateway.public_key(),
            secret: h.gateway.pairing_secret().unwrap(),
            lan_addr: String::new(),
            lan_port: 0,
        }
    }

    fn refusal(e: &anyhow::Error) -> Refusal {
        GatewayError::refusal(e).unwrap_or_else(|| panic!("not a refusal: {e:#}"))
    }

    #[test]
    fn pairs_with_a_token_and_connects() {
        let (h, me) = (host(), Arc::new(Identity::generate().unwrap()));
        let d = dialer(&h);
        h.gateway.open_pairing(Duration::from_secs(60));
        let token = token(&h);
        let pasted = format!("goatty net pair {}\n", token.encode().unwrap());

        let known = pair_with_token(&me, d.as_ref(), &pasted, "phone").unwrap();
        assert_eq!(
            KnownHost { paired_unix: 0, ..known.clone() },
            KnownHost {
                dns: "desk.tail1.ts.net".into(),
                name: "desk".into(),
                addr: "100.64.0.1".into(),
                addr6: "fd7a:115c:a1e0::1".into(),
                port: 7500,
                key: h.gateway.public_key(),
                paired_unix: 0,
                lan_addr: None,
                lan_port: None,
                encrypted: true,
                aliases: Vec::new(),
            }
        );
        assert!(known.paired_unix > 0);
        assert_eq!(d.dialed.lock()[0], DialTarget::from(&token), "every address and the port from the code");
        assert_eq!(h.gateway.devices().unwrap()[0].name, "phone");

        // Single-use, and only the host from the code gets the proof.
        assert_eq!(refusal(&pair_with_token(&me, d.as_ref(), &pasted, "phone").unwrap_err()), Refusal::PairingClosed);
        let other = PairToken { key: Identity::generate().unwrap().public(), ..token };
        let e = pair_with_token(&me, d.as_ref(), &other.encode().unwrap(), "phone").unwrap_err();
        assert!(matches!(e.downcast_ref(), Some(GatewayError::HostKeyChanged { .. })), "{e:#}");
        assert!(pair_with_token(&me, d.as_ref(), "goatty-pair:nope", "phone").is_err());

        // The stored host and the vault's key are all it takes to connect.
        let me = Arc::new(Identity::from_secret(&me.secret()));
        let endpoint = Endpoint::Tailnet(TailnetTarget::embedded(me, known.clone(), d.clone()));
        assert_eq!((endpoint.label(), endpoint.is_local()), ("desk", false));
        assert_eq!(endpoint.default_opts(), goatty_proto::StreamOpts::REMOTE);
        for _ in 0..2 {
            let mut t = endpoint.connect(false).unwrap();
            t.writer.write_all(b"hello").unwrap();
            let mut buf = [0u8; 5];
            t.reader.read_exact(&mut buf).unwrap();
            assert_eq!(&buf, b"hello");
            t.closer.close();
            assert_eq!(t.reader.read(&mut buf).unwrap_or(0), 0, "closing unblocks the reader");
        }
        assert_eq!(*d.dialed.lock().last().unwrap(), DialTarget::from(&known));

        // Another key, a host with another key, and a revoked device.
        let stranger = TailnetTarget::embedded(Arc::new(Identity::generate().unwrap()), known.clone(), d.clone());
        assert_eq!(refusal(&Endpoint::Tailnet(stranger).connect(false).err().unwrap()), Refusal::NotPaired);
        h.gateway.forget_all().unwrap();
        assert_eq!(refusal(&endpoint.connect(false).err().unwrap()), Refusal::NotPaired);
        let reinstalled = dialer(&host());
        let Endpoint::Tailnet(t) = &endpoint else { unreachable!() };
        let me = t.embedded.as_ref().unwrap().identity.clone();
        let e = Endpoint::Tailnet(TailnetTarget::embedded(me, known, reinstalled)).connect(false).err().unwrap();
        assert!(matches!(e.downcast_ref(), Some(GatewayError::HostKeyChanged { .. })), "{e:#}");
    }

    #[test]
    fn pairs_with_six_digits() {
        let (h, me) = (host(), Identity::generate().unwrap());
        let d = dialer(&h);
        let target = DialTarget::parse("desk.tail1.ts.net:7500").unwrap();
        assert_eq!(refusal(&Pairing::start(&me, d.as_ref(), &target, "phone").err().unwrap()), Refusal::PairingClosed);

        assert!(!probe(d.as_ref(), &target).unwrap().pairing);
        h.gateway.open_pairing(Duration::from_secs(60));
        let p = probe(d.as_ref(), &target).unwrap();
        assert!(p.pairing && p.greeting.key == h.gateway.public_key());

        let mut pairing = Pairing::start(&me, d.as_ref(), &target, "phone").unwrap();
        let pending = h.gateway.pairing().unwrap().pending;
        assert_eq!((pending[0].code.as_str(), pending[0].name.as_str()), (pairing.code.as_str(), "phone"));
        assert_eq!(pairing.greeting.key, h.gateway.public_key());
        h.gateway.decide(pending[0].id, true).unwrap();
        let known = pairing.wait().unwrap();
        assert_eq!((known.dns.as_str(), known.name.as_str(), known.port), ("desk.tail1.ts.net", "desk", 7500));
        assert_eq!(known.addr, "", "loopback isn't a tailnet address to remember");
        assert!(known.key == h.gateway.public_key() && known.paired_unix > 0);
        assert_eq!(h.gateway.devices().unwrap()[0].key, me.public());

        // The host's user says no.
        let mut pairing = Pairing::start(&me, d.as_ref(), &target, "phone").unwrap();
        h.gateway.decide(h.gateway.pairing().unwrap().pending[0].id, false).unwrap();
        assert_eq!(refusal(&pairing.wait().unwrap_err()), Refusal::Rejected);
    }

    #[test]
    fn cancelling_ends_the_wait() {
        let (h, me) = (host(), Identity::generate().unwrap());
        let d = dialer(&h);
        h.gateway.open_pairing(Duration::from_secs(60));
        let target = DialTarget::parse("100.64.0.1").unwrap();
        let mut pairing = Pairing::start(&me, d.as_ref(), &target, "phone").unwrap();
        let cancel = pairing.canceller();
        let since = Instant::now();
        let waiting = std::thread::spawn(move || pairing.wait());
        std::thread::sleep(Duration::from_millis(100));
        cancel();
        assert!(waiting.join().unwrap().is_err());
        assert!(since.elapsed() < Duration::from_secs(10));
        // Before the wait too.
        let mut pairing = Pairing::start(&me, d.as_ref(), &target, "phone").unwrap();
        pairing.canceller()();
        assert!(pairing.wait().is_err());
        assert!(h.gateway.devices().unwrap().is_empty());
    }

    #[derive(Debug, PartialEq)]
    struct VpnOff;
    impl std::fmt::Display for VpnOff {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str("the VPN is off")
        }
    }
    impl std::error::Error for VpnOff {}
    impl TailnetDialer for VpnOff {
        fn dial(&self, _: &DialTarget, _: Duration) -> Result<TcpStream> {
            Err(VpnOff.into())
        }
    }

    #[test]
    fn a_dialers_error_arrives_as_it_is() {
        let known = KnownHost {
            dns: "desk.ts.net".into(),
            name: "desk".into(),
            addr: String::new(),
            addr6: String::new(),
            port: 7422,
            key: String::new(),
            paired_unix: 0,
            lan_addr: None,
            lan_port: None,
            encrypted: false,
            aliases: Vec::new(),
        };
        let target = DialTarget::from(&known);
        let me = Arc::new(Identity::generate().unwrap());
        let endpoint = Endpoint::Tailnet(TailnetTarget::embedded(me.clone(), known, Arc::new(VpnOff)));
        assert_eq!(endpoint.connect(false).err().unwrap().downcast_ref(), Some(&VpnOff));
        assert_eq!(probe(&VpnOff, &target).unwrap_err().downcast_ref(), Some(&VpnOff));
        assert_eq!(Pairing::start(&me, &VpnOff, &target, "phone").err().unwrap().downcast_ref(), Some(&VpnOff));
    }

    #[test]
    fn a_silent_host_doesnt_hold_a_probe_forever() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let d = TestDialer { to: listener.local_addr().unwrap(), dialed: Mutex::default() };
        let since = Instant::now();
        assert!(probe(&d, &DialTarget::parse("100.64.0.1").unwrap()).is_err());
        assert!(since.elapsed() < PROBE_TIMEOUT * 3);
    }

    #[derive(Debug)]
    struct LanOnlyDialer {
        to: SocketAddr,
        dialed: Mutex<Vec<DialTarget>>,
    }

    impl TailnetDialer for LanOnlyDialer {
        fn dial(&self, target: &DialTarget, timeout: Duration) -> Result<TcpStream> {
            self.dialed.lock().push(target.clone());
            if target.addr.starts_with("100.") || target.dns.ends_with(".ts.net") {
                anyhow::bail!("tailnet unavailable on this phone");
            }
            Ok(TcpStream::connect_timeout(&self.to, timeout)?)
        }
    }

    #[test]
    fn dual_token_and_host_fall_back_to_lan_on_embedded_client() {
        let (h, me) = (host(), Arc::new(Identity::generate().unwrap()));
        let d = Arc::new(LanOnlyDialer { to: h.addr, dialed: Mutex::default() });
        h.gateway.open_pairing(Duration::from_secs(60));
        let mut tok = token(&h);
        tok.lan_addr = "192.168.1.42".into();
        tok.lan_port = 7422;
        let known = pair_with_token(&me, d.as_ref(), &tok.encode().unwrap(), "phone").unwrap();
        assert_eq!(known.lan_addr.as_deref(), Some("192.168.1.42"));
        assert_eq!(known.lan_port, Some(7422));
        assert!(known.encrypted);
        // Connecting falls back to LAN automatically when Tailscale fails.
        let endpoint = Endpoint::Tailnet(TailnetTarget::embedded(me, known, d.clone()));
        let mut t = endpoint.connect(false).unwrap();
        t.writer.write_all(b"hello").unwrap();
        let mut buf = [0u8; 5];
        t.reader.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"hello");
        assert!(d.dialed.lock().iter().any(|dt| dt.addr == "192.168.1.42"));
    }
}
