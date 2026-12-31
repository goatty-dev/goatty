//! Terminals on hosts without goattyd.
//!
//! A [`PlainHost`] stands in for goattyd inside the app. It answers goatty's
//! protocol itself, and each of its sessions is a shell with a terminal on
//! the SSH login. The rest of the app needs no second way to do things: tabs,
//! splits, scrollback and workspaces work as with a real goattyd.
//!
//! What it can't do is outlive the connection. When the SSH login ends, its
//! shells end with it, and every session is reported as exited. Clients can
//! come and go meanwhile, like with goattyd.

mod session;
mod workspaces;

use std::collections::HashMap;
use std::io::{self, BufReader, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::Result;
use goatty_proto::{ClientMsg, Frame, HostInfo, ReqId, ServerMsg, SessionId, WinSize, encode, read_msg};
use goatty_ssh::Size;
use parking_lot::Mutex;

use crate::session::Session;
use crate::workspaces::Workspaces;

/// Frames waiting for a client. A client that stops reading stops the
/// shells, and through SSH the programs in them.
const QUEUE: usize = 256;

/// Tells a client's writer to stop, once it wrote what came before. Real
/// frames are never empty.
const STOP: &[u8] = &[];

/// What to start in a new terminal.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Start {
    pub size: Size,
    /// Start here, if the folder is there.
    pub cwd: Option<String>,
    /// Run this first, then go on with the shell.
    pub command: Option<String>,
}

impl Start {
    /// The command for the host's `sh`, or `None` for the login shell.
    pub fn command_line(&self) -> Option<String> {
        if self.cwd.is_none() && self.command.is_none() {
            return None;
        }
        // Whatever the login shell is, `sh` understands this. The command
        // runs in the user's own shell with its settings, because programs
        // are often only in the PATH that those set. That shell then turns
        // into the one to work in: were it to end, the terminal would have
        // no program in front, and the next shell couldn't take its place.
        let mut script = String::new();
        let mut args = String::new();
        if let Some(dir) = &self.cwd {
            script += r#"cd -- "$1" 2>/dev/null; "#;
            args += &format!(" {}", quote(dir));
        }
        script += r#"exec "${SHELL:-/bin/sh}" -l"#;
        if let Some(command) = &self.command {
            script += &format!(r#" -i -c "${}""#, 1 + usize::from(self.cwd.is_some()));
            args += &format!(" {}", quote(&format!("{command}\nexec \"${{SHELL:-/bin/sh}}\" -l")));
        }
        Some(format!("sh -c {} sh{args}", quote(&script)))
    }
}

fn quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', r"'\''"))
}

/// A terminal that was started.
pub struct Shell {
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub control: Box<dyn Control>,
}

pub trait Control: Send + Sync {
    fn resize(&self, size: Size);
    /// End it. Its stdout ends too.
    fn kill(&self);
    /// Its exit code, once stdout ended. `None`: the connection was lost, or
    /// something ended it.
    fn code(&self) -> Option<i32>;
}

/// Starts terminals on the host. Called on threads that may wait.
pub trait Starter: Send + Sync {
    fn start(&self, start: &Start) -> Result<Shell>;
}

impl Control for goatty_ssh::Control {
    fn resize(&self, size: Size) {
        goatty_ssh::Control::resize(self, size);
    }

    fn kill(&self) {
        goatty_ssh::Control::kill(self);
    }

    fn code(&self) -> Option<i32> {
        self.wait(Duration::from_secs(1))
    }
}

impl From<goatty_ssh::Exec> for Shell {
    fn from(e: goatty_ssh::Exec) -> Self {
        Self { stdin: Box::new(e.stdin), stdout: Box::new(e.stdout), control: Box::new(e.control) }
    }
}

/// The client that is connected now.
struct Client {
    n: u64,
    out: Out,
    /// It asked about workspaces, so it hears of changes.
    watching: AtomicBool,
}

/// What to run on connect. It's asked each time, so it can change.
pub type OnConnect = Box<dyn Fn() -> Option<String> + Send + Sync>;

/// See the crate's documentation.
pub struct PlainHost {
    me: Weak<Self>,
    info: HostInfo,
    starter: Box<dyn Starter>,
    on_connect: OnConnect,
    sessions: Mutex<HashMap<SessionId, Arc<Session>>>,
    workspaces: Mutex<Workspaces>,
    next: AtomicU64,
    client: Mutex<Option<Arc<Client>>>,
}

