//! Connecting to a goattyd, shown in the tab that waits for it (#37).
//!
//! Every terminal window opens right away. A tab whose session isn't there
//! yet shows a [`ConnectView`]: it connects off the UI thread (to the local
//! daemon, or over SSH, which can take seconds and ask questions) and, when
//! that works, hands the workspace the session or the restored layout
//! ([`ConnectEvent::Ready`]), which replaces the view in the tab. When it
//! doesn't, it explains what's wrong and offers what goatty can do about it:
//!
//! * goattyd missing → install it (`goatty_client::remote::install`),
//! * goattyd too old → install this build's goattyd and restart the daemon
//!   (a daemon from protocol v10 on keeps its sessions; an older one's end,
//!   and the button says so),
//! * either way, or when goattyd can't run there → **plain SSH**: `ssh host`
//!   in a session of the *local* goattyd. Nothing is installed on the host,
//!   and nothing of goatty runs there; the session survives closing the
//!   window, but not the network dropping.
//!
//! A WSL distribution (#452, `crate::wsl`) gets the same questions, with
//! **plain WSL** (`wsl.exe -d <distro>` in a session of the local goattyd)
//! in place of plain SSH. A plan can also just run a program there
//! ([`ConnectPlan::run`]: Command Prompt, Windows PowerShell).
//!
//! The local daemon gets the same treatment: one that speaks no protocol
//! this goatty does, or that runs an older build than the installed goattyd
//! (after an update or a `cargo build`), is restarted with the installed
//! one. Right away when that keeps its sessions (goattyd re-executes itself
//! with them, protocol v10 on) or it holds none; else only after asking,
//! since they'd end. "Keep it running" is remembered for that daemon
//! (`goatty_client::local`).
//!
//! ssh's own questions (passphrases, host keys) come up as separate windows
//! from `crate::askpass`. Connections come from `crate::hosts::pool`, so a
//! second tab on a host reuses the first one's link.

use std::sync::Arc;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use anyhow::{Context as _, Result};
use goatty_client::local::{self, LocalProblem, Outdated, Restarted};
use goatty_client::remote::{self, Bundled, Platform, Probe};
use goatty_client::{Connection, Endpoint, RemoteProblem, SshTarget};
use goatty_shell::HostService;
use goatty_term::TermSize;
use gpui::{
    App, AsyncWindowContext, Context, EventEmitter, FocusHandle, Focusable, KeyBinding, KeyDownEvent, Render, SharedString, WeakEntity,
    Window, actions, div, prelude::*, px,
};

use crate::hosts::pool;
use crate::session::{AttachMode, Session, Spawner, plain_ssh_argv};
use crate::settings::AppSettings;
use crate::shared_sync::InstallSync;
use crate::toast::{self, Toast};
use crate::ui::controls::{ButtonKind, button, toggle};
use crate::ui::dialog::{self, Dialog};
use crate::ui::focus::Stops;
use crate::ui::icons::Icon;
use crate::ui::style::{Tone, Ui, radius};
use crate::workspace::saved::{self, Startup};

pub const CONTEXT: &str = "ConnectView";

actions!(connect_view, [Cancel, FocusNext, FocusPrev]);

pub fn bindings() -> Vec<KeyBinding> {
    let c = Some(CONTEXT);
    vec![
        KeyBinding::new("escape", Cancel, c),
        KeyBinding::new("tab", FocusNext, c),
        KeyBinding::new("right", FocusNext, c),
        KeyBinding::new("shift-tab", FocusPrev, c),
        KeyBinding::new("left", FocusPrev, c),
    ]
}

/// What `goatty` was asked to connect to.
#[derive(Clone)]
pub struct ConnectPlan {
    pub endpoint: Endpoint,
    pub mode: AttachMode,
    /// Initial links (`--settings[=PAGE]`, `goatty open <URL>`) to apply once connected.
    pub initial_links: Vec<crate::links::Link>,
    /// Plain SSH right away (the host is set to it): `ssh host` in a local
    /// session instead of goattyd on the host.
    pub plain: bool,
    /// A connection to the endpoint made already (the session picker's).
    pub conn: Option<Arc<Connection>>,
    /// How the window joins the host's workspace (#215); set by the window
    /// (`Workspace::open_connect_tab`). `None`: no joining (a plain SSH tab
    /// in a window that shows this computer's workspace already).
    pub join: Option<saved::Join>,
    /// The tab to show once there (a reopened window's, a new window's).
    pub active_tab: Option<u64>,
    /// Run this program in a new session of this computer's goattyd instead
    /// of a shell (Command Prompt, Windows PowerShell): an ordinary tab on
    /// this computer. Only with [`Endpoint::Local`].
    pub run: Option<Vec<String>>,
    /// Where a shell this starts opens (`goatty --working-directory`, or
    /// where goatty was run); a path on the endpoint's host.
    pub cwd: Option<String>,
}

/// Join the workspace `mode` asks for on `conn` (or, without `join`, just
/// make a session there).
fn start(conn: &Arc<Connection>, mode: AttachMode, join: Option<&saved::Join>) -> Result<Startup> {
    match join {
        Some(join) => saved::startup(conn, initial_size(), mode, join, None),
        None => Ok(Startup::Session(Session::daemon(conn.clone(), initial_size(), None, None)?)),
    }
}

/// The terminal window's first pane size; it resizes on first layout.
fn initial_size() -> TermSize {
    TermSize::new(100, 30)
}

enum Step {
    Working(String),
    Ask(Ask),
}

/// What the user can do about a failed connect.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Choice {
    /// Upload goattyd, then connect.
    Install,
    /// Upload goattyd if needed, stop the running (incompatible or outdated)
    /// daemon, connect.
    Restart,
    /// Use the outdated local daemon anyway (and don't ask again for it).
    Keep,
    Plain,
    Retry,
    Cancel,
}

/// A question for the user: what happened and the possible ways on.
#[derive(Debug, Clone)]
pub struct Ask {
    pub title: String,
    pub body: Vec<String>,
    /// Shown highlighted: what a choice costs.
    pub warning: Option<String>,
    /// In button order; the last one is the default (Enter).
    pub choices: Vec<(Choice, String)>,
    /// What [`Choice::Install`]/[`Choice::Restart`] upload (`None`: nothing,
    /// the right goattyd is installed already).
    pub upload: Option<Bundled>,
}

const PLAIN_NOTE: &str = "Plain SSH connects normally without installing anything on the host.";
const PLAIN_WSL_NOTE: &str = "Plain WSL opens the distribution in a session of this computer's goattyd without installing anything there.";

fn mib(path: &std::path::Path) -> String {
    std::fs::metadata(path).map(|m| format!("{:.1} MiB", m.len() as f64 / (1024. * 1024.))).unwrap_or_else(|_| "? MiB".into())
}

