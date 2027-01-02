//! One saved computer: its login, its goattyd connection, and what the UI
//! shows about both.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::io::{self, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use goatty_client::{
    Connection, Endpoint, RemoteProblem, RemoteProcess, RemoteProcessControl, RemoteShell, SshTarget, TailnetTarget, VersionMismatch,
    remote,
};
use goatty_net::api;
use goatty_plain::{PlainHost, Start, Starter};
use goatty_ssh::{Ask, Credential, Hop, LoggedIn, Login, Zeroizing};
use parking_lot::Mutex;

use crate::hosts::{Host, Way};
use crate::install::{self, InstallStep};
use crate::keys;
use crate::platform::{Progress, Topic};
use crate::questions::{Answer, KeyUse, QuestionField, QuestionKind, Who};
use crate::tailnet::{self, Dialer, HostTailscale};
use crate::workspace::Event;
use crate::workspace::catalog::has_workspaces;
use crate::workspace::saved::Layout;
use crate::{CoreError, Ctx, demo, now_unix, routes};

/// Foreground heartbeat cadence on remote connections.
const FOREGROUND_HEARTBEAT: Duration = Duration::from_secs(5);
/// Background heartbeat cadence (under goattyd's 60 s `SILENT_AFTER`) so the
/// cellular radio can sleep on SSH, Tailscale, and LAN alike (U2).
const BACKGROUND_HEARTBEAT: Duration = Duration::from_secs(44);
/// Initial scrollback lines per attach when data saver / metered mode is active.
const SAVER_HISTORY_LIMIT: u32 = 300;

/// What went wrong with a connection, for the right words and buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FailureKind {
    /// Not found, not reachable, or no answer.
    Network,
    /// The login was refused.
    Denied,
    /// The computer shows another key than before
    /// ([`HostView::changed_key`]).
    HostKeyChanged,
    /// It shows another key than its code says.
    HostKeyUnexpected,
    /// Tailscale is off on the phone, or doesn't lead to the host.
    Tailscale,
    /// The host doesn't know this phone (anymore): pair again.
    NotPaired,
    Other,
}

/// Why goattyd there can't be used yet.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum DaemonProblem {
    NotInstalled,
    /// It's running, but too old for this app.
    TooOld {
        version: Option<String>,
    },
    /// This app is too old for it.
    TooNew {
        version: Option<String>,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, Default, uniffi::Enum)]
pub enum Phase {
    #[default]
    Idle,
    Connecting,
    Connected,
    /// The link dropped, and the app keeps trying.
    Reconnecting {
        why: String,
    },
    /// It can't continue without asking (a password, a fingerprint).
    NeedsUser {
        why: String,
    },
    Failed {
        why: String,
        kind: FailureKind,
    },
    NeedsDaemon {
        problem: DaemonProblem,
        /// The computer's system, for people.
        system: String,
        /// Bytes to download; `None`: there's no goattyd for this system.
        size: Option<u64>,
    },
    Installing {
        step: InstallStep,
        done: u64,
        total: u64,
    },
}

/// A terminal running on a computer.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SessionView {
    pub id: u64,
    pub title: String,
    pub cwd: Option<String>,
    /// The program in the foreground.
    pub process: Option<String>,
    pub cols: u32,
    pub rows: u32,
    /// How many clients show it, this app included.
    pub attached: u32,
    pub created: u64,
    /// The app's pane showing it.
    pub pane: Option<u64>,
}

/// What the computer accepted when the app logged in.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LoginWay {
    /// The key, and nothing else.
    Key,
    /// The key and a password or a code.
    KeyAndMore,
    /// A password or a code. A key, if there's one, was no use.
    Password,
    /// It wants nothing (Tailscale SSH).
    Nothing,
}

/// A host on the way, or the destination itself, shows another key than the
/// app knows.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ChangedKey {
    /// Whose key it is.
    pub host_id: String,
    pub name: String,
    /// Where it was reached, one of several addresses maybe.
    pub address: String,
    /// What it shows now.
    pub fingerprint: String,
    /// The one that was confirmed; `None`: a code named another one.
    pub saved: Option<String>,
}

/// A saved computer and its connection.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct HostView {
    pub host: Host,
    pub phase: Phase,
    /// What the computer calls itself.
    pub hostname: Option<String>,
    pub os: Option<String>,
    pub daemon_version: Option<String>,
    /// This app could install a newer goattyd.
    pub update_available: bool,
    pub rtt_ms: Option<u32>,
    /// How this login went; `None` before the first one.
    pub login: Option<LoginWay>,
    pub sessions: Vec<SessionView>,
    /// When `sessions` was read, in Unix seconds.
    pub sessions_at: Option<u64>,
    /// It can't be reached because Tailscale is off on the phone.
    #[uniffi(default)]
    pub tailscale_off: bool,
    /// Connected in the same network, not over Tailscale.
    #[uniffi(default)]
    pub near: bool,
    /// goattyd there can be asked who may open it without SSH.
    #[uniffi(default)]
    pub has_tailscale: bool,
    /// The one of its other addresses that answered.
    #[uniffi(default)]
    pub reached_at: Option<String>,
    /// Whose key changed, if that's why there's no connection.
    #[uniffi(default)]
    pub changed_key: Option<ChangedKey>,
    /// The host's color on its tabs, as `0xAARRGGBB`.
    #[uniffi(default = 0)]
    pub color: u32,
    /// Its icon in every goatty, one of [`crate::looks::host_icons`]: the
    /// chosen one, else that of its system.
    #[uniffi(default = "server")]
    pub icon: String,
    /// Somebody chose it.
    #[uniffi(default = false)]
    pub icon_chosen: bool,
    /// The first saved host that leads to the same computer. The app shows
    /// those with the same one as one host, with several connections.
    #[uniffi(default = "")]
    pub computer: String,
    /// Of those, the one to show: in use, or what comes closest to it.
    #[uniffi(default = true)]
    pub front: bool,
    /// The user wants this one to be tried first.
    #[uniffi(default = false)]
    pub picked: bool,
}

/// The saved key a login was made with, to tell a refused key from one that
/// was chosen later.
#[derive(Default)]
struct TriedKey {
    id: Option<String>,
    /// It was set up meanwhile, and logged in on a login of its own.
    works: bool,
}

/// Why the last login failed.
#[derive(Clone)]
struct Failure {
    why: String,
    needs_user: bool,
    key: Option<WrongKey>,
}

/// A key that isn't the right one, at an address the SSH client knows.
#[derive(Clone)]
struct WrongKey {
    host: String,
    at: String,
    port: u16,
    fingerprint: String,
    saved: Option<String>,
}

impl WrongKey {
    fn of(e: &goatty_ssh::Error) -> Option<Self> {
        match e {
            goatty_ssh::Error::HostKeyChanged { host, port, at, fingerprint, saved, .. } => Some(Self {
                host: host.clone(),
                at: at.to_string(),
                port: *port,
                fingerprint: fingerprint.clone(),
                saved: Some(saved.clone()),
            }),
            goatty_ssh::Error::HostKeyUnexpected { host, port, at, fingerprint } => {
                Some(Self { host: host.clone(), at: at.to_string(), port: *port, fingerprint: fingerprint.clone(), saved: None })
            }
            _ => None,
        }
    }
}

impl From<&goatty_ssh::Error> for Failure {
    fn from(e: &goatty_ssh::Error) -> Self {
        Self { why: words(e), needs_user: e.needs_user(), key: WrongKey::of(e) }
    }
}

/// Counts wire bytes for a host (used by plain SSH shells, which bypass
/// `goatty_client::Connection`'s built-in byte counter).
struct WirePolicy {
    ctx: Arc<Ctx>,
    host: String,
}

impl WirePolicy {
    fn count(&self, received: usize, sent: usize) {
        self.ctx.usage.add(&self.host, received, sent, self.ctx.network.get().cellular);
    }
}

/// Pass-through `Read`/`Write` wrapper counting raw bytes for plain SSH shells.
struct Counted<T>(T, Arc<WirePolicy>);

