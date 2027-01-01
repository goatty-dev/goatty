//! The hosts goatty offers to connect to (#115, #4): this computer, the
//! ones added in the settings (`ssh.hosts`) and, with `ssh.discover`, the
//! ones in `~/.ssh/config`. On Windows, also this computer's WSL
//! distributions (`crate::wsl`).
//!
//! The command palette lists them. Ctrl+Shift+H (Cmd+Shift+H on a Mac) is the host switcher: the
//! hosts with user@host, OS and round-trip time for the ones goatty is
//! connected to, and for each host its sessions to attach to or a new one
//! (`command_palette::Scope::Sessions`). The settings window's Hosts page
//! lists them too.
//!
//! [`open`] puts a connection in a new tab of the last active terminal
//! window or in a window of its own (`ssh.open_in`). Either way the tab
//! shows the connect screen (`crate::connect`) until the session is ready:
//! goattyd on the host, with the offer to install it or to use plain SSH
//! when it isn't there, or plain SSH right away for hosts set to it.
//!
//! Tabs on the same host share one [`Connection`] ([`pool`]): a second tab
//! on a host doesn't log in again, and the switcher can show that host's
//! link while any tab uses it. A computer that several hosts lead to is one
//! host with several routes (`crate::routes`): it's listed once ([`listed`]),
//! and the pool tries its routes in turn.
//!
//! Computers on the user's tailnet that run goatty come from
//! `crate::tailnet` (paired ones connect, found ones offer to pair).
//!
//! `~/.ssh/config` is read off the UI thread into the [`HostList`] global,
//! when the app starts and whenever the palette or the Hosts page opens;
//! views that show hosts observe the global.

use std::sync::Arc;

use goatty_client::ssh_config::{self, ConfigHost};
use goatty_client::{Connection, Endpoint, SshTarget};
use goatty_config::{ClientSettings, OnLaunch, OpenIn};
use gpui::{AnyWindowHandle, App, Global};

use crate::command_palette::{Ask, Command, Field};
use crate::connect::ConnectPlan;
use crate::session::AttachMode;
use crate::settings::AppSettings;
use crate::toast::{self, Toast};

/// The goattyd connections in use, so tabs on the same host share one.
/// Weak: a connection closes with the last tab (or picker) holding it.
pub mod pool {
    use std::sync::atomic::{AtomicBool, Ordering};
    use std::sync::{Arc, Weak};

    use anyhow::Result;
    use goatty_client::{Connection, Endpoint};
    use parking_lot::Mutex;

    static LIVE: Mutex<Vec<(String, Weak<Connection>)>> = Mutex::new(Vec::new());
    /// Strong reference to the local daemon connection while warm standby is
    /// enabled, so closing the last window doesn't tear down the local socket
    /// before `on_window_closed` enters standby.
    static KEEP_LOCAL: AtomicBool = AtomicBool::new(false);
    static HELD_LOCAL: Mutex<Option<Arc<Connection>>> = Mutex::new(None);

    /// Enable or disable holding a strong reference to the local `goattyd`
    /// connection across zero-window warm standby.
    pub fn set_keep_local(keep: bool) {
        KEEP_LOCAL.store(keep, Ordering::Release);
        if keep {
            if let Some(conn) = live(&Endpoint::Local) {
                *HELD_LOCAL.lock() = Some(conn);
            }
        } else {
            *HELD_LOCAL.lock() = None;
        }
    }

    /// Which connections can be shared: the local daemon's, SSH hosts' and
    /// WSL distributions' (`--via` commands are one-offs).
    pub fn key(endpoint: &Endpoint) -> Option<String> {
        match endpoint {
            Endpoint::Local => Some("local".into()),
            Endpoint::Ssh(t) if t.remote_daemon.is_none() => Some(format!("ssh:{}", t.host)),
            Endpoint::Wsl(t) if t.remote_daemon.is_none() => Some(format!("wsl:{}", t.host)),
            Endpoint::Tailnet(t) => Some(format!("tailnet:{}", t.dns)),
            _ => None,
        }
    }