impl PlainHost {
    /// `on_connect`: run this in a terminal that is opened while there's no
    /// other one, `tmux new -A` for example.
    pub fn new(hostname: &str, user: &str, on_connect: OnConnect, starter: Box<dyn Starter>) -> Arc<Self> {
        Arc::new_cyclic(|me| Self {
            me: me.clone(),
            info: HostInfo { hostname: hostname.into(), user: user.into(), ..HostInfo::default() },
            starter,
            on_connect,
            sessions: Mutex::default(),
            workspaces: Mutex::default(),
            next: AtomicU64::new(1),
            client: Mutex::new(None),
        })
    }

    /// How many shells are open.
    pub fn open_shells(&self) -> usize {
        self.sessions.lock().len()
    }

    /// Connect a client: what it writes, and what it reads. A client that
    /// was connected before is let go. Shells keep running without one.
    pub fn connect(&self) -> io::Result<(Pipe, Pipe, Hangup)> {
        let (to_host, from_client) = pipe();
        let (to_client, from_host) = pipe();
        let (out, frames) = flume::bounded::<Frame>(QUEUE);
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let gone = Arc::<AtomicBool>::default();
        let client = Arc::new(Client { n, out: Out { frames: out, gone: gone.clone() }, watching: AtomicBool::new(false) });
        self.let_go(None);
        *self.client.lock() = Some(client.clone());

        std::thread::Builder::new().name("plain-writer".into()).spawn(move || {
            let mut to_client = to_client;
            loop {
                let next = if gone.load(Ordering::Acquire) { frames.try_recv().ok() } else { frames.recv().ok() };
                let Some(f) = next else { return };
                if f.is_empty() || to_client.write_all(&f).is_err() {
                    return;
                }
            }
        })?;
        let me = self.me.upgrade().ok_or(io::ErrorKind::BrokenPipe)?;
        std::thread::Builder::new().name("plain-reader".into()).spawn(move || {
            let mut from = BufReader::new(from_client);
            while let Ok(msg) = read_msg::<_, ClientMsg>(&mut from) {
                me.handle(&client, msg);
            }
            me.let_go(Some(client.n));
        })?;
        let hangup = Hangup { to_host: to_host.tx.clone(), to_client: from_host.rx.clone(), host: self.me.clone(), n };
        Ok((to_host, from_host, hangup))
    }

    /// Client `n` is gone (or whichever is there).
    fn let_go(&self, n: Option<u64>) {
        let gone = {
            let mut client = self.client.lock();
            if n.is_some_and(|n| client.as_ref().is_some_and(|c| c.n != n)) {
                return;
            }
            client.take()
        };
        if let Some(gone) = gone {
            // First, or a session that waits for this client would keep the others waiting.
            gone.out.close();
            for s in self.all() {
                s.unsubscribe(gone.n);
            }
            self.workspaces.lock().nobody_looks();
        }
    }

    fn all(&self) -> Vec<Arc<Session>> {
        self.sessions.lock().values().cloned().collect()
    }

    fn get(&self, id: SessionId) -> Option<Arc<Session>> {
        self.sessions.lock().get(&id).cloned()
    }

    fn with_workspaces<R>(&self, f: impl FnOnce(&mut Workspaces, &dyn Fn(SessionId) -> bool) -> R) -> R {
        let alive: Vec<SessionId> = self.sessions.lock().keys().copied().collect();
        f(&mut self.workspaces.lock(), &|id| alive.contains(&id))
    }

    fn announce_workspaces(&self) {
        let Some(client) = self.client.lock().clone().filter(|c| c.watching.load(Ordering::Relaxed)) else { return };
        let (list, seq) = self.with_workspaces(|w, alive| (w.list(alive), w.version()));
        client.out.send(&ServerMsg::WorkspacesChanged { seq, list });
    }

    /// Start a terminal and show it to `client`.
    fn create(&self, client: &Client, req: ReqId, size: WinSize, cwd: Option<String>, command: Option<String>) -> Result<()> {
        let command = command.or_else(|| {
            let first = self.sessions.lock().is_empty();
            first.then(|| (self.on_connect)()).flatten().map(|c| c.trim().to_string()).filter(|c| !c.is_empty())
        });
        let shell = self.starter.start(&Start { size: session::ssh_size(size), cwd, command })?;
        let id = self.next.fetch_add(1, Ordering::Relaxed);
        let me = self.me.clone();
        let ended = move |id, lost| {
            let Some(me) = me.upgrade() else { return };
            me.sessions.lock().remove(&id);
            let changed = me.with_workspaces(|w, alive| w.session_ended(id, alive));
            if changed {
                me.announce_workspaces();
            }
            // The client connects again, and learns whether the login is
            // still there.
            if lost {
                me.let_go(None);
            }
        };
        let session = Session::new(id, size, shell);
        self.sessions.lock().insert(id, session.clone());
        session.subscribe(client.n, &client.out, req, size, goatty_proto::StreamOpts::REMOTE.history);
        session.run(ended)
    }