impl<T: Read> Read for Counted<T> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let n = self.0.read(buf)?;
        self.1.count(n, 0);
        Ok(n)
    }
}

impl<T: Write> Write for Counted<T> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let n = self.0.write(buf)?;
        self.1.count(0, n);
        Ok(n)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.0.flush()
    }
}

/// The app's SSH client as goatty-client's way to run commands.
pub struct Shell {
    policy: Arc<WirePolicy>,
    /// The user disconnected: don't wait for a network.
    over: AtomicBool,
    login: Login,
    tried: Arc<Mutex<TriedKey>>,
    /// The last failure, for hosts without panes to tell about it.
    failure: Mutex<Option<Failure>>,
    /// When a command last started there.
    reached: Mutex<Option<Instant>>,
}

impl Shell {
    /// How it logged in; `None` if that says nothing about the host's `key`.
    fn way(&self, key: Option<&String>) -> Option<LoginWay> {
        if key.is_some() {
            let tried = self.tried.lock();
            if tried.id.as_ref() != key {
                return None;
            }
            if tried.works {
                return Some(LoginWay::Key);
            }
        }
        Some(match self.login.logged_in()? {
            LoggedIn { key: true, answers: false } => LoginWay::Key,
            LoggedIn { key: true, answers: true } => LoginWay::KeyAndMore,
            LoggedIn { key: false, answers: true } => LoginWay::Password,
            LoggedIn { key: false, answers: false } => LoginWay::Nothing,
        })
    }
}

impl fmt::Debug for Shell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Shell({})", self.login.destination().host)
    }
}

struct Process(goatty_ssh::Control);

impl RemoteProcessControl for Process {
    fn wait(&mut self, timeout: Duration) -> Option<i32> {
        self.0.wait(timeout)
    }

    fn kill(&mut self) {
        self.0.kill();
    }
}

impl RemoteShell for Shell {
    fn exec(&self, command: &str, interactive: bool) -> Result<RemoteProcess> {
        self.policy.ctx.network.wait(|| self.over.load(Ordering::Acquire));
        if self.over.load(Ordering::Acquire) {
            return Err(goatty_ssh::Error::Cancelled.into());
        }
        match self.login.exec(command, interactive) {
            Ok(e) => {
                *self.failure.lock() = None;
                *self.reached.lock() = Some(Instant::now());
                Ok(RemoteProcess {
                    stdin: Box::new(e.stdin),
                    stdout: Box::new(e.stdout),
                    stderr: Box::new(e.stderr),
                    control: Box::new(Process(e.control)),
                })
            }
            Err(e) => {
                *self.failure.lock() = Some(Failure::from(&e));
                Err(e.into())
            }
        }
    }
}

/// The way to a host without goattyd: "start the proxy there" leads to a
/// [`PlainHost`] in the app instead.
struct PlainShell {
    shell: Arc<Shell>,
    host: Arc<PlainHost>,
}

impl fmt::Debug for PlainShell {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "Plain{:?}", self.shell)
    }
}

struct PlainLine(goatty_plain::Hangup);

impl RemoteProcessControl for PlainLine {
    fn wait(&mut self, _: Duration) -> Option<i32> {
        None
    }

    fn kill(&mut self) {
        self.0.hang_up();
    }
}

impl RemoteShell for PlainShell {
    fn exec(&self, _: &str, interactive: bool) -> Result<RemoteProcess> {
        // Without a login there would be nothing behind it.
        let login = self.shell.login.connect(interactive);
        *self.shell.failure.lock() = login.as_ref().err().map(Failure::from);
        login?;
        let (stdin, stdout, hangup) = self.host.connect()?;
        Ok(RemoteProcess {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            stderr: Box::new(std::io::empty()),
            control: Box::new(PlainLine(hangup)),
        })
    }
}

/// Starts the shells of a [`PlainHost`].
struct Shells {
    login: Login,
    forward_agent: bool,
    policy: Arc<WirePolicy>,
}

impl Starter for Shells {
    fn start(&self, start: &Start) -> Result<goatty_plain::Shell> {
        let terminal = goatty_ssh::Terminal {
            term: "xterm-256color".into(),
            size: start.size,
            command: start.command_line(),
            env: vec![("COLORTERM".into(), "truecolor".into())],
            forward_agent: self.forward_agent,
        };
        let mut shell = goatty_plain::Shell::from(self.login.shell(&terminal, true)?);
        shell.stdin = Box::new(Counted(shell.stdin, self.policy.clone()));
        shell.stdout = Box::new(Counted(shell.stdout, self.policy.clone()));
        Ok(shell)
    }
}

/// Answers the SSH client's questions for one computer.
struct Asker {
    ctx: Arc<Ctx>,
    host_id: String,
    /// Log in with this key only (checking a key that was just set up).
    only: Option<Credential>,
    tried: Arc<Mutex<TriedKey>>,
    /// See [`HostConn::connect_quietly`].
    quiet: Arc<AtomicBool>,
    /// See [`HostConn::has_asked`].
    asked: Arc<AtomicBool>,
}

impl Asker {
    /// Ask the user about `hop`, which may be a jump host on the way.
    fn ask(&self, hop: &Hop, kind: QuestionKind) -> Option<Answer> {
        if self.quiet.load(Ordering::Acquire) {
            return None;
        }
        self.asked.store(true, Ordering::Release);
        let name = self.ctx.hosts.lock().get(&hop.id).map_or_else(|| hop.host.clone(), |h| h.label().to_string());
        let who = Who { host_id: self.host_id.clone(), name, asker: format!("{}@{}", hop.user, hop.host) };
        self.ctx.questions.ask(who, kind, || self.ctx.changed(Topic::Questions))
    }
}

impl Ask for Asker {
    fn credentials(&self, hop: &Hop, interactive: bool) -> Vec<Credential> {
        if let Some(only) = self.only.as_ref().filter(|_| hop.id == self.host_id) {
            return vec![only.clone()];
        }
        let Some(host) = self.ctx.hosts.lock().get(&hop.id).cloned() else { return vec![] };
        let platform = &*self.ctx.platform;
        // A fingerprint is a question too.
        let interactive = interactive && !self.quiet.load(Ordering::Acquire);
        let mut out = Vec::new();
        let mut tried = TriedKey::default();
        let key = host.key.as_ref().and_then(|id| self.ctx.keys.lock().get(id).cloned());
        if let Some(key) = key {
            match keys::credential(&key, platform, interactive) {
                Ok(Some(c)) => {
                    out.push(c);
                    tried.id = Some(key.id.clone());
                }
                Ok(None) => {}
                Err(e) => log::warn!("key {}: {e}", key.name),
            }
        }
        if hop.id == self.host_id {
            *self.tried.lock() = tried;
        }
        if host.has_password {
            match platform.secret_get(Host::password_secret(&host.id), interactive) {
                Ok(Some(p)) => match String::from_utf8(p) {
                    Ok(p) => out.push(Credential::Password(Zeroizing::new(p))),
                    Err(_) => log::warn!("the saved password is damaged"),
                },
                Ok(None) => {}
                Err(e) => log::warn!("saved password: {e}"),
            }
        }
        out
    }

    fn expected_keys(&self, hop: &Hop) -> Vec<String> {
        self.ctx.hosts.lock().get(&hop.id).map(|h| h.expected_keys.clone()).unwrap_or_default()
    }

    fn host_key(&self, q: &goatty_ssh::HostKeyQuestion) -> bool {
        let kind =
            QuestionKind::HostKey { algorithm: q.algorithm.clone(), fingerprint: q.fingerprint.clone(), known_before: q.known_before };
        self.ask(&q.hop, kind).is_some()
    }

    fn answer(&self, q: &goatty_ssh::Question) -> Option<goatty_ssh::Reply> {
        if self.only.is_some() {
            return None;
        }
        let kind = QuestionKind::Login {
            title: q.title.clone(),
            instructions: q.instructions.clone(),
            fields: q.prompts.iter().map(|p| QuestionField { text: p.text.clone(), visible: p.echo }).collect(),
            retry: q.retry,
            saved_refused: q.saved_refused,
            can_remember: q.can_remember,
        };
        let a = self.ask(&q.hop, kind)?;
        Some(goatty_ssh::Reply { answers: a.fields, remember: a.remember })
    }

