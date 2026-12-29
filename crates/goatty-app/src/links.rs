//! `goatty://` deep links: parsing, GUI-to-GUI handoff, and UI navigation (#305).
//!
//! Security rule: a link **only navigates**. It never changes a setting, runs
//! or types a command, connects to a host, or adds a registry. Values extracted
//! from a link (setting keys, plugin ids, versions, registry names) are matched
//! against the settings index and the host's plugin catalog — never interpolated
//! into paths, commands, or shell code.
//!
//! Handoff (Linux/Windows, and CLI `goatty open` on every platform):
//! - Each GUI process listens on `<runtime_dir>/app-<pid>.sock` (mode 0600 in a
//!   0700 dir on Unix; a Named Pipe via `goatty_client::ipc` with a marker file
//!   on Windows).
//! - The process whose window gained focus most recently records its PID in
//!   `<runtime_dir>/app-active` off the UI thread.
//! - `goatty open <URL>` tries the active PID first, then any other live
//!   `app-*.sock` (cleaning up stale sockets), and falls back to launching the
//!   GUI with the link as an initial link.
//! - On macOS, `Application::on_open_urls` feeds the exact same [`LinkInbox`].
//!
//! The same socket takes ssh's questions from goatty's askpass program
//! ([`ask_running`], `crate::askpass`): the ssh that goatty started names
//! this process, which shows the question as a dialog in its window.

use std::collections::VecDeque;
use std::fmt;
use std::io::{self, BufRead, BufReader, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, mpsc};
use std::thread::JoinHandle;
use std::time::{Duration, SystemTime};

use anyhow::{Context, Result, bail};
use goatty_client::{LocalListener, LocalStream};
use gpui::{App, Global};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::askpass::{Answer, PendingAsk, Question};
use crate::program::{Program, ProgramWindow, WindowLook};
use crate::session::{WakeListener, Waker};
use crate::settings_window::{self, Page};
use crate::toast::{self, Toast};

/// Fixed lowercase scheme for goatty links.
pub const SCHEME_PREFIX: &str = "goatty://";

/// Maximum accepted URL length in bytes (2 KiB).
pub const MAX_URL_LEN: usize = 2048;

/// Maximum IPC JSON request/reply line size in bytes.
const MAX_IPC_LINE: u64 = 16 * 1024;

/// The same for requests: `goatty -e` sends its caller's environment along.
const MAX_IPC_REQUEST: u64 = 1024 * 1024;

/// Read/write timeout on the local GUI-to-GUI socket.
const IPC_TIMEOUT: Duration = Duration::from_secs(2);

/// Longer timeout for `goatty run`, which waits for the daemon to spawn the session.
const RUN_IPC_TIMEOUT: Duration = Duration::from_secs(10);

/// Toast shown when a syntactically valid `goatty://` link targets an unknown
/// target, page, setting key, or plugin.
pub const UNKNOWN_TOAST: &str = "goatty doesn't know this link. Maybe it needs an update.";

const SOCKET_PREFIX: &str = "app-";
const SOCKET_SUFFIX: &str = ".sock";
const ACTIVE_FILE: &str = "app-active";

/// A settings page segment in a `goatty://settings/<page>` link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PageTarget {
    Known(Page),
    Unknown(String),
}

/// A parsed `goatty://` link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Link {
    /// `goatty://settings`, `goatty://settings/<page>`, or
    /// `goatty://settings/<page>?setting=<dotted.key>`.
    Settings { page: Option<PageTarget>, setting: Option<String> },
    /// `goatty://plugins`: Settings → Plugins → Browse.
    PluginsBrowse,
    /// `goatty://plugins/<id>[?version=<v>&registry=<name>]`: install review, or
    /// the plugin's detail page when already installed.
    Plugin { id: String, version: Option<String>, registry: Option<String> },
    /// A syntactically valid `goatty://` link whose target this build doesn't
    /// recognize (e.g. a link meant for a newer goatty).
    Unknown { target: String },
}

/// Why a string could not be parsed as a `goatty://` link.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LinkError(pub String);

impl fmt::Display for LinkError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for LinkError {}

fn err(msg: impl Into<String>) -> LinkError {
    LinkError(msg.into())
}

/// Parse a `goatty://` link strictly.
///
/// The scheme (`goatty://`) is fixed and lowercase. Targets, paths, and keys
/// are normalized to lowercase. Syntactically valid links with an unknown
/// target, page, key, or plugin parse into [`Link`] so the GUI can land on the
/// closest page with [`UNKNOWN_TOAST`]; malformed or junk input returns `Err`.
pub fn parse(raw: &str) -> Result<Link, LinkError> {
    if raw.is_empty() {
        return Err(err("empty link"));
    }
    if raw.len() > MAX_URL_LEN {
        return Err(err(format!("link is too long ({} bytes; max {MAX_URL_LEN})", raw.len())));
    }
    if raw.bytes().any(|b| b <= 0x20 || b == 0x7f) {
        return Err(err("link contains whitespace or control characters"));
    }
    let rest = raw.strip_prefix(SCHEME_PREFIX).ok_or_else(|| err("link must start with lowercase `goatty://`"))?;
    if rest.contains('#') {
        return Err(err("fragments (`#...`) aren't supported in goatty links"));
    }

    let (authority_and_path, query_str) = match rest.split_once('?') {
        Some((a, q)) => (a, Some(q)),
        None => (rest, None),
    };
    let (target_raw, path_raw) = match authority_and_path.split_once('/') {
        Some((t, p)) => (t, Some(p)),
        None => (authority_and_path, None),
    };

    if target_raw.is_empty() {
        return Err(err("missing target after `goatty://`"));
    }
    if target_raw.contains('@') || target_raw.contains(':') {
        return Err(err("userinfo and ports aren't allowed in goatty links"));
    }
    if !target_raw.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
        return Err(err(format!("invalid target {target_raw:?}")));
    }
    let target = target_raw.to_ascii_lowercase();

    let segments = parse_path(path_raw)?;
    let query = parse_query(query_str)?;

    match target.as_str() {
        "settings" => parse_settings(segments, query),
        "plugins" => parse_plugins(segments, query),
        _ => Ok(Link::Unknown { target }),
    }
}

fn parse_path(path_raw: Option<&str>) -> Result<Vec<String>, LinkError> {
    let Some(path) = path_raw else {
        return Ok(Vec::new());
    };
    let trimmed = path.strip_suffix('/').unwrap_or(path);
    if trimmed.is_empty() {
        return Ok(Vec::new());
    }
    let mut segments = Vec::new();
    for seg in trimmed.split('/') {
        if seg.is_empty() {
            return Err(err("empty path segment in link"));
        }
        let decoded = percent_decode(seg)?;
        if decoded.is_empty() || decoded == "." || decoded == ".." || decoded.contains(['/', '\\']) {
            return Err(err(format!("invalid path segment {seg:?}")));
        }
        segments.push(decoded);
    }
    Ok(segments)
}

fn parse_query(query_str: Option<&str>) -> Result<Vec<(String, String)>, LinkError> {
    let Some(q) = query_str else {
        return Ok(Vec::new());
    };
    if q.is_empty() {
        return Err(err("empty query string"));
    }
    let mut pairs: Vec<(String, String)> = Vec::new();
    for part in q.split('&') {
        let Some((k_raw, v_raw)) = part.split_once('=') else {
            return Err(err(format!("query parameter {part:?} is missing `=`")));
        };
        let key = percent_decode(k_raw)?.to_ascii_lowercase();
        let value = percent_decode(v_raw)?;
        if key.is_empty() {
            return Err(err("empty query parameter name"));
        }
        if value.is_empty() {
            return Err(err(format!("empty value for query parameter `{key}`")));
        }
        if pairs.iter().any(|(existing, _)| existing == &key) {
            return Err(err(format!("duplicate query parameter `{key}`")));
        }
        pairs.push((key, value));
    }
    Ok(pairs)
}

fn percent_decode(input: &str) -> Result<String, LinkError> {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return Err(err(format!("incomplete percent-encoding in {input:?}")));
            }
            let hi = hex_val(bytes[i + 1]).ok_or_else(|| err(format!("invalid percent-encoding in {input:?}")))?;
            let lo = hex_val(bytes[i + 2]).ok_or_else(|| err(format!("invalid percent-encoding in {input:?}")))?;
            let decoded = (hi << 4) | lo;
            if decoded < 0x20 || decoded == 0x7f {
                return Err(err("percent-encoded control character in link"));
            }
            out.push(decoded);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).map_err(|_| err("invalid UTF-8 in percent-encoded link"))
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn parse_settings(segments: Vec<String>, query: Vec<(String, String)>) -> Result<Link, LinkError> {
    if segments.len() > 1 {
        return Err(err("settings link accepts at most one page segment"));
    }
    let page = match segments.into_iter().next() {
        Some(seg) => {
            if !seg.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
                return Err(err(format!("invalid settings page name {seg:?}")));
            }
            Some(match Page::from_name(&seg) {
                Some(p) => PageTarget::Known(p),
                None => PageTarget::Unknown(seg.to_ascii_lowercase()),
            })
        }
        None => None,
    };

    let mut setting = None;
    for (k, v) in query {
        match k.as_str() {
            "setting" => {
                let norm = v.to_ascii_lowercase();
                if norm.starts_with('.')
                    || norm.ends_with('.')
                    || norm.contains("..")
                    || !norm.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
                {
                    return Err(err(format!("invalid setting key {v:?}")));
                }
                setting = Some(norm);
            }
            other => return Err(err(format!("unknown query parameter `{other}` for settings link"))),
        }
    }

    Ok(Link::Settings { page, setting })
}

fn parse_plugins(segments: Vec<String>, query: Vec<(String, String)>) -> Result<Link, LinkError> {
    if segments.len() > 1 {
        return Err(err("plugins link accepts at most one plugin id segment"));
    }
    let Some(id_raw) = segments.into_iter().next() else {
        if !query.is_empty() {
            return Err(err("query parameters on `goatty://plugins` require a plugin id"));
        }
        return Ok(Link::PluginsBrowse);
    };

    let id = id_raw.to_ascii_lowercase();
    if !id.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_')) {
        return Err(err(format!("invalid plugin id {id_raw:?}")));
    }

    let mut version = None;
    let mut registry = None;
    for (k, v) in query {
        match k.as_str() {
            "version" => {
                if !v.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'+' | b'_')) {
                    return Err(err(format!("invalid plugin version {v:?}")));
                }
                version = Some(v);
            }
            "registry" => {
                let norm = v.to_ascii_lowercase();
                if !norm.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.')) {
                    return Err(err(format!("invalid registry name {v:?}")));
                }
                registry = Some(norm);
            }
            other => return Err(err(format!("unknown query parameter `{other}` for plugins link"))),
        }
    }

    Ok(Link::Plugin { id, version, registry })
}