/// Turn a connect problem into a question. `find` looks up a goattyd to
/// upload for a target (`remote::find_bundled` outside tests). `wsl`: the
/// host is a WSL distribution (plain WSL instead of plain SSH).
pub fn describe(problem: &RemoteProblem, wsl: bool, find: impl Fn(&str) -> Option<Bundled>) -> Ask {
    let ver = env!("CARGO_PKG_VERSION");
    let dest = |platform: &Platform| {
        if platform.is_windows() { format!(r"%USERPROFILE%\{}", remote::WINDOWS_BIN_DIR) } else { format!("~/{}", remote::BIN_DIR) }
    };
    let cancel = (Choice::Cancel, "Cancel".to_string());
    let (plain, plain_note, plain_meanwhile, on) = if wsl {
        ("Plain WSL", PLAIN_WSL_NOTE, "Plain WSL works in the meantime.", "in")
    } else {
        ("Plain SSH", PLAIN_NOTE, "Plain SSH works in the meantime.", "on")
    };
    let plain = (Choice::Plain, plain.to_string());
    match problem {
        RemoteProblem::NotInstalled { host, platform } => match platform.target() {
            None => Ask {
                title: format!("goattyd doesn't run on {host}"),
                body: vec![
                    format!("{host} is {platform}. goattyd currently supports Linux, macOS and Windows (x86_64, aarch64)."),
                    plain_note.into(),
                ],
                warning: None,
                choices: vec![cancel, plain],
                upload: None,
            },
            Some(target) => match find(target) {
                Some(bundled) => {
                    let mut body = vec![format!(
                        "Copies goattyd {ver} ({platform}, {}) to {} (no sudo, no PATH or dotfile edits). Sessions survive disconnects.",
                        mib(&bundled.path),
                        dest(platform)
                    )];
                    if bundled.this_build {
                        body.push(if platform.is_macos() {
                            "Dev build: copies this build's goattyd, which may not run on an older macOS (checked before use).".into()
                        } else {
                            "Dev build: copies this build's goattyd, which may not run on an older C library (checked before use).".into()
                        });
                    }
                    body.push(plain_note.into());
                    Ask {
                        title: format!("Install goattyd {on} {host}?"),
                        body,
                        warning: None,
                        choices: vec![cancel, plain, (Choice::Install, "Install goattyd".into())],
                        upload: Some(bundled),
                    }
                }
                None => Ask {
                    title: format!("No goattyd to install {on} {host}"),
                    body: vec![
                        format!(
                            "No bundled goattyd for {platform}. Install it {on} {host} (`cargo install --path crates/goatty-daemon`), then retry."
                        ),
                        plain_note.into(),
                    ],
                    warning: None,
                    choices: vec![cancel, plain, (Choice::Retry, "Retry".into())],
                    upload: None,
                },
            },
        },
        RemoteProblem::Incompatible { host, mismatch, probe } => {
            if mismatch.daemon_is_newer {
                return Ask {
                    title: format!("goattyd on {host} is newer than this goatty"),
                    body: vec![format!("{mismatch}."), plain_meanwhile.into()],
                    warning: None,
                    choices: vec![cancel, plain],
                    upload: None,
                };
            }
            let platform = probe.as_ref().map(|p| &p.platform);
            let warning =
                (!remote_keeps_sessions(mismatch, platform)).then(|| format!("Restarting goattyd ends the sessions running on {host}."));
            if probe.as_ref().is_some_and(Probe::runs_ours) {
                return Ask {
                    title: format!("Restart goattyd on {host}?"),
                    body: vec![format!("{mismatch}."), format!("goattyd {ver} is installed there, but an older daemon is still running.")],
                    warning,
                    choices: vec![cancel, plain, (Choice::Restart, "Restart goattyd".into())],
                    upload: None,
                };
            }
            let platform: Option<&Platform> = probe.as_ref().map(|p| &p.platform);
            match platform.and_then(|p| Some((p, find(p.target()?)?))) {
                Some((platform, bundled)) => Ask {
                    title: format!("Update goattyd on {host}?"),
                    body: vec![
                        format!("{mismatch}."),
                        format!(
                            "goatty can copy goattyd {ver} for {platform} ({}) to {} on {host} and restart the daemon with it.",
                            mib(&bundled.path),
                            dest(platform)
                        ),
                    ],
                    warning,
                    choices: vec![cancel, plain, (Choice::Restart, "Update and restart".into())],
                    upload: Some(bundled),
                },
                None => Ask {
                    title: format!("goattyd on {host} is too old"),
                    body: vec![
                        format!("{mismatch}."),
                        format!("Update goattyd there and retry, or use plain {}.", if wsl { "WSL" } else { "SSH" }),
                    ],
                    warning: None,
                    choices: vec![cancel, plain, (Choice::Retry, "Retry".into())],
                    upload: None,
                },
            }
        }
    }
}

/// Whether restarting a remote host's goattyd keeps its sessions. That
/// depends on the host, not this computer: Windows daemons can't hand their
/// sessions to a new build. A host of unknown platform gets the warning.
fn remote_keeps_sessions(mismatch: &goatty_client::VersionMismatch, platform: Option<&Platform>) -> bool {
    !mismatch.daemon_is_newer
        && platform.is_some_and(|p| !p.is_windows())
        && mismatch.daemon_protocol.is_some_and(|v| v >= goatty_proto::RESTART_SINCE)
}

/// An older local daemon that a restart replaces with its sessions kept
/// (protocol v10 on Unix; Windows daemons cannot hand off ConPTY handles).
fn keeps_sessions(mismatch: &goatty_client::VersionMismatch) -> bool {
    !mismatch.daemon_is_newer && mismatch.daemon_protocol.is_some_and(local::can_keep_sessions)
}

/// The local daemon speaks no protocol this goatty does but is old enough
/// to restart with its sessions: restart it with the installed build right
/// away (no question: nothing is lost) and connect.
fn open_local(restarted: &Mutex<Option<Restart>>) -> Result<Arc<Connection>> {
    match pool::open(Endpoint::Local) {
        Err(e) => {
            let keeps = matches!(e.downcast_ref::<LocalProblem>(), Some(LocalProblem::Incompatible(m)) if keeps_sessions(m));
            if !keeps {
                return Err(e);
            }
            let _one = one_local_restart();
            if let Ok(conn) = pool::open(Endpoint::Local) {
                // Another window restarted it meanwhile.
                return Ok(conn);
            }
            log::info!("restarting the local goattyd, which is older than this goatty speaks: {e:#}");
            // Not forced: one that turns out unable to keep its sessions
            // isn't stopped (the error asks instead).
            let (conn, kept) = restart_local(None, false)?;
            *restarted.lock().unwrap_or_else(|p| p.into_inner()) = Some(if kept { Restart::Kept } else { Restart::Empty });
            Ok(conn)
        }
        ok => ok,
    }
}

/// A connect failure goatty can't fix. `plain`: the label of the plain
/// fallback to offer (an SSH host, a WSL distribution).
fn failed(label: &str, error: &anyhow::Error, plain: Option<&str>) -> Ask {
    let mut choices = vec![(Choice::Cancel, "Close".to_string())];
    if let Some(plain) = plain {
        choices.push((Choice::Plain, plain.into()));
    }
    choices.push((Choice::Retry, "Retry".into()));
    Ask { title: format!("Couldn't connect to {label}"), body: vec![format!("{error:#}")], warning: None, choices, upload: None }
}

/// Turn a problem with the local daemon into a question. `installed`: the
/// goattyd a restart starts.
pub fn describe_local(problem: &LocalProblem, installed: Option<&std::path::Path>) -> Ask {
    let close = (Choice::Cancel, "Close".to_string());
    let restart = (Choice::Restart, "Restart goattyd".to_string());
    let starts = match installed {
        Some(p) => format!("Restarting stops it and starts {}.", p.display()),
        None => "Restarting stops it and starts goattyd again.".into(),
    };
    match problem {
        LocalProblem::Outdated { outdated, sessions } => {
            let n = match sessions {
                1 => "1 session".to_string(),
                n => format!("{n} sessions"),
            };
            Ask {
                title: "Restart goattyd with the new build?".into(),
                body: vec![
                    format!(
                        "goattyd, which keeps your sessions, is still running an older build ({}, pid {}). {starts}",
                        outdated.running.display(),
                        outdated.pid
                    ),
                    "Keeping it works, but without what changed since. goatty won't ask again until it restarts.".into(),
                ],
                warning: Some(format!("Restarting goattyd ends the {n} running in it.")),
                choices: vec![(Choice::Keep, "Keep it running".into()), restart],
                upload: None,
            }
        }
        LocalProblem::Incompatible(mismatch) => {
            let daemon = match (&mismatch.daemon_version, mismatch.daemon_protocol) {
                (Some(v), Some(p)) => format!("goattyd {v} (protocol v{p})"),
                (None, Some(p)) => format!("a goattyd with protocol v{p}"),
                _ => "a goattyd".into(),
            };
            let (min, max) = (goatty_proto::MIN_PROTOCOL_VERSION, goatty_proto::PROTOCOL_VERSION);
            let age = if mismatch.daemon_is_newer { "newer" } else { "older" };
            let warning = (!keeps_sessions(mismatch)).then(|| "Restarting goattyd ends the sessions running in it.".to_string());
            Ask {
                title: "Restart goattyd?".into(),
                body: vec![format!("The running {daemon} is {age} than this goatty can talk to (protocol v{min}–v{max}). {starts}")],
                warning,
                choices: vec![close, (Choice::Retry, "Retry".into()), restart],
                upload: None,
            }
        }
    }
}

