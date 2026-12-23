//! goatty's own client against a [`PlainHost`]: with shells of this
//! computer, and with a real sshd (`testhost/run.sh up`, then
//! `cargo test -p goatty-plain -- --ignored`).

use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use anyhow::Result;
use goatty_client::{Connection, Endpoint, PaneEvent, PaneSink, RemoteProcess, RemoteProcessControl, RemoteShell, SshTarget};
use goatty_plain::{Control, Hangup, PlainHost, Shell, Start, Starter};
use goatty_proto::{ClientMsg, SaveOutcome, ServerMsg, StreamOpts, WinSize, read_msg, write_msg};
use goatty_ssh::{Ask, Credential, Hop, HostKeyQuestion, HostKeys, Login, Size, Terminal, Zeroizing};
use parking_lot::Mutex;

const SIZE: WinSize = WinSize { cols: 80, rows: 24, cell_width: 10, cell_height: 20 };

/// The app's side: "run the proxy" leads to the plain host instead.
struct Phone {
    host: Arc<PlainHost>,
    before: Box<dyn Fn(bool) -> Result<()> + Send + Sync>,
    connects: Arc<AtomicUsize>,
}

impl std::fmt::Debug for Phone {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Phone")
    }
}

struct Line(Hangup);

impl RemoteProcessControl for Line {
    fn wait(&mut self, _: Duration) -> Option<i32> {
        None
    }
    fn kill(&mut self) {
        self.0.hang_up();
    }
}

impl RemoteShell for Phone {
    fn exec(&self, _: &str, interactive: bool) -> Result<RemoteProcess> {
        (self.before)(interactive)?;
        self.connects.fetch_add(1, Ordering::Relaxed);
        let (stdin, stdout, hangup) = self.host.connect()?;
        Ok(RemoteProcess {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            stderr: Box::new(std::io::empty()),
            control: Box::new(Line(hangup)),
        })
    }
}

#[derive(Default)]
struct Pane {
    text: Mutex<Vec<u8>>,
    events: Mutex<Vec<PaneEvent>>,
}

impl PaneSink for Pane {
    fn feed(&self, bytes: &[u8]) {
        self.text.lock().extend(bytes);
    }
    fn event(&self, ev: PaneEvent) {
        self.events.lock().push(ev);
    }
}

impl goatty_client::WorkspaceSink for Pane {
    fn workspace(&self, _: usize, _: goatty_client::WorkspaceEvent) {}
}

impl Pane {
    fn shows(&self, text: &str) -> bool {
        String::from_utf8_lossy(&self.text.lock()).contains(text)
    }
    fn exited(&self) -> Option<Option<u32>> {
        self.events.lock().iter().find_map(|e| if let PaneEvent::Exited(c) = e { Some(*c) } else { None })
    }
}