    /// The open connection to `endpoint`'s host, if a tab uses one,
    /// whichever of the host's routes it was opened for.
    pub fn live(endpoint: &Endpoint) -> Option<Arc<Connection>> {
        let key = key(endpoint)?;
        let exact = {
            let mut live = LIVE.lock();
            live.retain(|(_, w)| w.strong_count() > 0);
            live.iter().find(|(k, _)| *k == key).and_then(|(_, w)| w.upgrade())
        };
        exact.or_else(|| {
            matches!(endpoint, Endpoint::Ssh(_) | Endpoint::Tailnet(_)).then(|| all().into_iter().find(|c| leads_to(c, endpoint))).flatten()
        })
    }

    /// Whether `conn` is on the goattyd `endpoint` leads to.
    pub fn leads_to(conn: &Connection, endpoint: &Endpoint) -> bool {
        crate::routes::same_host(conn.endpoint(), endpoint) || conn.routes().iter().any(|r| r.same(endpoint))
    }

    /// Every open, shared connection (the shared shell config relays
    /// between them).
    pub fn all() -> Vec<Arc<Connection>> {
        let mut live = LIVE.lock();
        live.retain(|(_, w)| w.strong_count() > 0);
        live.iter().filter_map(|(_, w)| w.upgrade()).collect()
    }

    /// One connection attempt in progress, shared by everyone asking for
    /// that host meanwhile (reopened windows connect to the same host at
    /// once): one login, one askpass prompt, one timeout.
    #[derive(Default)]
    struct Flight {
        /// Held while connecting; then the outcome for those who waited.
        outcome: Mutex<Option<std::result::Result<Arc<Connection>, Failed>>>,
    }

    /// A failed attempt, for each caller that waited for it.
    #[derive(Clone)]
    enum Failed {
        /// What the connect screen offers to fix (install, plain SSH).
        Remote(goatty_client::RemoteProblem),
        /// The local daemon speaks no protocol of ours (it offers a restart).
        Local(goatty_client::local::LocalProblem),
        Other(String),
    }

    impl Failed {
        fn of(e: &anyhow::Error) -> Self {
            if let Some(p) = e.downcast_ref::<goatty_client::RemoteProblem>() {
                return Failed::Remote(p.clone());
            }
            match e.downcast_ref::<goatty_client::local::LocalProblem>() {
                Some(p) => Failed::Local(p.clone()),
                None => Failed::Other(format!("{e:#}")),
            }
        }

        fn error(self) -> anyhow::Error {
            match self {
                Failed::Remote(p) => p.into(),
                Failed::Local(p) => p.into(),
                Failed::Other(msg) => anyhow::anyhow!(msg),
            }
        }
    }

    /// The flights in progress, by key, with how many callers are in each.
    static OPENING: Mutex<Vec<(String, Arc<Flight>, usize)>> = Mutex::new(Vec::new());

