//! `goattyd ssh-code`: how to reach this computer over SSH, as a code goatty's
//! phone app scans or pastes ([`goatty_net::ssh_code`]). For computers without
//! Tailscale; `goattyd net pair` is the way with it.
//!
//! It only looks: at sshd's public host keys and configuration, the network
//! interfaces and Tailscale's status. It talks to the SSH server on this
//! computer, never to goattyd, and changes nothing.
//!
//! The code goes to stdout and everything about it to stderr, so
//! `goattyd ssh-code | wl-copy` copies just the code.

use std::io::{IsTerminal, Read};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use anyhow::{Context, Result, bail};
use goatty_config::cli_style::{self as st, eprintln, println};
use goatty_net::ssh_code::{MAX_ADDRS, MAX_KEYS, MAX_NAME, SshCode, fingerprint, is_address};
use goatty_net::tailscale::{Tailscale, is_tailnet_ip};

#[derive(clap::Args)]
pub struct SshCodeArgs {
    /// Also draw it as a QR code, to scan with a phone.
    #[arg(long)]
    qr: bool,
    /// Add a name or address that works from elsewhere, such as your router's DynDNS name (repeatable).
    #[arg(long, value_name = "HOST", conflicts_with = "address")]
    public: Vec<String>,
    /// Use only this name or address, not the ones found on this computer (repeatable).
    #[arg(long, value_name = "HOST")]
    address: Vec<String>,
    /// The port phones connect to (default: the one sshd listens on here).
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    port: Option<u16>,
    /// The user to log in as (default: you).
    #[arg(long)]
    user: Option<String>,
    /// A public host key file of the SSH server (default: the ones in its configuration directory; repeatable).
    #[arg(long, value_name = "FILE.pub")]
    host_key: Vec<PathBuf>,
}

pub fn run(args: SshCodeArgs) -> Result<()> {
    let user = args.user.or_else(current_user).context("couldn't tell your user name: pass --user NAME")?;
    if let Some(bad) = args.public.iter().chain(&args.address).find(|a| !is_address(a)) {
        bail!("{bad:?} isn't a host name or IP address (the port goes in --port)");
    }
    let found = if args.address.is_empty() { Found::here() } else { Found::default() };
    let dir = config_dir();
    let config = SshdConfig::load(&dir);

    // The server on this computer. Behind a port forward, `--port` is the
    // outside port, so nothing has to answer on it here.
    let hosts: Vec<IpAddr> = [Ipv4Addr::LOCALHOST.into(), Ipv6Addr::LOCALHOST.into()]
        .into_iter()
        .chain(found.lan.iter().chain(&found.tailnet).copied())
        .collect();
    let ports: Vec<u16> = args.port.into_iter().chain(config.ports.iter().copied()).chain(config.ports.is_empty().then_some(22)).collect();
    let server = ports.iter().find_map(|&p| hosts.iter().map(|&ip| SocketAddr::new(ip, p)).find(|&a| ssh_answers(a)));
    let port = match (args.port, server) {
        (Some(port), server) => {
            if server.is_none_or(|s| s.port() != port) {
                eprintln!(
                    "{} no SSH server answers on port {port} on this computer: right only if something forwards that port to it.",
                    st::warn_mark()
                );
            }
            port
        }
        (None, Some(server)) => server.port(),
        (None, None) => bail!(
            "no SSH server answers on this computer (port {}). {}",
            ports.iter().map(u16::to_string).collect::<Vec<_>>().join(", "),
            START_SSHD
        ),
    };

    let (fingerprints, keys_from) = if args.host_key.is_empty() {
        host_keys(&dir, &config, server)?
    } else {
        let keys = args.host_key.iter().map(|p| read_public_key(p)).collect::<Result<Vec<_>>>()?;
        (keys, "the given files".to_string())
    };

    let mut addrs: Vec<String> = args.address;
    addrs.extend(found.lan.iter().map(IpAddr::to_string));
    addrs.extend(args.public.iter().cloned());
    addrs.extend(found.tailnet.iter().map(IpAddr::to_string));
    let mut seen = std::collections::HashSet::new();
    addrs.retain(|a| seen.insert(a.to_ascii_lowercase()));
    if addrs.is_empty() {
        bail!("this computer has no network address a phone could use: pass --address HOST");
    }
    if addrs.len() > MAX_ADDRS {
        bail!("too many addresses for one code ({}, at most {MAX_ADDRS}): choose with --address", addrs.len());
    }
    let mut name: String = goatty_client::hostname().chars().filter(|c| !c.is_control()).collect();
    name.truncate(name.floor_char_boundary(MAX_NAME));
    let code = SshCode { addrs, port, user, name, fingerprints };
    let text = code.encode()?;
    // Before anything is printed: a code that can't be drawn is an error.
    let qr =
        if args.qr { Some(crate::qr::draw(&text).context("too much for one QR code: choose the addresses with --address")?) } else { None };

    let tty = std::io::stdout().is_terminal();
    let copied = if tty { " (copied to your clipboard, if your terminal allows it)" } else { "" };
    eprintln!("{} for {}{}:\n", st::heading("SSH code"), st::name(format!("{}@{}", code.user, code.name)), st::dim(copied));
    println!("{text}");
    eprintln!();
    if tty {
        crate::net_cmd::copy_to_clipboard(&text);
    }
    if let Some(qr) = qr {
        st::print_always(&qr)?;
        eprintln!();
    }
    eprintln!("{} {}", st::label("Addresses", 10), code.addrs.join(", "));
    eprintln!("{} {port}", st::label("Port", 10));
    eprintln!("{} {} {}", st::label("Host keys", 10), code.fingerprints.len(), st::dim(format!("(from {keys_from})")));
    let scan = if args.qr { "Scan it" } else { "Paste it (or scan it: `--qr` draws it)" };
    eprintln!("\n{}", st::rich(&format!("{scan} in goatty on your phone. It holds no password and no key: you still log in there.")));
    if found.only_local() && args.public.is_empty() {
        eprintln!(
            "{}",
            st::rich(
                "These addresses work only in this network. For elsewhere, add `--public NAME` if your router forwards the port, or use Tailscale (`goattyd net pair --qr`)."
            )
        );
    }
    Ok(())
}