    fn remember_password(&self, hop: &Hop, password: &str) {
        match self.ctx.platform.secret_put(Host::password_secret(&hop.id), password.as_bytes().to_vec()) {
            Ok(()) => self.ctx.hosts.lock().edit(&hop.id, |h| h.has_password = true),
            Err(e) => log::warn!("saving the password: {e}"),
        }
        self.ctx.changed(Topic::Hosts);
    }

    fn sign(&self, id: &str, data: &[u8]) -> std::result::Result<Vec<u8>, String> {
        self.ctx.platform.sign(id.to_string(), data.to_vec()).map_err(|e| e.to_string())
    }

    fn agent_keys(&self, _: &Hop) -> Vec<String> {
        self.ctx.keys.lock().all().iter().map(|k| k.public_key.clone()).collect()
    }

    fn agent_key(&self, key: &goatty_ssh::KeyInfo) -> Option<Credential> {
        let key = self.ctx.keys.lock().all().iter().find(|k| k.fingerprint == key.fingerprint).cloned()?;
        keys::credential(&key, &*self.ctx.platform, true).map_err(|e| log::warn!("key {}: {e}", key.name)).ok().flatten()
    }

    fn use_key(&self, r: &goatty_ssh::KeyUse) -> bool {
        let name = self.ctx.keys.lock().all().iter().find(|k| k.fingerprint == r.key.fingerprint).map(|k| k.name.clone());
        let purpose = match &r.purpose {
            goatty_ssh::KeyPurpose::Login { user } => KeyUse::Login { user: user.clone() },
            goatty_ssh::KeyPurpose::Signature { namespace } => KeyUse::Signature { namespace: namespace.clone() },
            goatty_ssh::KeyPurpose::Unknown => KeyUse::Unknown,
        };
        let kind = QuestionKind::UseKey { key: name.unwrap_or_default(), fingerprint: r.key.fingerprint.clone(), purpose };
        self.ask(&r.hop, kind).is_some()
    }
}

#[derive(Default)]
struct State {
    phase: Phase,
    shell: Option<Arc<Shell>>,
    target: Option<SshTarget>,
    /// For a host over Tailscale, instead of `shell`.
    dialer: Option<Arc<Dialer>>,
    conn: Option<Arc<Connection>>,
    /// Since when `conn` has no link.
    down: Option<Instant>,
    /// goatty's name for the computer's system (`x86_64-linux`).
    platform: Option<String>,
    sessions: Vec<goatty_proto::SessionInfo>,
    sessions_at: Option<u64>,
    /// It said what it has since this connection was made.
    listed: bool,
    progress: Option<Arc<Progress>>,
    changed_key: Option<ChangedKey>,
    /// Counts connects and disconnects: a slow connect that was given up on
    /// must not change anything anymore.
    attempt: u64,
}

pub struct HostConn {
    pub(crate) ctx: Arc<Ctx>,
    pub id: String,
    state: Mutex<State>,
    refreshing: AtomicBool,
    /// The lists have to be read again.
    stale: AtomicBool,
    /// Nobody asked for this connection: don't ask them anything.
    quiet: Arc<AtomicBool>,
    /// The user was asked something since the last [`Self::connect`].
    asked: Arc<AtomicBool>,
    /// The host is about to refuse this phone, as it was told to.
    unpairing: AtomicBool,
    /// Held while this app's view changes what it shows there.
    pub(crate) view_order: Mutex<()>,
}

fn platform_name(p: &remote::Platform) -> String {
    match (p.is_windows(), p.is_macos()) {
        (true, _) => "Windows".into(),
        (_, true) => format!("macOS {}", p.arch),
        _ => p.to_string(),
    }
}

impl HostConn {
    pub(crate) fn new(ctx: Arc<Ctx>, id: &str) -> Arc<Self> {
        Arc::new(Self {
            ctx,
            id: id.into(),
            state: Mutex::default(),
            refreshing: AtomicBool::new(false),
            stale: AtomicBool::new(false),
            quiet: Arc::default(),
            asked: Arc::default(),
            unpairing: AtomicBool::new(false),
            view_order: Mutex::default(),
        })
    }

    /// Whether the workspaces it has are known, not only remembered.
    pub(crate) fn has_listed(&self) -> bool {
        self.state.lock().listed
    }

    /// Whether another client shows this session too.
    pub(crate) fn others_watch(&self, session: u64) -> bool {
        self.state.lock().sessions.iter().any(|s| s.id == session && s.attached > 1)
    }

    pub fn connection(&self) -> Option<Arc<Connection>> {
        self.state.lock().conn.clone()
    }

    pub fn phase(&self) -> Phase {
        self.state.lock().phase.clone()
    }

    /// Whether the user had to answer something for this login.
    pub(crate) fn has_asked(&self) -> bool {
        self.asked.load(Ordering::Acquire)
    }

    /// There was a link, and it's gone for longer than `t`.
    pub(crate) fn is_lost_for(&self, t: Duration) -> bool {
        let s = self.state.lock();
        s.down.is_some_and(|d| d.elapsed() > t)
            && matches!(s.phase, Phase::Reconnecting { .. } | Phase::NeedsUser { .. } | Phase::Failed { .. })
            && !self.unpairing.load(Ordering::Acquire)
    }

    /// Change the state, if `attempt` is still the one that counts.
    fn update(&self, attempt: u64, f: impl FnOnce(&mut State)) -> bool {
        {
            let mut s = self.state.lock();
            if s.attempt != attempt {
                return false;
            }
            f(&mut s);
        }
        self.ctx.changed(Topic::Hosts);
        true
    }

    fn login(&self, only: Option<Credential>) -> Option<(Login, Arc<Mutex<TriedKey>>)> {
        let route = self.ctx.hosts.lock().route(&self.id);
        if route.last().is_none_or(|h| h.id != self.id) {
            return None;
        }
        let network = routes::network_here();
        let ways = self.ctx.routes.lock();
        // A jump host connects to the next one from where it is, which says
        // nothing about the network the phone is on.
        let hops = route.into_iter().enumerate().map(|(i, h)| Hop {
            routes: ways.of(&h, network.as_deref().filter(|_| i == 0)),
            id: h.id,
            host: h.address,
            port: h.port,
            user: h.user,
        });
        let hops = hops.collect();
        drop(ways);
        let tried = Arc::<Mutex<TriedKey>>::default();
        let ask = Asker {
            ctx: self.ctx.clone(),
            host_id: self.id.clone(),
            only,
            tried: tried.clone(),
            quiet: self.quiet.clone(),
            asked: self.asked.clone(),
        };
        Some((Login::new(hops, Arc::new(ask), self.ctx.host_keys.clone()), tried))
    }

    /// Connect unless it's connected or busy. Returns at once.
    pub fn connect(self: &Arc<Self>) {
        self.quiet.store(false, Ordering::Release);
        self.asked.store(false, Ordering::Release);
        self.connect_with(None);
    }

    /// Connect if that needs no question to the user, who is busy with
    /// something else. Otherwise it stays unconnected until they want it.
    pub fn connect_quietly(self: &Arc<Self>) {
        if !matches!(self.phase(), Phase::Idle | Phase::Failed { .. }) {
            return;
        }
        self.quiet.store(true, Ordering::Release);
        self.connect_with(None);
    }

    /// `shell`: go on with this login instead of asking for everything again.
    fn connect_with(self: &Arc<Self>, shell: Option<Arc<Shell>>) {
        self.ctx.network.nudge();
        let attempt = {
            let mut s = self.state.lock();
            let refused = s.dialer.as_ref().is_some_and(|d| d.refused().is_some());
            match s.phase {
                Phase::Connecting | Phase::Connected | Phase::Installing { .. } => return,
                Phase::Reconnecting { .. } | Phase::NeedsUser { .. } | Phase::Failed { .. }
                    if refused || !matches!(s.phase, Phase::Failed { .. }) =>
                {
                    // The connection is there and only needs a nudge.
                    if let Some(conn) = &s.conn {
                        if let Some(shell) = &s.shell {
                            *shell.failure.lock() = None;
                        }
                        if let Some(dialer) = &s.dialer {
                            dialer.try_again();
                        }
                        conn.reconnect();
                        s.phase = Phase::Reconnecting { why: String::new() };
                        drop(s);
                        self.ctx.changed(Topic::Hosts);
                        return;
                    }
                }
                _ => {}
            }
            s.attempt += 1;
            s.phase = Phase::Connecting;
            s.attempt
        };
        self.ctx.changed(Topic::Hosts);
        self.in_background("goatty-connect", move |me| me.open(attempt, shell));
    }