    /// The open connection to `endpoint`, else a new one. Blocks (ssh can
    /// take seconds): call it off the UI thread. Concurrent calls for one
    /// host share one attempt, failures included.
    pub fn open(endpoint: Endpoint) -> Result<Arc<Connection>> {
        if let Some(conn) = live(&endpoint) {
            return Ok(conn);
        }
        let (endpoint, routes) = crate::routes::plan(endpoint);
        let Some(k) = key(&endpoint) else { return Connection::open(endpoint, crate::CLIENT) };
        let flight = {
            let mut opening = OPENING.lock();
            match opening.iter_mut().find(|(o, _, _)| *o == k) {
                Some((_, f, users)) => {
                    *users += 1;
                    f.clone()
                }
                None => {
                    let f = Arc::new(Flight::default());
                    opening.push((k.clone(), f.clone(), 1));
                    f
                }
            }
        };
        // Leaves the flight (the last one out removes it), also on a panic.
        struct Leave<'a>(&'a str, &'a Arc<Flight>);
        impl Drop for Leave<'_> {
            fn drop(&mut self) {
                let mut opening = OPENING.lock();
                if let Some(pos) = opening.iter().position(|(o, f, _)| o == self.0 && Arc::ptr_eq(f, self.1)) {
                    opening[pos].2 -= 1;
                    if opening[pos].2 == 0 {
                        opening.remove(pos);
                    }
                }
            }
        }
        let _leave = Leave(&k, &flight);
        let mut outcome = flight.outcome.lock();
        match &*outcome {
            // The attempt we waited for.
            Some(Ok(conn)) => return Ok(conn.clone()),
            Some(Err(failed)) => return Err(failed.clone().error()),
            _ => {}
        }
        if let Some(conn) = live(&endpoint) {
            return Ok(conn);
        }
        let result = Connection::open_routes(endpoint, routes, crate::CLIENT).inspect(add);
        *outcome = Some(match &result {
            Ok(conn) => Ok(conn.clone()),
            Err(e) => Err(Failed::of(e)),
        });
        result
    }

    /// Connect to `endpoint` itself, not over another route to its host (to
    /// repair one of them).
    pub fn open_exact(endpoint: Endpoint) -> Result<Arc<Connection>> {
        if let Some(conn) = live(&endpoint) {
            return Ok(conn);
        }
        Connection::open(endpoint, crate::CLIENT).inspect(add)
    }

    /// Share `conn` from now on (opened elsewhere, e.g. after installing goattyd).
    pub fn add(conn: &Arc<Connection>) {
        let Some(key) = key(conn.endpoint()) else { return };
        if conn.endpoint().is_local() && KEEP_LOCAL.load(Ordering::Acquire) {
            *HELD_LOCAL.lock() = Some(conn.clone());
        }
        let mut live = LIVE.lock();
        live.retain(|(k, w)| w.strong_count() > 0 && *k != key);
        live.push((key, Arc::downgrade(conn)));
        drop(live);
        crate::host_look::watch(conn);
    }
}

/// A host to open sessions on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum HostRef {
    /// This computer's goattyd.
    Local,
    /// What ssh is given: an alias or `user@host`.
    Ssh(String),
    /// A paired computer on the user's tailnet, by its MagicDNS name.
    Tailnet { dns: String, name: String },
    /// A WSL distribution of this computer, by name (`crate::wsl`).
    Wsl(String),
}

impl HostRef {
    /// The host `endpoint` leads to, by its computer's first name. `None`
    /// for a custom command.
    pub fn of(endpoint: &Endpoint) -> Option<Self> {
        Some(crate::routes::canonical(match endpoint {
            Endpoint::Local => HostRef::Local,
            Endpoint::Ssh(t) => HostRef::Ssh(t.host.clone()),
            Endpoint::Wsl(t) => HostRef::Wsl(t.host.clone()),
            Endpoint::Tailnet(t) => HostRef::Tailnet { dns: t.dns.clone(), name: t.name.clone() },
            Endpoint::Command { .. } => return None,
        }))
    }

    /// How to reach goattyd there (ssh's prompts come up in goatty's dialogs).
    pub fn endpoint(&self) -> Endpoint {
        match self {
            HostRef::Local => Endpoint::Local,
            HostRef::Ssh(host) => {
                let mut target = SshTarget::new(host);
                target.askpass = std::env::current_exe().ok();
                Endpoint::Ssh(target)
            }
            HostRef::Tailnet { dns, name } => Endpoint::Tailnet(goatty_client::TailnetTarget {
                dns: dns.clone(),
                name: name.clone(),
                paths: crate::tailnet::paths(),
                tailscale: goatty_net::tailscale::Tailscale::system(),
                embedded: None,
            }),
            HostRef::Wsl(distro) => Endpoint::wsl(distro, None),
        }
    }

    pub fn label(&self) -> &str {
        match self {
            HostRef::Local => "this computer",
            HostRef::Ssh(host) | HostRef::Wsl(host) => host,
            HostRef::Tailnet { name, .. } => name,
        }
    }

