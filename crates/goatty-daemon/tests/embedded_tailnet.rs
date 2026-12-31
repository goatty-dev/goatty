#![cfg(unix)]
//! What goatty's mobile apps do, end to end against a real goattyd: pair with
//! the code `goattyd net pair` prints and with six digits, then connect, lose
//! the link, update and restart goattyd, all through a [`TailnetDialer`], a key
//! in memory and no files. The host's `tailscale` is the fake one; the client
//! has none. The dialer goes to a loopback port that relays into the gateway
//! socket, as tailscaled does. Never the user's Tailscale or daemon.

use std::io::{Read, Write};
use std::net::{Shutdown, TcpListener, TcpStream};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use goatty_client::tailnet::{
    self,
    embedded::{self, Pairing},
};
use goatty_client::{Connection, Control, Endpoint, PaneEvent, PaneSink, TailnetDialer, TailnetTarget, remote};
use goatty_net::api::{NetStatus, Reply, Request};
use goatty_net::gateway::{GatewayError, Refusal};
use goatty_net::identity::Identity;
use goatty_net::link::DialTarget;
use goatty_net::look::{HostLook, LookMsg};
use goatty_net::pairing::{PairToken, spaced};
use goatty_proto::WinSize;
use goatty_term::TermSize;
use goatty_term::pty::{Pty, ShellCommand};
use parking_lot::Mutex;

const FAKE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../goatty-net/tests/fake-tailscale.sh");
const STATUS: &str = r#"{"Version": "1.104.7", "TUN": true, "BackendState": "Running",
  "Self": {"HostName": "desk", "DNSName": "desk.tail1.ts.net.", "OS": "linux", "UserID": 1,
           "TailscaleIPs": ["100.64.0.1", "fd7a:115c:a1e0::1"]},
  "Peer": {}, "User": {}}"#;

struct Daemon {
    child: Child,
    root: PathBuf,
    sock: PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// goattyd in the sandbox `root`, with the fake `tailscale` first on `PATH`.
fn goattyd(root: &Path) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_goattyd"));
    let path = format!("{}:{}", root.join("fakebin").display(), std::env::var("PATH").unwrap_or_default());
    c.env("GOATTY_SOCKET", root.join("d.sock"))
        .env("GOATTY_SHELL", "/bin/sh")
        .env("RUST_LOG", "warn,rio_vt=error")
        .env("PATH", path)
        .env("HOME", root)
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_STATE_HOME");
    c
}