/// What happened to an outdated daemon on the way (the tab tells
/// the user once it's connected).
pub(crate) enum Restart {
    /// Local daemon restarted; it had no sessions.
    Empty,
    /// Local daemon restarted with its sessions.
    Kept,
    /// Local daemon could have kept its sessions, but didn't restart (why):
    /// goatty goes on with it.
    Refused(String),
    /// Remote daemon updated and restarted with its sessions.
    RemoteUpdated(String),
    /// Remote daemon restarted (this build was already installed) with its sessions.
    RemoteRestarted(String),
}

pub(crate) fn restart_toast(restarted: Restart) -> Toast {
    let t = match restarted {
        Restart::Empty => Toast::success("Restarted goattyd").body("It was an older build and had no sessions."),
        Restart::Kept => Toast::success("Restarted goattyd").body("It was an older build. Your sessions kept running."),
        Restart::Refused(why) => Toast::warning("goattyd still runs the older build")
            .body(format!("It couldn't restart with the new one: {why}. Everything works, without what changed since.")),
        Restart::RemoteUpdated(host) => {
            Toast::success(format!("Updated goattyd on {host}")).body("It was an older build. Your sessions kept running.")
        }
        Restart::RemoteRestarted(host) => {
            Toast::success(format!("Restarted goattyd on {host}")).body("It was an older build. Your sessions kept running.")
        }
    };
    t.key("goattyd-restarted")
}

/// Completed outcome of an early background [`Preconnect`].
pub struct PreconnectResult {
    pub outcome: Result<Ready>,
    pub(crate) restarted: Option<Restart>,
}

/// A daemon connection + workspace join started in `main` before GPUI
/// initializes the display/GPU, so daemon startup and session attach overlap
/// with window creation. Dropping an unconsumed `Preconnect` cleanly discards
/// any sessions/workspace view it attached.
pub struct Preconnect {
    view_id: Option<goatty_proto::ViewId>,
    rx: Option<flume::Receiver<PreconnectResult>>,
}

impl Preconnect {
    /// Start connecting to `endpoint` off the main thread immediately.
    pub fn start(endpoint: Endpoint, mode: AttachMode, join: Option<saved::Join>) -> Self {
        let view_id = join.as_ref().map(|j| j.view);
        let (tx, rx) = flume::bounded(1);
        let thread_tx = tx.clone();
        let spawn = std::thread::Builder::new().name("preconnect".into()).spawn(move || {
            let restarted = Arc::new(Mutex::new(None));
            let check = endpoint.is_local();
            let outcome = connect_once(endpoint, mode, None, join, check, &restarted);
            let restarted = restarted.lock().unwrap_or_else(|p| p.into_inner()).take();
            let _ = thread_tx.send(PreconnectResult { outcome, restarted });
        });
        if let Err(e) = spawn {
            let _ = tx.send(PreconnectResult { outcome: Err(e.into()), restarted: None });
        }
        Self { view_id, rx: Some(rx) }
    }

    /// Wrap an already-computed result so [`ConnectView`] can finish it through
    /// its normal UI path without starting a second connection.
    pub(crate) fn from_result(view_id: Option<goatty_proto::ViewId>, result: PreconnectResult) -> Self {
        let (tx, rx) = flume::bounded(1);
        let _ = tx.send(result);
        Self { view_id, rx: Some(rx) }
    }

    /// An attempt that failed already.
    pub(crate) fn failed(error: anyhow::Error) -> Self {
        Self::from_result(None, PreconnectResult { outcome: Err(error), restarted: None })
    }

    /// Take the result if it has already finished (non-blocking).
    pub fn try_take(&mut self) -> Option<PreconnectResult> {
        let res = self.rx.as_ref()?.try_recv().ok()?;
        self.rx = None;
        Some(res)
    }

    fn into_receiver(mut self) -> Option<flume::Receiver<PreconnectResult>> {
        self.rx.take()
    }
}

impl Drop for Preconnect {
    fn drop(&mut self) {
        let Some(rx) = self.rx.take() else { return };
        let view_id = self.view_id;
        match rx.try_recv() {
            Ok(PreconnectResult { outcome: Ok(ready), .. }) => discard(ready, view_id),
            Ok(_) | Err(flume::TryRecvError::Disconnected) => {}
            Err(flume::TryRecvError::Empty) => {
                let _ = std::thread::Builder::new().name("preconnect-cleanup".into()).spawn(move || {
                    if let Ok(PreconnectResult { outcome: Ok(ready), .. }) = rx.recv() {
                        discard(ready, view_id);
                    }
                });
            }
        }
    }
}

fn connect_once(
    endpoint: Endpoint,
    mode: AttachMode,
    conn: Option<Arc<Connection>>,
    join: Option<saved::Join>,
    check: bool,
    restarted: &Mutex<Option<Restart>>,
) -> Result<Ready> {
    let mut conn = match conn {
        Some(c) => c,
        None if check => open_local(restarted)?,
        None => open_remote(endpoint, restarted)?,
    };
    // The route it took may not be the one asked for.
    let route = conn.route();
    if check {
        conn = check_local(conn, restarted)?;
    } else if route.remote_target().is_some() {
        conn = check_remote(conn, &route, restarted)?;
    } else if let Endpoint::Tailnet(t) = &route {
        conn = check_tailnet(conn, &t.name, restarted);
    }
    let startup = start(&conn, mode, join.as_ref())?;
    Ok((startup, Spawner::Daemon(conn)))
}

/// Restart the local daemon with the installed build and connect to it. Its
/// sessions carry over when it can do that, else they end (callers only get
/// here with none, or after the user agreed). A connection to it that's in
/// use (`conn`, else the pooled one) reconnects by itself; wait for that
/// rather than racing it to start one. True when the sessions were kept.
fn restart_local(conn: Option<Arc<Connection>>, force: bool) -> Result<(Arc<Connection>, bool)> {
    let conn = conn.or_else(|| pool::live(&Endpoint::Local));
    let old = conn.as_ref().map(|c| c.daemon_pid());
    let installed = local::installed_daemon();
    let kept = match local::restart_daemon(installed.as_deref(), force).context("couldn't restart the running goattyd")? {
        Restarted::Kept { .. } => true,
        Restarted::NotRunning | Restarted::Stopped(_) => false,
    };
    let Some(conn) = conn else { return Ok((pool::open(Endpoint::Local)?, kept)) };
    conn.reconnect();
    let deadline = Instant::now() + Duration::from_secs(5);
    // Kept: the same pid answers again (the old link is gone, so a reply
    // comes from the new image). Else a new daemon.
    while !(conn.is_connected() && if kept { conn.list_sessions().is_ok() } else { Some(conn.daemon_pid()) != old }) {
        anyhow::ensure!(Instant::now() < deadline, "the new goattyd didn't come up");
        std::thread::sleep(Duration::from_millis(20));
    }
    Ok((conn, kept))
}