// ---- Inbox + UI waking ------------------------------------------------------

/// Thread-safe queue of incoming links, window-open requests, and `goatty run`
/// pane launches, waking the UI thread via [`Waker`].
pub struct LinkInbox {
    queue: Mutex<VecDeque<Link>>,
    windows: Mutex<VecDeque<WindowLaunch>>,
    panes: Mutex<VecDeque<PendingPaneLaunch>>,
    programs: Mutex<VecDeque<(ProgramWindow, WindowLook)>>,
    asks: Mutex<VecDeque<PendingAsk>>,
    standby_exit: AtomicBool,
    waker: Waker,
}

impl LinkInbox {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            queue: Mutex::new(VecDeque::new()),
            windows: Mutex::new(VecDeque::new()),
            panes: Mutex::new(VecDeque::new()),
            programs: Mutex::new(VecDeque::new()),
            asks: Mutex::new(VecDeque::new()),
            standby_exit: AtomicBool::new(false),
            waker: Waker::default(),
        })
    }

    /// Push a link from any thread (the socket listener or macOS `on_open_urls`)
    /// and wake the UI thread.
    pub fn push(&self, link: Link) {
        self.queue.lock().push_back(link);
        self.waker.wake();
    }

    /// Push a new-window handoff request from another `goatty` invocation.
    pub fn push_window(&self, req: WindowLaunch) {
        self.windows.lock().push_back(req);
        self.waker.wake();
    }

    /// Push a `goatty run` pane launch request and wake the UI thread.
    pub fn push_pane(&self, req: PendingPaneLaunch) {
        self.panes.lock().push_back(req);
        self.waker.wake();
    }

    /// Push a program `goatty -e` started, for a window of its own.
    pub fn push_program(&self, program: ProgramWindow, look: WindowLook) {
        self.programs.lock().push_back((program, look));
        self.waker.wake();
    }

    /// Take every program waiting for its window in arrival order.
    pub fn drain_programs(&self) -> Vec<(ProgramWindow, WindowLook)> {
        self.programs.lock().drain(..).collect()
    }

    /// Push a question from ssh (goatty's askpass program) and wake the UI thread.
    pub fn push_ask(&self, ask: PendingAsk) {
        self.asks.lock().push_back(ask);
        self.waker.wake();
    }

    /// Take every queued ssh question in arrival order.
    pub fn drain_asks(&self) -> Vec<PendingAsk> {
        self.asks.lock().drain(..).collect()
    }

    /// Ask a zero-window standby GUI process to exit cleanly (for example,
    /// because a newer/different `goatty` binary was launched in the same env).
    pub fn request_standby_exit(&self) {
        self.standby_exit.store(true, Ordering::Release);
        self.waker.wake();
    }

    /// Whether a standby exit was requested since the last check.
    pub fn take_standby_exit(&self) -> bool {
        self.standby_exit.swap(false, Ordering::AcqRel)
    }

    /// Take every queued link in arrival order.
    pub fn drain(&self) -> Vec<Link> {
        self.queue.lock().drain(..).collect()
    }

    /// Take every queued window-open request in arrival order.
    pub fn drain_windows(&self) -> Vec<WindowLaunch> {
        self.windows.lock().drain(..).collect()
    }

    /// Take every queued `goatty run` pane launch in arrival order.
    pub fn drain_panes(&self) -> Vec<PendingPaneLaunch> {
        self.panes.lock().drain(..).collect()
    }

    /// Subscribe the UI thread to wake-ups when links arrive.
    pub(crate) fn subscribe(&self) -> (Arc<WakeListener>, flume::Receiver<()>) {
        self.waker.subscribe()
    }
}

// ---- Wire protocol ----------------------------------------------------------

/// Environment identity that must match for GUI-to-GUI window handoff, so
/// sandboxed instances, separate displays, or different builds never cross-talk.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct AppIdentity {
    pub socket: String,
    pub config: Option<String>,
    pub wayland_display: Option<String>,
    pub display: Option<String>,
    /// Fingerprint of the `goatty` executable so an updated build replaces an
    /// idle standby process instead of handing off to an older binary.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exe_stamp: Option<String>,
}

fn current_exe_stamp() -> Option<String> {
    let exe = std::env::current_exe().ok()?;
    let meta = std::fs::metadata(&exe).ok()?;
    let mtime = meta.modified().ok().and_then(|t| t.duration_since(SystemTime::UNIX_EPOCH).ok());
    let (secs, nanos) = mtime.map(|d| (d.as_secs(), d.subsec_nanos())).unwrap_or((0, 0));
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        Some(format!("{}:{}:{}:{}:{}.{}", exe.display(), meta.dev(), meta.ino(), meta.len(), secs, nanos))
    }
    #[cfg(not(unix))]
    {
        Some(format!("{}:{}:{}.{}", exe.display(), meta.len(), secs, nanos))
    }
}

impl AppIdentity {
    pub fn current() -> Self {
        Self {
            socket: goatty_proto::socket_path().to_string_lossy().into_owned(),
            config: goatty_config::client_file().map(|p| p.to_string_lossy().into_owned()),
            wayland_display: std::env::var("WAYLAND_DISPLAY").ok().filter(|s| !s.is_empty()),
            display: std::env::var("DISPLAY").ok().filter(|s| !s.is_empty()),
            exe_stamp: current_exe_stamp(),
        }
    }

    /// Same environment (socket, config, display), ignoring `exe_stamp`.
    fn same_env(&self, other: &Self) -> bool {
        self.socket == other.socket
            && self.config == other.config
            && self.wayland_display == other.wayland_display
            && self.display == other.display
    }
}

/// Serializable attach mode for single-instance window handoff.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaunchMode {
    /// Plain `goatty` invocation (no `--new`/`--attach`): the receiving GUI
    /// applies its loaded `workspace.on_launch` setting (and reopens standby
    /// window records when no windows are currently open).
    Default,
    Join,
    New,
    Attach {
        id: u64,
    },
}

/// Serializable endpoint for single-instance window handoff (`--via` is
/// intentionally excluded so IPC never spawns arbitrary commands).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum LaunchEndpoint {
    Local,
    Ssh {
        host: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_daemon: Option<String>,
        #[serde(default)]
        plain: bool,
    },
    Tailnet {
        dns: String,
        name: String,
    },
    Wsl {
        distro: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        remote_daemon: Option<String>,
    },
}

/// Request from a newly launched `goatty` CLI to open a window inside an
/// already-running `goatty` GUI process (skipping cold GPU/font initialization).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WindowLaunch {
    pub mode: LaunchMode,
    pub endpoint: LaunchEndpoint,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings: Option<String>,
    /// Where a shell started for it opens (`ConnectPlan::cwd`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default)]
    pub look: WindowLook,
}

impl WindowLaunch {
    /// Convert a CLI endpoint + mode into a handoff request (`None` for
    /// endpoints that must run in their own process, such as `--via`).
    #[cfg_attr(not(test), allow(dead_code))]
    pub fn from_cli(
        endpoint: &goatty_client::Endpoint,
        mode: crate::session::AttachMode,
        plain: bool,
        settings: Option<String>,
    ) -> Option<Self> {
        let mode = match mode {
            crate::session::AttachMode::Join(None) => LaunchMode::Join,
            crate::session::AttachMode::New => LaunchMode::New,
            crate::session::AttachMode::Id(id) => LaunchMode::Attach { id },
            _ => return None,
        };
        Self::with_endpoint(endpoint, mode, plain, settings)
    }

    /// Fast-path CLI conversion that avoids loading `settings.json` before
    /// handing off to an already-running GUI process (which already has
    /// `AppSettings` loaded in memory).
    /// `cwd`: [`crate::cli::Cli::start_dir`].
    pub fn from_cli_fast(cli: &crate::cli::Cli, endpoint: &goatty_client::Endpoint, cwd: Option<String>) -> Option<Self> {
        let mode = if let Some(id) = cli.attach {
            LaunchMode::Attach { id }
        } else if cli.new || cli.working_directory.is_some() {
            LaunchMode::New
        } else {
            LaunchMode::Default
        };
        let req = Self::with_endpoint(endpoint, mode, cli.plain, cli.settings.clone())?;
        Some(Self { cwd, look: WindowLook::from_cli(cli), ..req })
    }

    fn with_endpoint(endpoint: &goatty_client::Endpoint, mode: LaunchMode, plain: bool, settings: Option<String>) -> Option<Self> {
        let endpoint = match endpoint {
            goatty_client::Endpoint::Local => LaunchEndpoint::Local,
            goatty_client::Endpoint::Ssh(t) => LaunchEndpoint::Ssh { host: t.host.clone(), remote_daemon: t.remote_daemon.clone(), plain },
            goatty_client::Endpoint::Tailnet(t) => LaunchEndpoint::Tailnet { dns: t.dns.clone(), name: t.name.clone() },
            goatty_client::Endpoint::Wsl(t) => LaunchEndpoint::Wsl { distro: t.host.clone(), remote_daemon: t.remote_daemon.clone() },
            goatty_client::Endpoint::Command { .. } => return None,
        };
        Some(Self { mode, endpoint, settings, cwd: None, look: WindowLook::default() })
    }