    /// The host behind a palette command's id ([`command`], [`local_command`],
    /// [`typed_command`]).
    pub fn from_command_id(id: &str) -> Option<Self> {
        if id == LOCAL_ID {
            return Some(HostRef::Local);
        }
        if let Some(dns) = id.strip_prefix("tailnet.host:") {
            return Some(HostRef::Tailnet { dns: dns.to_string(), name: crate::tailnet::name_of(dns) });
        }
        if let Some(distro) = id.strip_prefix(crate::wsl::ID_PREFIX) {
            return Some(HostRef::Wsl(distro.to_string()));
        }
        id.strip_prefix("ssh.host:").map(|h| HostRef::Ssh(h.to_string()))
    }
}

const LOCAL_ID: &str = "host.local";

/// The terminal window that was active last: where [`OpenIn::Tab`] opens.
pub struct LastWorkspace(pub AnyWindowHandle);

impl Global for LastWorkspace {}

/// Something to open: a session on a host, in a tab or a window.
pub struct OpenRequest {
    pub host: HostRef,
    pub attach: AttachMode,
    /// A connection to the host made already (the session picker's).
    pub conn: Option<Arc<Connection>>,
    pub place: OpenIn,
}

/// The hosts found in `~/.ssh/config`.
#[derive(Default)]
pub struct HostList {
    pub discovered: Arc<Vec<ConfigHost>>,
    /// `~/.ssh/config` was read at least once.
    pub read: bool,
    reading: bool,
}

impl Global for HostList {}

/// Re-read `~/.ssh/config` and the tailnet's hosts in the background;
/// observers of [`HostList`] (and `tailnet::TailnetList`) hear about it
/// when they changed.
pub fn refresh(cx: &mut App) {
    crate::tailnet::refresh(cx);
    crate::wsl::refresh(cx);
    read_ssh_config(cx);
}

/// Re-read `~/.ssh/config` in the background.
pub fn read_ssh_config(cx: &mut App) {
    let list = cx.default_global::<HostList>();
    if list.reading {
        return;
    }
    list.reading = true;
    cx.spawn(async move |cx| {
        let found = cx.background_executor().spawn(async move { ssh_config::user_hosts() }).await;
        cx.update(|cx| {
            let list = cx.global::<HostList>();
            if list.read && *list.discovered == found {
                cx.global_mut::<HostList>().reading = false;
            } else {
                log::debug!("ssh config: {} hosts", found.len());
                cx.set_global(HostList { discovered: Arc::new(found), read: true, reading: false });
            }
        });
    })
    .detach();
}

/// A host to offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostEntry {
    /// What ssh is given.
    pub host: String,
    pub label: String,
    /// `user@hostname` from the ssh configuration.
    pub detail: Option<String>,
    pub plain: bool,
    /// Found in `~/.ssh/config` (else added in the settings).
    pub discovered: bool,
}

/// Every host to offer: the ones added in the settings, then the ones from
/// `~/.ssh/config` (with their settings, when they have some).
pub fn entries(settings: &ClientSettings, discovered: &[ConfigHost]) -> Vec<HostEntry> {
    let ssh = &settings.ssh;
    let discovered = if ssh.discover { discovered } else { &[] };
    let added = ssh.hosts.iter().filter(|h| !discovered.iter().any(|d| d.alias == h.host)).map(|h| HostEntry {
        host: h.host.clone(),
        label: h.label().to_string(),
        detail: None,
        plain: h.plain,
        discovered: false,
    });
    let found = discovered.iter().map(|d| {
        let own = ssh.get(&d.alias);
        HostEntry {
            host: d.alias.clone(),
            label: own.map_or_else(|| d.alias.clone(), |h| h.label().to_string()),
            detail: d.detail(),
            plain: own.is_some_and(|h| h.plain),
            discovered: true,
        }
    });
    added.chain(found).collect()
}