/// Held while checking or restarting the local daemon: windows reopened
/// together (each with its own question) restart it once.
fn one_local_restart() -> std::sync::MutexGuard<'static, ()> {
    static RESTARTING: Mutex<()> = Mutex::new(());
    RESTARTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Held while auto-updating a remote daemon so concurrent tabs on the same
/// host don't upload and restart it twice.
fn one_remote_restart() -> std::sync::MutexGuard<'static, ()> {
    static RESTARTING: Mutex<()> = Mutex::new(());
    RESTARTING.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Connect to a host. When an older goattyd is running there and can
/// keep its sessions over a restart (Unix, protocol v10+), upload this
/// build's goattyd if needed and restart it right away without asking.
fn open_remote(endpoint: Endpoint, restarted: &Mutex<Option<Restart>>) -> Result<Arc<Connection>> {
    let err = match pool::open(endpoint.clone()) {
        Ok(conn) => return Ok(conn),
        Err(e) => e,
    };
    let Some(problem @ RemoteProblem::Incompatible { host, mismatch, probe }) = err.downcast_ref::<RemoteProblem>() else {
        return Err(err);
    };
    let reached = crate::routes::with_problem(&endpoint, problem);
    let Some(target) = reached.remote_target() else { return Err(err) };
    if target.remote_daemon.is_some() {
        return Err(err);
    }
    let platform = probe.as_ref().map(|p| &p.platform);
    if !remote_keeps_sessions(mismatch, platform) {
        return Err(err);
    }
    let runs_ours = probe.as_ref().is_some_and(Probe::runs_ours);
    let bundled = if runs_ours {
        None
    } else {
        let Some(b) = platform.and_then(Platform::target).and_then(remote::find_bundled) else {
            return Err(err);
        };
        Some(b)
    };
    let _one = one_remote_restart();
    if let Ok(conn) = pool::open(endpoint.clone()) {
        // Another tab updated and restarted it meanwhile.
        return Ok(conn);
    }
    log::info!("updating goattyd on {host} automatically (sessions kept): {err:#}");
    if let Some(bundled) = bundled {
        remote::install(target, &bundled.path)?;
    }
    remote::restart_daemon(target, false)?;
    let conn = pool::open(endpoint)?;
    let how = if runs_ours { Restart::RemoteRestarted(host.clone()) } else { Restart::RemoteUpdated(host.clone()) };
    *restarted.lock().unwrap_or_else(|p| p.into_inner()) = Some(how);
    Ok(conn)
}