    /// Turn this request into a [`crate::connect::ConnectPlan`] + initial links
    /// inside the receiving GUI process, resolving `LaunchMode::Default` and
    /// `ssh.plain` against the already-loaded client settings.
    pub fn into_plan_with(self, client: &goatty_config::ClientSettings) -> (crate::connect::ConnectPlan, Vec<Link>) {
        let mode = match self.mode {
            LaunchMode::Default => {
                if client.workspace.on_launch == goatty_config::OnLaunch::New {
                    crate::session::AttachMode::New
                } else {
                    crate::session::AttachMode::Join(None)
                }
            }
            LaunchMode::Join => crate::session::AttachMode::Join(None),
            LaunchMode::New => crate::session::AttachMode::New,
            LaunchMode::Attach { id } => crate::session::AttachMode::Id(id),
        };
        let (endpoint, plain) = match self.endpoint {
            LaunchEndpoint::Local => (goatty_client::Endpoint::Local, false),
            LaunchEndpoint::Ssh { host, remote_daemon, plain } => {
                let effective_plain = plain || client.ssh.plain(&host);
                let mut target = goatty_client::SshTarget::new(&host);
                target.remote_daemon = remote_daemon;
                target.askpass = std::env::current_exe().ok();
                (goatty_client::Endpoint::Ssh(target), effective_plain)
            }
            LaunchEndpoint::Tailnet { dns, name } => (
                goatty_client::Endpoint::Tailnet(goatty_client::TailnetTarget {
                    dns,
                    name,
                    paths: crate::tailnet::paths(),
                    tailscale: goatty_net::tailscale::Tailscale::system(),
                    embedded: None,
                }),
                false,
            ),
            LaunchEndpoint::Wsl { distro, remote_daemon } => (goatty_client::Endpoint::wsl(&distro, remote_daemon.as_deref()), false),
        };
        let mut initial_links = Vec::new();
        if let Some(page) = self.settings {
            initial_links.push(Link::Settings { page: settings_window::Page::from_name(&page).map(PageTarget::Known), setting: None });
        }
        (
            crate::connect::ConnectPlan {
                endpoint,
                mode,
                initial_links: Vec::new(),
                plain,
                conn: None,
                join: None,
                active_tab: None,
                run: None,
                cwd: self.cwd,
            },
            initial_links,
        )
    }
}

/// Where `goatty run` places the newly opened pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PanePlacement {
    Tab,
    SplitRight,
    SplitDown,
    SplitLeft,
    SplitUp,
    Floating,
}

/// Request from `goatty run` to open a tab, split, or floating pane in a
/// running GUI window. Delivered only over the owner-verified local app socket
/// (never via `goatty://` URLs).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PaneLaunch {
    pub placement: PanePlacement,
    /// Command argv to run directly, or empty for an interactive shell.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub argv: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub title: Option<String>,
    #[serde(default)]
    pub keep_open: bool,
    #[serde(default)]
    pub no_focus: bool,
    /// Daemon session id of the pane that invoked `goatty run`, if any.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub source_session: Option<u64>,
}

/// A queued `goatty run` request paired with the one-shot channel back to the
/// waiting IPC client thread.
pub struct PendingPaneLaunch {
    pub req: PaneLaunch,
    pub reply: mpsc::SyncSender<Result<Option<u64>, String>>,
}

/// Request from `goatty -e` to run its program in a window of a running
/// goatty. Delivered only over the owner-verified local app socket (never via
/// `goatty://` URLs), like [`PaneLaunch`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ProgramLaunch {
    pub program: Program,
    pub look: WindowLook,
}

#[derive(Debug, Serialize, Deserialize)]
#[serde(untagged)]
enum IpcRequest {
    /// Answered with an [`OpenReply`] once the program runs, and with an
    /// [`ExitReply`] once it's over.
    RunProgram {
        run_program: ProgramLaunch,
        identity: AppIdentity,
    },
    OpenWindow {
        open_window: WindowLaunch,
        identity: AppIdentity,
    },
    RunPane {
        run_pane: PaneLaunch,
        identity: AppIdentity,
    },
    Open {
        open: String,
    },
    /// A question from ssh, from the askpass program of an ssh this process started.
    Ask {
        ask: Question,
    },
}

/// The reply to [`IpcRequest::Ask`]: `ok` false when this process couldn't
/// show the question (the askpass program shows it itself).
#[derive(Debug, Serialize, Deserialize)]
struct AskReply {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    answer: Option<Answer>,
}

#[derive(Debug, Serialize, Deserialize)]
struct OpenReply {
    ok: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    error: Option<String>,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    mismatch: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    session_id: Option<u64>,
}

/// The second reply to [`IpcRequest::RunProgram`].
#[derive(Debug, Serialize, Deserialize)]
struct ExitReply {
    exit: i32,
}

// ---- Socket paths & `app-active` --------------------------------------------

pub fn socket_path_in(dir: &Path, pid: u32) -> PathBuf {
    dir.join(format!("{SOCKET_PREFIX}{pid}{SOCKET_SUFFIX}"))
}

pub fn active_path_in(dir: &Path) -> PathBuf {
    dir.join(ACTIVE_FILE)
}

fn parse_socket_pid(name: &str) -> Option<u32> {
    let mid = name.strip_prefix(SOCKET_PREFIX)?.strip_suffix(SOCKET_SUFFIX)?;
    if mid.is_empty() || !mid.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    mid.parse().ok()
}

fn ensure_runtime_dir(dir: &Path) -> io::Result<()> {
    std::fs::create_dir_all(dir)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(dir, std::fs::Permissions::from_mode(0o700))?;
    }
    Ok(())
}

/// Atomically write `pid` to `<dir>/app-active`.
pub fn write_active_in(dir: &Path, pid: u32) -> io::Result<()> {
    ensure_runtime_dir(dir)?;
    let target = active_path_in(dir);
    let tmp = dir.join(format!("{ACTIVE_FILE}.{pid}.tmp"));
    {
        let mut f = std::fs::File::create(&tmp)?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
        }
        writeln!(f, "{pid}")?;
        f.flush()?;
    }
    std::fs::rename(&tmp, &target)?;
    Ok(())
}

fn read_active_in(dir: &Path) -> Option<u32> {
    std::fs::read_to_string(active_path_in(dir)).ok()?.trim().parse().ok()
}

fn remove_active_if_pid(dir: &Path, pid: u32) {
    if read_active_in(dir) == Some(pid) {
        let _ = std::fs::remove_file(active_path_in(dir));
    }
}

// ---- Off-UI active-PID writer -----------------------------------------------

/// Global handle for updating `app-active` off the UI thread whenever a window
/// gains focus.
struct ActiveWriter {
    tx: mpsc::Sender<()>,
}

impl Global for ActiveWriter {}

/// Start the background `app-active` writer and record this process as active.
pub fn init_active_writer(cx: &mut App) {
    let dir = goatty_proto::runtime_dir();
    let pid = std::process::id();
    let (tx, rx) = mpsc::channel::<()>();
    let _ = std::thread::Builder::new().name("app-active".into()).spawn(move || {
        while rx.recv().is_ok() {
            // Coalesce bursts of focus events into one write.
            while rx.try_recv().is_ok() {}
            if let Err(e) = write_active_in(&dir, pid) {
                log::debug!("writing app-active: {e}");
            }
        }
    });
    let _ = tx.send(());
    cx.set_global(ActiveWriter { tx });
}

/// Record this process as the most recently focused goatty GUI, off the UI thread.
pub fn mark_active(cx: &App) {
    if let Some(w) = cx.try_global::<ActiveWriter>() {
        let _ = w.tx.send(());
    }
}

// ---- Per-process app socket listener ----------------------------------------

/// Listening end of `<runtime_dir>/app-<pid>.sock`. Dropping stops the
/// listener thread and removes the socket file.
pub struct AppListener {
    dir: PathBuf,
    pid: u32,
    path: PathBuf,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl AppListener {
    /// Bind the app socket for this process in `goatty_proto::runtime_dir()`.
    /// `takes_windows`: open windows for other goatty invocations
    /// ([`Server::takes_windows`]).
    pub fn bind(inbox: Arc<LinkInbox>, takes_windows: bool) -> Result<Self> {
        let server = Server { identity: AppIdentity::current(), takes_windows };
        Self::bind_server(&goatty_proto::runtime_dir(), std::process::id(), inbox, server)
    }

    /// Bind an app socket for `pid` inside `dir` (sandboxable for tests).
    #[cfg(test)]
    pub fn bind_in(dir: &Path, pid: u32, inbox: Arc<LinkInbox>) -> Result<Self> {
        Self::bind_in_with_identity(dir, pid, inbox, AppIdentity::current())
    }

    /// Bind an app socket with an explicit [`AppIdentity`] (tests).
    #[cfg(test)]
    pub fn bind_in_with_identity(dir: &Path, pid: u32, inbox: Arc<LinkInbox>, identity: AppIdentity) -> Result<Self> {
        Self::bind_server(dir, pid, inbox, Server { identity, takes_windows: true })
    }

    fn bind_server(dir: &Path, pid: u32, inbox: Arc<LinkInbox>, server: Server) -> Result<Self> {
        ensure_runtime_dir(dir).with_context(|| format!("create {}", dir.display()))?;
        let path = socket_path_in(dir, pid);
        #[cfg(unix)]
        {
            if path.exists() {
                if LocalStream::connect(&path).is_ok() {
                    bail!("app socket {} is already active", path.display());
                }
                let _ = std::fs::remove_file(&path);
            }
        }
        let listener = LocalListener::bind(&path).with_context(|| format!("bind {}", path.display()))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))
                .with_context(|| format!("chmod 0600 {}", path.display()))?;
        }
        #[cfg(windows)]
        {
            // On Windows `LocalListener` uses a Named Pipe derived from `path`
            // and doesn't create a file in `dir`. Keep a zero-byte marker file
            // so `send_to_running` can enumerate live instances identically.
            let _ = std::fs::File::create(&path);
        }

        let stop = Arc::new(AtomicBool::new(false));
        let stop_loop = stop.clone();
        let thread = std::thread::Builder::new()
            .name(format!("link-listener-{pid}"))
            .spawn(move || accept_loop(listener, inbox, server, stop_loop))
            .context("spawn link-listener thread")?;

        Ok(Self { dir: dir.to_path_buf(), pid, path, stop, thread: Some(thread) })
    }
}

impl Drop for AppListener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        // Unblock `accept()` cleanly on both Unix sockets and Windows Named Pipes.
        let _ = LocalStream::connect(&self.path);
        if let Some(handle) = self.thread.take() {
            let _ = handle.join();
        }
        let _ = std::fs::remove_file(&self.path);
        remove_active_if_pid(&self.dir, self.pid);
    }
}

fn accept_loop(listener: LocalListener, inbox: Arc<LinkInbox>, server: Server, stop: Arc<AtomicBool>) {
    for stream in listener.incoming() {
        if stop.load(Ordering::Acquire) {
            break;
        }
        let stream = match stream {
            Ok(s) => s,
            Err(e) => {
                if stop.load(Ordering::Acquire) {
                    break;
                }
                log::debug!("app socket accept: {e}");
                continue;
            }
        };
        if let Err(e) = handle_client(stream, &inbox, &server) {
            log::debug!("app socket request failed: {e:#}");
        }
    }
}

/// The process behind an app socket, for deciding what it takes.
struct Server {
    identity: AppIdentity,
    /// Opens windows for other goatty invocations. Not a process that's
    /// there for one program or has settings of its own (`goatty -e`, `-o`).
    takes_windows: bool,
}