/// [`entries`] for the app's settings and the last read of `~/.ssh/config`.
pub fn current(cx: &App) -> Vec<HostEntry> {
    let discovered = cx.try_global::<HostList>().map(|l| l.discovered.clone()).unwrap_or_default();
    entries(&cx.global::<AppSettings>().client, &discovered)
}

/// [`current`], with each computer once: without the hosts that are other
/// routes to a computer listed already (here or among the paired ones).
pub fn listed(cx: &App) -> Vec<HostEntry> {
    let mut out = current(cx);
    out.retain(|e| e.plain || !crate::routes::listed_elsewhere(&HostRef::Ssh(e.host.clone())));
    for e in &mut out {
        if let Some(c) = crate::routes::computer(&HostRef::Ssh(e.host.clone())).filter(|_| !e.plain) {
            e.label = c.label.clone();
        }
    }
    out
}

/// The attach mode for a connection without an explicit session: the
/// host's most recently active workspace, with a fresh tab when
/// `workspace.on_launch` asks for a new session.
pub fn default_attach(cx: &App) -> AttachMode {
    if cx.global::<AppSettings>().client.workspace.on_launch == OnLaunch::New { AttachMode::New } else { AttachMode::Join(None) }
}

/// Connect to `host` (an alias or `user@host`) the way the settings say:
/// in a new tab or window (`ssh.open_in`), with plain SSH for hosts set to
/// it.
pub fn connect(cx: &mut App, host: &str) {
    let place = cx.global::<AppSettings>().client.ssh.open_in;
    open(cx, OpenRequest { host: HostRef::Ssh(host.to_string()), attach: default_attach(cx), conn: None, place });
}

/// Open `req`: a tab of the last active terminal window that shows the
/// connect screen until the session is there, or a new window doing the
/// same. Deferred, so it can be called while a workspace is being updated
/// (the palette runs its commands from one).
pub fn open(cx: &mut App, req: OpenRequest) {
    open_or_say_why(cx, req, None);
}

/// Like [`open`], after the session picker tried to connect and couldn't
/// (`error`). The connect screen says what's wrong right away: trying again
/// would ask for the password or host key a second time. What connecting
/// repairs by itself (an older goattyd) it does try.
pub fn open_failed(cx: &mut App, req: OpenRequest, error: anyhow::Error) {
    open_or_say_why(cx, req, (!repairs_itself(&error)).then_some(error));
}

/// Whether the connect screen may get past `error` without the user
/// (`connect::open_remote`, `connect::open_local`).
fn repairs_itself(error: &anyhow::Error) -> bool {
    matches!(error.downcast_ref(), Some(goatty_client::RemoteProblem::Incompatible { .. }))
        || error.downcast_ref::<goatty_client::local::LocalProblem>().is_some()
}

fn open_or_say_why(cx: &mut App, req: OpenRequest, error: Option<anyhow::Error>) {
    // Plain SSH only for a fresh session: restoring or reattaching means the
    // host's goattyd that listed them (even after the host was set to plain).
    let fresh = matches!(req.attach, AttachMode::New | AttachMode::Join(None));
    let plain = match &req.host {
        HostRef::Ssh(host) => fresh && cx.global::<AppSettings>().client.ssh.plain(host),
        HostRef::Local | HostRef::Tailnet { .. } | HostRef::Wsl(_) => false,
    };
    log::info!("opening a session on {}{}", req.host.label(), if plain { " (plain SSH)" } else { "" });
    let plan = ConnectPlan {
        endpoint: req.host.endpoint(),
        mode: req.attach,
        initial_links: Vec::new(),
        plain,
        conn: req.conn,
        join: None,
        active_tab: None,
        run: None,
        cwd: None,
    };
    // Plain SSH doesn't need the goattyd that couldn't be reached.
    open_plan(cx, plan, req.place, error.filter(|_| !plain));
}