/// Check an already-connected remote daemon is not an older version than this
/// build: when it can keep its sessions (Unix, protocol v10+) and we have a
/// matching binary, update and restart it seamlessly without asking. Any
/// failure logs and keeps the working connection.
fn check_remote(conn: Arc<Connection>, endpoint: &Endpoint, restarted: &Mutex<Option<Restart>>) -> Result<Arc<Connection>> {
    let Some(target) = endpoint.remote_target() else { return Ok(conn) };
    if target.remote_daemon.is_some() || target.is_windows() {
        return Ok(conn);
    }
    if !remote::is_older_version(&conn.host().daemon_version, env!("CARGO_PKG_VERSION")) {
        return Ok(conn);
    }
    if conn.protocol_version() < goatty_proto::RESTART_SINCE {
        return Ok(conn);
    }
    let Some(probe) = conn.remote_probe() else { return Ok(conn) };
    if probe.platform.is_windows() {
        return Ok(conn);
    }
    let runs_ours = probe.runs_ours();
    let bundled = if runs_ours {
        None
    } else {
        let Some(b) = probe.platform.target().and_then(remote::find_bundled) else { return Ok(conn) };
        Some(b)
    };
    let _one = one_remote_restart();
    let conn = pool::live(endpoint).unwrap_or(conn);
    if !remote::is_older_version(&conn.host().daemon_version, env!("CARGO_PKG_VERSION")) {
        return Ok(conn);
    }
    log::info!("updating older goattyd {} on {} to {} (sessions kept)", conn.host().daemon_version, target.host, env!("CARGO_PKG_VERSION"));
    if let Some(bundled) = bundled
        && let Err(e) = remote::install(target, &bundled.path)
    {
        log::warn!("couldn't update goattyd on {}: {e:#}; keeping the running daemon", target.host);
        return Ok(conn);
    }
    if let Err(e) = remote::restart_daemon(target, false) {
        log::warn!("couldn't restart goattyd on {}: {e:#}; keeping the running daemon", target.host);
        return Ok(conn);
    }
    conn.reconnect();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !(conn.is_connected() && !remote::is_older_version(&conn.host().daemon_version, env!("CARGO_PKG_VERSION"))) {
        if Instant::now() >= deadline {
            log::warn!("restarted goattyd on {} didn't answer within 10s; continuing", target.host);
            return Ok(conn);
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let how = if runs_ours { Restart::RemoteRestarted(target.host.clone()) } else { Restart::RemoteUpdated(target.host.clone()) };
    *restarted.lock().unwrap_or_else(|p| p.into_inner()) = Some(how);
    Ok(conn)
}

/// [`check_remote`] for a host on the tailnet, where there's no SSH to
/// install with: the build goes up through the connection itself
/// (`Connection::install_daemon`, protocol v19) and the daemon restarts as
/// it, keeping its sessions. Daemons before v19 (and Windows hosts, which
/// don't restart in place) are left as they are. Any failure logs and
/// keeps the working connection.
fn check_tailnet(conn: Arc<Connection>, host: &str, restarted: &Mutex<Option<Restart>>) -> Arc<Connection> {
    let ours = env!("CARGO_PKG_VERSION");
    if !remote::is_older_version(&conn.host().daemon_version, ours) || !conn.supports_install() {
        return conn;
    }
    let target = match conn.platform() {
        Ok(t) => t,
        Err(e) => {
            log::warn!("couldn't ask goattyd on {host} for its platform: {e:#}");
            return conn;
        }
    };
    if target.ends_with("-windows") {
        return conn;
    }
    let Some(bundled) = remote::find_bundled(&target) else {
        log::info!("goattyd on {host} is older ({}), but this goatty carries no goattyd for {target}", conn.host().daemon_version);
        return conn;
    };
    let _one = one_remote_restart();
    let endpoint = conn.endpoint().clone();
    let conn = pool::live(&endpoint).unwrap_or(conn);
    if !remote::is_older_version(&conn.host().daemon_version, ours) {
        // Another tab updated it meanwhile.
        return conn;
    }
    log::info!("updating older goattyd {} on {host} to {ours} over the tailnet (sessions kept)", conn.host().daemon_version);
    let path = match conn.install_daemon(&bundled.path) {
        Ok(p) => p,
        Err(e) => {
            log::warn!("couldn't update goattyd on {host}: {e:#}; keeping the running daemon");
            return conn;
        }
    };
    if let Err(e) = conn.restart_daemon(&path) {
        log::warn!("couldn't restart goattyd on {host}: {e:#}; keeping the running daemon");
        return conn;
    }
    conn.reconnect();
    let deadline = Instant::now() + Duration::from_secs(10);
    while !(conn.is_connected() && !remote::is_older_version(&conn.host().daemon_version, ours)) {
        if Instant::now() >= deadline {
            log::warn!("restarted goattyd on {host} didn't answer within 10s; continuing");
            return conn;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    *restarted.lock().unwrap_or_else(|p| p.into_inner()) = Some(Restart::RemoteUpdated(host.to_string()));
    conn
}

/// Update the older goattyd behind `conn` to this build, keeping its sessions
/// (the user asked for it). Blocks.
pub fn update_host(conn: Arc<Connection>) -> Result<()> {
    let route = conn.route();
    let name = conn.endpoint().label().to_owned();
    let done = Mutex::new(None);
    let conn = match &route {
        Endpoint::Tailnet(t) => check_tailnet(conn, &t.name, &done),
        _ => check_remote(conn, &route, &done)?,
    };
    if remote::is_older_version(&conn.host().daemon_version, env!("CARGO_PKG_VERSION")) {
        anyhow::bail!("this goatty can't update {name} from here. Update goatty on {name} itself, the way it was installed");
    }
    Ok(())
}

/// Check the local daemon is the installed build: restart it right away
/// when that keeps its sessions or it holds none, else ask
/// ([`LocalProblem::Outdated`]). `restarted` says how that went.
fn check_local(conn: Arc<Connection>, restarted: &Mutex<Option<Restart>>) -> Result<Arc<Connection>> {
    // One check at a time: windows reopened together mustn't restart the
    // daemon twice. The second one then finds the restarted daemon current.
    let _one = one_local_restart();
    let conn = match crate::hosts::pool::live(&Endpoint::Local) {
        // Restarted by the check before this one.
        Some(live) if !Arc::ptr_eq(&live, &conn) => live,
        _ => conn,
    };
    let Some(outdated) = local::outdated(conn.daemon_pid()) else { return Ok(conn) };
    // Kept running on purpose, or a restart was refused: until it or the
    // installed build changes.
    if local::declined(&outdated) {
        return Ok(conn);
    }
    let keeps = local::can_keep_sessions(conn.protocol_version());
    let sessions = conn.list_sessions()?.len();
    if sessions > 0 && !keeps {
        return Err(LocalProblem::Outdated { outdated, sessions }.into());
    }
    log::info!("restarting goattyd ({sessions} sessions, kept): {} replaces {}", outdated.installed.display(), outdated.running.display());
    let old = conn.clone();
    // Forced only when nothing would end: with sessions, a daemon that
    // can't keep them (or doesn't answer as one that can) isn't stopped.
    let (conn, kept) = match restart_local(Some(conn), sessions == 0) {
        Ok(done) => done,
        // It refused (e.g. the installed build can't take over) and runs on:
        // keep using it rather than asking to retry the same thing.
        Err(e) if keeps && old.is_connected() => {
            log::warn!("goattyd didn't restart with the new build: {e:#}");
            local::decline(&outdated);
            *restarted.lock().unwrap_or_else(|p| p.into_inner()) = Some(Restart::Refused(format!("{e:#}")));
            return Ok(old);
        }
        Err(e) => return Err(e),
    };
    let how = if kept && sessions > 0 { Restart::Kept } else { Restart::Empty };
    *restarted.lock().unwrap_or_else(|p| p.into_inner()) = Some(how);
    Ok(conn)
}

/// What the connect view tells the tab it sits in.
pub enum ConnectEvent {
    /// The session (or layout) is there: take it with [`ConnectView::take_ready`].
    Ready,
    /// The user gave up: close the tab.
    Cancelled,
    /// What it shows changed (the window title follows it).
    Changed,
}

pub struct ConnectView {
    plan: ConnectPlan,
    step: Step,
    focus: FocusHandle,
    stops: Stops,
    ready: Option<Ready>,
    /// Check that the local daemon is the installed build (off once the
    /// user chose, or it was restarted).
    check_local: bool,
    /// The outdated local daemon being asked about.
    outdated: Option<Outdated>,
    /// What a restart of the local daemon on the way did (tell the user).
    restarted: Arc<Mutex<Option<Restart>>>,
    /// goattyd is being installed on the host (a fresh install, not an update).
    installing: bool,
    /// Show the inline "Sync shell config to <host>" opt-in toggle on the
    /// install prompt (only when this computer already follows a shared config, #382).
    offer_sync_on_install: bool,
    /// Whether the user toggled "Sync shell config to <host>" on before installing.
    sync_on_install: bool,
    /// Resulting sync choice after a fresh install finishes.
    install_sync: InstallSync,
}

impl EventEmitter<ConnectEvent> for ConnectView {}

impl Focusable for ConnectView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        if matches!(self.step, Step::Ask(_))
            && let Some(h) = self.stops.last()
        {
            return h.clone();
        }
        self.focus.clone()
    }
}

/// A connected tab: what it starts with, and where its next sessions come from.
pub type Ready = (Startup, Spawner);

impl ConnectView {
    /// A view connecting for `plan`, started right away — or adopting an
    /// already-started [`Preconnect`] instead of opening a second connection.
    pub fn new(plan: ConnectPlan, preconnect: Option<Preconnect>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let mut view = Self {
            plan,
            step: Step::Working(String::new()),
            focus: cx.focus_handle(),
            stops: Stops::default(),
            ready: None,
            check_local: true,
            outdated: None,
            restarted: Arc::default(),
            installing: false,
            offer_sync_on_install: false,
            sync_on_install: false,
            install_sync: InstallSync::None,
        };
        match preconnect {
            Some(pre) => view.await_preconnect(pre, window, cx),
            None => view.connect(window, cx),
        }
        view
    }

    /// The endpoint being connected to.
    pub fn endpoint(&self) -> &Endpoint {
        &self.plan.endpoint
    }

    /// The host, for the tab's label.
    /// Connecting to this computer's goattyd.
    pub fn is_local(&self) -> bool {
        self.plan.endpoint.is_local()
    }

    pub fn host_label(&self) -> &str {
        match &self.plan.endpoint {
            Endpoint::Local => "local",
            e => e.label(),
        }
    }

    /// The window title while this tab is active.
    pub fn title(&self) -> String {
        match &self.step {
            Step::Working(_) => format!("Connecting to {} — goatty", self.host_label()),
            Step::Ask(ask) => format!("{} — goatty", ask.title),
        }
    }

    /// Initial links (`--settings`, `goatty open`), to apply once connected.
    pub fn take_initial_links(&mut self) -> Vec<crate::links::Link> {
        std::mem::take(&mut self.plan.initial_links)
    }

    /// Sync choice from a fresh `goattyd` install on this host (#382).
    pub fn take_install_sync(&mut self) -> InstallSync {
        std::mem::take(&mut self.install_sync)
    }

    /// The result after [`ConnectEvent::Ready`].
    pub fn take_ready(&mut self) -> Option<Ready> {
        self.ready.take()
    }

    /// The tab to show once connected.
    pub fn active_tab(&self) -> Option<u64> {
        self.plan.active_tab
    }

    /// The SSH host or WSL distribution connected to, which goatty can
    /// install goattyd on (or fall back to plain SSH or WSL for).
    fn ssh_target(&self) -> Option<SshTarget> {
        self.plan.endpoint.remote_target().cloned()
    }

    /// The plain fallback's button, when there is one.
    fn plain_label(&self) -> Option<&'static str> {
        self.ssh_target().map(|t| if t.is_wsl() { "Plain WSL" } else { "Plain SSH" })
    }

    /// Plain SSH (`ssh host`) or plain WSL (`wsl.exe -d <distro>`) in a
    /// session of this computer's goattyd.
    fn open_plain(&mut self, target: SshTarget, window: &mut Window, cx: &mut Context<'_, Self>) {
        let join = self.plan.join.clone();
        if target.is_wsl() {
            let argv = crate::wsl::plain_argv(&target.host);
            self.work(format!("Opening {}…", target.host), window, cx, move || local_program(argv, None, join.as_ref()));
        } else {
            self.work(format!("Opening ssh {}…", target.host), window, cx, move || plain_ssh(&target.host, join.as_ref()));
        }
    }

    /// Run `job` off the UI thread with `label` showing; then open the
    /// terminal or ask what to do.
    fn work(
        &mut self,
        label: String,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
        job: impl FnOnce() -> Result<Ready> + Send + 'static,
    ) {
        if self.stops.any_focused(window) {
            window.focus(&self.focus, cx);
        }
        self.stops.clear();
        self.step = Step::Working(label);
        cx.emit(ConnectEvent::Changed);
        cx.notify();
        let view_id = self.plan.join.as_ref().map(|j| j.view);
        cx.spawn_in(window, async move |this: WeakEntity<Self>, cx: &mut AsyncWindowContext| {
            let result = cx.background_executor().spawn(async move { job() }).await;
            let mut result = Some(result);
            let delivered = this.update_in(cx, |view, window, cx| {
                if let Some(result) = result.take() {
                    view.finish(result, window, cx);
                }
            });
            // The tab (or its window) went away meanwhile: let go of what
            // it brought, so nothing stays subscribed or joined for it.
            if delivered.is_err()
                && let Some(Ok(ready)) = result
            {
                discard(ready, view_id);
            }
        })
        .detach();
    }

    fn finish(&mut self, result: Result<Ready>, window: &mut Window, cx: &mut Context<'_, Self>) {
        match result {
            Ok(ready) => {
                if let Some(restarted) = self.restarted.lock().unwrap_or_else(|p| p.into_inner()).take() {
                    toast::show(cx, restart_toast(restarted));
                }
                let freshly_installed = std::mem::take(&mut self.installing);
                self.install_sync = if freshly_installed && self.offer_sync_on_install {
                    if self.sync_on_install { InstallSync::Sync } else { InstallSync::Separate }
                } else {
                    InstallSync::None
                };
                self.ready = Some(ready);
                cx.emit(ConnectEvent::Ready);
            }
            Err(e) => {
                log::warn!("connecting to {}: {e:#}", self.plan.endpoint.label());
                self.outdated = None;
                self.installing = false;
                let ask = if let Some(problem) = e.downcast_ref::<RemoteProblem>() {
                    // What it offers (an install, a restart) goes where it was found.
                    self.plan.endpoint = crate::routes::with_problem(&self.plan.endpoint, problem);
                    describe(problem, self.ssh_target().is_some_and(|t| t.is_wsl()), remote::find_bundled)
                } else if let Some(problem) = e.downcast_ref::<LocalProblem>() {
                    if let LocalProblem::Outdated { outdated, .. } = problem {
                        self.outdated = Some(outdated.clone());
                    }
                    describe_local(problem, local::installed_daemon().as_deref())
                } else {
                    failed(self.plan.endpoint.label(), &e, self.plain_label())
                };
                self.offer_sync_on_install = ask.choices.iter().any(|(c, _)| *c == Choice::Install)
                    && crate::shared_sync::state(cx).is_some_and(|s| s.is_local_member());
                self.sync_on_install = false;
                let extra = usize::from(self.offer_sync_on_install);
                let last = extra + ask.choices.len().saturating_sub(1);
                self.stops.resize(extra + ask.choices.len(), cx);
                let should_focus = self.focus.contains_focused(window, cx) || window.focused(cx).is_none();
                self.step = Step::Ask(ask);
                if should_focus {
                    self.stops.focus(last, window, cx);
                }
                cx.emit(ConnectEvent::Changed);
                cx.notify();
            }
        }
    }

    fn connect_label(&self, switching: bool) -> String {
        let restoring = self.plan.mode.restores();
        match (self.plan.endpoint.is_local(), restoring) {
            _ if switching => "Opening the workspace…".to_string(),
            (true, false) => "Starting a shell…".to_string(),
            (true, true) => "Restoring your tabs…".to_string(),
            (false, false) => format!("Connecting to {}…", self.plan.endpoint.label()),
            (false, true) => format!("Restoring your tabs on {}…", self.plan.endpoint.label()),
        }
    }

    fn await_preconnect(&mut self, preconnect: Preconnect, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(rx) = preconnect.into_receiver() else {
            self.connect(window, cx);
            return;
        };
        let label = self.connect_label(false);
        let restarted = self.restarted.clone();
        self.work(label, window, cx, move || {
            let res = rx.recv().context("preconnect cancelled")?;
            if let Some(r) = res.restarted {
                *restarted.lock().unwrap_or_else(|p| p.into_inner()) = Some(r);
            }
            res.outcome
        });
    }

    fn connect(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(argv) = self.plan.run.clone() {
            let join = self.plan.join.clone();
            let name = argv.first().map_or("the program", |p| program_name(p)).to_string();
            self.work(format!("Starting {name}…"), window, cx, move || local_program(argv, None, join.as_ref()));
            return;
        }
        if self.plan.plain
            && let Some(target) = self.ssh_target()
            && !target.is_wsl()
        {
            self.open_plain(target, window, cx);
            return;
        }
        let (endpoint, mode, conn, join) = (self.plan.endpoint.clone(), self.plan.mode, self.plan.conn.take(), self.plan.join.clone());
        // A workspace this window switches to: the host is there already.
        let switching = conn.is_some() && matches!(mode, AttachMode::Join(Some(_)) | AttachMode::JoinUid(_));
        let label = self.connect_label(switching);
        let check = endpoint.is_local() && self.check_local;
        let restarted = self.restarted.clone();
        self.work(label, window, cx, move || connect_once(endpoint, mode, conn, join, check, &restarted));
    }

    fn choose(&mut self, choice: Choice, window: &mut Window, cx: &mut Context<'_, Self>) {
        let upload = match &self.step {
            Step::Ask(ask) => ask.upload.clone(),
            Step::Working(_) => return,
        };
        match choice {
            Choice::Cancel => cx.emit(ConnectEvent::Cancelled),
            Choice::Retry => self.connect(window, cx),
            Choice::Keep => {
                self.check_local = false;
                if let Some(o) = self.outdated.take() {
                    cx.background_executor().spawn(async move { local::decline(&o) }).detach();
                }
                self.connect(window, cx);
            }
            Choice::Restart if self.plan.endpoint.is_local() => {
                self.check_local = false;
                self.outdated = None;
                let (mode, join) = (self.plan.mode, self.plan.join.clone());
                self.work("Restarting goattyd…".into(), window, cx, move || {
                    let _one = one_local_restart();
                    // Another window's answer may have replaced it meanwhile:
                    // then this one runs the installed build and speaks our protocol.
                    let current = pool::open(Endpoint::Local).ok().filter(|c| local::outdated(c.daemon_pid()).is_none());
                    let conn = match current {
                        Some(conn) => conn,
                        None => restart_local(None, true)?.0,
                    };
                    let startup = start(&conn, mode, join.as_ref())?;
                    Ok((startup, Spawner::Daemon(conn)))
                });
            }
            Choice::Plain => {
                let Some(target) = self.ssh_target() else { return };
                self.open_plain(target, window, cx);
            }
            Choice::Install | Choice::Restart => {
                let Some(target) = self.ssh_target() else { return };
                let (endpoint, mode, join) = (self.plan.endpoint.clone(), self.plan.mode, self.plan.join.clone());
                let restart = choice == Choice::Restart;
                self.installing = choice == Choice::Install;
                let label = if upload.is_some() {
                    format!("Installing goattyd on {}…", target.host)
                } else {
                    format!("Restarting goattyd on {}…", target.host)
                };
                let restarted = self.restarted.clone();
                self.work(label, window, cx, move || {
                    if let Some(bundled) = upload {
                        remote::install(&target, &bundled.path)?;
                    }
                    if restart {
                        remote::restart_daemon(&target, true)?;
                    }
                    let conn = if restart {
                        let c = Connection::open(endpoint, crate::CLIENT)?;
                        pool::add(&c);
                        c
                    } else {
                        open_remote(endpoint, &restarted)?
                    };
                    let startup = start(&conn, mode, join.as_ref())?;
                    Ok((startup, Spawner::Daemon(conn)))
                });
            }
        }
    }

    fn cancel(&mut self, _: &Cancel, window: &mut Window, cx: &mut Context<'_, Self>) {
        if matches!(self.step, Step::Ask(_)) {
            self.choose(Choice::Cancel, window, cx);
        }
    }

    fn focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<'_, Self>) {
        if matches!(self.step, Step::Ask(_)) {
            self.stops.step(1, window, cx);
        }
    }

    fn focus_prev(&mut self, _: &FocusPrev, window: &mut Window, cx: &mut Context<'_, Self>) {
        if matches!(self.step, Step::Ask(_)) {
            self.stops.step(-1, window, cx);
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Step::Ask(ask) = &self.step else { return };
        // Focused buttons handle Enter and Space through GPUI's on_click;
        // Enter here is only the fallback when focus sits on the backdrop.
        if ev.keystroke.key == "enter"
            && !ev.keystroke.modifiers.modified()
            && !self.stops.any_focused(window)
            && let Some((choice, _)) = ask.choices.last()
        {
            cx.stop_propagation();
            self.choose(*choice, window, cx);
        }
    }
}

/// What a connecting tab brought when nobody's there to take it: its
/// sessions are let go (they keep running) and the window `view` leaves the
/// workspace it joined.
fn discard((startup, spawner): Ready, view: Option<goatty_proto::ViewId>) {
    match startup {
        Startup::Session(s) => {
            s.release_view();
        }
        Startup::Joined(j) => {
            for s in j.sessions.values().chain(j.extra.iter().map(|(s, _)| s)) {
                s.release_view();
            }
            if let (Some(conn), Some(view)) = (spawner.connection(), view) {
                conn.leave_workspace(view);
            }
        }
        Startup::Nothing => {}
    }
}

/// `ssh host` in a new session of the local goattyd ([`local_program`]).
/// New tabs from it run `ssh host` again.
pub fn plain_ssh(host: &str, join: Option<&saved::Join>) -> Result<Ready> {
    local_program(plain_ssh_argv(host), Some(host.to_string()), join)
}

/// `cmd.exe` from `C:\Windows\System32\cmd.exe`, `wsl` from `wsl.exe`.
fn program_name(path: &str) -> &str {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    name.strip_suffix(".exe").or_else(|| name.strip_suffix(".EXE")).unwrap_or(name)
}

/// `argv` in a new session of the local goattyd (it survives closing the
/// window), in this computer's workspace (`join`: the window shows none
/// yet, so it joins one). If the local daemon can't (too old, won't
/// start), in a PTY of this window instead. `plain`: the SSH host of a plain
/// SSH tab (its group, and new tabs from it run `ssh host` again); without
/// it, an ordinary tab on this computer.
pub fn local_program(argv: Vec<String>, plain: Option<String>, join: Option<&saved::Join>) -> Result<Ready> {
    let name = argv.first().map_or("the program", |p| program_name(p)).to_string();
    let spawner_on = |base: Spawner| match &plain {
        Some(host) => Spawner::Plain { host: host.clone(), base: Box::new(base) },
        None => base,
    };
    match pool::open(Endpoint::Local) {
        Ok(conn) => match Session::daemon_run(conn.clone(), initial_size(), argv.clone(), None) {
            Ok(session) => {
                let spawner = spawner_on(Spawner::Daemon(conn.clone()));
                let startup = match join {
                    Some(join) => {
                        let id = session.daemon_id();
                        match saved::startup(&conn, initial_size(), AttachMode::Join(None), join, Some((session, plain.clone()))) {
                            Ok(s) => s,
                            Err(e) => {
                                // Nothing would show it: a retry starts another.
                                if let Some(id) = id
                                    && let Err(k) = conn.kill(id)
                                {
                                    log::info!("ending the unused {name} session: {k:#}");
                                }
                                return Err(e);
                            }
                        }
                    }
                    None => Startup::Session(session),
                };
                return Ok((startup, spawner));
            }
            Err(e) => log::warn!("the local goattyd can't run {name} ({e:#}); running it in this window"),
        },
        Err(e) => log::warn!("no local goattyd ({e:#}); running {name} in this window"),
    }
    let session = Session::local_command(initial_size(), None, argv, None).with_context(|| format!("couldn't start {name}"))?;
    let daemon = goatty_client::sibling(&format!("goattyd{}", std::env::consts::EXE_SUFFIX));
    let base = Spawner::Local(Arc::new(HostService::from_env(daemon)));
    Ok((Startup::Session(session), spawner_on(base)))
}

impl Render for ConnectView {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        let ui_font = cx.global::<AppSettings>().ui_font.clone();
        let outer = div()
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::focus_prev))
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .items_center()
            .justify_center()
            .p_4()
            // No background of its own: the panes area paints the terminal's
            // (with its opacity and the card's rounded corners).
            .font_family(ui_font)
            .text_sm()
            .text_color(ui.text);
        let card = div().w(px(560.)).max_w_full().flex().flex_col().gap_3();
        let card = match &self.step {
            Step::Working(label) => card.items_center().child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(Icon::Loader.show(|s| s.size(px(18.)).text_color(ui.accent)))
                    .child(div().text_base().child(SharedString::from(label.clone()))),
            ),
            Step::Ask(ask) => {
                let extra = usize::from(self.offer_sync_on_install);
                let last = ask.choices.len().saturating_sub(1);
                let buttons: Vec<_> = ask
                    .choices
                    .iter()
                    .enumerate()
                    .map(|(i, (choice, label))| {
                        // Restarting is the main action; when it ends sessions
                        // (the warning says so) it's filled red.
                        let kind = match choice {
                            Choice::Restart if ask.warning.is_some() => ButtonKind::Destructive,
                            Choice::Restart => ButtonKind::Primary,
                            // Dismissing is the quietest choice, as in every dialog.
                            Choice::Cancel => ButtonKind::Ghost,
                            _ if i == last => ButtonKind::Primary,
                            _ => ButtonKind::Normal,
                        };
                        let (choice, view) = (*choice, cx.entity().downgrade());
                        let btn = button(SharedString::from(format!("connect-{i}")), label.clone(), kind, ui, move |window, cx| {
                            let _ = view.update(cx, |v, cx| v.choose(choice, window, cx));
                        });
                        self.stops.wrap(extra + i, btn, ui, ui.dialog)
                    })
                    .collect();
                let sync_toggle = self.offer_sync_on_install.then(|| {
                    let host = self.host_label().to_string();
                    let on = self.sync_on_install;
                    let view = cx.entity().downgrade();
                    let t = toggle("connect-install-sync", on, ui, move |_, cx| {
                        let _ = view.update(cx, |v, cx| {
                            v.sync_on_install = !v.sync_on_install;
                            cx.notify();
                        });
                    })
                    .aria_label(SharedString::from(format!("Sync shell config to {host}")));
                    div()
                        .flex()
                        .items_center()
                        .justify_between()
                        .gap_3()
                        .px(px(14.))
                        .py(px(10.))
                        .rounded(px(radius::of(radius::CONTROL)))
                        .bg(ui.inset)
                        .child(div().text_color(ui.text).child(SharedString::from(format!("Sync shell config to {host}"))))
                        .child(self.stops.wrap(0, t, ui, ui.inset))
                });
                let (tone, icon) = if ask.warning.is_some() { (Tone::Warning, Icon::TriangleAlert) } else { (Tone::Accent, Icon::Info) };
                let mut paragraphs = ask.body.iter();
                let lead = paragraphs.next().cloned().unwrap_or_default();
                let rest: Vec<_> = paragraphs.map(|p| div().text_color(ui.text).child(SharedString::from(p.clone()))).collect();
                let warning = ask.warning.clone().map(|w| dialog::callout(ui, Tone::Warning, Icon::TriangleAlert, w, None, true));
                let has_body = !rest.is_empty() || warning.is_some() || sync_toggle.is_some();
                let dialog = Dialog::new("connect-ask", ask.title.clone())
                    .tone(tone)
                    .icon(icon)
                    .description(lead)
                    .size(dialog::Size::Medium)
                    .actions(buttons);
                let dialog = if has_body {
                    dialog.body(div().flex().flex_col().gap(px(12.)).children(rest).children(warning).children(sync_toggle))
                } else {
                    dialog
                };
                return outer.child(dialog.card(ui));
            }
        };
        outer.child(card)
    }
}