impl Server {
    /// Whether a window wanted by `caller` opens here; `false` sends the
    /// caller on to the next goatty, or to a process of its own.
    fn takes_window_of(&self, caller: &AppIdentity, inbox: &LinkInbox) -> bool {
        if !self.takes_windows {
            return false;
        }
        // Same environment but a different/updated binary: if this process is
        // sitting idle in zero-window standby, let it exit cleanly so the new
        // binary takes over.
        if caller.same_env(&self.identity) && caller.exe_stamp != self.identity.exe_stamp {
            inbox.request_standby_exit();
        }
        *caller == self.identity
    }
}

fn mismatch() -> OpenReply {
    OpenReply { ok: false, error: Some("environment mismatch".into()), mismatch: true, session_id: None }
}

fn send_line(stream: &mut LocalStream, reply: &impl Serialize) -> Result<()> {
    let mut encoded = serde_json::to_string(reply)?;
    encoded.push('\n');
    stream.write_all(encoded.as_bytes())?;
    stream.flush()?;
    Ok(())
}

/// Start the program of a `goatty -e` for a window here, and tell the caller
/// how that went and, when it's over, its exit status.
fn serve_program(mut stream: LocalStream, req: ProgramLaunch, inbox: &LinkInbox) -> Result<()> {
    let (done, over) = mpsc::sync_channel(1);
    match req.program.start(done) {
        Ok(window) => inbox.push_program(window, req.look),
        Err(e) => {
            return send_line(&mut stream, &OpenReply { ok: false, error: Some(format!("{e:#}")), mismatch: false, session_id: None });
        }
    }
    send_line(&mut stream, &OpenReply { ok: true, error: None, mismatch: false, session_id: None })?;
    let exit = over.recv().unwrap_or(0);
    send_line(&mut stream, &ExitReply { exit })
}

fn handle_client(mut stream: LocalStream, inbox: &Arc<LinkInbox>, server: &Server) -> Result<()> {
    let _ = stream.set_read_timeout(Some(IPC_TIMEOUT));
    let _ = stream.set_write_timeout(Some(IPC_TIMEOUT));
    let mut line = String::new();
    let n = BufReader::new((&mut stream).take(MAX_IPC_REQUEST)).read_line(&mut line)?;
    if n == 0 {
        return Ok(());
    }
    let reply = match serde_json::from_str::<IpcRequest>(line.trim_end_matches(['\r', '\n'])) {
        Ok(IpcRequest::Ask { ask }) => {
            // The answer takes as long as the user does: off the accept loop.
            let inbox = inbox.clone();
            std::thread::Builder::new()
                .name("askpass".into())
                .spawn(move || {
                    if let Err(e) = serve_ask(stream, ask, &inbox) {
                        log::debug!("ssh question: {e:#}");
                    }
                })
                .context("spawn askpass thread")?;
            return Ok(());
        }
        Ok(IpcRequest::Open { open }) => match parse(&open) {
            Ok(link) => {
                inbox.push(link);
                OpenReply { ok: true, error: None, mismatch: false, session_id: None }
            }
            Err(e) => OpenReply { ok: false, error: Some(e.to_string()), mismatch: false, session_id: None },
        },
        Ok(IpcRequest::OpenWindow { open_window, identity }) => {
            if server.takes_window_of(&identity, inbox) {
                inbox.push_window(open_window);
                OpenReply { ok: true, error: None, mismatch: false, session_id: None }
            } else {
                mismatch()
            }
        }
        Ok(IpcRequest::RunProgram { run_program, identity }) => {
            if server.takes_window_of(&identity, inbox) {
                // For as long as the program runs: off the accept loop.
                let inbox = inbox.clone();
                std::thread::Builder::new()
                    .name("program".into())
                    .spawn(move || {
                        if let Err(e) = serve_program(stream, run_program, &inbox) {
                            log::debug!("goatty -e: {e:#}");
                        }
                    })
                    .context("spawn program thread")?;
                return Ok(());
            }
            mismatch()
        }
        Ok(IpcRequest::RunPane { run_pane, identity }) => {
            if identity.same_env(&server.identity) {
                let (tx, rx) = mpsc::sync_channel(1);
                inbox.push_pane(PendingPaneLaunch { req: run_pane, reply: tx });
                let _ = stream.set_write_timeout(Some(RUN_IPC_TIMEOUT));
                match rx.recv_timeout(RUN_IPC_TIMEOUT) {
                    Ok(Ok(session_id)) => OpenReply { ok: true, error: None, mismatch: false, session_id },
                    Ok(Err(msg)) => OpenReply { ok: false, error: Some(msg), mismatch: false, session_id: None },
                    Err(_) => OpenReply {
                        ok: false,
                        error: Some("timed out waiting for goatty to start the pane".into()),
                        mismatch: false,
                        session_id: None,
                    },
                }
            } else {
                mismatch()
            }
        }
        Err(e) => OpenReply { ok: false, error: Some(format!("invalid request: {e}")), mismatch: false, session_id: None },
    };
    send_line(&mut stream, &reply)
}

/// Show `ask` in a window of this process and send back the answer, or
/// `ok: false` when no window took it.
fn serve_ask(mut stream: LocalStream, ask: Question, inbox: &LinkInbox) -> Result<()> {
    let (tx, rx) = mpsc::sync_channel(1);
    let gone = Arc::new(AtomicBool::new(false));
    // The askpass program sends nothing more: its end of the socket closing
    // means ssh ended it (gave up, or the connect was cancelled), and the
    // dialog closes. Not on Windows, where a blocking read on the pipe
    // would hold up the reply.
    #[cfg(unix)]
    if let Ok(mut watch) = stream.try_clone() {
        let gone = gone.clone();
        let _ = watch.set_read_timeout(None);
        let _ = std::thread::Builder::new().name("askpass-watch".into()).spawn(move || {
            let mut b = [0u8; 64];
            while matches!(watch.read(&mut b), Ok(n) if n > 0) {}
            gone.store(true, Ordering::Release);
        });
    }
    inbox.push_ask(PendingAsk { question: ask, reply: tx, gone });
    let reply = match rx.recv() {
        Ok(answer) => AskReply { ok: true, answer: Some(answer) },
        Err(_) => AskReply { ok: false, answer: None },
    };
    let mut encoded = serde_json::to_string(&reply)?;
    encoded.push('\n');
    stream.write_all(encoded.as_bytes())?;
    stream.flush()?;
    Ok(())
}

/// From goatty's askpass program: show `q` in a window of the goatty
/// process `pid` (the one that started ssh) and wait for the answer. `None`
/// when that process can't show it: gone, no terminal window, or a build
/// that doesn't take questions.
pub fn ask_running(pid: u32, q: &Question) -> Option<Answer> {
    ask_running_in(&goatty_proto::runtime_dir(), pid, q)
}

/// [`ask_running`] scoped to `dir` (for sandboxed tests).
pub fn ask_running_in(dir: &Path, pid: u32, q: &Question) -> Option<Answer> {
    let path = socket_path_in(dir, pid);
    let mut stream = LocalStream::connect(&path).ok()?;
    // Only the process ssh named, never whoever took over its socket path.
    if stream.peer_owner_pid(&path).ok()? != pid {
        return None;
    }
    let _ = stream.set_write_timeout(Some(IPC_TIMEOUT));
    let mut payload = serde_json::to_string(&IpcRequest::Ask { ask: q.clone() }).ok()?;
    payload.push('\n');
    stream.write_all(payload.as_bytes()).and_then(|()| stream.flush()).ok()?;
    // As long as the user takes; ssh ends this process if it gives up.
    let _ = stream.set_read_timeout(None);
    let mut line = String::new();
    BufReader::new((&mut stream).take(MAX_IPC_LINE)).read_line(&mut line).ok()?;
    match serde_json::from_str::<AskReply>(line.trim_end_matches(['\r', '\n'])) {
        Ok(AskReply { ok: true, answer }) => answer,
        _ => None,
    }
}

// ---- Sending a link or window request to a running GUI process --------------

/// Outcome of trying to hand a URL or window request to a running goatty GUI.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SendOutcome {
    /// Delivered to a running GUI process.
    Delivered,
    /// No matching running GUI process was reachable.
    NoRunningApp,
}

/// Try to send `url` to the most recently focused running goatty GUI process
/// (or any other live one), cleaning up stale sockets along the way.
pub fn send_to_running(url: &str) -> Result<SendOutcome> {
    send_to_running_in(&goatty_proto::runtime_dir(), url, std::process::id())
}

/// [`send_to_running`] scoped to `dir` (for sandboxed tests). `self_pid` is
/// skipped so a process never sends to itself.
pub fn send_to_running_in(dir: &Path, url: &str, self_pid: u32) -> Result<SendOutcome> {
    parse(url)?;
    send_request_in(dir, &IpcRequest::Open { open: url.to_owned() }, self_pid, IPC_TIMEOUT).map(outcome)
}

/// Try to ask an already-running goatty GUI process in the same environment
/// to open a new terminal window, avoiding a cold GPU/font startup.
pub fn send_open_window(req: WindowLaunch) -> SendOutcome {
    match send_open_window_in(&goatty_proto::runtime_dir(), req, AppIdentity::current(), std::process::id()) {
        Ok(outcome) => outcome,
        Err(e) => {
            log::debug!("window handoff declined: {e:#}");
            SendOutcome::NoRunningApp
        }
    }
}

/// [`send_open_window`] scoped to `dir` and `identity` (for sandboxed tests).
pub fn send_open_window_in(dir: &Path, req: WindowLaunch, identity: AppIdentity, self_pid: u32) -> Result<SendOutcome> {
    send_request_in(dir, &IpcRequest::OpenWindow { open_window: req, identity }, self_pid, IPC_TIMEOUT).map(outcome)
}

fn outcome(delivered: Option<Delivered>) -> SendOutcome {
    if delivered.is_some() { SendOutcome::Delivered } else { SendOutcome::NoRunningApp }
}

/// The program of a `goatty -e`, running in a window of another goatty.
pub struct RemoteProgram(BufReader<io::Take<LocalStream>>);

impl RemoteProgram {
    /// Wait until it's over; its exit status. 0 when that goatty went away.
    pub fn wait(mut self) -> i32 {
        let _ = self.0.get_ref().get_ref().set_read_timeout(None);
        let mut line = String::new();
        let _ = self.0.read_line(&mut line);
        serde_json::from_str::<ExitReply>(line.trim_end()).map_or(0, |r| r.exit)
    }
}