    fn handle(&self, client: &Arc<Client>, msg: ClientMsg) {
        let reply = |m: ServerMsg| {
            client.out.send(&m);
        };
        let refuse = |req: ReqId, why: String| reply(ServerMsg::Error { req: Some(req), message: why });
        match msg {
            ClientMsg::Hello { version, .. } => {
                // Plain SSH shells don't run goattyd's v21 StateSync / StatusOnly /
                // WatchSessions / streaming-zstd machinery; speak v20 cleanly.
                let max_v = goatty_proto::LOW_NET_SINCE - 1;
                let version = goatty_proto::negotiate(version.min(max_v)).unwrap_or(max_v);
                reply(ServerMsg::Hello { version, daemon_pid: std::process::id(), host: self.info.clone() });
            }
            ClientMsg::ListSessions { req } => {
                let mut list: Vec<_> = self.all().iter().map(|s| s.info()).collect();
                list.sort_by_key(|s| s.id);
                reply(ServerMsg::Sessions { req, list });
            }
            ClientMsg::Create { req, size, .. } | ClientMsg::Run { req, size, .. } | ClientMsg::Attach { req, size, .. }
                if !size.is_sane() =>
            {
                refuse(req, format!("a window of {} by {} is too large", size.cols, size.rows));
            }
            // Starting one asks the host, and maybe the user: not on this thread.
            ClientMsg::Create { req, size, cwd, .. } => self.create_soon(client, req, size, cwd, None),
            ClientMsg::Run { req, size, cwd, argv, .. } => {
                let command = argv.iter().map(|a| quote(a)).collect::<Vec<_>>().join(" ");
                self.create_soon(client, req, size, cwd, Some(command));
            }
            ClientMsg::Attach { req, session, size, opts } => match self.get(session) {
                Some(s) => s.subscribe(client.n, &client.out, req, size, opts.history),
                None => refuse(req, format!("no session {session}")),
            },
            ClientMsg::Detach { session } => {
                if let Some(s) = self.get(session) {
                    s.unsubscribe(client.n);
                }
            }
            ClientMsg::Input { session, data } => {
                if let Some(s) = self.get(session) {
                    s.input(data);
                }
            }
            ClientMsg::SendInput { req, session, data } => match self.get(session) {
                Some(s) => {
                    s.input(data);
                    reply(ServerMsg::Ok { req });
                }
                None => refuse(req, format!("no session {session}")),
            },
            ClientMsg::Resize { session, size } => {
                if let Some(s) = self.get(session).filter(|_| size.is_sane()) {
                    s.resize(size);
                }
            }
            ClientMsg::SetPalette { session, colors } => {
                if let Some(s) = self.get(session) {
                    s.set_palette(&colors);
                }
            }
            ClientMsg::FetchHistory { req, session, before, count } => match self.get(session) {
                Some(s) => reply(s.history(req, before, count)),
                None => refuse(req, format!("no session {session}")),
            },
            ClientMsg::Kill { req, session } => match self.get(session) {
                Some(s) => {
                    s.kill();
                    reply(ServerMsg::Ok { req });
                }
                None => refuse(req, format!("no session {session}")),
            },
            ClientMsg::Shutdown { req } => {
                for s in self.all() {
                    s.kill();
                }
                reply(ServerMsg::Ok { req });
            }
            ClientMsg::Ping { nonce } => reply(ServerMsg::Pong { nonce }),
            // The client is in the same process: nothing to save or to pace,
            // and nobody to share the size with.
            ClientMsg::Ack { .. } | ClientMsg::Compress { .. } | ClientMsg::Rtt { .. } | ClientMsg::TakeSize { .. } => {}
            ClientMsg::StatPath { req, .. } => reply(ServerMsg::PathStat { req, info: None }),

            ClientMsg::ListWorkspaces { req } => {
                client.watching.store(true, Ordering::Relaxed);
                let (list, seq) = self.with_workspaces(|w, alive| (w.list(alive), w.version()));
                reply(ServerMsg::Workspaces { req, seq, list });
            }
            ClientMsg::JoinWorkspace { req, view, id } => {
                client.watching.store(true, Ordering::Relaxed);
                let (info, layout) = self.with_workspaces(|w, alive| w.join(view, id, alive));
                reply(ServerMsg::Joined { req, info, layout });
                self.announce_workspaces();
            }
            ClientMsg::CreateWorkspace { req, view, uid, name, name_updated_at } => {
                client.watching.store(true, Ordering::Relaxed);
                let (info, layout) = self.with_workspaces(|w, alive| w.create(view, uid, name.as_deref(), name_updated_at, alive));
                reply(ServerMsg::Joined { req, info, layout });
                self.announce_workspaces();
            }
            ClientMsg::LeaveWorkspace { view } => {
                let left = self.workspaces.lock().leave(view);
                if left {
                    self.announce_workspaces();
                }
            }
            ClientMsg::SaveWorkspace { req, view, id, base, tabs, sessions, json } => {
                let saved = self.with_workspaces(|w, alive| w.save(view, id, base, tabs, sessions, json, alive));
                match saved {
                    Ok(saved) => {
                        reply(ServerMsg::WorkspaceSaved { req, outcome: saved.outcome });
                        if let Some(layout) = saved.others {
                            reply(ServerMsg::LayoutChanged { by: view, layout });
                        }
                        if saved.list {
                            self.announce_workspaces();
                        }
                    }
                    Err(why) => refuse(req, why),
                }
            }
            ClientMsg::RenameWorkspace { req, id, name, updated_at } => {
                let done = self.workspaces.lock().rename(id, &name, updated_at);
                self.workspace_done(client, req, done);
            }
            ClientMsg::SetWorkspacePeers { req, id, peers } => {
                let done = self.workspaces.lock().set_peers(id, peers);
                self.workspace_done(client, req, done);
            }
            ClientMsg::CloseWorkspace { req, id } => {
                let done = self.workspaces.lock().close(id);
                self.workspace_done(client, req, done);
            }
            ClientMsg::GetWorkspace { req, id } => {
                let layout = self.with_workspaces(|w, alive| w.get(id, alive));
                reply(ServerMsg::WorkspaceLayout { req, layout });
            }

            ClientMsg::GetHostSettings { req }
            | ClientMsg::SetHostSettings { req, .. }
            | ClientMsg::ListGenerations { req }
            | ClientMsg::Rollback { req, .. }
            | ClientMsg::ReloadShells { req }
            | ClientMsg::Plugin { req, .. }
            | ClientMsg::Shell { req, .. }
            | ClientMsg::Restart { req, .. }
            | ClientMsg::Net { req, .. }
            | ClientMsg::ReadFile { req, .. }
            | ClientMsg::Shared { req, .. }
            | ClientMsg::Platform { req }
            | ClientMsg::InstallDaemon { req, .. } => refuse(req, "This needs goattyd on the host.".into()),
            ClientMsg::RetiredSaveLayout
            | ClientMsg::RetiredClaimLayout
            | ClientMsg::RetiredListLayouts
            | ClientMsg::RetiredClaimLayoutId
            | ClientMsg::RetiredReleaseLayout
            | ClientMsg::SetStreamMode { .. }
            | ClientMsg::StateAck { .. }
            | ClientMsg::EvictConnection { .. }
            | ClientMsg::WatchSessions { .. }
            | ClientMsg::WatchLook => {}
            ClientMsg::SetStreamPolicy { .. } => reply(ServerMsg::StreamPolicy { compression: goatty_proto::CompressionMode::None }),
            ClientMsg::InputV2 { session, seq, data, .. } => {
                if let Some(s) = self.get(session) {
                    s.input(data);
                    reply(ServerMsg::InputAck { session, ack_seq: seq });
                }
            }
            ClientMsg::AttachResume { req, session, size, opts, .. } => match self.get(session) {
                Some(s) => s.subscribe(client.n, &client.out, req, size, opts.history),
                None => refuse(req, format!("no session {session}")),
            },
        }
    }

