//! A byte stream to a peer's goatty port: a plain TCP connection to its
//! tailnet address when Tailscale has a TUN device, else `tailscale nc`
//! (userspace networking, where tailnet addresses aren't routable from
//! ordinary sockets).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::process::{Child, Stdio};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, anyhow, bail};
use parking_lot::{Condvar, Mutex};

use crate::DEFAULT_PORT;
use crate::pairing::{KnownHost, PairToken};
use crate::tailscale::{Tailscale, parse_host_port};

/// How to reach tailnet addresses from this computer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// A TCP connection (Tailscale has a TUN device).
    Direct,
    /// `tailscale nc` (userspace networking).
    Nc,
}

impl Mode {
    pub fn for_tun(tun: bool) -> Self {
        if tun { Mode::Direct } else { Mode::Nc }
    }
}

pub struct Link {
    pub reader: Box<dyn Read + Send>,
    pub writer: Box<dyn Write + Send>,
    pub closer: Closer,
    /// What `tailscale nc` said on stderr (empty for TCP).
    pub stderr: Arc<Mutex<Vec<String>>>,
}

enum Inner {
    Tcp(TcpStream),
    Child(Child),
}

/// Closes a link from any thread, which unblocks its reader.
#[derive(Clone)]
pub struct Closer(Arc<Mutex<Option<Inner>>>);

impl Closer {
    pub fn close(&self) {
        match self.0.lock().take() {
            Some(Inner::Tcp(s)) => shutdown(&s),
            Some(Inner::Child(mut c)) => {
                let _ = c.kill();
                let _ = c.wait();
            }
            None => {}
        }
    }
}

/// Shut `s` down in both directions and wake the threads that read or write
/// it (through clones).
pub(crate) fn shutdown(s: &TcpStream) {
    let _ = s.shutdown(std::net::Shutdown::Both);
    // Elsewhere that wakes them. Windows only fails the calls made after it: a
    // `recv` that waits already goes on waiting until the peer closes.
    #[cfg(windows)]
    {
        use std::os::windows::io::AsRawSocket;
        use windows_sys::Win32::System::IO::CancelIoEx;
        // SAFETY: the socket is open for as long as `s` is borrowed, and a
        // null OVERLAPPED means every pending call on it.
        unsafe {
            CancelIoEx(s.as_raw_socket() as _, std::ptr::null());
        }
    }
}

impl Link {
    /// A link over a TCP connection that's already open.
    pub fn tcp(s: TcpStream) -> Result<Self> {
        // Keystrokes and echoes are tiny: don't let Nagle hold them back.
        s.set_nodelay(true)?;
        let r = s.try_clone()?;
        let w = s.try_clone()?;
        Ok(Link {
            reader: Box::new(r),
            writer: Box::new(w),
            closer: Closer(Arc::new(Mutex::new(Some(Inner::Tcp(s))))),
            stderr: Arc::default(),
        })
    }
}

/// Where a host's gateway is, for a client that opens the connection itself
/// (goatty's mobile apps, which have no `tailscale` command to ask).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DialTarget {
    /// Its MagicDNS name; empty when it isn't known.
    pub dns: String,
    /// Its tailnet address, IPv4 unless it only has IPv6; empty when only the
    /// name is known.
    pub addr: String,
    /// Its tailnet IPv6 address when `addr` is IPv4; empty when unknown.
    pub addr6: String,
    pub port: u16,
}

impl DialTarget {
    /// What a user typed: a MagicDNS name or tailnet address, with an
    /// optional `:port` (else [`DEFAULT_PORT`]).
    pub fn parse(input: &str) -> Result<Self> {
        let (host, port) = parse_host_port(input);
        if host.is_empty() || host.chars().any(|c| c.is_whitespace() || c.is_control() || matches!(c, '/' | '@' | '[' | ']')) {
            bail!("enter a Tailscale host name or address, like box.tail1234.ts.net or 100.64.0.1");
        }
        let port = port.unwrap_or(DEFAULT_PORT);
        // A colon that's neither an IPv6 address' nor in front of a port.
        let is_ip = host.parse::<IpAddr>().is_ok();
        if !is_ip && host.contains(':') {
            bail!("{input} isn't a host name or address with a port");
        }
        let (dns, addr) = if is_ip { (String::new(), host) } else { (host, String::new()) };
        Ok(Self { dns, addr, addr6: String::new(), port })
    }