/// Ask a running goatty in the same environment to run `req` in a window of
/// its own. `None` without one; an error when the program can't be started.
pub fn send_program(req: ProgramLaunch) -> Result<Option<RemoteProgram>> {
    send_program_in(&goatty_proto::runtime_dir(), req, AppIdentity::current(), std::process::id())
}

/// [`send_program`] scoped to `dir` and `identity` (for sandboxed tests).
pub fn send_program_in(dir: &Path, req: ProgramLaunch, identity: AppIdentity, self_pid: u32) -> Result<Option<RemoteProgram>> {
    let req = IpcRequest::RunProgram { run_program: req, identity };
    if serde_json::to_string(&req)?.len() as u64 >= MAX_IPC_REQUEST {
        // More arguments or environment than the socket takes: a process of its own.
        return Ok(None);
    }
    Ok(send_request_in(dir, &req, self_pid, RUN_IPC_TIMEOUT)?.map(|d| RemoteProgram(d.reader)))
}

/// Ask a running goatty GUI process in the same environment to open a tab,
/// split, or floating pane running `req`. Returns the new daemon session id
/// when available.
pub fn send_run_pane(req: PaneLaunch) -> Result<Option<u64>> {
    send_run_pane_in(&goatty_proto::runtime_dir(), req, AppIdentity::current(), std::process::id())
}

/// [`send_run_pane`] scoped to `dir` and `identity` (for sandboxed tests).
pub fn send_run_pane_in(dir: &Path, req: PaneLaunch, identity: AppIdentity, self_pid: u32) -> Result<Option<u64>> {
    let delivered = send_request_in(dir, &IpcRequest::RunPane { run_pane: req, identity }, self_pid, RUN_IPC_TIMEOUT)?;
    match delivered {
        Some(d) => Ok(d.session_id),
        None => bail!("no running goatty window found in this environment; open goatty first"),
    }
}

/// A request a goatty took, and the connection for what it says later.
struct Delivered {
    session_id: Option<u64>,
    reader: BufReader<io::Take<LocalStream>>,
}

fn send_request_in(dir: &Path, req: &IpcRequest, self_pid: u32, timeout: Duration) -> Result<Option<Delivered>> {
    if !dir.exists() {
        return Ok(None);
    }
    // Without an answer the program may run all the same: asking the next
    // goatty would run it twice.
    let once = matches!(req, IpcRequest::RunProgram { .. });
    let mut payload = serde_json::to_string(req)?;
    payload.push('\n');

    let active_pid = read_active_in(dir).filter(|&p| p != self_pid);
    let mut active_missing = false;

    // Fast path: try `app-active` directly before scanning the runtime dir.
    if let Some(pid) = active_pid {
        let p = socket_path_in(dir, pid);
        if p.exists() {
            match send_one(&p, payload.as_bytes(), timeout, once) {
                SendAttempt::Delivered(d) => return Ok(Some(d)),
                SendAttempt::Rejected(msg) => bail!("{msg}"),
                SendAttempt::Stale => {
                    let _ = std::fs::remove_file(&p);
                    remove_active_if_pid(dir, pid);
                }
                SendAttempt::Unreachable(e) => {
                    log::debug!("skipping {}: {e}", p.display());
                }
            }
        } else {
            active_missing = true;
        }
    }

    let mut others: Vec<(SystemTime, u32, PathBuf)> = Vec::new();
    if let Ok(entries) = std::fs::read_dir(dir) {
        for entry in entries.flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_owned) else { continue };
            let Some(pid) = parse_socket_pid(&name) else { continue };
            if pid == self_pid || Some(pid) == active_pid {
                continue;
            }
            let path = entry.path();
            let mtime = entry.metadata().and_then(|m| m.modified()).unwrap_or(SystemTime::UNIX_EPOCH);
            others.push((mtime, pid, path));
        }
    }
    others.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| b.1.cmp(&a.1)));

    for (_, _pid, path) in others {
        match send_one(&path, payload.as_bytes(), timeout, once) {
            SendAttempt::Delivered(d) => return Ok(Some(d)),
            SendAttempt::Rejected(msg) => bail!("{msg}"),
            SendAttempt::Stale => {
                let _ = std::fs::remove_file(&path);
            }
            SendAttempt::Unreachable(e) => {
                log::debug!("skipping {}: {e}", path.display());
            }
        }
    }

    if active_missing && let Some(pid) = active_pid {
        remove_active_if_pid(dir, pid);
    }

    Ok(None)
}

enum SendAttempt {
    Delivered(Delivered),
    Rejected(String),
    Stale,
    Unreachable(anyhow::Error),
}

fn is_stale_connect_error(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::ConnectionRefused | io::ErrorKind::NotFound | io::ErrorKind::ConnectionReset | io::ErrorKind::InvalidInput
    )
}

fn send_one(path: &Path, payload: &[u8], timeout: Duration, once: bool) -> SendAttempt {
    let mut stream = match LocalStream::connect(path) {
        Ok(s) => s,
        Err(e) if is_stale_connect_error(&e) => return SendAttempt::Stale,
        Err(e) => return SendAttempt::Unreachable(e.into()),
    };
    let target_pid = match stream.peer_owner_pid(path) {
        Ok(pid) => pid,
        Err(e) => {
            // macOS: LOCAL_PEERPID fails with ENOTCONN when the listener went
            // away between our connect and the check, so the socket is stale.
            if e.downcast_ref::<io::Error>().is_some_and(|e| e.kind() == io::ErrorKind::NotConnected) {
                return SendAttempt::Stale;
            }
            return SendAttempt::Unreachable(e);
        }
    };
    #[cfg(windows)]
    {
        // Grant the existing/standby GUI process permission to bring its newly
        // opened window to the foreground (Windows foreground lock timeout).
        // SAFETY: `AllowSetForegroundWindow` accepts any PID and safely returns
        // FALSE if the caller is not allowed to transfer foreground focus.
        unsafe {
            windows_sys::Win32::UI::WindowsAndMessaging::AllowSetForegroundWindow(target_pid);
        }
    }
    #[cfg(not(windows))]
    let _ = target_pid;
    let _ = stream.set_read_timeout(Some(timeout));
    let _ = stream.set_write_timeout(Some(timeout));

    if let Err(e) = stream.write_all(payload).and_then(|()| stream.flush()) {
        return SendAttempt::Unreachable(e.into());
    }

    let mut line = String::new();
    let mut reader = BufReader::new(stream.take(MAX_IPC_LINE));
    match reader.read_line(&mut line) {
        Err(e) if once => SendAttempt::Rejected(format!("the running goatty didn't answer: {e}")),
        Ok(0) => SendAttempt::Unreachable(anyhow::anyhow!("running goatty closed the connection without replying")),
        Ok(_) => match serde_json::from_str::<OpenReply>(line.trim_end_matches(['\r', '\n'])) {
            Ok(reply) if reply.ok => SendAttempt::Delivered(Delivered { session_id: reply.session_id, reader }),
            Ok(reply) if reply.mismatch => {
                SendAttempt::Unreachable(anyhow::anyhow!("{}", reply.error.unwrap_or_else(|| "environment mismatch".into())))
            }
            Ok(reply) => SendAttempt::Rejected(reply.error.unwrap_or_else(|| "link rejected".into())),
            Err(e) => SendAttempt::Unreachable(e.into()),
        },
        Err(e) => SendAttempt::Unreachable(e.into()),
    }
}

/// Open an external `http(s)://` URL in the user's browser. On Linux, when
/// goatty suppressed unused EGL probing at startup, spawns `xdg-open` with the
/// sentinel stripped so the launched browser inherits the user's normal EGL
/// environment.
pub fn open_external_url(url: &str, cx: &mut App) {
    #[cfg(target_os = "linux")]
    if goatty_proto::process::has_suppressed_env() {
        let mut cmd = std::process::Command::new("xdg-open");
        goatty_proto::process::clean_child_env(&mut cmd);
        cmd.arg(url).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match cmd.spawn() {
            Ok(mut child) => {
                let _ = std::thread::Builder::new().name("url-opener".into()).spawn(move || {
                    let _ = child.wait();
                });
                return;
            }
            Err(e) => log::warn!("xdg-open failed ({e}); falling back to platform open_url"),
        }
    }
    cx.open_url(url);
}

/// Where a pane's working directory lives, for opening it in the system file
/// manager (#481).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum FolderLocation {
    /// A directory on this computer.
    Local(PathBuf),
    /// A Linux directory inside a WSL distribution on this Windows computer.
    Wsl { distro: String, path: String },
}