/// Run `argv` (Command Prompt, Windows PowerShell) in a new session of this
/// computer's goattyd, in a tab of the last active terminal window
/// (`place`) or a new window.
pub fn open_command(cx: &mut App, argv: Vec<String>, place: OpenIn) {
    log::info!("opening {argv:?} on this computer");
    let plan = ConnectPlan {
        endpoint: Endpoint::Local,
        mode: AttachMode::New,
        initial_links: Vec::new(),
        plain: false,
        conn: None,
        join: None,
        active_tab: None,
        run: Some(argv),
        cwd: None,
    };
    open_plan(cx, plan, place, None);
}

/// Show `plan`'s connect screen in a tab of the last active terminal
/// window (`place == OpenIn::Tab`), else in a new window. `error`: it
/// failed already, say so instead of connecting.
fn open_plan(cx: &mut App, plan: ConnectPlan, place: OpenIn, error: Option<anyhow::Error>) {
    let window = cx.try_global::<LastWorkspace>().map(|w| w.0).filter(|_| place == OpenIn::Tab);
    cx.defer(move |cx| {
        let mut error = error;
        if let Some(handle) = window {
            let opened = handle.update(cx, |root, window, cx| {
                let Ok(ws) = root.downcast::<crate::workspace::Workspace>() else { return false };
                window.activate_window();
                ws.update(cx, |ws, cx| match error.take() {
                    Some(e) => ws.open_failed_tab(plan.clone(), e, window, cx),
                    None => ws.open_connect_tab(plan.clone(), window, cx),
                });
                true
            });
            if matches!(opened, Ok(true)) {
                return;
            }
        }
        match error {
            Some(e) => crate::app::open_failed_window(cx, plan, e),
            None => crate::app::open_terminal_window(cx, crate::app::Initial::Connect(plan), Vec::new()),
        }
    });
}

/// What the switcher shows for a host goatty is connected to:
/// `user@hostname · OS · 23 ms`.
pub fn live_detail(host: &HostRef) -> Option<String> {
    let conn = pool::live(&host.endpoint())?;
    let info = conn.host();
    let mut parts = vec![format!("{}@{}", info.user, info.hostname)];
    if !info.os.is_empty() {
        parts.push(info.os.clone());
    }
    if !conn.is_connected() {
        parts.push("reconnecting…".into());
    } else if let Some(rtt) = conn.rtt() {
        parts.push(format_rtt(rtt));
    }
    // Which way it goes, when there's a choice.
    if let Some(route) = crate::routes::computer(host).and_then(|c| c.route(&conn.route()).map(crate::routes::Route::label)) {
        parts.push(route);
    }
    Some(parts.join(" · "))
}

/// `23 ms`, `0.4 ms`, `1.2 s`.
pub fn format_rtt(rtt: std::time::Duration) -> String {
    let ms = rtt.as_secs_f64() * 1000.0;
    if ms < 1.0 {
        format!("{ms:.1} ms")
    } else if ms < 1000.0 {
        format!("{ms:.0} ms")
    } else {
        format!("{:.1} s", ms / 1000.0)
    }
}

/// The switcher's entry for this computer.
pub fn local_command() -> Command {
    let mut c = Command::handler(LOCAL_ID, "Local", "This computer", |_, cx| {
        let place = cx.global::<AppSettings>().client.ssh.open_in;
        open(cx, OpenRequest { host: HostRef::Local, attach: default_attach(cx), conn: None, place });
    });
    c = c.keywords(&["local", "localhost", "here"]);
    c.detail = Some(live_detail(&HostRef::Local).unwrap_or_else(|| "goattyd on this computer".into()).into());
    c
}