const START_SSHD: &str = if cfg!(target_os = "macos") {
    "Turn on System Settings → General → Sharing → Remote Login, or pass --port if it listens elsewhere"
} else if cfg!(windows) {
    "Install and start Windows' OpenSSH Server (Settings → System → Optional features), or pass --port if it listens elsewhere"
} else {
    "Install and start one (the package is usually openssh-server or openssh, the service sshd or ssh), or pass --port if it listens elsewhere"
};

fn current_user() -> Option<String> {
    let vars: &[&str] = if cfg!(windows) { &["USERNAME"] } else { &["USER", "LOGNAME"] };
    vars.iter().filter_map(|v| std::env::var(v).ok()).find(|u| !u.is_empty())
}

/// Where the SSH server keeps its configuration and host keys.
fn config_dir() -> PathBuf {
    if cfg!(windows) {
        std::env::var_os("ProgramData").map_or_else(|| PathBuf::from(r"C:\ProgramData"), PathBuf::from).join("ssh")
    } else {
        "/etc/ssh".into()
    }
}

/// What matters here of `sshd_config`, as far as this user may read it.
#[derive(Debug, Default, PartialEq, Eq)]
struct SshdConfig {
    ports: Vec<u16>,
    /// Private key paths, as configured; only their `.pub` is ever read.
    host_keys: Vec<PathBuf>,
}