#[cfg(test)]
mod tests {
    use goatty_client::VersionMismatch;

    use super::*;

    fn linux(arch: &str) -> Platform {
        Platform { os: "Linux".into(), arch: arch.into() }
    }

    fn bundle(this_build: bool) -> impl Fn(&str) -> Option<Bundled> {
        move |t: &str| Some(Bundled { path: format!("/nonexistent/goattyd-{t}").into(), this_build })
    }

    fn choices(a: &Ask) -> Vec<Choice> {
        a.choices.iter().map(|c| c.0).collect()
    }

    #[test]
    fn missing_goattyd_offers_install_or_plain_ssh() {
        let p = RemoteProblem::NotInstalled { host: "box".into(), platform: linux("x86_64") };
        let a = describe(&p, false, bundle(false));
        assert_eq!(choices(&a), [Choice::Cancel, Choice::Plain, Choice::Install]);
        assert!(a.upload.is_some() && a.warning.is_none());
        assert!(a.body.iter().any(|b| b.contains("no sudo")));
        assert!(describe(&p, false, bundle(true)).body.iter().any(|b| b.contains("older C library")));
        // Nothing to upload: retry after installing by hand.
        assert_eq!(choices(&describe(&p, false, |_| None)), [Choice::Cancel, Choice::Plain, Choice::Retry]);
        // Macs get the macOS build.
        let mac = RemoteProblem::NotInstalled { host: "mac".into(), platform: Platform { os: "Darwin".into(), arch: "arm64".into() } };
        let a = describe(&mac, false, bundle(false));
        assert_eq!(choices(&a), [Choice::Cancel, Choice::Plain, Choice::Install]);
        assert!(a.upload.unwrap().path.ends_with("goattyd-aarch64-macos"));
        assert!(describe(&mac, false, bundle(true)).body.iter().any(|b| b.contains("older macOS")));
        // No goattyd for that platform at all.
        let bsd = RemoteProblem::NotInstalled { host: "bsd".into(), platform: Platform { os: "FreeBSD".into(), arch: "amd64".into() } };
        assert_eq!(choices(&describe(&bsd, false, bundle(false))), [Choice::Cancel, Choice::Plain]);
    }