fn wait(what: &str, mut f: impl FnMut() -> bool) {
    let start = Instant::now();
    while !f() {
        assert!(start.elapsed() < Duration::from_secs(15), "waiting for {what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// `sh` on this computer, without a terminal.
struct Local(Arc<Mutex<Vec<Start>>>);

struct LocalControl(Mutex<Child>, Arc<Mutex<Vec<Size>>>);

impl Control for LocalControl {
    fn resize(&self, size: Size) {
        self.1.lock().push(size);
    }
    fn kill(&self) {
        let _ = self.0.lock().kill();
    }
    fn code(&self) -> Option<i32> {
        self.0.lock().wait().ok()?.code()
    }
}

impl Starter for Local {
    fn start(&self, start: &Start) -> Result<Shell> {
        self.0.lock().push(start.clone());
        let mut child = Command::new("sh").stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null()).spawn()?;
        Ok(Shell {
            stdin: Box::new(child.stdin.take().unwrap()),
            stdout: Box::new(child.stdout.take().unwrap()),
            control: Box::new(LocalControl(Mutex::new(child), Arc::default())),
        })
    }
}

struct Setup {
    conn: Arc<Connection>,
    host: Arc<PlainHost>,
    connects: Arc<AtomicUsize>,
    started: Arc<Mutex<Vec<Start>>>,
}

fn local(on_connect: Option<&str>) -> Setup {
    let started = Arc::<Mutex<Vec<Start>>>::default();
    let host = PlainHost::new(
        "box",
        "me",
        Box::new({
            let c = on_connect.map(String::from);
            move || c.clone()
        }),
        Box::new(Local(started.clone())),
    );
    let connects = Arc::<AtomicUsize>::default();
    let phone = Phone { host: host.clone(), before: Box::new(|_| Ok(())), connects: connects.clone() };
    let conn = Connection::open(Endpoint::Ssh(SshTarget::with_shell("box", Arc::new(phone))), "test").unwrap();
    Setup { conn, host, connects, started }
}

#[test]
fn a_session_from_start_to_end() {
    let s = local(None);
    assert_eq!((s.conn.host().hostname.as_str(), s.conn.host().user.as_str()), ("box", "me"));
    assert!(s.conn.list_sessions().unwrap().is_empty());
    let pane = Arc::new(Pane::default());
    let id = s.conn.create(SIZE, None, pane.clone()).unwrap();
    s.conn.input(id, b"echo he''llo; printf '\\033]2;my title\\007'\n");
    wait("output", || pane.shows("hello"));
    wait("the title", || s.conn.list_sessions().unwrap()[0].title == "my title");
    s.conn.input(id, b"exit 3\n");
    wait("the end", || pane.exited().is_some());
    assert_eq!(pane.exited(), Some(Some(3)));
    wait("the list", || s.conn.list_sessions().unwrap().is_empty());
    assert!(s.conn.is_connected(), "an exit isn't a lost connection");
    assert!(s.conn.attach(id, SIZE, pane).is_err());
}

#[test]
fn programs_get_answers_and_errors_are_told() {
    let s = local(None);
    let pane = Arc::new(Pane::default());
    let id = s.conn.create(SIZE, None, pane.clone()).unwrap();
    // The terminal answers "where is the cursor?" into the shell's input.
    s.conn.input(id, b"printf 'ab\\033[6n'; echo \"got $(dd bs=1 count=6 2>/dev/null | tr '\\033' E)\"\n");
    wait("the answer", || pane.shows("got E[1;3"));
    let e = s.conn.platform().unwrap_err().to_string();
    assert!(e.contains("goattyd"), "{e}");
}

#[test]
fn sessions_outlive_a_client() {
    let s = local(None);
    let pane = Arc::new(Pane::default());
    let id = s.conn.create(SIZE, None, pane.clone()).unwrap();
    s.conn.input(id, b"echo before\n");
    wait("output", || pane.shows("before"));
    s.conn.force_disconnect();
    wait("the second connection", || s.connects.load(Ordering::Relaxed) == 2);
    wait("the pane", || pane.events.lock().iter().any(|e| matches!(e, PaneEvent::Reconnected)));
    s.conn.input(id, b"echo aft''er\n");
    wait("more output", || pane.shows("after"));
    assert_eq!(s.host.open_shells(), 1);
}

#[test]
fn a_flood_reaches_the_end() {
    let s = local(None);
    let pane = Arc::new(Pane::default());
    let id = s.conn.create(SIZE, None, pane.clone()).unwrap();
    s.conn.input(id, b"i=0; while [ $i -lt 40000 ]; do echo \"line $i of many\"; i=$((i+1)); done; echo do''ne\n");
    wait("everything", || pane.shows("done"));
    assert!(pane.shows("line 39999 of many"));
    s.conn.kill(id).unwrap();
    wait("the end", || pane.exited().is_some());
    assert!(s.conn.is_connected());
}

#[test]
fn the_command_runs_only_in_the_first_terminal() {
    let s = local(Some(" tmux new -A "));
    let pane = Arc::new(Pane::default());
    s.conn.create(SIZE, None, pane.clone()).unwrap();
    s.conn.create(SIZE, Some("/tmp".into()), pane).unwrap();
    let started = s.started.lock().clone();
    assert_eq!(started[0].command.as_deref(), Some("tmux new -A"));
    assert_eq!((started[1].command.as_deref(), started[1].cwd.as_deref()), (None, Some("/tmp")));
}

#[test]
fn workspaces_hold_the_tabs() {
    let s = local(None);
    let pane = Arc::new(Pane::default());
    let id = s.conn.create(SIZE, None, pane.clone()).unwrap();
    let (info, layout) = s.conn.join_workspace(7, None, pane.clone()).unwrap();
    assert_eq!((info.name.as_str(), layout.revision), ("Main", 0));
    let saved = s.conn.save_workspace(7, info.id, 0, 1, vec![id], r#"{"a":1}"#.into()).unwrap();
    assert_eq!(saved, SaveOutcome::Saved { revision: 1 });
    let list = s.conn.list_workspaces().unwrap();
    assert_eq!((list.len(), list[0].tabs, list[0].sessions.clone()), (1, 1, vec![id]));
    assert_eq!(s.conn.get_workspace(info.id).unwrap().unwrap().json, r#"{"a":1}"#);
}

#[test]
fn a_client_that_stops_reading_holds_up_nobody() {
    let host = PlainHost::new("box", "me", Box::new(|| None), Box::new(Local(Arc::default())));
    let (mut to, mut from, _hangup) = host.connect().unwrap();
    write_msg(&mut to, &ClientMsg::Create { req: 1, size: SIZE, cwd: None, opts: StreamOpts::REMOTE }).unwrap();
    let session = loop {
        if let ServerMsg::Attached { session, .. } = read_msg(&mut from).unwrap() {
            break session;
        }
    };
    // More than all the queues hold.
    write_msg(&mut to, &ClientMsg::Input { session, data: b"yes | head -c 100000000\n".to_vec() }).unwrap();
    std::thread::sleep(Duration::from_millis(1500));
    let (tx, rx) = std::sync::mpsc::channel();
    let h = host.clone();
    std::thread::spawn(move || tx.send(h.connect().map(|_| h.open_shells()).ok()));
    assert_eq!(rx.recv_timeout(Duration::from_secs(5)).expect("the next client gets through"), Some(1));
    drop(from);
}

// ---- a real host ----

struct Trusting(Credential);

impl Ask for Trusting {
    fn credentials(&self, _: &Hop, _: bool) -> Vec<Credential> {
        vec![self.0.clone()]
    }
    fn host_key(&self, _: &HostKeyQuestion) -> bool {
        true
    }
    fn answer(&self, _: &goatty_ssh::Question) -> Option<goatty_ssh::Reply> {
        None
    }
    fn remember_password(&self, _: &Hop, _: &str) {}
    fn sign(&self, _: &str, _: &[u8]) -> Result<Vec<u8>, String> {
        Err("no key".into())
    }
}

struct OverSsh(Login);

impl Starter for OverSsh {
    fn start(&self, start: &Start) -> Result<Shell> {
        let terminal =
            Terminal { term: "xterm-256color".into(), size: start.size, command: start.command_line(), env: vec![], forward_agent: false };
        Ok(self.0.shell(&terminal, true)?.into())
    }
}

fn testhost(user: &str, on_connect: Option<&str>) -> (Arc<Connection>, Login, tempfile::TempDir) {
    let dir = tempfile::tempdir().unwrap();
    let port = std::env::var("TESTHOST_PORT").map_or(2200, |p| p.parse().unwrap());
    let ask = Trusting(Credential::Password(Zeroizing::new("goatty-test".into())));
    let login = Login::new(vec![Hop::new("t", "127.0.0.1", port, user)], Arc::new(ask), HostKeys::new(dir.path().join("known_hosts")));
    let host = PlainHost::new(
        "testhost",
        user,
        Box::new({
            let c = on_connect.map(String::from);
            move || c.clone()
        }),
        Box::new(OverSsh(login.clone())),
    );
    let l = login.clone();
    let phone = Phone { host, before: Box::new(move |i| Ok(l.connect(i)?)), connects: Arc::default() };
    let conn = Connection::open(Endpoint::Ssh(SshTarget::with_shell("testhost", Arc::new(phone))), "test").unwrap();
    (conn, login, dir)
}

#[test]
#[ignore = "needs testhost"]
fn over_ssh() {
    let (conn, login, _dir) = testhost("dev", None);
    let pane = Arc::new(Pane::default());
    let id = conn.create(SIZE, Some("/usr/share".into()), pane.clone()).unwrap();
    conn.input(id, b"pwd; stty size; echo $TERM $0\r");
    wait("folder, size and type", || pane.shows("/usr/share") && pane.shows("24 80") && pane.shows("xterm-256color"));
    conn.resize(id, WinSize { cols: 100, rows: 30, ..SIZE });
    std::thread::sleep(Duration::from_millis(300));
    conn.input(id, b"stty size\r");
    wait("the new size", || pane.shows("30 100"));

    // Without the login there's no shell, and the client gets to know.
    login.reset();
    wait("the end", || pane.exited().is_some());
    assert_eq!(pane.exited(), Some(None));
    wait("a new connection", || conn.is_connected() && conn.list_sessions().is_ok_and(|l| l.is_empty()));
    let next = Arc::new(Pane::default());
    let id = conn.create(SIZE, None, next.clone()).unwrap();
    conn.input(id, b"echo ag''ain\r");
    wait("a new shell", || next.shows("again"));
}

#[test]
#[ignore = "needs testhost"]
fn a_command_on_connect_over_ssh() {
    let (conn, _login, _dir) = testhost("dev", Some("echo \"it's $((40 + 2))\"; sleep 0.2"));
    let pane = Arc::new(Pane::default());
    let id = conn.create(SIZE, None, pane.clone()).unwrap();
    wait("the command", || pane.shows("it's 42"));
    conn.input(id, b"echo sh''ell; stty size\r");
    wait("the shell after it", || pane.shows("shell") && pane.shows("24 80"));
    conn.input(id, b"sleep 60\r");
    std::thread::sleep(Duration::from_millis(500));
    conn.input(id, b"\x03");
    conn.input(id, b"echo inter''rupted\r");
    wait("ctrl c", || pane.shows("interrupted"));
}