impl SshdConfig {
    /// `sshd_config.d/*.conf` and `sshd_config` in `dir`.
    fn load(dir: &Path) -> Self {
        let mut files: Vec<PathBuf> = std::fs::read_dir(dir.join("sshd_config.d"))
            .map(|d| d.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|e| e == "conf")).collect())
            .unwrap_or_default();
        files.sort();
        files.push(dir.join("sshd_config"));
        let mut config = Self::default();
        for text in files.iter().filter_map(|f| std::fs::read_to_string(f).ok()) {
            config.add(&text);
        }
        config
    }

    fn add(&mut self, text: &str) {
        for line in text.lines() {
            let Some((key, value)) = line.trim().split_once(|c: char| c.is_whitespace() || c == '=') else { continue };
            let value = value.trim_matches(|c: char| c.is_whitespace() || matches!(c, '=' | '"'));
            match key.to_ascii_lowercase().as_str() {
                // Everything after it applies to some connections only.
                "match" => break,
                "port" => self.ports.extend(value.parse::<u16>().ok().filter(|&p| p > 0 && !self.ports.contains(&p))),
                "hostkey" => self.host_keys.push(value.into()),
                _ => {}
            }
        }
    }
}

/// Whether an SSH server introduces itself at `addr`.
fn ssh_answers(addr: SocketAddr) -> bool {
    let greeting = || -> std::io::Result<[u8; 4]> {
        let mut s = TcpStream::connect_timeout(&addr, Duration::from_secs(1))?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        let mut start = [0u8; 4];
        s.read_exact(&mut start)?;
        Ok(start)
    };
    greeting().is_ok_and(|g| &g == b"SSH-")
}

/// The fingerprints of the server's host keys and where they come from: the
/// public key files the configuration names, else the usual ones in `dir`,
/// else what the server at `server` shows.
fn host_keys(dir: &Path, config: &SshdConfig, server: Option<SocketAddr>) -> Result<(Vec<String>, String)> {
    let mut files: Vec<PathBuf> = config
        .host_keys
        .iter()
        .map(|p| if p.extension().is_some_and(|e| e == "pub") { p.clone() } else { PathBuf::from(format!("{}.pub", p.display())) })
        .collect();
    if files.is_empty() {
        files = std::fs::read_dir(dir).map(|d| d.flatten().map(|e| e.path()).filter(|p| is_host_key_file(p)).collect()).unwrap_or_default();
        files.sort();
    }
    let mut keys = Vec::new();
    for f in &files {
        match read_public_key(f) {
            Ok(k) => keys.push(k),
            Err(e) => log::warn!("{e:#}"),
        }
    }
    let mut from = dir.display().to_string();
    if keys.is_empty()
        && let Some(server) = server
    {
        keys = scan(server);
        from = "ssh-keyscan".into();
    }
    keys.sort();
    keys.dedup();
    if keys.is_empty() {
        bail!(
            "found no public host key of the SSH server in {} and ssh-keyscan showed none: pass its file with --host-key FILE.pub",
            dir.display()
        );
    }
    if keys.len() > MAX_KEYS {
        bail!("the SSH server has {} host keys, more than a code holds ({MAX_KEYS}): choose with --host-key", keys.len());
    }
    Ok((keys, from))
}

fn is_host_key_file(p: &Path) -> bool {
    p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("ssh_host_") && n.ends_with("_key.pub"))
}

/// The fingerprint of the key in a `.pub` file.
fn read_public_key(path: &Path) -> Result<String> {
    let mut text = String::new();
    std::fs::File::open(path)
        .and_then(|f| f.take(64 << 10).read_to_string(&mut text))
        .with_context(|| format!("couldn't read {}", path.display()))?;
    let mut words = text.split_whitespace();
    let key = words.next().zip(words.next()).and_then(|(kind, key)| key_fingerprint(kind, key));
    key.with_context(|| format!("{} isn't an SSH public key file (ssh_host_…_key.pub)", path.display()))
}

/// The fingerprint of `ssh-ed25519 AAAA…`; `None` when that isn't a key.
fn key_fingerprint(kind: &str, base64: &str) -> Option<String> {
    use base64::Engine as _;
    let blob = base64::engine::general_purpose::STANDARD.decode(base64).ok()?;
    // A key repeats its kind inside, behind its length.
    let (len, rest) = blob.split_first_chunk::<4>()?;
    let inner = rest.get(..u32::from_be_bytes(*len) as usize)?;
    (inner == kind.as_bytes()).then(|| fingerprint(&blob))
}