    pub(crate) fn in_background(self: &Arc<Self>, name: &str, f: impl FnOnce(Arc<Self>) + Send + 'static) {
        let me = self.clone();
        if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(move || f(me)) {
            log::error!("starting a thread: {e}");
        }
    }

    /// Connect to a host that was paired with.
    fn open_tailnet(self: &Arc<Self>, attempt: u64, host: &Host) {
        let dialer = Dialer::lasting(&self.ctx, &self.id);
        if !self.update(attempt, |s| {
            (s.shell, s.target, s.platform) = (None, None, None);
            s.dialer = Some(dialer.clone());
        }) {
            return;
        }
        let open = || {
            let peer = host.tailnet.as_ref().context("Pair with this host first.")?;
            let target = TailnetTarget::embedded(tailnet::identity(&self.ctx)?, peer.into(), dialer.clone());
            Connection::open(Endpoint::Tailnet(target), &self.ctx.client_name)
        };
        match open() {
            Ok(conn) => {
                self.opened(attempt, conn.clone());
                if let Ok(platform) = conn.platform() {
                    self.update(attempt, |s| s.platform = Some(platform));
                }
                tailnet::learn_lan(&self.ctx, &self.id, &conn);
            }
            Err(e) => {
                log::info!("connecting to {}: {e:#}", host.address);
                let (why, kind) = dialer.explain(&e).unwrap_or_else(|| (format!("{e:#}"), FailureKind::Other));
                self.update(attempt, |s| s.phase = Phase::Failed { why, kind });
            }
        }
    }

    /// goatty-client stops trying when a host refuses this phone and tells
    /// only its terminals why. Ask once more, for the host's own page.
    fn ask_why_refused(&self, conn: &Connection, dialer: &Dialer) {
        match Connection::open_once(conn.endpoint().clone(), &self.ctx.client_name, Some(Duration::from_secs(10))) {
            Ok(_) => conn.reconnect(),
            Err(e) => match dialer.explain(&e) {
                Some((why, kind)) if matches!(kind, FailureKind::NotPaired | FailureKind::HostKeyChanged) => dialer.refuse(why, kind),
                _ => conn.reconnect(),
            },
        }
    }

    /// goatty-client keeps trying when the goattyd there isn't one this app can
    /// talk to anymore, and tells nobody why. Ask once more, for the host's
    /// own page. `None`: it's something else, or fine by now.
    fn ask_what_is_wrong(&self, conn: &Connection) -> Option<(Phase, Option<String>)> {
        let Err(e) = Connection::open_once(conn.endpoint().clone(), &self.ctx.client_name, Some(Duration::from_secs(10))) else {
            conn.reconnect();
            return None;
        };
        if let (phase @ Phase::NeedsDaemon { .. }, platform) = explain(&e) {
            return Some((phase, platform));
        }
        if e.downcast_ref::<VersionMismatch>().is_none() && !tailnet::stopped_encrypting(&e) {
            return None;
        }
        tailnet::explain(&e).map(|(why, kind)| (Phase::Failed { why, kind }, None))
    }

    /// Ask goattyd there about its Tailscale. Blocks.
    pub(crate) fn tailscale(&self, request: &api::Request) -> Result<HostTailscale, CoreError> {
        tailnet::ask(&self.ctx, &*self.connection().ok_or(CoreError::NotConnected)?, request)
    }

    /// Make a host forget this phone, over the connection that ends with it.
    /// Blocks.
    pub(crate) fn unpair(&self) -> Result<(), CoreError> {
        self.unpairing.store(true, Ordering::Release);
        let done = self.ask_to_unpair();
        self.unpairing.store(false, Ordering::Release);
        done
    }