    fn workspace_done(&self, client: &Client, req: ReqId, done: Result<bool, String>) {
        match done {
            Ok(changed) => {
                client.out.send(&ServerMsg::Ok { req });
                if changed {
                    self.announce_workspaces();
                }
            }
            Err(message) => {
                client.out.send(&ServerMsg::Error { req: Some(req), message });
            }
        }
    }

    fn create_soon(&self, client: &Arc<Client>, req: ReqId, size: WinSize, cwd: Option<String>, command: Option<String>) {
        let Some(me) = self.me.upgrade() else { return };
        let c = client.clone();
        let started = std::thread::Builder::new().name("plain-start".into()).spawn(move || {
            if let Err(e) = me.create(&c, req, size, cwd, command) {
                c.out.send(&ServerMsg::Error { req: Some(req), message: format!("{e:#}") });
            }
        });
        if let Err(e) = started {
            client.out.send(&ServerMsg::Error { req: Some(req), message: e.to_string() });
        }
    }
}

impl Drop for PlainHost {
    fn drop(&mut self) {
        for s in self.sessions.get_mut().values() {
            s.kill();
        }
    }
}

/// The way to a client. Sending waits while the client is behind, but never
/// for one that was let go: a session is locked while it sends.
#[derive(Clone)]
pub(crate) struct Out {
    frames: flume::Sender<Frame>,
    gone: Arc<AtomicBool>,
}