    #[test]
    fn a_wsl_distribution_offers_plain_wsl() {
        let p = RemoteProblem::NotInstalled { host: "Ubuntu".into(), platform: linux("x86_64") };
        let a = describe(&p, true, bundle(false));
        assert_eq!(a.title, "Install goattyd in Ubuntu?");
        assert_eq!(a.choices.iter().map(|c| c.1.as_str()).collect::<Vec<_>>(), ["Cancel", "Plain WSL", "Install goattyd"]);
        assert!(a.body.iter().any(|b| b.contains("Plain WSL")) && !a.body.iter().any(|b| b.contains("SSH")), "{:?}", a.body);
    }

    #[test]
    fn program_names() {
        assert_eq!(program_name(r"C:\Windows\System32\wsl.exe"), "wsl");
        assert_eq!(program_name("cmd.exe"), "cmd");
        assert_eq!(program_name("/usr/bin/ssh"), "ssh");
    }

    #[test]
    fn old_goattyd_offers_a_restart_that_says_what_it_costs() {
        let older = VersionMismatch { daemon_protocol: Some(3), daemon_version: Some("0.0.0".into()), daemon_is_newer: false };
        let probe = |daemon: &str| Some(Probe { platform: linux("aarch64"), daemon: Some(daemon.into()) });
        let p = RemoteProblem::Incompatible { host: "box".into(), mismatch: older.clone(), probe: probe("/usr/bin/goattyd") };
        let a = describe(&p, false, bundle(false));
        assert_eq!(choices(&a), [Choice::Cancel, Choice::Plain, Choice::Restart]);
        assert!(a.upload.as_ref().unwrap().path.ends_with("goattyd-aarch64-linux"));
        assert!(a.warning.as_ref().unwrap().contains("ends the sessions"));
        // This build's goattyd is installed; only the running daemon is old.
        let ours = format!("/home/u/{}/{}", remote::BIN_DIR, remote::binary_name());
        let p = RemoteProblem::Incompatible { host: "box".into(), mismatch: older, probe: probe(&ours) };
        let a = describe(&p, false, bundle(false));
        assert!(a.upload.is_none());
        assert_eq!(a.choices.last().unwrap().1, "Restart goattyd");
        // A newer daemon: never offer to replace it from here.
        let newer = VersionMismatch { daemon_protocol: Some(99), daemon_version: None, daemon_is_newer: true };
        let p = RemoteProblem::Incompatible { host: "box".into(), mismatch: newer, probe: None };
        assert_eq!(choices(&describe(&p, false, bundle(false))), [Choice::Cancel, Choice::Plain]);
        // A daemon from v10 on keeps its sessions over the restart: no warning.
        let v16 = VersionMismatch { daemon_protocol: Some(16), daemon_version: Some("0.3.0".into()), daemon_is_newer: false };
        let p = RemoteProblem::Incompatible { host: "box".into(), mismatch: v16.clone(), probe: probe("/usr/bin/goattyd") };
        assert!(describe(&p, false, bundle(false)).warning.is_none());
        // Not on a Windows host, whatever this computer runs: its daemon can't hand sessions over.
        let windows = Some(Probe {
            platform: Platform { os: "Windows".into(), arch: String::new() },
            daemon: Some(format!(r"C:\Users\u\{}\{}", remote::WINDOWS_BIN_DIR, remote::windows_binary_name())),
        });
        let p = RemoteProblem::Incompatible { host: "win".into(), mismatch: v16, probe: windows };
        assert!(describe(&p, false, bundle(false)).warning.is_some());
    }

    #[test]
    fn local_daemon_problems_offer_a_restart() {
        let older = VersionMismatch { daemon_protocol: Some(3), daemon_version: Some("0.0.0".into()), daemon_is_newer: false };
        let a = describe_local(&LocalProblem::Incompatible(older), Some(std::path::Path::new("/x/goattyd")));
        assert_eq!(choices(&a), [Choice::Cancel, Choice::Retry, Choice::Restart]);
        assert!(a.body[0].contains("older") && a.body[0].contains("/x/goattyd"), "{:?}", a.body);
        assert!(a.warning.unwrap().contains("ends the sessions"));
        let v16 = VersionMismatch { daemon_protocol: Some(16), daemon_version: Some("0.3.0".into()), daemon_is_newer: false };
        if cfg!(windows) {
            assert!(describe_local(&LocalProblem::Incompatible(v16), None).warning.unwrap().contains("ends the sessions"));
        } else {
            assert!(describe_local(&LocalProblem::Incompatible(v16), None).warning.is_none());
        }
    }
}