    fn ask_to_unpair(&self) -> Result<(), CoreError> {
        let conn = self.connection().ok_or(CoreError::NotConnected)?;
        let key = tailnet::identity(&self.ctx).map_err(CoreError::failed)?.public();
        let Err(e) = tailnet::ask(&self.ctx, &conn, &api::Request::Revoke { key }) else {
            // An older goattyd leaves the connection open.
            conn.force_disconnect();
            return Ok(());
        };
        // A newer one closes it before it can answer. Whether it did what it
        // was asked shows when the phone tries to come back.
        let asked = Instant::now();
        while asked.elapsed() < Duration::from_secs(20) {
            if matches!(self.phase(), Phase::Failed { kind: FailureKind::NotPaired, .. }) {
                return Ok(());
            }
            if asked.elapsed() > Duration::from_secs(1) && conn.is_connected() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        Err(e)
    }

    fn open(self: Arc<Self>, attempt: u64, shell: Option<Arc<Shell>>) {
        if self.id == demo::ID {
            match Connection::open(Endpoint::Ssh(demo::target()), &self.ctx.client_name) {
                Ok(conn) => self.opened(attempt, conn),
                Err(e) => log::error!("the demo: {e:#}"),
            }
            return;
        }
        let Some(host) = self.ctx.hosts.lock().get(&self.id).cloned() else { return };
        if host.way == Way::Tailscale {
            return self.open_tailnet(attempt, &host);
        }
        let new = || {
            let (login, tried) = self.login(None)?;
            let policy = Arc::new(WirePolicy { ctx: self.ctx.clone(), host: self.id.clone() });
            Some(Arc::new(Shell {
                policy,
                over: AtomicBool::new(false),
                login,
                tried,
                failure: Mutex::default(),
                reached: Mutex::default(),
            }))
        };
        let Some(shell) = shell.or_else(new) else { return };
        let mut target = if host.way == Way::Shell {
            let shells = Shells { login: shell.login.clone(), forward_agent: host.forward_agent, policy: shell.policy.clone() };
            let (ctx, id) = (self.ctx.clone(), self.id.clone());
            let on_connect = move || ctx.hosts.lock().get(&id).and_then(|h| h.on_connect.clone());
            let plain = PlainHost::new(host.label(), &host.user, Box::new(on_connect), Box::new(shells));
            SshTarget::with_shell(&host.address, Arc::new(PlainShell { shell: shell.clone(), host: plain }))
        } else {
            SshTarget::with_shell(&host.address, shell.clone())
        };
        target.remote_daemon = host.daemon;
        if !self.update(attempt, |s| (s.shell, s.target) = (Some(shell.clone()), Some(target.clone()))) {
            return;
        }
        match Connection::open(Endpoint::Ssh(target), &self.ctx.client_name) {
            Ok(conn) => self.opened(attempt, conn),
            Err(e) => {
                log::info!("connecting to {}: {e:#}", host.address);
                let (mut phase, platform) = explain(&e);
                let key = e.downcast_ref().and_then(WrongKey::of).and_then(|k| self.whose(k));
                if matches!(phase, Phase::Failed { kind: FailureKind::Network, .. }) && self.needs_tailscale() {
                    phase = Phase::Failed { why: CoreError::TailscaleOff { near: None }.to_string(), kind: FailureKind::Tailscale };
                }
                self.update(attempt, |s| {
                    s.phase = phase;
                    s.changed_key = key;
                    s.platform = platform.or(s.platform.take());
                });
            }
        }
    }

    fn opened(self: &Arc<Self>, attempt: u64, conn: Arc<Connection>) {
        let probe = conn.remote_probe();
        let platform = probe.as_ref().and_then(|p| p.platform.target()).map(str::to_string);
        let version = conn.host().daemon_version;
        if !has_workspaces(&version) {
            // Everything here is made of workspaces, and updating keeps what
            // runs there.
            self.update(attempt, |s| {
                s.phase = Phase::NeedsDaemon {
                    problem: DaemonProblem::TooOld { version: Some(version) },
                    system: probe.as_ref().map(|p| platform_name(&p.platform)).unwrap_or_default(),
                    size: platform.as_deref().and_then(install::size_for),
                };
                s.platform = platform;
            });
            return;
        }
        let taken = self.update(attempt, |s| {
            s.phase = Phase::Connected;
            s.conn = Some(conn.clone());
            s.platform = platform;
        });
        if !taken {
            return;
        }
        self.ctx.hosts.lock().edit(&self.id, |h| h.last_used = now_unix());
        self.remember_route();
        // U2: unified connection policy (wire byte counting, adaptive heartbeat
        // cadence, and metered history cap) across SSH, Tailscale, and LAN.
        {
            let ctx = self.ctx.clone();
            let host_id = self.id.clone();
            conn.set_byte_counter(Some(Arc::new(move |rx, tx| {
                ctx.usage.add(&host_id, rx, tx, ctx.network.get().cellular);
            })));
        }
        self.apply_policy();
        // v21: subscribe to push session-list and workspace-list updates so
        // `watch_link` doesn't need to poll `list_sessions()`/`list_workspaces()`
        // every 5–15 seconds while staying immediately in sync across devices.
        {
            let weak = Arc::downgrade(self);
            let conn_weak = Arc::downgrade(&conn);
            conn.watch_sessions(Arc::new(move |_seq, sessions| {
                let (Some(host), Some(c)) = (weak.upgrade(), conn_weak.upgrade()) else { return };
                host.apply_sessions_push(&c, sessions);
            }));
        }
        {
            let weak = Arc::downgrade(self);
            conn.watch_workspaces(Arc::new(move |_seq, _list| {
                let Some(host) = weak.upgrade() else { return };
                host.in_background("goatty-ws-refresh", |h| h.refresh());
            }));
        }
        self.watch_look(&conn);
        self.ctx.send(Event::Up { host: self.id.clone() });
        self.refresh();
        let weak = Arc::downgrade(self);
        let watch = Arc::downgrade(&conn);
        let _ = std::thread::Builder::new().name("goatty-watch".into()).spawn(move || watch_link(&weak, &watch, attempt));
        self.learn_who(&conn);
    }

    /// Push the current foreground / data-saver policy onto this host's live
    /// `goatty_client::Connection` (works uniformly on SSH, Tailscale, and LAN).
    pub fn apply_policy(&self) {
        let Some(conn) = self.connection() else { return };
        let fg = self.ctx.foreground.load(Ordering::Acquire);
        conn.set_heartbeat_interval(if fg { FOREGROUND_HEARTBEAT } else { BACKGROUND_HEARTBEAT });
        let saves = self.ctx.saves_data();
        conn.set_history_limit(saves.then_some(SAVER_HISTORY_LIMIT));
        // v21: enable continuous streaming zstd (64 KiB sliding dictionary) on
        // all remote transports, and defer heavy inline images under Data Saver.
        conn.set_stream_policy(goatty_client::CompressionMode::Stream { window_log: goatty_proto::STREAM_ZSTD_WINDOW_LOG }, saves);
    }

    /// Apply a v21 `ServerMsg::SessionsChanged` push update without polling.
    /// If the set of session IDs changed (created or exited), refreshes the
    /// workspace catalog in the background so newly created workspaces appear
    /// immediately without waiting for any polling timer.
    fn apply_sessions_push(self: &Arc<Self>, conn: &Arc<Connection>, sessions: Vec<goatty_proto::SessionInfo>) {
        if !self.connection().is_some_and(|c| Arc::ptr_eq(&c, conn)) {
            return;
        }
        let (changed, ids_changed) = {
            let mut s = self.state.lock();
            s.sessions_at = Some(now_unix());
            let changed = s.sessions != sessions;
            let ids_changed =
                !s.listed || s.sessions.len() != sessions.len() || s.sessions.iter().zip(&sessions).any(|(a, b)| a.id != b.id);
            s.sessions = sessions;
            (changed, ids_changed)
        };
        if changed {
            self.ctx.changed(Topic::Hosts);
        }
        if ids_changed {
            self.in_background("goatty-sess-refresh", |h| h.refresh());
        }
    }

    /// Which goattyd this is, by its key: another saved host may lead there
    /// too. Blocks.
    fn learn_who(self: &Arc<Self>, conn: &Arc<Connection>) {
        let Some(host) = self.ctx.hosts.lock().get(&self.id).cloned().filter(|h| h.id != demo::ID) else { return };
        let key = match host.way {
            Way::Shell => return,
            Way::Tailscale => host.tailnet.as_ref().map(|p| p.key.clone()),
            // An older goattyd has none.
            Way::Goattyd => tailnet::key_of(conn),
        };
        let Some(key) = key.filter(|k| !k.is_empty()) else { return };
        // Meanwhile the host may have been changed, or connected again.
        if !self.connection().is_some_and(|c| Arc::ptr_eq(&c, conn)) {
            return;
        }
        let user = conn.host().user;
        let news = self.ctx.catalog.lock().learn(&self.id, &key, Some(&user));
        if news {
            self.tell_who();
        }
        if host.way == Way::Tailscale && !user.is_empty() {
            self.in_background("goatty-recognize", move |me| {
                if me.ctx.recognize(&host, &user) {
                    me.tell_who();
                }
            });
        }
    }

    /// Other saved hosts turned out to lead to this computer, or not to.
    fn tell_who(&self) {
        self.ctx.match_colors();
        self.ctx.changed(Topic::Hosts);
        self.ctx.changed(Topic::Workspaces);
        self.ctx.send(Event::Lists { host: self.id.clone() });
    }

    /// The first hop's address is one that only Tailscale leads to, and it's
    /// off.
    fn needs_tailscale(&self) -> bool {
        let Some(first) = self.ctx.hosts.lock().route(&self.id).into_iter().next() else { return false };
        let mut addresses = std::iter::once(&first.address).chain(first.routes.iter().map(|r| &r.address));
        addresses.all(|a| tailnet::is_tailnet_name(a)) && tailnet::is_off(&self.ctx)
    }

    /// Which saved host on the way shows this key.
    fn whose(&self, key: WrongKey) -> Option<ChangedKey> {
        let route = self.ctx.hosts.lock().route(&self.id);
        let host = route.into_iter().find(|h| goatty_ssh::tidy(&h.address) == key.host && h.port == key.port)?;
        Some(ChangedKey {
            name: host.label().to_string(),
            host_id: host.id,
            address: key.at,
            fingerprint: key.fingerprint,
            saved: key.saved,
        })
    }

    /// The host whose key has to be forgotten to go on: a jump host maybe.
    pub fn changed_key(&self) -> Option<ChangedKey> {
        self.state.lock().changed_key.clone()
    }

    /// The way that worked is the first to try the next time.
    fn remember_route(&self) {
        let Some(route) = self.state.lock().shell.as_ref().and_then(|s| s.login.route()) else { return };
        let Some(first) = self.ctx.hosts.lock().route(&self.id).first().map(|h| h.id.clone()) else { return };
        self.ctx.routes.lock().worked(&first, routes::network_here().as_deref(), &route);
    }

    /// The shells of a host without goattyd end with its login.
    fn is_plain(&self) -> bool {
        self.ctx.hosts.lock().get(&self.id).is_some_and(|h| h.way == Way::Shell)
    }

    /// Use the host through goattyd, or without it. A login that is there
    /// goes on, but shells without goattyd end.
    pub fn set_way(self: &Arc<Self>, way: Way) {
        let was = self.ctx.hosts.lock().get(&self.id).map(|h| h.way);
        if was.is_none_or(|w| w == way || w == Way::Tailscale || way == Way::Tailscale) {
            return;
        }
        self.ctx.hosts.lock().edit(&self.id, |h| h.way = way);
        let (shell, conn) = {
            let mut s = self.state.lock();
            s.attempt += 1;
            s.phase = Phase::Idle;
            s.target = None;
            (s.sessions, s.sessions_at) = (vec![], None);
            (s.shell.clone(), s.conn.take())
        };
        drop(conn);
        self.connect_with(shell);
    }

    /// Close the connection. Sessions keep running on the computer.
    pub fn disconnect(&self) {
        self.ctx.questions.cancel(&self.id);
        if self.id == demo::ID {
            demo::let_go();
        }
        let old = {
            let mut s = self.state.lock();
            s.attempt += 1;
            if let Some(p) = &s.progress {
                p.cancelled.store(true, Ordering::Release);
            }
            let attempt = s.attempt;
            std::mem::replace(&mut *s, State { attempt, ..State::default() })
        };
        if let Some(shell) = &old.shell {
            shell.over.store(true, Ordering::Release);
            shell.login.reset();
        }
        if let Some(dialer) = &old.dialer {
            dialer.end();
        }
        self.ctx.network.nudge();
        drop(old);
        self.ctx.changed(Topic::Questions);
        self.ctx.changed(Topic::Hosts);
    }

    /// Read the sessions and workspaces again. Blocks on the network.
    pub fn refresh(&self) {
        self.stale.store(true, Ordering::SeqCst);
        // Whoever is at it already looks once more: what it reads now may be
        // from before whatever this is about.
        while self.stale.load(Ordering::SeqCst) && !self.refreshing.swap(true, Ordering::SeqCst) {
            self.stale.store(false, Ordering::SeqCst);
            if let Some(conn) = self.connection().filter(|c| c.is_connected())
                && let Err(e) = self.read_lists(&conn)
            {
                log::info!("listing sessions: {e:#}");
            }
            self.refreshing.store(false, Ordering::SeqCst);
        }
    }

    pub fn sessions(&self) -> (Vec<goatty_proto::SessionInfo>, Option<u64>) {
        let s = self.state.lock();
        (s.sessions.clone(), s.sessions_at)
    }

    /// The other way to the same goattyd has a newer list.
    pub fn hear_sessions(&self, sessions: Vec<goatty_proto::SessionInfo>, at: Option<u64>) {
        {
            let mut s = self.state.lock();
            if s.conn.is_none() || s.sessions == sessions {
                return;
            }
            (s.sessions, s.sessions_at) = (sessions, at);
        }
        self.ctx.changed(Topic::Hosts);
    }

    fn read_lists(&self, conn: &Arc<Connection>) -> Result<()> {
        // At the same time: that's one round trip less.
        let (sessions, workspaces) = std::thread::scope(|s| {
            let sessions = s.spawn(|| conn.list_sessions());
            let workspaces = conn.list_workspaces();
            (sessions.join().unwrap_or_else(|_| Err(anyhow::anyhow!("listing panicked"))), workspaces)
        });
        let (sessions, workspaces) = (sessions?, workspaces?);
        let outdated = self.ctx.catalog.lock().outdated(&self.id, &workspaces);
        let mut layouts = HashMap::new();
        for id in outdated {
            if let Some(l) = conn.get_workspace(id)? {
                let alive: HashSet<u64> = l.sessions.iter().copied().collect();
                layouts.insert(id, Layout::parse(&l.json, &alive));
            }
        }
        // Another connection since: its lists are newer.
        if !self.connection().is_some_and(|c| Arc::ptr_eq(&c, conn)) {
            return Ok(());
        }
        let known = self.ctx.catalog.lock().update(&self.id, now_unix(), &sessions, &workspaces, &layouts);
        let known = self.ctx.link_mains() || known;
        let (changed, first) = {
            let mut s = self.state.lock();
            s.sessions_at = Some(now_unix());
            let changed = s.sessions != sessions;
            s.sessions = sessions;
            (changed, !std::mem::replace(&mut s.listed, true))
        };
        // It may have turned out to be a computer that's known over another way.
        if (known && self.ctx.match_colors()) || changed {
            self.ctx.changed(Topic::Hosts);
        }
        if known || first {
            self.ctx.send(Event::Lists { host: self.id.clone() });
        }
        Ok(())
    }

    /// The network changed (Wi-Fi to cellular, a tunnel came up), or the app
    /// was away: old connections are probably dead without saying so. Blocks
    /// for a few seconds on a host without goattyd.
    pub fn network_changed(self: &Arc<Self>) {
        let (dialer, conn, phase) = {
            let s = self.state.lock();
            (s.dialer.clone(), s.conn.clone(), s.phase.clone())
        };
        let paired = || self.ctx.hosts.lock().get(&self.id).is_some_and(|h| h.way == Way::Tailscale);
        if matches!(phase, Phase::Failed { kind: FailureKind::Tailscale, .. })
            || matches!(phase, Phase::Failed { kind: FailureKind::Network, .. }) && paired()
        {
            // Maybe it was turned on, or switched to the right tailnet. Or
            // the phone came home.
            let near = || self.ctx.hosts.lock().get(&self.id).is_some_and(|h| h.tailnet.as_ref().is_some_and(|p| p.on_lan()));
            if near() || !tailnet::is_off(&self.ctx) {
                self.connect();
            }
            return;
        }
        match (dialer, conn) {
            // The tunnel moves between networks by itself: probe liveness AND
            // start a non-destructive hedged reconnect in parallel so a silent
            // half-open TCP socket swaps over immediately without dropping a
            // still-healthy tunnel.
            (Some(_), Some(conn)) if conn.is_connected() => {
                conn.hedge_reconnect(false);
                self.check_alive(Duration::from_secs(4));
            }
            (Some(dialer), Some(conn)) if dialer.refused().is_none() => conn.reconnect(),
            (Some(_), _) => {}
            _ => self.drop_link(),
        }
    }

    /// A host that wasn't reached was found nearby.
    pub fn came_near(self: &Arc<Self>) {
        let (conn, phase) = {
            let s = self.state.lock();
            (s.conn.clone(), s.phase.clone())
        };
        match (phase, conn) {
            (Phase::Failed { kind: FailureKind::Network | FailureKind::Tailscale, .. }, _) => self.connect(),
            (Phase::Reconnecting { .. }, Some(conn)) if !conn.is_connected() => conn.reconnect(),
            _ => {}
        }
    }

    /// Give up the link. goatty-client makes a new one at once.
    fn drop_link(&self) {
        let (shell, conn, dialer) = {
            let s = self.state.lock();
            (s.shell.clone(), s.conn.clone(), s.dialer.is_some())
        };
        if let Some(conn) = conn.as_ref().filter(|_| dialer) {
            conn.force_disconnect();
        }
        if let (Some(shell), Some(conn)) = (shell, conn) {
            // Without goattyd, giving up the login ends every shell. It may
            // still be fine: some networks change without a new address.
            if self.is_plain() && shell.login.check() {
                return;
            }
            shell.login.reset();
            conn.force_disconnect();
        }
    }

    /// Whether the link still answers; if not, drop it so that it's made
    /// again. Blocks up to an RTT-aware patience floor so one lost packet on
    /// 3G never tears down a healthy connection (M3).
    pub fn check_alive(self: &Arc<Self>, patience: Duration) {
        let Some(conn) = self.connection() else { return };
        if !conn.is_connected() {
            return;
        }
        // Bytes just arrived on this link: it's demonstrably alive.
        if conn.recently_received(Duration::from_secs(2)) {
            return;
        }
        // Scale patience to observed RTT (e.g., 400 ms RTT -> ~4.6 s) so one
        // lost packet on 3G doesn't trigger a needless full reconnect.
        let rtt_budget = conn.rtt().map_or(Duration::ZERO, |r| r.saturating_mul(4) + Duration::from_secs(2));
        let effective = patience.max(rtt_budget).min(Duration::from_secs(10));
        let plain = self.is_plain().then(|| self.state.lock().shell.clone()).flatten();
        let alive = match plain {
            Some(shell) => {
                let (tx, rx) = flume::bounded(1);
                std::thread::spawn(move || {
                    let _ = tx.send(shell.login.check());
                });
                rx.recv_timeout(effective).unwrap_or(false)
            }
            None => conn.ping(effective).is_ok() || conn.recently_received(effective),
        };
        if !alive {
            log::info!("no answer after {effective:?}; connecting again");
            self.drop_link();
        }
    }

    pub fn view(&self, host: Host, panes: &HashMap<(String, u64), u64>) -> HostView {
        let s = self.state.lock();
        let info = s.conn.as_ref().map(|c| c.host());
        let phase = match (&s.phase, &s.progress) {
            (Phase::Installing { step, .. }, Some(p)) => {
                Phase::Installing { step: *step, done: p.done.load(Ordering::Relaxed), total: p.total.load(Ordering::Relaxed) }
            }
            (p, _) => p.clone(),
        };
        let sessions = s.sessions.iter().map(|i| SessionView {
            id: i.id,
            title: i.title.clone(),
            cwd: i.cwd.clone(),
            process: i.process.clone(),
            cols: i.cols.into(),
            rows: i.rows.into(),
            attached: i.attached,
            created: i.created_unix,
            pane: panes.get(&(self.id.clone(), i.id)).copied(),
        });
        let (icon, icon_chosen) = self.ctx.looks.icon(&host, info.as_ref().map(|i| i.os.as_str()));
        let shared = self.ctx.looks.color(&host);
        HostView {
            color: self.ctx.settings.read().host_color_or(shared, host.label()),
            icon,
            icon_chosen,
            sessions: sessions.collect(),
            sessions_at: s.sessions_at,
            tailscale_off: !matches!(s.phase, Phase::Connected | Phase::Idle)
                && (matches!(s.phase, Phase::Failed { kind: FailureKind::Tailscale, .. })
                    || s.dialer.as_ref().is_some_and(|d| d.trouble().is_some_and(|t| t.is_off()))),
            near: s.phase == Phase::Connected && s.dialer.as_ref().is_some_and(|d| d.is_near()),
            has_tailscale: host.way != Way::Shell && s.phase == Phase::Connected,
            reached_at: s
                .shell
                .as_ref()
                .filter(|_| s.phase == Phase::Connected && host.way != Way::Tailscale && host.jump.is_none())
                .and_then(|shell| shell.login.route())
                .filter(|r| (r.host.as_str(), r.port) != (goatty_ssh::tidy(&host.address).as_str(), host.port))
                .map(|r| if r.port == host.port { r.host } else { format!("{}:{}", r.host, r.port) }),
            changed_key: s.changed_key.clone().filter(|_| matches!(s.phase, Phase::Failed { .. })),
            login: s.shell.as_ref().and_then(|s| s.way(host.key.as_ref())),
            // Without goattyd it's the app itself that answers.
            rtt_ms: s.conn.as_ref().filter(|_| host.way != Way::Shell).and_then(|c| c.rtt()).map(|d| d.as_millis() as u32),
            update_available: info.as_ref().is_some_and(|i| remote::is_older_version(&i.daemon_version, install::VERSION))
                && s.platform.as_deref().is_some_and(|p| install::size_for(p).is_some()),
            hostname: info.as_ref().map(|i| i.hostname.clone()),
            os: info.as_ref().map(|i| i.os.clone()),
            daemon_version: info.map(|i| i.daemon_version),
            phase,
            computer: String::new(),
            front: true,
            picked: false,
            host,
        }
    }

    /// Install or update goattyd and connect again. `end_sessions`: also when
    /// the running one can't hand its sessions over. Returns at once.
    pub fn install(self: &Arc<Self>, end_sessions: bool) {
        if self.state.lock().dialer.is_some() {
            return self.install_over_connection();
        }
        let started = {
            let mut s = self.state.lock();
            let (Some(target), Some(shell), Some(platform)) = (s.target.clone(), s.shell.clone(), s.platform.clone()) else { return };
            if matches!(s.phase, Phase::Installing { .. } | Phase::Connecting) {
                return;
            }
            s.attempt += 1;
            let running = !matches!(s.phase, Phase::NeedsDaemon { problem: DaemonProblem::NotInstalled, .. });
            s.phase = Phase::Installing { step: InstallStep::Start, done: 0, total: 0 };
            (s.attempt, target, shell, platform, running)
        };
        self.ctx.changed(Topic::Hosts);
        self.in_background("goatty-install", move |me| {
            let (attempt, target, shell, platform, running) = started;
            let step = |step, progress: Option<Arc<Progress>>| {
                me.update(attempt, |s| {
                    s.phase = Phase::Installing { step, done: 0, total: 0 };
                    s.progress = progress;
                });
            };
            let result = install::install(&target, &*shell, &platform, &me.ctx.dir, &*me.ctx.platform, step).and_then(|()| {
                step(InstallStep::Start, None);
                if running { remote::restart_daemon(&target, end_sessions) } else { Ok(()) }
            });
            let mut next = None;
            me.update(attempt, |s| {
                s.progress = None;
                match result {
                    Ok(()) => {
                        // An open connection finds the new goattyd by itself.
                        s.phase = if s.conn.is_some() { Phase::Reconnecting { why: "goattyd restarts".into() } } else { Phase::Idle };
                        next = Some(s.conn.is_none());
                    }
                    Err(e) => s.phase = Phase::Failed { why: format!("{e:#}"), kind: FailureKind::Other },
                }
            });
            match next {
                Some(true) => me.connect_with(Some(shell)),
                Some(false) => {
                    if let Some(conn) = me.connection() {
                        let (weak, watch) = (Arc::downgrade(&me), Arc::downgrade(&conn));
                        drop((me, conn));
                        watch_link(&weak, &watch, attempt);
                    }
                }
                None => {}
            }
        });
    }

    /// Update goattyd through the connection to it: a host over Tailscale has
    /// no SSH. Its sessions go on.
    fn install_over_connection(self: &Arc<Self>) {
        let (attempt, conn, platform) = {
            let mut s = self.state.lock();
            let (Some(conn), Phase::Connected) = (s.conn.clone(), &s.phase) else { return };
            s.attempt += 1;
            s.phase = Phase::Installing { step: InstallStep::Start, done: 0, total: 0 };
            (s.attempt, conn, s.platform.clone())
        };
        self.ctx.changed(Topic::Hosts);
        self.in_background("goatty-install", move |me| {
            let step = |step, progress: Option<Arc<Progress>>| {
                me.update(attempt, |s| {
                    s.phase = Phase::Installing { step, done: 0, total: 0 };
                    s.progress = progress;
                });
            };
            // Right after connecting it may not have said yet what it runs on.
            let platform = platform.map_or_else(|| conn.platform(), Ok);
            let file = platform.and_then(|p| install::file_for(&p, &me.ctx.dir, &*me.ctx.platform, step));
            let result = file.and_then(|file| {
                step(InstallStep::Upload, None);
                let there = conn.install_daemon(&file)?;
                step(InstallStep::Start, None);
                conn.restart_daemon(&there)
            });
            me.update(attempt, |s| {
                s.progress = None;
                s.phase = match &result {
                    Ok(()) => Phase::Reconnecting { why: "goattyd restarts".into() },
                    Err(e) => Phase::Failed { why: format!("{e:#}"), kind: FailureKind::Other },
                };
            });
            if result.is_err() {
                // Long enough to read; the connection itself is fine.
                std::thread::sleep(Duration::from_secs(8));
            }
            let (weak, watch) = (Arc::downgrade(&me), Arc::downgrade(&conn));
            drop((me, conn));
            watch_link(&weak, &watch, attempt);
        });
    }

    /// Make `key` log in there: add it to `authorized_keys` over the open
    /// login, then try it on a login of its own. Blocks.
    pub fn set_up_key(&self, key: &keys::SshKey) -> Result<()> {
        let (shell, windows) = {
            let s = self.state.lock();
            (s.shell.clone(), s.target.as_ref().is_some_and(|t| t.is_windows()))
        };
        let shell = shell.context("connect to the host first")?;
        anyhow::ensure!(!windows, "On Windows, add the public key by hand.");
        install::authorize(&*shell, &key.public_key)?;
        let credential = keys::credential(key, &*self.ctx.platform, true)?.context("the key can't be read")?;
        let (check, _) = self.login(Some(credential)).context("the host isn't saved anymore")?;
        let tried = check.connect(true);
        check.reset();
        tried.context("the host didn't accept the new key")?;
        *shell.tried.lock() = TriedKey { id: Some(key.id.clone()), works: true };
        self.ctx.hosts.lock().edit(&self.id, |h| h.key = Some(key.id.clone()));
        self.ctx.changed(Topic::Hosts);
        Ok(())
    }
}

/// How long a host may be reached without a connection coming of it.
const ODD: Duration = Duration::from_secs(3);
const ASK_AGAIN: Duration = Duration::from_secs(30);

/// Follows a connection until it's replaced or closed, and tells the UI how
/// it's doing. goatty-client reconnects by itself.
fn watch_link(host: &Weak<HostConn>, conn: &Weak<Connection>, attempt: u64) {
    let mut was = None;
    let mut last_list = Instant::now();
    let mut up_at = Instant::now();
    let mut front = true;
    let mut asked: Option<Instant> = None;
    let mut wrong = None;
    loop {
        // Nobody sees it in the background, and waking up costs battery.
        std::thread::sleep(Duration::from_millis(if front { 300 } else { 2000 }));
        let (Some(host), Some(conn)) = (host.upgrade(), conn.upgrade()) else { return };
        front = host.ctx.foreground.load(Ordering::Acquire);
        if host.state.lock().attempt != attempt {
            return;
        }
        let up = conn.is_connected();
        if up {
            up_at = Instant::now();
            (asked, wrong) = (None, None);
        }
        let (shell, dialer) = {
            let mut s = host.state.lock();
            s.down = if up { None } else { s.down.or_else(|| Some(Instant::now())) };
            (s.shell.clone(), s.dialer.clone())
        };
        let mut reached = shell.as_ref().and_then(|s| *s.reached.lock());
        let mut failure = shell.and_then(|s| s.failure.lock().clone());
        let mut refused = None;
        if let Some(dialer) = dialer {
            failure = dialer.trouble().map(|t| Failure { why: t.to_string(), needs_user: false, key: None });
            if !up && dialer.went_quiet(up_at) {
                host.ask_why_refused(&conn, &dialer);
            }
            refused = dialer.refused();
            reached = dialer.reached();
        }
        // The way there is fine, yet no connection comes of it.
        let odd = !up && failure.is_none() && refused.is_none() && reached.is_some_and(|t| t > up_at) && up_at.elapsed() > ODD;
        if odd && asked.is_none_or(|t| t.elapsed() > ASK_AGAIN) {
            wrong = host.ask_what_is_wrong(&conn);
            asked = Some(Instant::now());
        }
        let mut changed_key = None;
        let now = match (up, failure) {
            (true, _) => Phase::Connected,
            _ if refused.is_some() => refused.map(|(why, kind)| Phase::Failed { why, kind }).unwrap_or_default(),
            // Asking again doesn't help: the user has to look at the key.
            (false, Some(Failure { why, key: Some(key), .. })) => {
                let kind = if key.saved.is_some() { FailureKind::HostKeyChanged } else { FailureKind::HostKeyUnexpected };
                changed_key = host.whose(key);
                Phase::Failed { why, kind }
            }
            (false, Some(Failure { why, needs_user: true, .. })) => Phase::NeedsUser { why },
            (false, None) if let Some((phase, _)) = &wrong => phase.clone(),
            (false, f) => Phase::Reconnecting { why: f.map(|f| f.why).unwrap_or_default() },
        };
        if was.as_ref() != Some(&now) {
            if up {
                host.remember_route();
            }
            let current = host.state.lock().phase.clone();
            if current != now
                && !host.update(attempt, |s| {
                    (s.phase, s.changed_key) = (now.clone(), changed_key);
                    if let Some((_, Some(platform))) = &wrong {
                        s.platform = Some(platform.clone());
                    }
                })
            {
                return;
            }
            if up && was.is_some() {
                host.ctx.send(Event::Up { host: host.id.clone() });
                host.refresh();
            }
            was = Some(now);
        }
        // Titles and programs of sessions that aren't open here. v21 daemons
        // push `SessionsChanged` automatically, so only v20 daemons need polling.
        if !conn.supports_low_net() {
            let every = Duration::from_secs(if host.ctx.saves_data() { 15 } else { 5 });
            if up && front && last_list.elapsed() > every {
                last_list = Instant::now();
                host.refresh();
            }
        }
    }
}

/// What the UI says about a failed connect, and the computer's platform if
/// that's known by now.
fn explain(e: &anyhow::Error) -> (Phase, Option<String>) {
    if let Some(problem) = e.downcast_ref::<RemoteProblem>() {
        let (problem, platform) = match problem {
            RemoteProblem::NotInstalled { platform, .. } => (DaemonProblem::NotInstalled, Some(platform)),
            RemoteProblem::Incompatible { mismatch, probe, .. } => {
                let version = mismatch.daemon_version.clone();
                let problem = if mismatch.daemon_is_newer { DaemonProblem::TooNew { version } } else { DaemonProblem::TooOld { version } };
                (problem, probe.as_ref().map(|p| &p.platform))
            }
        };
        let target = platform.and_then(|p| p.target()).map(str::to_string);
        let phase = Phase::NeedsDaemon {
            problem,
            system: platform.map(platform_name).unwrap_or_default(),
            size: target.as_deref().and_then(install::size_for),
        };
        return (phase, target);
    }
    let ssh = e.downcast_ref::<goatty_ssh::Error>();
    let kind = match ssh {
        Some(goatty_ssh::Error::Cancelled) => return (Phase::Idle, None),
        Some(goatty_ssh::Error::HostKeyChanged { .. }) => FailureKind::HostKeyChanged,
        Some(goatty_ssh::Error::HostKeyUnexpected { .. }) => FailureKind::HostKeyUnexpected,
        Some(goatty_ssh::Error::HostKeyUnknown { .. }) => return (Phase::Idle, None),
        Some(goatty_ssh::Error::Denied { .. }) => FailureKind::Denied,
        Some(
            goatty_ssh::Error::Resolve { .. }
            | goatty_ssh::Error::Unreachable { .. }
            | goatty_ssh::Error::Timeout { .. }
            | goatty_ssh::Error::Closed { .. },
        ) => FailureKind::Network,
        _ => FailureKind::Other,
    };
    (Phase::Failed { why: ssh.map_or_else(|| format!("{e:#}"), words), kind }, None)
}

/// A sentence for people. How it starts is for goatty-client, which tells from
/// it what the user has to do.
fn words(e: &goatty_ssh::Error) -> String {
    let e = e.to_string();
    let e = e.trim_start_matches("Permission denied: ").trim_start_matches("Host key verification failed: ");
    if e.ends_with(['.', '?', '!']) { e.into() } else { format!("{e}.") }
}

#[cfg(test)]
mod tests {
    use goatty_ssh::Error;

    use super::*;

    #[test]
    fn failures_are_sorted() {
        let of = |e: Error| explain(&anyhow::Error::from(e).context("connecting")).0;
        assert_eq!(of(Error::Cancelled), Phase::Idle, "the user knows");
        assert!(matches!(of(Error::Timeout { host: "h".into() }), Phase::Failed { kind: FailureKind::Network, .. }));
        let denied = Error::Denied { host: "h".into(), user: "me".into(), asked: true, why: "password".into() };
        assert!(matches!(of(denied), Phase::Failed { kind: FailureKind::Denied, .. }));
    }

    #[test]
    fn a_missing_goattyd_names_the_system() {
        let platform = remote::Platform { os: "Linux".into(), arch: "x86_64".into() };
        let e = RemoteProblem::NotInstalled { host: "h".into(), platform };
        let (phase, target) = explain(&anyhow::Error::from(e));
        assert_eq!(target.as_deref(), Some("x86_64-linux"));
        assert_eq!(
            phase,
            Phase::NeedsDaemon {
                problem: DaemonProblem::NotInstalled,
                system: "Linux x86_64".into(),
                size: install::size_for("x86_64-linux"),
            }
        );
    }
}