/// The palette's command for `e`. Its id carries the host, so recently
/// used hosts come first.
pub fn command(e: &HostEntry) -> Command {
    let host = e.host.clone();
    let mut c =
        Command::handler(&format!("ssh.host:{}", e.host), "SSH", &format!("Connect to {}", e.label), move |_, cx| connect(cx, &host));
    let mut words: Vec<&str> = vec!["remote", "server"];
    words.extend([e.host.as_str()].into_iter().filter(|h| *h != e.label));
    words.extend(e.detail.as_deref());
    let computer = if e.plain { None } else { crate::routes::computer(&HostRef::Ssh(e.host.clone())) };
    words.extend(computer.iter().flat_map(|c| &c.routes).map(|r| r.host.label()));
    c = c.keywords(&words);
    let live = if e.plain { None } else { live_detail(&HostRef::Ssh(e.host.clone())) };
    let detail = match (&e.detail, e.plain) {
        _ if live.is_some() => live,
        (Some(d), true) => Some(format!("{d} · plain SSH")),
        (Some(d), false) => Some(d.clone()),
        (None, true) => Some("plain SSH".into()),
        (None, false) => (e.label != e.host).then(|| e.host.clone()),
    };
    c.detail = detail.map(Into::into);
    c.only_when_searched = true;
    c
}

/// The palette's command for a host that was typed rather than listed.
pub fn typed_command(host: &str) -> Command {
    let h = host.to_string();
    let mut c = Command::handler(&format!("ssh.host:{host}"), "SSH", &format!("Connect to {host}"), move |_, cx| connect(cx, &h));
    c.detail = Some("not in your hosts".into());
    c
}

/// The hosts to suggest when asking for one: (host, label).
fn known_hosts(cx: &App) -> Vec<(String, String)> {
    listed(cx).into_iter().map(|e| (e.host, e.label)).collect()
}

/// "SSH: Connect to a custom host…": ask for an address (your hosts are
/// suggested) and connect, without adding it to the list.
pub fn ask_connect(window: &mut gpui::Window, cx: &mut App) {
    let field = Field::host("host", "Host", known_hosts(cx))
        .placeholder("user@example.com, or an alias from ~/.ssh/config")
        .help("Connects once; \"SSH: Add a host to the list…\" keeps it");
    let a = Ask::new("Connect to a host", vec![field], |answers, _, cx| connect(cx, &answers["host"]));
    crate::command_palette::ask(window, cx, a);
}

/// Ask for a host (yours suggested) and open a new session there in a tab
/// of the active window, whatever `ssh.open_in` says (the new-tab menu's
/// "Another host…").
pub fn ask_new_tab(window: &mut gpui::Window, cx: &mut App) {
    let field = Field::host("host", "Host", known_hosts(cx))
        .placeholder("user@example.com, or an alias from ~/.ssh/config")
        .help("Opens a new tab there");
    let a = Ask::new("New tab on a host", vec![field], |answers, _, cx| {
        let host = HostRef::Ssh(answers["host"].clone());
        open(cx, OpenRequest { host, attach: AttachMode::New, conn: None, place: OpenIn::Tab });
    });
    crate::command_palette::ask(window, cx, a);
}

/// "SSH: Add a host to the list…": ask for the address, a name and how to connect,
/// then keep it in `ssh.hosts`.
pub fn ask_add_host(window: &mut gpui::Window, cx: &mut App) {
    let fields = vec![
        Field::host("host", "Address", Vec::new())
            .placeholder("user@example.com, or an alias from ~/.ssh/config")
            .help("What ssh is given"),
        Field::text("name", "Name").optional().placeholder("Shown instead of the address (optional)"),
        Field::choice(
            "how",
            "How to connect",
            vec![
                (
                    "goatty".into(),
                    "With goatty".into(),
                    "goattyd on the host: sessions survive disconnects, goatty's shell there too".into(),
                ),
                ("plain".into(), "Plain SSH".into(), "ssh in a local session: nothing is installed on the host".into()),
            ],
        ),
    ];
    let a = Ask::new("Add a host", fields, |answers, _, cx| {
        let host = answers["host"].clone();
        let name = Some(answers["name"].trim().to_string()).filter(|n| !n.is_empty() && *n != host);
        let plain = answers["how"] == "plain";
        AppSettings::update(cx, |s| {
            s.ssh.edit(&host, true, |h| {
                h.name = name.clone();
                h.plain = plain;
            })
        });
        let label = name.unwrap_or_else(|| host.clone());
        toast::show(
            cx,
            Toast::success(format!("Added {label} to your hosts"))
                .body(format!(
                    "It's in the host switcher{} and in Settings → Hosts.",
                    crate::ui::context_menu::shortcut_hint("connect_to_host", cx)
                ))
                .action("Connect", move |_, cx| connect(cx, &host))
                .key("ssh.add_host"),
        );
    });
    crate::command_palette::ask(window, cx, a);
}