    /// The known addresses: `addr`, then `addr6`.
    pub fn ips(&self) -> Vec<IpAddr> {
        [&self.addr, &self.addr6].into_iter().filter_map(|a| a.parse().ok()).collect()
    }

    /// How hosts are keyed: the MagicDNS name, else the address.
    pub fn host_id(&self) -> &str {
        if self.dns.is_empty() { &self.addr } else { &self.dns }
    }

    /// Ordered `(DialTarget, is_lan)` candidates for connecting to a paired
    /// host: Tailscale first when present, then LAN (or LAN only).
    pub fn candidates_for_host(h: &KnownHost) -> Vec<(Self, bool)> {
        let mut out = Vec::new();
        if h.has_tailnet() {
            out.push((
                Self {
                    dns: real_name(&h.dns),
                    addr: h.addr.clone(),
                    addr6: h.addr6.clone(),
                    port: if h.port > 0 { h.port } else { DEFAULT_PORT },
                },
                false,
            ));
        }
        if h.has_lan() {
            out.push((
                Self {
                    dns: String::new(),
                    addr: h.lan_addr.clone().unwrap_or_default(),
                    addr6: String::new(),
                    port: h.lan_port.unwrap_or(DEFAULT_PORT),
                },
                true,
            ));
        }
        if out.is_empty() {
            out.push((Self::from(h), false));
        }
        out
    }

    /// Ordered `(DialTarget, is_lan)` candidates for pairing with a token:
    /// Tailscale first when present, then LAN (or LAN only).
    pub fn candidates_for_token(t: &PairToken) -> Vec<(Self, bool)> {
        let mut out = Vec::new();
        if t.has_tailnet() {
            out.push((Self { dns: real_name(&t.dns), addr: t.addr.clone(), addr6: t.addr6.clone(), port: t.port }, false));
        }
        if t.has_lan() {
            out.push((Self { dns: String::new(), addr: t.lan_addr.clone(), addr6: String::new(), port: t.lan_port }, true));
        }
        if out.is_empty() {
            out.push((Self::from(t), false));
        }
        out
    }
}

/// `dns`, unless it's the address that stands in for a missing name.
fn real_name(dns: &str) -> String {
    if dns.parse::<IpAddr>().is_ok() { String::new() } else { dns.to_string() }
}

impl From<&KnownHost> for DialTarget {
    fn from(h: &KnownHost) -> Self {
        if !h.has_tailnet() && h.has_lan() {
            Self {
                dns: String::new(),
                addr: h.lan_addr.clone().unwrap_or_default(),
                addr6: String::new(),
                port: h.lan_port.unwrap_or(DEFAULT_PORT),
            }
        } else {
            Self { dns: real_name(&h.dns), addr: h.addr.clone(), addr6: h.addr6.clone(), port: h.port }
        }
    }
}

impl From<&PairToken> for DialTarget {
    fn from(t: &PairToken) -> Self {
        if !t.has_tailnet() && t.has_lan() {
            Self { dns: String::new(), addr: t.lan_addr.clone(), addr6: String::new(), port: t.lan_port }
        } else {
            Self { dns: real_name(&t.dns), addr: t.addr.clone(), addr6: t.addr6.clone(), port: t.port }
        }
    }
}