/// Build a Windows `\\wsl$\<distro>\…` UNC path for an absolute Linux path
/// inside a WSL distribution.
pub fn wsl_unc_path(distro: &str, linux_path: &str) -> Option<PathBuf> {
    if distro.is_empty() || distro.contains(['/', '\\', '\0']) {
        return None;
    }
    if !linux_path.starts_with('/') || linux_path.contains('\0') {
        return None;
    }
    let mut parts: Vec<&str> = Vec::new();
    for seg in linux_path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        Some(PathBuf::from(format!(r"\\wsl$\{distro}\")))
    } else {
        Some(PathBuf::from(format!(r"\\wsl$\{distro}\{}", parts.join(r"\"))))
    }
}

/// Normalize a Windows path for `explorer.exe`: use backslashes (OSC 7 reports
/// `C:/…` and `explorer.exe` treats `/` as option flags) and strip any `\\?\`
/// extended-length prefix.
#[cfg_attr(not(windows), allow(dead_code))]
pub(crate) fn windows_explorer_path(path: &Path) -> String {
    let normalized = path.to_string_lossy().replace('/', r"\");
    if let Some(unc) = normalized.strip_prefix(r"\\?\UNC\") {
        format!(r"\\{unc}")
    } else if let Some(rest) = normalized.strip_prefix(r"\\?\") {
        rest.to_string()
    } else {
        normalized
    }
}

fn resolve_wsl_folder(distro: &str, linux_path: &str) -> Result<PathBuf, String> {
    let fallback = wsl_unc_path(distro, linux_path).ok_or_else(|| format!("Invalid WSL folder path: {linux_path}"))?;
    #[cfg(windows)]
    {
        // Ask `wslpath -w` first so DrvFs paths like `/mnt/c/…` open natively
        // (`C:\…`) instead of going through 9P, and symlinks resolve cleanly.
        let mut cmd = std::process::Command::new(goatty_client::wsl::program());
        cmd.args(["-d", distro, "--exec", "wslpath", "-w", linux_path]).env("WSL_UTF8", "1").stdin(std::process::Stdio::null());
        goatty_proto::process::hide_console(&mut cmd);
        match cmd.output() {
            Ok(out) if out.status.success() => {
                let translated = String::from_utf8_lossy(&out.stdout);
                let translated = translated.trim_end_matches(['\r', '\n']);
                if !translated.is_empty() {
                    return Ok(PathBuf::from(translated));
                }
            }
            Ok(out) => {
                let stderr = String::from_utf8_lossy(&out.stderr);
                if stderr.contains("No such file or directory") {
                    return Err(format!("{distro}:{linux_path} no longer exists."));
                }
                log::debug!("wslpath -w failed for {distro}:{linux_path} ({}): {}", out.status, stderr.trim());
            }
            Err(e) => {
                log::debug!("couldn't run wslpath for {distro}:{linux_path}: {e}");
            }
        }
        Ok(fallback)
    }
    #[cfg(not(windows))]
    {
        let _ = fallback;
        Err(format!("WSL folders can only be opened on Windows ({distro}:{linux_path})."))
    }
}

fn folder_opener_command(path: &Path) -> std::process::Command {
    use std::process::{Command, Stdio};
    #[cfg(target_os = "macos")]
    let mut cmd = {
        let mut c = Command::new("open");
        c.arg(path);
        c
    };
    #[cfg(windows)]
    let mut cmd = {
        let mut c = Command::new("explorer.exe");
        c.arg(windows_explorer_path(path));
        c
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut cmd = {
        let mut c = Command::new("xdg-open");
        goatty_proto::process::clean_child_env(&mut c);
        c.arg(path);
        c
    };
    cmd.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    cmd
}

#[cfg(unix)]
fn wait_briefly(child: &mut std::process::Child, limit: Duration) -> Option<std::process::ExitStatus> {
    let deadline = std::time::Instant::now() + limit;
    loop {
        match child.try_wait() {
            Ok(Some(status)) => return Some(status),
            Ok(None) => {
                let now = std::time::Instant::now();
                if now >= deadline {
                    return None;
                }
                std::thread::sleep(Duration::from_millis(25).min(deadline - now));
            }
            Err(_) => return None,
        }
    }
}

#[cfg(unix)]
fn describe_opener_exit(program: &str, status: std::process::ExitStatus) -> String {
    #[cfg(not(target_os = "macos"))]
    if program == "xdg-open" {
        match status.code() {
            Some(2) => return "The folder no longer exists.".into(),
            Some(3) => return "No file manager was found (xdg-open couldn't find a handler).".into(),
            Some(4) => return "The file manager couldn't open this folder.".into(),
            _ => {}
        }
    }
    match status.code() {
        Some(code) => format!("{program} failed (exit code {code})."),
        None => format!("{program} stopped unexpectedly."),
    }
}

fn spawn_folder_opener(cmd: &mut std::process::Command) -> Result<(), String> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd.spawn().map_err(|e| {
        if e.kind() == io::ErrorKind::NotFound { format!("Couldn't find {program}.") } else { format!("Couldn't run {program}: {e}") }
    })?;
    // On Unix, catch immediate failures (e.g. `xdg-open` exit 3 when no file
    // manager is installed) without blocking indefinitely on openers that stay
    // attached to the launched window. On Windows, `explorer.exe` routinely
    // exits with code 1 even on success, so only spawn failures count.
    #[cfg(unix)]
    if let Some(status) = wait_briefly(&mut child, Duration::from_millis(600)) {
        if !status.success() {
            return Err(describe_opener_exit(&program, status));
        }
        return Ok(());
    }
    let _ = std::thread::Builder::new().name("folder-opener".into()).spawn(move || {
        let _ = child.wait();
    });
    Ok(())
}

/// Open `location` in the system file manager (`xdg-open` on Linux with EGL
/// env cleanup, `open` on macOS, `explorer.exe` on Windows). Call off the UI
/// thread.
pub fn open_folder(location: FolderLocation) -> Result<(), String> {
    let (path, display) = match location {
        FolderLocation::Local(p) => {
            let d = p.display().to_string();
            (p, d)
        }
        FolderLocation::Wsl { distro, path } => {
            let win_path = resolve_wsl_folder(&distro, &path)?;
            (win_path, format!("{distro}:{path}"))
        }
    };
    match std::fs::metadata(&path) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => return Err(format!("{display} is not a folder.")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(format!("{display} no longer exists.")),
        Err(e) => return Err(format!("{display}: {e}")),
    }
    let mut cmd = folder_opener_command(&path);
    spawn_folder_opener(&mut cmd)
}

// ---- Applying a Link on the UI thread ---------------------------------------

/// Apply `link` on the UI thread: raise the app and navigate to the target
/// page, row, or plugin review/detail.
pub fn apply(cx: &mut App, link: Link) {
    cx.activate(true);
    match link {
        Link::Settings { page, setting } => settings_window::open_link_settings(cx, page, setting),
        Link::PluginsBrowse => settings_window::open_link_plugins_browse(cx),
        Link::Plugin { id, version, registry } => settings_window::open_link_plugin(cx, id, version, registry),
        Link::Unknown { .. } => {
            activate_any_window(cx);
            toast::show(cx, Toast::info(UNKNOWN_TOAST).key("links.unknown"));
        }
    }
}

fn activate_any_window(cx: &mut App) {
    if let Some(handle) = cx.try_global::<crate::hosts::LastWorkspace>().map(|w| w.0)
        && handle.update(cx, |_, window, _| window.activate_window()).is_ok()
    {
        return;
    }
    if let Some(handle) = cx.windows().into_iter().next() {
        let _ = handle.update(cx, |_, window, _| window.activate_window());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_documented_links() {
        assert_eq!(parse("goatty://settings"), Ok(Link::Settings { page: None, setting: None }));
        assert_eq!(parse("goatty://settings/"), Ok(Link::Settings { page: None, setting: None }));
        assert_eq!(parse("goatty://settings/terminal"), Ok(Link::Settings { page: Some(PageTarget::Known(Page::Mouse)), setting: None }));
        assert_eq!(parse("goatty://settings/ssh"), Ok(Link::Settings { page: Some(PageTarget::Known(Page::Hosts)), setting: None }));
        assert_eq!(
            parse("goatty://settings/terminal?setting=links.open_on"),
            Ok(Link::Settings { page: Some(PageTarget::Known(Page::Mouse)), setting: Some("links.open_on".into()) })
        );
        assert_eq!(parse("goatty://settings?setting=font.size"), Ok(Link::Settings { page: None, setting: Some("font.size".into()) }));
        assert_eq!(parse("goatty://plugins"), Ok(Link::PluginsBrowse));
        assert_eq!(parse("goatty://plugins/"), Ok(Link::PluginsBrowse));
        assert_eq!(parse("goatty://plugins/eza"), Ok(Link::Plugin { id: "eza".into(), version: None, registry: None }));
        assert_eq!(
            parse("goatty://plugins/eza?version=1.2.3&registry=official"),
            Ok(Link::Plugin { id: "eza".into(), version: Some("1.2.3".into()), registry: Some("official".into()) })
        );
        assert_eq!(
            parse("goatty://plugins/eza?version=1.2.3+build.1"),
            Ok(Link::Plugin { id: "eza".into(), version: Some("1.2.3+build.1".into()), registry: None })
        );
    }

    /// Links and `--settings=` names from before the pages were renamed
    /// (#528) keep landing, and the new names work.
    #[test]
    fn old_and_new_page_names() {
        let page = |name: &str| match parse(&format!("goatty://settings/{name}")) {
            Ok(Link::Settings { page: Some(PageTarget::Known(p)), .. }) => Some(p),
            _ => None,
        };
        for (name, p) in [
            ("workspace", Page::Tabs),
            ("terminal", Page::Mouse),
            ("shortcuts", Page::Keyboard),
            ("path", Page::Environment),
            ("dotfiles", Page::Shell),
            ("import", Page::Environment),
            ("shell-profile", Page::Shell),
            ("profile", Page::Backup),
            ("diagnostics", Page::Troubleshooting),
            ("tabs", Page::Tabs),
            ("panes", Page::Tabs),
            ("tabs-and-panes", Page::Tabs),
            ("mouse", Page::Mouse),
            ("clipboard", Page::Mouse),
            ("keyboard", Page::Keyboard),
            ("notifications", Page::Notifications),
            ("environment", Page::Environment),
            ("env", Page::Environment),
            ("variables", Page::Environment),
            ("commands", Page::Commands),
            ("custom-commands", Page::Commands),
            ("sync", Page::Sync),
            ("backup", Page::Backup),
            ("troubleshooting", Page::Troubleshooting),
        ] {
            assert_eq!(page(name), Some(p), "{name}");
            assert_eq!(Page::from_name(name), Some(p), "{name}");
        }
        // Every page is found by its own title.
        for p in Page::ALL {
            assert_eq!(Page::from_name(p.title()), Some(p), "{}", p.title());
        }
    }

    #[test]
    fn case_insensitivity_and_aliases() {
        // Scheme must be lowercase.
        assert!(parse("GOATTY://settings").is_err());
        assert!(parse("Goatty://settings").is_err());

        // Targets, paths, aliases, query keys, setting keys, plugin ids, registry names are case-insensitive.
        assert_eq!(
            parse("goatty://SETTINGS/SSH?SETTING=SSH.Open_In"),
            Ok(Link::Settings { page: Some(PageTarget::Known(Page::Hosts)), setting: Some("ssh.open_in".into()) })
        );
        assert_eq!(
            parse("goatty://Settings/Keybindings"),
            Ok(Link::Settings { page: Some(PageTarget::Known(Page::Keyboard)), setting: None })
        );
        assert_eq!(parse("goatty://Settings/Tailnet"), Ok(Link::Settings { page: Some(PageTarget::Known(Page::Network)), setting: None }));
        assert_eq!(
            parse("goatty://PLUGINS/FZF-Tab?VERSION=2.0.0-RC1&REGISTRY=Community"),
            Ok(Link::Plugin { id: "fzf-tab".into(), version: Some("2.0.0-RC1".into()), registry: Some("community".into()) })
        );
        // Percent-encoded characters work.
        assert_eq!(
            parse("goatty://settings/terminal?setting=links%2Eopen_on"),
            Ok(Link::Settings { page: Some(PageTarget::Known(Page::Mouse)), setting: Some("links.open_on".into()) })
        );
    }

    #[test]
    fn unknown_targets_and_pages_parse_for_graceful_fallback() {
        assert_eq!(parse("goatty://pair?code=goatty-pair:abc"), Ok(Link::Unknown { target: "pair".into() }));
        assert_eq!(parse("goatty://theme?name=nord"), Ok(Link::Unknown { target: "theme".into() }));
        assert_eq!(parse("goatty://future/a/b"), Ok(Link::Unknown { target: "future".into() }));
        assert_eq!(
            parse("goatty://settings/future-page"),
            Ok(Link::Settings { page: Some(PageTarget::Unknown("future-page".into())), setting: None })
        );
        assert_eq!(
            parse("goatty://settings/terminal?setting=future.key"),
            Ok(Link::Settings { page: Some(PageTarget::Known(Page::Mouse)), setting: Some("future.key".into()) })
        );
        assert_eq!(
            parse("goatty://plugins/does-not-exist"),
            Ok(Link::Plugin { id: "does-not-exist".into(), version: None, registry: None })
        );
    }

    #[test]
    fn rejects_length_cap_and_junk() {
        assert!(parse("").is_err());
        assert!(parse("http://settings").is_err());
        assert!(parse("goatty:settings").is_err());
        assert!(parse("goatty://").is_err());
        assert!(parse("goatty:///settings").is_err());
        assert!(parse("goatty://?setting=a").is_err());
        assert!(parse("goatty://user@settings").is_err());
        assert!(parse("goatty://settings:8080").is_err());
        assert!(parse("goatty://settings/terminal#frag").is_err());
        assert!(parse("goatty://settings/terminal/extra").is_err());
        assert!(parse("goatty://settings//terminal").is_err());
        assert!(parse("goatty://settings/..").is_err());
        assert!(parse("goatty://settings/%2e%2e").is_err());
        assert!(parse("goatty://settings/foo%2fbar").is_err());
        assert!(parse("goatty://settings?").is_err());
        assert!(parse("goatty://settings?setting").is_err());
        assert!(parse("goatty://settings?setting=").is_err());
        assert!(parse("goatty://settings?setting=a&setting=b").is_err());
        assert!(parse("goatty://settings?unknown=1").is_err());
        assert!(parse("goatty://settings/terminal?setting=.bad").is_err());
        assert!(parse("goatty://settings/terminal?setting=bad..key").is_err());
        assert!(parse("goatty://plugins?version=1.0").is_err());
        assert!(parse("goatty://plugins/a/b").is_err());
        assert!(parse("goatty://plugins/eza?foo=bar").is_err());
        assert!(parse("goatty://plugins/eza?version=1;rm").is_err());
        assert!(parse("goatty://settings/terminal\n").is_err());
        assert!(parse("goatty://settings/terminal ").is_err());
        assert!(parse("goatty://settings/%00").is_err());
        assert!(parse("goatty://settings/%ZZ").is_err());
        assert!(parse("goatty://settings/%2").is_err());

        // Length cap (2048 bytes).
        let base = "goatty://settings/terminal?setting=";
        let at_cap = format!("{base}{}", "a".repeat(MAX_URL_LEN - base.len()));
        assert_eq!(at_cap.len(), MAX_URL_LEN);
        assert!(parse(&at_cap).is_ok());

        let over_cap = format!("{at_cap}a");
        assert_eq!(over_cap.len(), MAX_URL_LEN + 1);
        assert!(parse(&over_cap).is_err());
    }

    #[test]
    fn ipc_prefers_active_process_falls_back_and_cleans_stale_sockets() {
        let dir = tempfile::tempdir().unwrap();
        let inbox1 = LinkInbox::new();
        let inbox2 = LinkInbox::new();
        let (w1, rx1) = inbox1.subscribe();
        let (w2, rx2) = inbox2.subscribe();
        // Drain initial subscription wake-ups and re-arm the coalescing wakers.
        let _ = rx1.try_recv();
        let _ = rx2.try_recv();
        w1.clear();
        w2.clear();

        let l1 = AppListener::bind_in(dir.path(), 1001, inbox1.clone()).unwrap();
        let _l2 = AppListener::bind_in(dir.path(), 1002, inbox2.clone()).unwrap();

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let dir_mode = std::fs::metadata(dir.path()).unwrap().permissions().mode() & 0o777;
            let sock_mode = std::fs::metadata(socket_path_in(dir.path(), 1001)).unwrap().permissions().mode() & 0o777;
            assert_eq!(dir_mode, 0o700);
            assert_eq!(sock_mode, 0o600);
        }

        // Mark 1002 active: delivery goes to 1002.
        write_active_in(dir.path(), 1002).unwrap();
        assert_eq!(send_to_running_in(dir.path(), "goatty://settings/terminal", 9999).unwrap(), SendOutcome::Delivered);
        assert!(rx2.recv_timeout(Duration::from_secs(2)).is_ok());
        assert_eq!(inbox2.drain(), vec![Link::Settings { page: Some(PageTarget::Known(Page::Mouse)), setting: None }]);
        assert!(inbox1.drain().is_empty());

        // Switch focus to 1001: delivery goes to 1001.
        write_active_in(dir.path(), 1001).unwrap();
        assert_eq!(send_to_running_in(dir.path(), "goatty://plugins/eza", 9999).unwrap(), SendOutcome::Delivered);
        assert!(rx1.recv_timeout(Duration::from_secs(2)).is_ok());
        assert_eq!(inbox1.drain(), vec![Link::Plugin { id: "eza".into(), version: None, registry: None }]);
        assert!(inbox2.drain().is_empty());

        // Create a stale socket for a dead process (e.g. crashed without Drop),
        // and point app-active at it.
        let stale_path = socket_path_in(dir.path(), 5555);
        #[cfg(unix)]
        {
            let dead_listener = std::os::unix::net::UnixListener::bind(&stale_path).unwrap();
            drop(dead_listener);
        }
        #[cfg(windows)]
        {
            std::fs::File::create(&stale_path).unwrap();
        }
        assert!(stale_path.exists());
        write_active_in(dir.path(), 5555).unwrap();

        // Sending cleans up the stale socket and falls back to a live listener.
        assert_eq!(send_to_running_in(dir.path(), "goatty://plugins", 9999).unwrap(), SendOutcome::Delivered);
        assert!(!stale_path.exists(), "stale socket should be removed");
        let got: Vec<Link> = inbox1.drain().into_iter().chain(inbox2.drain()).collect();
        assert_eq!(got, vec![Link::PluginsBrowse]);

        // Drop listener 1: its socket is removed and delivery reaches listener 2.
        drop(l1);
        assert!(!socket_path_in(dir.path(), 1001).exists());
        assert_eq!(send_to_running_in(dir.path(), "goatty://settings", 9999).unwrap(), SendOutcome::Delivered);
        assert_eq!(inbox2.drain(), vec![Link::Settings { page: None, setting: None }]);
    }

    #[test]
    fn ssh_questions_are_answered_through_the_app_socket() {
        use crate::askpass::WireKind;
        let dir = tempfile::tempdir().unwrap();
        let inbox = LinkInbox::new();
        let me = std::process::id();
        let _l = AppListener::bind_in(dir.path(), me, inbox.clone()).unwrap();
        let q = Question { prompt: "me@box's password: ".into(), kind: WireKind::Secret };

        // A window shows it and the user answers.
        let ui = {
            let inbox = inbox.clone();
            std::thread::spawn(move || {
                loop {
                    if let Some(p) = inbox.drain_asks().pop() {
                        assert_eq!(p.question.prompt, "me@box's password: ");
                        p.reply.send(Answer { accepted: true, secret: Some("hunter2".into()) }).unwrap();
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        assert_eq!(ask_running_in(dir.path(), me, &q), Some(Answer { accepted: true, secret: Some("hunter2".into()) }));
        ui.join().unwrap();

        // No window took it: the askpass program asks by itself.
        let ui = {
            let inbox = inbox.clone();
            std::thread::spawn(move || {
                loop {
                    if let Some(p) = inbox.drain_asks().pop() {
                        drop(p);
                        return;
                    }
                    std::thread::sleep(Duration::from_millis(5));
                }
            })
        };
        assert_eq!(ask_running_in(dir.path(), me, &q), None);
        ui.join().unwrap();

        // Only the process ssh named answers.
        assert_eq!(ask_running_in(dir.path(), me + 1, &q), None);
    }

    #[test]
    fn ipc_returns_no_running_app_when_empty() {
        let dir = tempfile::tempdir().unwrap();
        assert_eq!(send_to_running_in(dir.path(), "goatty://settings", 9999).unwrap(), SendOutcome::NoRunningApp);
    }

    #[test]
    fn ipc_rejects_invalid_url_before_touching_sockets() {
        let dir = tempfile::tempdir().unwrap();
        assert!(send_to_running_in(dir.path(), "http://example.com", 9999).is_err());
    }

    #[test]
    fn ipc_open_window_handoff_checks_identity_and_excludes_via() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = LinkInbox::new();
        let (w, rx) = inbox.subscribe();
        let _ = rx.try_recv();
        w.clear();

        let id_a = AppIdentity {
            socket: "/tmp/a/goattyd.sock".into(),
            config: Some("/tmp/a/settings.json".into()),
            wayland_display: Some("wayland-1".into()),
            display: None,
            exe_stamp: Some("v1".into()),
        };
        let id_b = AppIdentity { socket: "/tmp/b/goattyd.sock".into(), ..id_a.clone() };
        let _listener = AppListener::bind_in_with_identity(dir.path(), 2001, inbox.clone(), id_a.clone()).unwrap();

        let req = WindowLaunch {
            mode: LaunchMode::New,
            endpoint: LaunchEndpoint::Local,
            settings: Some("appearance".into()),
            cwd: Some("/src".into()),
            look: WindowLook { title: Some("t".into()), ..Default::default() },
        };

        // Different environment identity: declined cleanly without delivering.
        assert_eq!(send_open_window_in(dir.path(), req.clone(), id_b, 9999).unwrap(), SendOutcome::NoRunningApp);
        assert!(inbox.drain_windows().is_empty());

        // Matching identity: delivered and wakes subscriber.
        assert_eq!(send_open_window_in(dir.path(), req.clone(), id_a, 9999).unwrap(), SendOutcome::Delivered);
        assert!(rx.recv_timeout(Duration::from_secs(2)).is_ok());
        assert_eq!(inbox.drain_windows(), vec![req]);

        // `--via` endpoints are never handed off over IPC.
        let via = goatty_client::Endpoint::command_line("docker exec -i box goattyd proxy").unwrap();
        assert!(WindowLaunch::from_cli(&via, crate::session::AttachMode::Join(None), false, None).is_none());
    }

    #[test]
    fn wsl_unc_path_builds_and_validates() {
        assert_eq!(wsl_unc_path("Ubuntu", "/home/alice/src"), Some(PathBuf::from(r"\\wsl$\Ubuntu\home\alice\src")));
        assert_eq!(
            wsl_unc_path("Ubuntu 24.04", "/home/alice/my project/"),
            Some(PathBuf::from(r"\\wsl$\Ubuntu 24.04\home\alice\my project"))
        );
        assert_eq!(wsl_unc_path("Ubuntu", "/"), Some(PathBuf::from(r"\\wsl$\Ubuntu\")));
        assert_eq!(wsl_unc_path("Ubuntu", "/home/alice/../bob/./repo"), Some(PathBuf::from(r"\\wsl$\Ubuntu\home\bob\repo")));
        assert_eq!(wsl_unc_path("Ubuntu", "/../../etc"), Some(PathBuf::from(r"\\wsl$\Ubuntu\etc")));
        assert_eq!(wsl_unc_path("", "/home/alice"), None);
        assert_eq!(wsl_unc_path("bad/distro", "/home/alice"), None);
        assert_eq!(wsl_unc_path(r"bad\distro", "/home/alice"), None);
        assert_eq!(wsl_unc_path("Ubuntu", "relative/path"), None);
        assert_eq!(wsl_unc_path("Ubuntu", ""), None);
        assert_eq!(wsl_unc_path("Ubuntu", "/home/\0bad"), None);
    }

    #[test]
    fn windows_explorer_path_normalizes_slashes_and_extended_prefixes() {
        assert_eq!(windows_explorer_path(Path::new("C:/Users/some dir")), r"C:\Users\some dir");
        assert_eq!(windows_explorer_path(Path::new(r"C:\Users\me")), r"C:\Users\me");
        assert_eq!(windows_explorer_path(Path::new(r"\\wsl$\Ubuntu\home\me")), r"\\wsl$\Ubuntu\home\me");
        assert_eq!(windows_explorer_path(Path::new(r"\\?\C:\Users\me")), r"C:\Users\me");
        assert_eq!(windows_explorer_path(Path::new(r"\\?\UNC\wsl$\Ubuntu\home\me")), r"\\wsl$\Ubuntu\home\me");
    }

    #[test]
    fn folder_opener_command_picks_platform_opener() {
        let path = Path::new("/tmp/goatty-test-dir");
        let cmd = folder_opener_command(path);
        let prog = cmd.get_program().to_string_lossy();
        let args: Vec<_> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        #[cfg(target_os = "macos")]
        {
            assert_eq!(prog, "open");
            assert_eq!(args, ["/tmp/goatty-test-dir"]);
        }
        #[cfg(windows)]
        {
            assert_eq!(prog, "explorer.exe");
            assert_eq!(args, [r"\tmp\goatty-test-dir"]);
        }
        #[cfg(all(unix, not(target_os = "macos")))]
        {
            assert_eq!(prog, "xdg-open");
            assert_eq!(args, ["/tmp/goatty-test-dir"]);
        }
    }

    #[test]
    fn open_folder_reports_missing_and_non_directory_paths() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("gone");
        let err = open_folder(FolderLocation::Local(missing)).unwrap_err();
        assert!(err.contains("no longer exists"), "{err}");

        let file = dir.path().join("plain.txt");
        std::fs::write(&file, "hi").unwrap();
        let err = open_folder(FolderLocation::Local(file)).unwrap_err();
        assert!(err.contains("is not a folder"), "{err}");
    }

    #[test]
    fn spawn_folder_opener_reports_missing_binary_and_unix_exit_errors() {
        let mut missing = std::process::Command::new("goatty-definitely-missing-file-manager-bin");
        let err = spawn_folder_opener(&mut missing).unwrap_err();
        assert!(err.contains("Couldn't find"), "{err}");

        #[cfg(unix)]
        {
            let mut fail = std::process::Command::new("sh");
            fail.args(["-c", "exit 3"]);
            let err = spawn_folder_opener(&mut fail).unwrap_err();
            assert!(err.contains("exit code 3"), "{err}");

            let mut ok = std::process::Command::new("true");
            assert!(spawn_folder_opener(&mut ok).is_ok());
        }
    }

    #[test]
    fn window_launch_default_mode_respects_on_launch_setting() {
        let req = WindowLaunch {
            mode: LaunchMode::Default,
            endpoint: LaunchEndpoint::Local,
            settings: None,
            cwd: None,
            look: WindowLook::default(),
        };

        let mut reattach = goatty_config::ClientSettings::default();
        reattach.workspace.on_launch = goatty_config::OnLaunch::Reattach;
        let (plan, _) = req.clone().into_plan_with(&reattach);
        assert_eq!(plan.mode, crate::session::AttachMode::Join(None));

        let mut fresh = goatty_config::ClientSettings::default();
        fresh.workspace.on_launch = goatty_config::OnLaunch::New;
        let (plan, _) = req.into_plan_with(&fresh);
        assert_eq!(plan.mode, crate::session::AttachMode::New);
    }

    #[test]
    fn updated_exe_stamp_requests_standby_exit_without_handoff() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = LinkInbox::new();
        let old_id = AppIdentity {
            socket: "/tmp/test.sock".into(),
            config: Some("/tmp/settings.json".into()),
            wayland_display: Some("wayland-1".into()),
            display: None,
            exe_stamp: Some("old-build".into()),
        };
        let new_id = AppIdentity { exe_stamp: Some("new-build".into()), ..old_id.clone() };
        let _listener = AppListener::bind_in_with_identity(dir.path(), 1001, inbox.clone(), old_id).unwrap();
        write_active_in(dir.path(), 1001).unwrap();

        let req = WindowLaunch {
            mode: LaunchMode::Default,
            endpoint: LaunchEndpoint::Local,
            settings: None,
            cwd: None,
            look: WindowLook::default(),
        };
        let outcome = send_open_window_in(dir.path(), req, new_id, 2002).unwrap();
        assert_eq!(outcome, SendOutcome::NoRunningApp);
        assert!(inbox.take_standby_exit(), "mismatched exe_stamp in same env must ask standby to exit");
        assert!(inbox.drain_windows().is_empty(), "window request must not be accepted by older binary");
    }

    /// `goatty -e` while goatty runs: the program starts in the running one
    /// with the caller's environment, and the caller gets its exit status.
    #[cfg(unix)]
    #[test]
    fn program_ipc_waits_for_the_exit_status() {
        let dir = tempfile::tempdir().unwrap();
        let id = |socket: &str| AppIdentity {
            socket: socket.into(),
            config: None,
            wayland_display: None,
            display: Some(":0".into()),
            exe_stamp: Some("build-1".into()),
        };
        let launch = |argv: &[&str]| ProgramLaunch {
            program: Program {
                argv: argv.iter().map(|s| s.to_string()).collect(),
                cwd: None,
                env: vec![("PATH".into(), std::env::var("PATH").unwrap()), ("CODE".into(), "9".into())],
                hold: false,
            },
            look: WindowLook { app_id: Some("org.example.app".into()), ..Default::default() },
        };
        // One that's there for its own program only is passed over.
        let own = LinkInbox::new();
        let server = Server { identity: id("a"), takes_windows: false };
        let _own = AppListener::bind_server(dir.path(), 3101, own.clone(), server).unwrap();
        write_active_in(dir.path(), 3101).unwrap();
        assert!(send_program_in(dir.path(), launch(&["true"]), id("a"), 4002).unwrap().is_none());

        let inbox = LinkInbox::new();
        let _listener = AppListener::bind_in_with_identity(dir.path(), 3102, inbox.clone(), id("a")).unwrap();
        let running = send_program_in(dir.path(), launch(&["sh", "-c", "exit $CODE"]), id("a"), 4002).unwrap().expect("delivered");
        assert_eq!(running.wait(), 9);
        let windows = inbox.drain_programs();
        assert_eq!(windows.len(), 1);
        assert_eq!(windows[0].1.app_id(), "org.example.app");
        assert!(own.drain_programs().is_empty());

        let err = send_program_in(dir.path(), launch(&["goatty-no-such-program"]), id("a"), 4002).err().unwrap();
        assert!(err.to_string().contains("goatty-no-such-program"), "{err:#}");
        assert!(send_program_in(dir.path(), launch(&["true"]), id("b"), 4002).unwrap().is_none(), "another environment");
        assert!(inbox.drain_programs().is_empty());
    }

    #[test]
    fn run_pane_ipc_delivers_session_id_and_rejects_mismatched_env() {
        let dir = tempfile::tempdir().unwrap();
        let inbox = LinkInbox::new();
        let id = AppIdentity {
            socket: "/tmp/test.sock".into(),
            config: Some("/tmp/settings.json".into()),
            wayland_display: None,
            display: Some(":0".into()),
            exe_stamp: Some("build-1".into()),
        };
        let _listener = AppListener::bind_in_with_identity(dir.path(), 3001, inbox.clone(), id.clone()).unwrap();
        write_active_in(dir.path(), 3001).unwrap();

        let (wake, wake_rx) = inbox.subscribe();
        let _ = wake_rx.try_recv();
        wake.clear();
        let worker_inbox = inbox.clone();
        let worker = std::thread::spawn(move || {
            assert!(wake_rx.recv_timeout(Duration::from_secs(3)).is_ok());
            wake.clear();
            let panes = worker_inbox.drain_panes();
            assert_eq!(panes.len(), 1);
            for p in panes {
                assert_eq!(p.req.placement, PanePlacement::Floating);
                assert_eq!(p.req.argv, vec!["npm", "run", "dev"]);
                assert!(p.req.keep_open);
                assert_eq!(p.req.source_session, Some(7));
                let _ = p.reply.send(Ok(Some(42)));
            }
        });

        let req = PaneLaunch {
            placement: PanePlacement::Floating,
            argv: vec!["npm".into(), "run".into(), "dev".into()],
            cwd: Some("/repo".into()),
            title: Some("Dev".into()),
            keep_open: true,
            no_focus: false,
            source_session: Some(7),
        };
        let sid = send_run_pane_in(dir.path(), req.clone(), id.clone(), 4002).unwrap();
        assert_eq!(sid, Some(42));
        worker.join().unwrap();

        // Different socket environment is rejected.
        let other_id = AppIdentity { socket: "/tmp/other.sock".into(), ..id };
        let err = send_run_pane_in(dir.path(), req, other_id, 4002).unwrap_err();
        assert!(err.to_string().contains("no running goatty"), "{err:#}");
    }
}