/// The host keys the server at `addr` shows, through OpenSSH's `ssh-keyscan`.
fn scan(addr: SocketAddr) -> Vec<String> {
    let out = Command::new("ssh-keyscan")
        .args(["-T", "3", "-p", &addr.port().to_string(), "--", &addr.ip().to_string()])
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output();
    match out {
        Ok(out) => scanned_keys(&String::from_utf8_lossy(&out.stdout)),
        Err(e) => {
            log::warn!("couldn't run ssh-keyscan: {e}");
            Vec::new()
        }
    }
}

/// `ssh-keyscan`'s output: `host kind base64` lines and `#` comments.
fn scanned_keys(out: &str) -> Vec<String> {
    let key = |line: &str| {
        let mut words = line.split_whitespace().skip(1);
        key_fingerprint(words.next()?, words.next()?)
    };
    out.lines().filter(|l| !l.starts_with('#')).filter_map(key).collect()
}

/// The addresses this computer has.
#[derive(Debug, Default)]
struct Found {
    lan: Vec<IpAddr>,
    tailnet: Vec<IpAddr>,
}

impl Found {
    fn here() -> Self {
        let tailnet = match Tailscale::system().detect().running() {
            Some(s) => s.me.addrs.iter().filter_map(|a| a.parse().ok()).collect(),
            None => Vec::new(),
        };
        let default = [("0.0.0.0:0", "192.0.2.1:9"), ("[::]:0", "[2001:db8::1]:9")].map(|(from, to)| default_source(from, to));
        let mut lan = pick_lan(interfaces(), default.into_iter().flatten().collect());
        // Tailscale's own, and room for the tailnet and `--public`.
        lan.retain(|ip| !tailnet.contains(ip));
        lan.truncate(4);
        Self { lan, tailnet }
    }

    /// Nothing here is reachable from another network.
    fn only_local(&self) -> bool {
        let private = |ip: &IpAddr| match ip {
            IpAddr::V4(ip) => ip.is_private(),
            IpAddr::V6(ip) => ip.is_unique_local(),
        };
        !self.lan.is_empty() && self.tailnet.is_empty() && self.lan.iter().all(private)
    }
}

/// The address this computer uses towards `to`: its address on the default
/// route. Connecting a UDP socket sends nothing.
fn default_source(from: &str, to: &str) -> Option<IpAddr> {
    let s = UdpSocket::bind(from).ok()?;
    s.connect(to).ok()?;
    Some(s.local_addr().ok()?.ip())
}

/// The addresses other devices in the network can use: `default` (the default
/// routes') first, then the other interfaces'. IPv6 only without IPv4: those
/// change every day. Without a list of interfaces, `default` has to do.
fn pick_lan(interfaces: Vec<(String, IpAddr)>, default: Vec<IpAddr>) -> Vec<IpAddr> {
    let on_lan: Vec<IpAddr> = interfaces.iter().filter(|(name, _)| !is_virtual(name)).map(|&(_, ip)| ip).collect();
    let mut all: Vec<IpAddr> = default.into_iter().filter(|ip| interfaces.is_empty() || on_lan.contains(ip)).collect();
    all.extend(on_lan);
    let mut seen = std::collections::HashSet::new();
    all.retain(|ip| is_reachable(ip) && seen.insert(*ip));
    if all.iter().any(IpAddr::is_ipv4) {
        all.retain(IpAddr::is_ipv4);
    } else {
        all.truncate(1);
    }
    all
}

/// Interfaces of containers and virtual machines on this computer.
fn is_virtual(interface: &str) -> bool {
    const PREFIXES: &[&str] = &[
        "docker",
        "br-",
        "veth",
        "virbr",
        "podman",
        "cni",
        "flannel",
        "cali",
        "lxc",
        "lxdbr",
        "incusbr",
        "vmnet",
        "vboxnet",
        "bridge1",
        "tailscale",
    ];
    PREFIXES.iter().any(|p| interface.starts_with(p))
}