impl Out {
    /// Encode and queue. `false`: the client is gone.
    pub fn send(&self, msg: &ServerMsg) -> bool {
        let mut frame = match encode(msg) {
            Ok(f) => f,
            Err(e) => {
                log::error!("encode: {e}");
                return true;
            }
        };
        while !self.gone.load(Ordering::Acquire) {
            match self.frames.send_timeout(frame, Duration::from_millis(100)) {
                Ok(()) => return true,
                Err(flume::SendTimeoutError::Timeout(f)) => frame = f,
                Err(flume::SendTimeoutError::Disconnected(_)) => return false,
            }
        }
        false
    }

    /// Nothing more goes to it after what is queued.
    fn close(&self) {
        self.gone.store(true, Ordering::Release);
        // Wakes the writer if it waits. With a full queue it doesn't, and
        // looks at `gone` by itself.
        let _ = self.frames.try_send(STOP.into());
    }
}

/// One end of a pipe inside the app: written to, or read from.
pub struct Pipe {
    tx: Arc<Mutex<Option<flume::Sender<Vec<u8>>>>>,
    rx: Arc<Mutex<Option<flume::Receiver<Vec<u8>>>>>,
    now: io::Cursor<Vec<u8>>,
}

fn pipe() -> (Pipe, Pipe) {
    let (tx, rx) = flume::bounded(QUEUE);
    let end = |tx, rx| Pipe { tx: Arc::new(Mutex::new(tx)), rx: Arc::new(Mutex::new(rx)), now: io::Cursor::default() };
    (end(Some(tx), None), end(None, Some(rx)))
}

impl Write for Pipe {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        // Not locked while it waits, so that a hangup gets through.
        let tx = self.tx.lock().clone().ok_or(io::ErrorKind::BrokenPipe)?;
        tx.send(buf.to_vec()).map_err(|_| io::ErrorKind::BrokenPipe)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Read for Pipe {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if buf.is_empty() {
            return Ok(0);
        }
        loop {
            let n = self.now.read(buf)?;
            if n > 0 {
                return Ok(n);
            }
            let Some(rx) = self.rx.lock().clone() else { return Ok(0) };
            match rx.recv() {
                Ok(next) => self.now = io::Cursor::new(next),
                Err(_) => return Ok(0),
            }
        }
    }
}

/// Ends a client's connection from outside.
pub struct Hangup {
    to_host: Arc<Mutex<Option<flume::Sender<Vec<u8>>>>>,
    to_client: Arc<Mutex<Option<flume::Receiver<Vec<u8>>>>>,
    host: Weak<PlainHost>,
    n: u64,
}

impl Hangup {
    pub fn hang_up(&self) {
        self.to_host.lock().take();
        self.to_client.lock().take();
        if let Some(host) = self.host.upgrade() {
            host.let_go(Some(self.n));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn what_the_host_runs() {
        let size = Size { cols: 80, rows: 24, width: 0, height: 0 };
        let start = |cwd: Option<&str>, command: Option<&str>| {
            Start { size, cwd: cwd.map(Into::into), command: command.map(Into::into) }.command_line()
        };
        assert_eq!(start(None, None), None);
        assert_eq!(start(Some("/it's"), None).unwrap(), r#"sh -c 'cd -- "$1" 2>/dev/null; exec "${SHELL:-/bin/sh}" -l' sh '/it'\''s'"#);
        assert_eq!(
            start(None, Some("tmux new -A")).unwrap(),
            "sh -c 'exec \"${SHELL:-/bin/sh}\" -l -i -c \"$1\"' sh 'tmux new -A\nexec \"${SHELL:-/bin/sh}\" -l'"
        );
        assert!(start(Some("/a"), Some("b")).unwrap().contains(r#"-c "$2""#));
    }
}
