//! One saved computer: its login, its goattyd connection, and what the UI
//! shows about both.

use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use anyhow::{Context, Result};
use goatty_client::{Connection, Endpoint, RemoteProblem, RemoteProcess, RemoteProcessControl, RemoteShell, SshTarget, remote};
use goatty_ssh::{Ask, Credential, Hop, LoggedIn, Login, Zeroizing};
use parking_lot::Mutex;

use crate::hosts::Host;
use crate::install::{self, InstallStep};
use crate::keys;
use crate::network::DataUse;
use crate::platform::{Progress, Topic};
use crate::questions::{QuestionField, QuestionKind};
use crate::workspace::Event;
use crate::workspace::catalog::has_workspaces;
use crate::workspace::saved::Layout;
use crate::{Ctx, demo, now_unix, wire};

/// What went wrong with a connection, for the right words and buttons.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum FailureKind {
    /// Not found, not reachable, or no answer.
    Network,
    /// The login was refused.
    Denied,
    /// The computer shows another key than before.
    HostKeyChanged,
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
    /// The host's color on its tabs, as `0xAARRGGBB`.
    #[uniffi(default = 0)]
    pub color: u32,
}

/// The saved key a login was made with, to tell a refused key from one that
/// was chosen later.
#[derive(Default)]
struct TriedKey {
    id: Option<String>,
    /// It was set up meanwhile, and logged in on a login of its own.
    works: bool,
}

/// What [`wire`] asks about the app, for one host.
struct WirePolicy {
    ctx: Arc<Ctx>,
    host: String,
}

impl wire::Policy for WirePolicy {
    fn in_background(&self) -> bool {
        !self.ctx.foreground.load(Ordering::Acquire)
    }

    fn saves_data(&self) -> bool {
        self.ctx.saves_data()
    }

    fn count(&self, received: usize, sent: usize) {
        self.ctx.usage.add(&self.host, received, sent, self.ctx.network.get().cellular);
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
    failure: Mutex<Option<(String, bool)>>,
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
                let (stdin, stdout) = wire::wrap(Box::new(e.stdin), Box::new(e.stdout), self.policy.clone());
                Ok(RemoteProcess {
                    stdin: Box::new(stdin),
                    stdout: Box::new(stdout),
                    stderr: Box::new(e.stderr),
                    control: Box::new(Process(e.control)),
                })
            }
            Err(e) => {
                *self.failure.lock() = Some((e.to_string(), e.needs_user()));
                Err(e.into())
            }
        }
    }
}

/// Answers the SSH client's questions for one computer.
struct Asker {
    ctx: Arc<Ctx>,
    host_id: String,
    /// Log in with this key only (checking a key that was just set up).
    only: Option<Credential>,
    tried: Arc<Mutex<TriedKey>>,
}

fn asker(hop: &Hop) -> String {
    format!("{}@{}", hop.user, hop.host)
}

impl Ask for Asker {
    fn credentials(&self, hop: &Hop, interactive: bool) -> Vec<Credential> {
        if let Some(only) = self.only.as_ref().filter(|_| hop.id == self.host_id) {
            return vec![only.clone()];
        }
        let Some(host) = self.ctx.hosts.lock().get(&hop.id).cloned() else { return vec![] };
        let platform = &*self.ctx.platform;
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

    fn host_key(&self, q: &goatty_ssh::HostKeyQuestion) -> bool {
        let kind =
            QuestionKind::HostKey { algorithm: q.algorithm.clone(), fingerprint: q.fingerprint.clone(), known_before: q.known_before };
        self.ctx.questions.ask(&self.host_id, asker(&q.hop), kind, || self.ctx.changed(Topic::Questions)).is_some()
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
            can_remember: q.can_remember,
        };
        let a = self.ctx.questions.ask(&self.host_id, asker(&q.hop), kind, || self.ctx.changed(Topic::Questions))?;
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
}

#[derive(Default)]
struct State {
    phase: Phase,
    shell: Option<Arc<Shell>>,
    target: Option<SshTarget>,
    conn: Option<Arc<Connection>>,
    /// goatty's name for the computer's system (`x86_64-linux`).
    platform: Option<String>,
    sessions: Vec<goatty_proto::SessionInfo>,
    sessions_at: Option<u64>,
    /// It said what it has since this connection was made.
    listed: bool,
    progress: Option<Arc<Progress>>,
    /// Counts connects and disconnects: a slow connect that was given up on
    /// must not change anything anymore.
    attempt: u64,
}

pub struct HostConn {
    ctx: Arc<Ctx>,
    pub id: String,
    state: Mutex<State>,
    refreshing: AtomicBool,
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
        Arc::new(Self { ctx, id: id.into(), state: Mutex::default(), refreshing: AtomicBool::new(false), view_order: Mutex::default() })
    }