/// Not loopback, link-local or the like; Tailscale's come from Tailscale.
fn is_reachable(ip: &IpAddr) -> bool {
    !is_tailnet_ip(ip)
        && match ip {
            IpAddr::V4(ip) => !(ip.is_loopback() || ip.is_link_local() || ip.is_unspecified() || ip.is_multicast() || ip.is_broadcast()),
            IpAddr::V6(ip) => !(ip.is_loopback() || ip.is_unicast_link_local() || ip.is_unspecified() || ip.is_multicast()),
        }
}

/// The addresses of the interfaces that are up, except point-to-point ones
/// (VPNs), with the interface's name.
#[cfg(unix)]
fn interfaces() -> Vec<(String, IpAddr)> {
    let mut list: *mut libc::ifaddrs = std::ptr::null_mut();
    // SAFETY: `list` is a valid out-pointer; on success it is freed below.
    if unsafe { libc::getifaddrs(&raw mut list) } != 0 {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut at = list;
    while !at.is_null() {
        // SAFETY: `at` is a node of the list getifaddrs made, not freed yet.
        let i = unsafe { &*at };
        at = i.ifa_next;
        let flags = i.ifa_flags as libc::c_int;
        if i.ifa_addr.is_null() || flags & libc::IFF_UP == 0 || flags & (libc::IFF_LOOPBACK | libc::IFF_POINTOPOINT) != 0 {
            continue;
        }
        // SAFETY: `ifa_addr` isn't null and points to an address of the family
        // it names, valid until freeifaddrs. Read unaligned, as a `sockaddr`
        // promises less alignment than the types behind it.
        let ip = unsafe {
            match libc::c_int::from((*i.ifa_addr).sa_family) {
                libc::AF_INET => {
                    let a = i.ifa_addr.cast::<libc::sockaddr_in>().read_unaligned();
                    IpAddr::from(a.sin_addr.s_addr.to_ne_bytes())
                }
                libc::AF_INET6 => IpAddr::from(i.ifa_addr.cast::<libc::sockaddr_in6>().read_unaligned().sin6_addr.s6_addr),
                _ => continue,
            }
        };
        // SAFETY: `ifa_name` is a NUL-terminated string, valid until freeifaddrs.
        let name = unsafe { std::ffi::CStr::from_ptr(i.ifa_name) };
        out.push((name.to_string_lossy().into_owned(), ip));
    }
    // SAFETY: `list` came from getifaddrs and nothing refers to it any more.
    unsafe { libc::freeifaddrs(list) };
    out
}

/// Windows: the default route's address is enough.
#[cfg(not(unix))]
fn interfaces() -> Vec<(String, IpAddr)> {
    Vec::new()
}

#[cfg(test)]
mod tests {
    use std::io::Write;
    use std::net::TcpListener;

    use super::*;

    const ED25519: &str = "ssh-ed25519 AAAAC3NzaC1lZDI1NTE5AAAAIAABAgMEBQYHCAkKCwwNDg8QERITFBUWFxgZGhscHR4f root@desk";

    fn ed25519() -> String {
        let mut w = ED25519.split(' ');
        key_fingerprint(w.next().unwrap(), w.next().unwrap()).unwrap()
    }

    #[test]
    fn reads_sshd_config() {
        let mut c = SshdConfig::default();
        c.add("# Port 1\nPort 2222\n  port=22\nPort 2222\nPort nope\nHostKey \"/etc/ssh/keys/a\"\nMatch User x\nPort 99\n");
        assert_eq!(c, SshdConfig { ports: vec![2222, 22], host_keys: vec!["/etc/ssh/keys/a".into()] });
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(SshdConfig::load(dir.path()), SshdConfig::default());
        std::fs::create_dir(dir.path().join("sshd_config.d")).unwrap();
        std::fs::write(dir.path().join("sshd_config.d/10-port.conf"), "Port 2200\n").unwrap();
        std::fs::write(dir.path().join("sshd_config.d/old.bak"), "Port 1\n").unwrap();
        std::fs::write(dir.path().join("sshd_config"), "Port 2201\n").unwrap();
        assert_eq!(SshdConfig::load(dir.path()).ports, [2200, 2201]);
    }

    #[test]
    fn host_keys_come_from_public_files_only() {
        let dir = tempfile::tempdir().unwrap();
        let none = SshdConfig::default();
        assert!(host_keys(dir.path(), &none, None).unwrap_err().to_string().contains("--host-key"));

        let private = "-----BEGIN OPENSSH PRIVATE KEY-----\nb3Bl\n-----END OPENSSH PRIVATE KEY-----\n";
        std::fs::write(dir.path().join("ssh_host_ed25519_key"), private).unwrap();
        std::fs::write(dir.path().join("ssh_host_ed25519_key.pub"), ED25519).unwrap();
        std::fs::write(dir.path().join("ssh_host_ed25519_key-cert.pub"), "ssh-ed25519-cert-v01@openssh.com AAAA").unwrap();
        std::fs::write(dir.path().join("ssh_host_rsa_key.pub"), private).unwrap();
        assert_eq!(host_keys(dir.path(), &none, None).unwrap().0, [ed25519()]);
        assert!(read_public_key(&dir.path().join("ssh_host_ed25519_key")).is_err());

        // A server configured with other keys.
        let other = tempfile::tempdir().unwrap();
        std::fs::write(other.path().join("k.pub"), ED25519).unwrap();
        let config = SshdConfig { host_keys: vec![other.path().join("k")], ports: vec![] };
        assert_eq!(host_keys(other.path(), &config, None).unwrap().0, [ed25519()]);
        assert_eq!(key_fingerprint("ssh-rsa", ED25519.split(' ').nth(1).unwrap()), None, "another kind than it says");
    }

    #[test]
    fn reads_ssh_keyscan() {
        let out = format!("# 127.0.0.1:22 SSH-2.0-x\n127.0.0.1 {ED25519}\n[127.0.0.1]:2222 {ED25519}\nnonsense\n");
        assert_eq!(scanned_keys(&out), [ed25519(), ed25519()]);
    }

    #[test]
    fn picks_the_lan_addresses() {
        let ip = |s: &str| s.parse::<IpAddr>().unwrap();
        let ifs = |l: &[(&str, &str)]| l.iter().map(|(n, a)| (n.to_string(), ip(a))).collect::<Vec<_>>();
        let home = ifs(&[
            ("lo", "127.0.0.1"),
            ("eth0", "192.168.1.20"),
            ("wlan0", "192.168.1.21"),
            ("wlan0", "2001:db8::5"),
            ("docker0", "172.17.0.1"),
            ("br-0a1b", "172.18.0.1"),
            ("tailscale0", "100.64.0.9"),
            ("eth1", "169.254.3.4"),
            ("eth2", "100.70.0.1"),
        ]);
        assert_eq!(pick_lan(home.clone(), vec![ip("192.168.1.21"), ip("2001:db8::5")]), [ip("192.168.1.21"), ip("192.168.1.20")]);
        // The default route goes into a VPN: its address isn't one of the LAN's.
        assert_eq!(pick_lan(home, vec![ip("10.8.0.2")]), [ip("192.168.1.20"), ip("192.168.1.21")]);
        assert_eq!(pick_lan(ifs(&[("eth0", "2001:db8::5"), ("eth0", "fe80::1")]), vec![]), [ip("2001:db8::5")]);
        assert_eq!(pick_lan(vec![], vec![ip("192.168.1.21")]), [ip("192.168.1.21")], "no list of interfaces (Windows)");
        assert!(interfaces().iter().all(|(name, ip)| !name.is_empty() && !ip.is_loopback()));
    }

    #[test]
    fn tells_an_ssh_server_from_others() {
        let serve = |greeting: &'static [u8]| {
            let l = TcpListener::bind("127.0.0.1:0").unwrap();
            let addr = l.local_addr().unwrap();
            std::thread::spawn(move || l.accept().unwrap().0.write_all(greeting));
            addr
        };
        assert!(ssh_answers(serve(b"SSH-2.0-OpenSSH_10.0\r\n")));
        assert!(!ssh_answers(serve(b"220 mail\r\n")));
        assert!(!ssh_answers(serve(b"")));
    }
}