/// Connect to `addr:port` on the tailnet. TCP connects give up after
/// `timeout`; `tailscale nc` reports failures when its stream is read.
pub fn open(ts: &Tailscale, mode: Mode, addr: &str, port: u16, timeout: Duration) -> Result<Link> {
    match mode {
        Mode::Direct => {
            let target = resolve(addr, port)?;
            let s = TcpStream::connect_timeout(&target, timeout).with_context(|| format!("couldn't connect to {addr}:{port}"))?;
            Link::tcp(s)
        }
        Mode::Nc => {
            let mut child = ts
                .nc(addr, port)
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()
                .with_context(|| format!("couldn't run {} nc", ts.program.display()))?;
            let stdin = child.stdin.take().context("stdin")?;
            let stdout = child.stdout.take().context("stdout")?;
            let stderr = Arc::new(Mutex::new(Vec::new()));
            if let Some(err) = child.stderr.take() {
                let lines = stderr.clone();
                let _ = std::thread::Builder::new().name("tailscale-nc-stderr".into()).spawn(move || {
                    for line in BufReader::new(err).lines().map_while(Result::ok) {
                        log::info!("tailscale nc: {line}");
                        let mut l = lines.lock();
                        if l.len() == 20 {
                            l.remove(0);
                        }
                        l.push(line);
                    }
                });
            }
            Ok(Link {
                reader: Box::new(stdout),
                writer: Box::new(stdin),
                closer: Closer(Arc::new(Mutex::new(Some(Inner::Child(child))))),
                stderr,
            })
        }
    }
}

fn resolve(addr: &str, port: u16) -> Result<SocketAddr> {
    (addr, port)
        .to_socket_addrs()
        .with_context(|| format!("couldn't resolve {addr}"))?
        .next()
        .ok_or_else(|| anyhow!("no address for {addr}"))
}

/// Closes the link unless dropped within `timeout`: a deadline for the
/// handshake, which works for pipes (`tailscale nc`) too.
pub struct Deadline {
    done: Arc<(Mutex<bool>, Condvar)>,
}

impl Deadline {
    pub fn start(closer: &Closer, timeout: Duration) -> Self {
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let (d, closer) = (done.clone(), closer.clone());
        let _ = std::thread::Builder::new().name("gateway-deadline".into()).spawn(move || {
            let mut finished = d.0.lock();
            if !*finished && d.1.wait_for(&mut finished, timeout).timed_out() && !*finished {
                drop(finished);
                closer.close();
            }
        });
        Self { done }
    }
}

impl Drop for Deadline {
    fn drop(&mut self) {
        *self.done.0.lock() = true;
        self.done.1.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn dial_targets() {
        let t = |s: &str| DialTarget::parse(s).unwrap();
        let name = t("box.tail1.ts.net.");
        assert_eq!((name.dns.as_str(), name.addr.as_str(), name.port), ("box.tail1.ts.net", "", DEFAULT_PORT));
        assert_eq!(name.host_id(), "box.tail1.ts.net");
        assert!(name.ips().is_empty());
        let v4 = t(" 100.64.0.1:7500 ");
        assert_eq!((v4.dns.as_str(), v4.host_id(), v4.port), ("", "100.64.0.1", 7500));
        let v6 = t("[fd7a:115c:a1e0::1]:7500");
        assert_eq!((v6.ips(), v6.port), (vec!["fd7a:115c:a1e0::1".parse().unwrap()], 7500));
        assert_eq!(t("fd7a:115c:a1e0::1").port, DEFAULT_PORT);
        for bad in ["", "  ", "a b", "user@box", "ssh://box", "box:99999", "[fd7a::1", "a\u{7}b"] {
            assert!(DialTarget::parse(bad).is_err(), "{bad:?}");
        }

        let mut host = KnownHost {
            dns: "100.64.0.1".into(),
            name: "box".into(),
            addr: "100.64.0.1".into(),
            addr6: "fd7a:115c:a1e0::1".into(),
            port: 7422,
            key: String::new(),
            paired_unix: 0,
            lan_addr: Some("192.168.1.50".into()),
            lan_port: Some(7422),
            encrypted: false,
            aliases: Vec::new(),
        };
        assert_eq!(DialTarget::from(&host).dns, "", "an address in place of the name isn't a name");
        assert_eq!(DialTarget::from(&host).ips().len(), 2);
        let cands = DialTarget::candidates_for_host(&host);
        assert_eq!(cands.len(), 2);
        assert!(!cands[0].1 && cands[1].1 && cands[1].0.addr == "192.168.1.50");
        host.dns = "box.ts.net".into();
        assert_eq!(DialTarget::from(&host).dns, "box.ts.net");
    }
}