    /// Whether the workspaces it has are known, not only remembered.
    pub(crate) fn has_listed(&self) -> bool {
        self.state.lock().listed
    }

    /// Whether another client shows this session too.
    pub(crate) fn others_watch(&self, session: u64) -> bool {
        self.state.lock().sessions.iter().any(|s| s.id == session && s.attached > 1)
    }

    pub(crate) fn data_use(&self) -> DataUse {
        self.ctx.usage.of(&self.id)
    }

    pub fn connection(&self) -> Option<Arc<Connection>> {
        self.state.lock().conn.clone()
    }

    pub fn phase(&self) -> Phase {
        self.state.lock().phase.clone()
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
        let hops = route.into_iter().map(|h| Hop { id: h.id, host: h.address, port: h.port, user: h.user }).collect();
        let tried = Arc::<Mutex<TriedKey>>::default();
        let ask = Asker { ctx: self.ctx.clone(), host_id: self.id.clone(), only, tried: tried.clone() };
        Some((Login::new(hops, Arc::new(ask), self.ctx.host_keys.clone()), tried))
    }

    /// Connect unless it's connected or busy. Returns at once.
    pub fn connect(self: &Arc<Self>) {
        self.connect_with(None);
    }

    /// `shell`: go on with this login instead of asking for everything again.
    fn connect_with(self: &Arc<Self>, shell: Option<Arc<Shell>>) {
        self.ctx.network.nudge();
        let attempt = {
            let mut s = self.state.lock();
            match s.phase {
                Phase::Connecting | Phase::Connected | Phase::Installing { .. } => return,
                Phase::Reconnecting { .. } | Phase::NeedsUser { .. } => {
                    // The connection is there and only needs a nudge.
                    if let Some(conn) = &s.conn {
                        if let Some(shell) = &s.shell {
                            *shell.failure.lock() = None;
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

    fn in_background(self: &Arc<Self>, name: &str, f: impl FnOnce(Arc<Self>) + Send + 'static) {
        let me = self.clone();
        if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(move || f(me)) {
            log::error!("starting a thread: {e}");
        }
    }

    fn open(self: Arc<Self>, attempt: u64, shell: Option<Arc<Shell>>) {
        if self.id == demo::ID {
            match Connection::open(Endpoint::Ssh(demo::target()), &self.ctx.client_name) {
                Ok(conn) => self.opened(attempt, conn),
                Err(e) => log::error!("the demo: {e:#}"),
            }
            return;
        }
        let new = || {
            let (login, tried) = self.login(None)?;
            let policy = Arc::new(WirePolicy { ctx: self.ctx.clone(), host: self.id.clone() });
            Some(Arc::new(Shell { policy, over: AtomicBool::new(false), login, tried, failure: Mutex::default() }))
        };
        let Some(shell) = shell.or_else(new) else { return };
        let Some(host) = self.ctx.hosts.lock().get(&self.id).cloned() else { return };
        let mut target = SshTarget::with_shell(&host.address, shell.clone());
        target.remote_daemon = host.daemon;
        if !self.update(attempt, |s| (s.shell, s.target) = (Some(shell.clone()), Some(target.clone()))) {
            return;
        }
        match Connection::open(Endpoint::Ssh(target), &self.ctx.client_name) {
            Ok(conn) => self.opened(attempt, conn),
            Err(e) => {
                log::info!("connecting to {}: {e:#}", host.address);
                let (phase, platform) = explain(&e);
                self.update(attempt, |s| {
                    s.phase = phase;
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
        self.ctx.send(Event::Up);
        self.refresh();
        let weak = Arc::downgrade(self);
        let watch = Arc::downgrade(&conn);
        let _ = std::thread::Builder::new().name("goatty-watch".into()).spawn(move || watch_link(&weak, &watch, attempt));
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
            self.ctx.network.nudge();
            shell.login.reset();
        }
        drop(old);
        self.ctx.changed(Topic::Questions);
        self.ctx.changed(Topic::Hosts);
    }

    /// Read the sessions and workspaces again. Blocks on the network.
    pub fn refresh(&self) {
        let Some(conn) = self.connection().filter(|c| c.is_connected()) else { return };
        if self.refreshing.swap(true, Ordering::AcqRel) {
            return;
        }
        let read = self.read_lists(&conn);
        self.refreshing.store(false, Ordering::Release);
        if let Err(e) = read {
            log::info!("listing sessions: {e:#}");
        }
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
        let (changed, first) = {
            let mut s = self.state.lock();
            s.sessions_at = Some(now_unix());
            let changed = s.sessions != sessions;
            s.sessions = sessions;
            (changed, !std::mem::replace(&mut s.listed, true))
        };
        if changed {
            self.ctx.changed(Topic::Hosts);
        }
        if known || first {
            self.ctx.send(Event::Lists { host: self.id.clone() });
        }
        Ok(())
    }

    /// The network changed (Wi-Fi to cellular, a tunnel came up), or the app
    /// was away: old connections are probably dead without saying so.
    pub fn network_changed(&self) {
        let (shell, conn) = {
            let s = self.state.lock();
            (s.shell.clone(), s.conn.clone())
        };
        if let (Some(shell), Some(conn)) = (shell, conn) {
            shell.login.reset();
            conn.force_disconnect();
        }
    }

    /// Whether the link still answers; if not, drop it so that it's made
    /// again. Blocks up to `patience`.
    pub fn check_alive(self: &Arc<Self>, patience: Duration) {
        let Some(conn) = self.connection() else { return };
        if !conn.is_connected() {
            return;
        }
        let (tx, rx) = flume::bounded(1);
        std::thread::spawn(move || {
            let _ = tx.send(conn.list_sessions().is_ok());
        });
        if !rx.recv_timeout(patience).unwrap_or(false) {
            log::info!("no answer after coming back; connecting again");
            self.network_changed();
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
        HostView {
            color: self.ctx.settings.read().host_color(host.label()),
            sessions: sessions.collect(),
            sessions_at: s.sessions_at,
            login: s.shell.as_ref().and_then(|s| s.way(host.key.as_ref())),
            rtt_ms: s.conn.as_ref().and_then(|c| c.rtt()).map(|d| d.as_millis() as u32),
            update_available: info.as_ref().is_some_and(|i| remote::is_older_version(&i.daemon_version, install::VERSION))
                && s.platform.as_deref().is_some_and(|p| install::size_for(p).is_some()),
            hostname: info.as_ref().map(|i| i.hostname.clone()),
            os: info.as_ref().map(|i| i.os.clone()),
            daemon_version: info.map(|i| i.daemon_version),
            phase,
            host,
        }
    }

    /// Install or update goattyd and connect again. `end_sessions`: also when
    /// the running one can't hand its sessions over. Returns at once.
    pub fn install(self: &Arc<Self>, end_sessions: bool) {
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

/// Follows a connection until it's replaced or closed, and tells the UI how
/// it's doing. goatty-client reconnects by itself.
fn watch_link(host: &Weak<HostConn>, conn: &Weak<Connection>, attempt: u64) {
    let mut was = None;
    let mut last_list = Instant::now();
    let mut front = true;
    loop {
        // Nobody sees it in the background, and waking up costs battery.
        std::thread::sleep(Duration::from_millis(if front { 300 } else { 2000 }));
        let (Some(host), Some(conn)) = (host.upgrade(), conn.upgrade()) else { return };
        front = host.ctx.foreground.load(Ordering::Acquire);
        if host.state.lock().attempt != attempt {
            return;
        }
        let up = conn.is_connected();
        let failure = host.state.lock().shell.as_ref().and_then(|s| s.failure.lock().clone());
        let now = match (up, &failure) {
            (true, _) => Phase::Connected,
            (false, Some((why, true))) => Phase::NeedsUser { why: why.clone() },
            (false, f) => Phase::Reconnecting { why: f.as_ref().map(|f| f.0.clone()).unwrap_or_default() },
        };
        if was.as_ref() != Some(&now) {
            let current = host.state.lock().phase.clone();
            if current != now && !host.update(attempt, |s| s.phase = now.clone()) {
                return;
            }
            if up && was.is_some() {
                host.ctx.send(Event::Up);
                host.refresh();
            }
            was = Some(now);
        }
        // Titles and programs of sessions that aren't open here.
        let every = Duration::from_secs(if host.ctx.saves_data() { 15 } else { 5 });
        if up && front && last_list.elapsed() > every {
            last_list = Instant::now();
            host.refresh();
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
    let kind = match e.downcast_ref::<goatty_ssh::Error>() {
        Some(goatty_ssh::Error::Cancelled) => return (Phase::Idle, None),
        Some(goatty_ssh::Error::HostKeyChanged { .. }) => FailureKind::HostKeyChanged,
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
    (Phase::Failed { why: format!("{e:#}"), kind }, None)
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