fn start_daemon() -> Daemon {
    let dir = tempfile::Builder::new().prefix("goatty-test-").tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let bin = root.join("fakebin");
    std::fs::create_dir_all(bin.join("tcp")).unwrap();
    std::fs::copy(FAKE, bin.join("tailscale")).unwrap();
    std::fs::write(bin.join("status.json"), STATUS).unwrap();
    let sock = root.join("d.sock");
    let child = goattyd(&root).spawn().unwrap();
    // The guard first: a panic while waiting still kills the daemon.
    let d = Daemon { child, root, sock, _dir: dir };
    let deadline = Instant::now() + Duration::from_secs(5);
    while UnixStream::connect(&d.sock).is_err() {
        assert!(Instant::now() < deadline, "daemon did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    d
}

fn net(c: &mut Control, req: &Request) -> NetStatus {
    let reply = c.net(serde_json::to_string(req).unwrap()).unwrap();
    serde_json::from_str::<Reply>(&reply).unwrap().into_result().unwrap()
}

fn run(d: &Daemon, args: &[&str]) -> Output {
    goattyd(&d.root).args(args).stdin(std::process::Stdio::null()).output().unwrap()
}

/// Dials a loopback port that relays into the gateway socket.
#[derive(Debug)]
struct Phone {
    gateway: PathBuf,
    dials: AtomicUsize,
    last: Mutex<Option<DialTarget>>,
}

impl TailnetDialer for Phone {
    fn dial(&self, target: &DialTarget, timeout: Duration) -> anyhow::Result<TcpStream> {
        self.dials.fetch_add(1, Ordering::Relaxed);
        *self.last.lock() = Some(target.clone());
        let gateway = UnixStream::connect(&self.gateway)?;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let phone = TcpStream::connect_timeout(&listener.local_addr()?, timeout)?;
        let (tailscaled, _) = listener.accept()?;
        let (from_host, to_phone) = (gateway.try_clone()?, tailscaled.try_clone()?);
        std::thread::spawn(move || relay(&tailscaled, &gateway, || drop(gateway.shutdown(Shutdown::Both))));
        std::thread::spawn(move || relay(&from_host, &to_phone, || drop(to_phone.shutdown(Shutdown::Both))));
        Ok(phone)
    }
}

fn relay(mut from: impl Read, mut to: impl Write, end: impl FnOnce()) {
    let mut buf = vec![0u8; 64 << 10];
    while let Ok(n @ 1..) = from.read(&mut buf) {
        if to.write_all(&buf[..n]).is_err() {
            break;
        }
    }
    end();
}

fn phone(d: &Daemon) -> Arc<Phone> {
    Arc::new(Phone { gateway: goatty_net::gateway_socket(&d.sock), dials: AtomicUsize::new(0), last: Mutex::default() })
}

#[derive(Default)]
struct Sink {
    bytes: Mutex<Vec<u8>>,
    events: Mutex<Vec<String>>,
}

impl PaneSink for Sink {
    fn feed(&self, bytes: &[u8]) {
        self.bytes.lock().extend_from_slice(bytes);
    }
    fn event(&self, ev: PaneEvent) {
        self.events.lock().push(format!("{ev:?}"));
    }
}

fn wait_for(what: &str, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(15);
    while !done() {
        assert!(Instant::now() < deadline, "{what} didn't happen");
        std::thread::sleep(Duration::from_millis(20));
    }
}

impl Sink {
    fn shows(&self, text: &str) -> bool {
        String::from_utf8_lossy(&self.bytes.lock()).contains(text)
    }
}

#[test]
fn a_phone_pairs_with_the_printed_code_and_uses_the_host() {
    let d = start_daemon();
    let out = run(&d, &["net", "pair", "--port", "7510", "--qr"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let printed = String::from_utf8(out.stdout).unwrap();
    // The QR code keeps its colors without a terminal; nothing else has any.
    assert!(printed.contains("\x1b[38;5;16;48;5;231m") && printed.contains('▀'), "{printed}");
    assert!(printed.lines().filter(|l| l.contains('\x1b')).all(|l| l.contains("48;5;231")), "{printed}");
    let token = PairToken::decode(&PairToken::find(&printed).unwrap()).unwrap();
    assert_eq!((token.addr.as_str(), token.addr6.as_str(), token.port), ("100.64.0.1", "fd7a:115c:a1e0::1", 7510));

    let dialer = phone(&d);
    let me = Arc::new(Identity::generate().unwrap());
    let known = embedded::pair_with_token(&me, dialer.as_ref(), &printed, "phone").unwrap();
    assert_eq!((known.dns.as_str(), known.name.as_str(), known.port), ("desk.tail1.ts.net", "desk", 7510));
    assert_eq!(known.addr6, "fd7a:115c:a1e0::1");
    assert_eq!(dialer.last.lock().clone(), Some(DialTarget::from(&known)));

    let endpoint = Endpoint::Tailnet(TailnetTarget::embedded(me, known, dialer.clone()));
    let conn = Connection::open(endpoint, "phone").unwrap();
    assert_eq!(conn.ssh_host().as_deref(), Some("desk.tail1.ts.net"));
    let size = WinSize { cols: 80, rows: 24, cell_width: 8, cell_height: 16 };
    let sink = Arc::new(Sink::default());
    let id = conn.create(size, None, sink.clone()).unwrap();
    conn.input(id, b"echo from-the-$((40+2))-phone\r");
    wait_for("the output", || sink.shows("from-the-42-phone"));

    // The network drops: it dials again by itself.
    let dials = dialer.dials.load(Ordering::Relaxed);
    conn.force_disconnect();
    wait_for("the reconnect", || sink.events.lock().iter().any(|e| e == "Reconnected"));
    assert!(dialer.dials.load(Ordering::Relaxed) > dials);
    conn.input(id, b"echo still-$((20+1))-here\r");
    wait_for("output after the reconnect", || sink.shows("still-21-here"));

    // Updating goattyd over the link (v19), and restarting it with the session kept.
    assert!(conn.supports_install());
    assert_eq!(conn.platform().unwrap(), format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS));
    let build = d.root.join("build");
    std::fs::write(&build, format!("#!/bin/sh\necho \"goattyd {}\"\n", env!("CARGO_PKG_VERSION"))).unwrap();
    let installed = conn.install_daemon(&build).unwrap();
    assert_eq!(PathBuf::from(installed), d.root.join(remote::BIN_DIR).join(remote::binary_name()));
    let pid = conn.daemon_pid();
    conn.restart_daemon(env!("CARGO_BIN_EXE_goattyd")).unwrap();
    wait_for("goattyd after its restart", || {
        conn.reconnect();
        conn.is_connected() && conn.list_sessions().is_ok_and(|l| l.iter().any(|s| s.id == id))
    });
    assert_eq!(conn.daemon_pid(), pid, "re-executed in place");
}

#[test]
fn a_phone_pairs_with_six_digits() {
    let d = start_daemon();
    let mut c = Control::connect(&d.sock, "test").unwrap();
    net(&mut c, &Request::Enable { port: None });
    let dialer = phone(&d);
    let me = Arc::new(Identity::generate().unwrap());
    let target = DialTarget::parse("desk.tail1.ts.net").unwrap();

    let e = Pairing::start(&me, dialer.as_ref(), &target, "phone").err().unwrap();
    assert_eq!(GatewayError::refusal(&e), Some(Refusal::PairingClosed), "{e:#}");
    net(&mut c, &Request::OpenPairing { secs: None });
    assert!(embedded::probe(dialer.as_ref(), &target).unwrap().pairing);

    // Cancelled on the phone: the host never lists it as a device.
    let mut pairing = Pairing::start(&me, dialer.as_ref(), &target, "phone").unwrap();
    let cancel = pairing.canceller();
    let waiting = std::thread::spawn(move || pairing.wait());
    cancel();
    assert!(waiting.join().unwrap().is_err());
    assert!(net(&mut c, &Request::Status).devices.is_empty());

    let mut pairing = Pairing::start(&me, dialer.as_ref(), &target, "phone").unwrap();
    let pending = net(&mut c, &Request::Status).pairing.unwrap().pending;
    let mine = pending.iter().find(|p| p.code == pairing.code).expect("both screens show the code");
    net(&mut c, &Request::Decide { id: mine.id, accept: true });
    let known = pairing.wait().unwrap();
    assert_eq!(known.key, net(&mut c, &Request::Status).key);

    let endpoint = Endpoint::Tailnet(TailnetTarget::embedded(me.clone(), known, dialer));
    let conn = Connection::open(endpoint.clone(), "phone").unwrap();
    assert_eq!(conn.protocol_version(), goatty_proto::PROTOCOL_VERSION);
    let size = WinSize { cols: 80, rows: 24, cell_width: 8, cell_height: 16 };
    let sink = Arc::new(Sink::default());
    let id = conn.create(size, None, sink.clone()).unwrap();

    // Revoked while connected: out at once and not back in by itself, and the
    // session stays on the host.
    net(&mut c, &Request::Revoke { key: me.public()[..8].into() });
    wait_for("the end of the connection", || sink.events.lock().iter().any(|e| e.starts_with("NeedsReconnect")));
    assert!(!conn.is_connected());
    assert!(c.list_sessions().unwrap().iter().any(|s| s.id == id));
    drop(conn);
    let e = Connection::open(endpoint, "phone").err().unwrap();
    assert_eq!(GatewayError::refusal(&e), Some(Refusal::NotPaired), "{e:#}");
}

/// The phone gets the right to share right after pairing, hands the host's
/// code to a tablet, and everyone sees the icon one of them chose.
#[test]
fn a_phone_shares_the_host_and_its_icon_reaches_everyone() {
    let d = start_daemon();
    let mut c = Control::connect(&d.sock, "test").unwrap();
    net(&mut c, &Request::Enable { port: None });
    let dialer = phone(&d);
    let pair = |code: &str, name: &str| {
        let me = Arc::new(Identity::generate().unwrap());
        let known = embedded::pair_with_token(&me, dialer.as_ref(), code, name).unwrap();
        let conn = Connection::open(Endpoint::Tailnet(TailnetTarget::embedded(me.clone(), known, dialer.clone())), name).unwrap();
        (me.public(), conn)
    };
    let code = net(&mut c, &Request::OpenPairing { secs: None }).pairing.unwrap().token.unwrap();
    let (key, phone) = pair(&code, "phone");

    let e = tailnet::code_for_another(&phone).unwrap_err().to_string();
    assert!(e.contains("may not add others"), "{e}");
    assert!(phone.net_status(&Request::SetAccess { key, share: true }).unwrap().may_share());
    let code = tailnet::code_for_another(&phone).unwrap();
    let (tablet_key, tablet) = pair(&code, "tablet");
    let s = net(&mut c, &Request::Status);
    assert_eq!(s.devices.iter().find(|d| d.key == tablet_key).unwrap().shared_by.as_deref(), Some("phone"));
    // The right stays with the phone.
    assert!(tablet.net_status(&Request::SetAccess { key: tablet_key, share: true }).is_err());

    let heard = Arc::new(Mutex::new(Vec::new()));
    let h = heard.clone();
    phone.watch_look(Arc::new(move |m: &LookMsg| h.lock().push(m.look.icon().map(String::from))));
    wait_for("the look after the handshake", || heard.lock().as_slice() == [None]);
    let look = HostLook::default().changed(Some("rocket".into()), Some("blue".into()));
    assert_eq!(tablet.set_look(look.clone()).unwrap().look, look);
    wait_for("the new icon", || heard.lock().last() == Some(&Some("rocket".into())));
    // An older choice changes nothing, and a new connection hears it at once.
    let older = HostLook { icon: Some("tv".into()), color: None, updated_ms: 1 };
    assert_eq!(phone.set_look(older).unwrap().look, look);
    let out = run(&d, &["net", "icon", "house"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    wait_for("the icon from the command line", || heard.lock().last() == Some(&Some("house".into())));
    assert_eq!(heard.lock().len(), 3);
    let code = tailnet::code_for_another(&phone).unwrap();
    let (_, late) = pair(&code, "late");
    let seen = Arc::new(Mutex::new(None));
    let s2 = seen.clone();
    late.watch_look(Arc::new(move |m: &LookMsg| *s2.lock() = Some(m.look.clone())));
    wait_for("the look on a new connection", || seen.lock().is_some());
    let seen = seen.lock().clone().unwrap();
    assert_eq!((seen.icon(), seen.color.as_deref()), (Some("house"), Some("blue")));

    let out = run(&d, &["net", "access", "phone", "--share", "off"]);
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(tailnet::code_for_another(&phone).is_err());
}

/// Two computers: the one that paired lets the other open it too.
#[test]
fn a_computer_pairs_in_both_directions() {
    let (desk, laptop) = (start_daemon(), start_daemon());
    let status = STATUS.replace("desk", "laptop").replace("100.64.0.1", "100.64.0.2");
    std::fs::write(laptop.root.join("fakebin/status.json"), status).unwrap();
    let mut on_desk = Control::connect(&desk.sock, "test").unwrap();
    let mut here = Control::connect(&laptop.sock, "test").unwrap();
    net(&mut on_desk, &Request::Enable { port: None });
    let code = net(&mut on_desk, &Request::OpenPairing { secs: None }).pairing.unwrap().token.unwrap();
    // The laptop's own key, as its goatty uses it.
    let laptop_key = net(&mut here, &Request::Status).key;
    let own_key = |d: &Daemon| Arc::new(Identity::load_or_create(&d.root.join(".local/share/goatty/tailnet/device.key")).unwrap());
    let me = own_key(&laptop);
    assert_eq!(laptop_key, me.public());
    let dialer = phone(&desk);
    let known = embedded::pair_with_token(&me, dialer.as_ref(), &code, "laptop").unwrap();
    let conn = Connection::open(Endpoint::Tailnet(TailnetTarget::embedded(me.clone(), known.clone(), dialer)), "laptop").unwrap();

    fn ask(c: &mut Control, r: &Request) -> anyhow::Result<NetStatus> {
        let reply = c.net(serde_json::to_string(r)?)?;
        serde_json::from_str::<Reply>(&reply)?.into_result()
    }
    // It fails halfway: nothing stays changed on the laptop.
    let fails = |r: &Request| match r {
        Request::Introduce { .. } => anyhow::bail!("gone"),
        r => conn.net_status(r),
    };
    assert!(tailnet::open_both_ways(&known, |r| ask(&mut here, r), fails).is_err());
    let s = net(&mut here, &Request::Status);
    assert!(!s.available && s.devices.is_empty());

    tailnet::open_both_ways(&known, |r| ask(&mut here, r), |r| conn.net_status(r)).unwrap();
    let s = net(&mut here, &Request::Status);
    assert!(s.available && s.devices[0].key == known.key && !s.devices[0].share);
    let hosts = goatty_net::pairing::KnownHosts::load(&desk.root.join(".local/share/goatty/tailnet/hosts.json")).unwrap().hosts;
    assert_eq!((hosts[0].dns.as_str(), hosts[0].key == me.public()), ("laptop.tail1.ts.net", true));

    // The desk opens the laptop with its own key, and finds the key it knows.
    let back = Endpoint::Tailnet(TailnetTarget::embedded(own_key(&desk), hosts[0].clone(), phone(&laptop)));
    assert!(Connection::open(back, "desk").unwrap().is_connected());
}

/// The digits differed on the phone, or it went away: the host stops asking,
/// and a confirmation that comes too late pairs nothing.
#[test]
fn a_phone_that_cancels_isnt_asked_about_any_more() {
    let d = start_daemon();
    let mut c = Control::connect(&d.sock, "test").unwrap();
    net(&mut c, &Request::Enable { port: None });
    net(&mut c, &Request::OpenPairing { secs: None });
    let dialer = phone(&d);
    let me = Arc::new(Identity::generate().unwrap());
    let target = DialTarget::parse("desk.tail1.ts.net").unwrap();
    let start = || Pairing::start(&me, dialer.as_ref(), &target, "phone").unwrap();
    let window = |c: &mut Control| net(c, &Request::Status).pairing.unwrap();

    let pairing = start();
    let asked = window(&mut c).pending;
    assert_eq!((asked.len(), asked[0].code.as_str()), (1, pairing.code.as_str()));
    drop(pairing);
    wait_for("the withdrawal", || window(&mut c).pending.is_empty());
    assert_eq!(window(&mut c).withdrawn, asked);
    let late = c.net(serde_json::to_string(&Request::Decide { id: asked[0].id, accept: true }).unwrap()).unwrap();
    let e = serde_json::from_str::<Reply>(&late).unwrap().into_result().unwrap_err();
    assert_eq!(e.to_string(), "phone cancelled the pairing");
    assert!(net(&mut c, &Request::Status).devices.is_empty());

    // Trying again works, and nothing is said about the first time then.
    let mut pairing = start();
    let again = window(&mut c);
    assert!(again.withdrawn.is_empty() && again.pending[0].code == pairing.code, "{again:?}");
    let s = net(&mut c, &Request::Decide { id: again.pending[0].id, accept: true });
    assert_eq!(s.devices[0].key, me.public(), "saved by the time the user hears of it");
    pairing.wait().unwrap();
}

/// `goattyd net pair` in a terminal: the open question is taken back, and the
/// next one is answered as usual.
#[test]
fn the_terminal_stops_asking_when_the_phone_cancels() {
    let d = start_daemon();
    let mut cmd = ShellCommand::new(env!("CARGO_BIN_EXE_goattyd").into(), vec!["net".into(), "pair".into()], Vec::new());
    for (k, v) in goattyd(&d.root).get_envs() {
        let k = k.to_str().unwrap().to_string();
        match v {
            Some(v) => cmd.env.push((k, v.to_str().unwrap().into())),
            None => cmd.env_remove.push(k),
        }
    }
    cmd.cwd = Some(d.root.clone());
    let (pty, mut out) = Pty::spawn(&cmd, TermSize { cols: 200, rows: 50, cell_width: 8, cell_height: 16 }).unwrap();
    let screen = Arc::new(Sink::default());
    let feed = screen.clone();
    std::thread::spawn(move || {
        let mut buf = [0u8; 4096];
        while let Ok(n @ 1..) = out.read(&mut buf) {
            feed.feed(&buf[..n]);
        }
    });
    let shows = |text: &str| goatty_config::cli_style::plain(&String::from_utf8_lossy(&screen.bytes.lock())).contains(text);
    wait_for("the pairing window", || shows("Waiting for a device"));

    let dialer = phone(&d);
    let me = Arc::new(Identity::generate().unwrap());
    let target = DialTarget::parse("desk.tail1.ts.net").unwrap();
    let start = || Pairing::start(&me, dialer.as_ref(), &target, "phone").unwrap();
    let question = |p: &Pairing| format!("Does its screen show {}?", spaced(&p.code));

    let pairing = start();
    wait_for("the question", || shows(&question(&pairing)));
    drop(pairing);
    wait_for("the end of the question", || shows("phone cancelled the pairing."));

    let mut pairing = start();
    wait_for("the second question", || shows(&question(&pairing)));
    pty.input().unwrap().write(b"y\r").unwrap();
    pairing.wait().unwrap();
    wait_for("the result", || shows("Paired with phone."));
}

#[test]
fn pairing_output_for_scripts_stays_bare() {
    let d = start_daemon();
    let out = run(&d, &["net", "pair", "--token-only"]);
    let printed = String::from_utf8(out.stdout).unwrap();
    assert!(PairToken::decode(&printed).is_ok() && printed.lines().count() == 1, "{printed}");
    // Two contradicting wishes: say so rather than guess.
    let out = run(&d, &["net", "pair", "--token-only", "--qr"]);
    assert!(!out.status.success() && out.stdout.is_empty());
    assert!(String::from_utf8_lossy(&out.stderr).contains("cannot be used with"));
}