#[cfg(test)]
mod tests {
    use goatty_config::SshHost;

    use super::*;

    #[test]
    fn round_trip_times() {
        use std::time::Duration;
        assert_eq!(format_rtt(Duration::from_micros(420)), "0.4 ms");
        assert_eq!(format_rtt(Duration::from_micros(23_400)), "23 ms");
        assert_eq!(format_rtt(Duration::from_millis(1234)), "1.2 s");
    }

    /// A refused password or host key is shown, never asked for again.
    #[test]
    fn only_an_older_goattyd_is_tried_again() {
        assert!(!repairs_itself(&anyhow::anyhow!("Host key verification failed.")));
        assert!(!repairs_itself(&anyhow::anyhow!("me@box: Permission denied (publickey,password).").context("box")));
        let platform = goatty_client::remote::Platform { os: "linux".into(), arch: "x86_64".into() };
        assert!(!repairs_itself(&goatty_client::RemoteProblem::NotInstalled { host: "box".into(), platform }.into()));
        let mismatch = goatty_client::VersionMismatch { daemon_protocol: Some(16), daemon_version: None, daemon_is_newer: false };
        assert!(repairs_itself(&goatty_client::RemoteProblem::Incompatible { host: "box".into(), mismatch, probe: None }.into()));
    }

    #[test]
    fn hosts_behind_command_ids() {
        assert_eq!(HostRef::from_command_id(LOCAL_ID), Some(HostRef::Local));
        assert_eq!(HostRef::from_command_id("ssh.host:pi@10.0.0.5"), Some(HostRef::Ssh("pi@10.0.0.5".into())));
        assert_eq!(HostRef::from_command_id("tabs.new"), None);
        assert_eq!(HostRef::from_command_id(&command(&entry("box")).id), Some(HostRef::Ssh("box".into())));
        assert_eq!(HostRef::from_command_id(&typed_command("u@h").id), Some(HostRef::Ssh("u@h".into())));
    }

    fn entry(host: &str) -> HostEntry {
        HostEntry { host: host.into(), label: host.into(), detail: None, plain: false, discovered: true }
    }

    #[test]
    fn added_hosts_and_discovered_ones_merge() {
        let mut s = ClientSettings::default();
        s.ssh.hosts = vec![
            SshHost { host: "pi@10.0.0.5".into(), name: Some("Pi".into()), ..Default::default() },
            SshHost { host: "nas".into(), name: None, plain: true },
        ];
        let found = vec![
            ConfigHost { alias: "nas".into(), hostname: Some("192.168.1.2".into()), user: Some("admin".into()), ..Default::default() },
            ConfigHost { alias: "box".into(), ..Default::default() },
        ];
        let e = entries(&s, &found);
        let summary: Vec<_> = e.iter().map(|e| (e.host.as_str(), e.label.as_str(), e.plain, e.discovered)).collect();
        assert_eq!(summary, [("pi@10.0.0.5", "Pi", false, false), ("nas", "nas", true, true), ("box", "box", false, true)]);
        assert_eq!(e[1].detail.as_deref(), Some("admin@192.168.1.2"));
        // Without discovery, a discovered host's settings make it a host of its own.
        s.ssh.discover = false;
        let hosts: Vec<_> = entries(&s, &found).into_iter().map(|e| (e.host, e.discovered)).collect();
        assert_eq!(hosts, [("pi@10.0.0.5".to_string(), false), ("nas".to_string(), false)]);
    }
}
