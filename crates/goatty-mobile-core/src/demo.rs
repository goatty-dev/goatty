//! A host that isn't there: what "Look around" shows before there's a real
//! one. A small goattyd inside the app, without a network, speaks the real
//! protocol, so everything around it works as with any other host. Its
//! programs only pretend: nothing that's typed leaves the phone or runs.

use std::io::{self, PipeReader, PipeWriter, Write};
use std::sync::{Arc, LazyLock};
use std::time::{Duration, Instant};

use goatty_client::{RemoteProcess, RemoteProcessControl, RemoteShell, SshTarget};
use goatty_proto::{
    ClientMsg, Frame, HostInfo, SaveOutcome, ServerMsg, SessionId, SessionInfo, WinSize, WorkspaceInfo, WorkspaceLayout, WorkspaceUid,
    encode, read_msg,
};
use parking_lot::{Condvar, Mutex};

use crate::demo_setup::Setup;
use crate::hosts::Host;
use crate::now_unix;
use crate::workspace::layout::{Axis, Node};
use crate::workspace::saved::{Layout, SavedTab, VERSION, now_ms};

/// The demo's id among the hosts. Real ones are longer.
pub const ID: &str = "demo";
/// Its first workspace.
pub const UID: WorkspaceUid = WorkspaceUid(0xde30);
const SECOND: WorkspaceUid = WorkspaceUid(0xde31);
const HOME: &str = "/home/guest";

pub fn host() -> Host {
    Host { id: ID.into(), name: "Demo".into(), ..Host::new("demo", crate::hosts::SSH_PORT, "guest") }
}

pub fn target() -> SshTarget {
    SshTarget::with_shell("demo", Arc::new(Demo(let_go())))
}

/// End the connection for good. A terminal somebody still holds keeps it, and
/// it would come back and take the next one's place.
pub fn let_go() -> u64 {
    let mut w = WORLD.world.lock();
    (w.visit, w.out) = (w.visit + 1, None);
    WORLD.news.notify_all();
    w.visit
}

/// As it was at first. Its last connection is closed.
pub fn start_over() {
    let mut w = WORLD.world.lock();
    // Counted on, or the end of the last connection would be the next one's.
    let (link, visit) = (w.link + 1, w.visit + 1);
    *w = World { link, visit, ..World::new() };
    WORLD.news.notify_all();
}

/// What runs in a session.
enum Program {
    Shell {
        line: String,
        last: Option<String>,
        escape: u8,
    },
    /// Lines written, of a test run that never fails.
    Tests(u32),
    Agent(Agent),
}

enum Agent {
    Asks,
    /// Percent.
    Works(u32),
    Waits(String),
    Thinks,
}

struct Session {
    id: SessionId,
    title: String,
    cwd: String,
    process: &'static str,
    size: WinSize,
    /// Everything it wrote.
    log: Vec<u8>,
    attached: bool,
    created: u64,
    program: Program,
    /// When it goes on by itself.
    due: Option<Instant>,
}

struct Space {
    info: WorkspaceInfo,
    json: String,
}

struct World {
    sessions: Vec<Session>,
    spaces: Vec<Space>,
    next: u64,
    seq: u64,
    out: Option<flume::Sender<Frame>>,
    /// Counts the connections; only the newest one is served.
    link: u64,
    /// Counts the times somebody came to look.
    visit: u64,
    setup: Setup,
}

struct Shared {
    world: Mutex<World>,
    news: Condvar,
}

/// One for as long as the app runs, like a real host's.
static WORLD: LazyLock<Shared> = LazyLock::new(|| Shared { world: Mutex::new(World::new()), news: Condvar::new() });

fn prompt(cwd: &str) -> String {
    format!("\x1b[32mguest@demo\x1b[0m \x1b[34m{}\x1b[0m $ ", cwd.replacen(HOME, "~", 1))
}

fn title(text: &str) -> String {
    format!("\x1b]0;{text}\x07")
}

const FILES: &[(&str, &str)] = &[
    ("README.md", "# Weather\r\n\r\nShows the weather where you are.\r\n\r\n    cargo run -- berlin\r\n"),
    ("Cargo.toml", "[package]\r\nname = \"weather\"\r\nversion = \"0.2.0\"\r\nedition = \"2024\"\r\n"),
];

const TESTS: &[&str] = &[
    "parses_a_forecast",
    "rounds_temperatures",
    "knows_the_units",
    "asks_only_once_an_hour",
    "keeps_the_last_answer",
    "shows_rain",
    "shows_snow",
    "survives_no_network",
];

impl World {
    fn new() -> Self {
        let mut w = Self { sessions: vec![], spaces: vec![], next: 1, seq: 1, out: None, link: 0, visit: 0, setup: Setup::new() };
        let project = format!("{HOME}/weather");
        let shell = w.start_shell(project.clone());
        w.write(
            shell,
            "\x1b[1mThis is a demo.\x1b[0m Nothing here leaves your phone.\r\nType \x1b[33mhelp\x1b[0m to see what works.\r\n\r\n",
        );
        w.write(shell, &prompt(&project));
        let tests = w.start("cargo watch", "cargo", project.clone(), Program::Tests(0));
        w.write(tests, "\x1b[2J\x1b[H\x1b[1;32m     Running\x1b[0m unit tests\r\n\r\n");
        let agent = w.start("Fix the rounding", "claude", project.clone(), Program::Agent(Agent::Asks));
        w.write(agent, "> Temperatures below zero are rounded the wrong way.\r\n\r\n");
        w.write(
            agent,
            "\x1b[36m*\x1b[0m Read \x1b[1msrc/units.rs\x1b[0m\r\n\x1b[36m*\x1b[0m Found it: the cast cuts off instead of rounding.\r\n\r\n",
        );
        w.write(agent, "\x1b[31m- (t * 10.0) as i32\x1b[0m\r\n\x1b[32m+ (t * 10.0).round() as i32\x1b[0m\r\n\r\n");
        w.write(agent, "\x1b[1mMay I change src/units.rs?\x1b[0m\r\n  1. Yes\r\n  2. No\r\n\r\n");
        w.write(agent, "\x1b]7501;state=blocked:kind=permission:app=claude-code:title=RWRpdCBzcmMvdW5pdHMucnM\x07");
        let notes = w.start_shell(HOME.into());
        w.write(notes, &prompt(HOME));
        let other = w.start_shell(HOME.into());
        w.write(other, &prompt(HOME));

        let tab = |id, tree| SavedTab { id, name: None, tree, floating: vec![], plain: None, detached_at: None };
        let split = Node::Split { axis: Axis::Vertical, children: vec![Node::Leaf(shell), Node::Leaf(tests)], sizes: vec![0.6, 0.4] };
        let main = Layout {
            version: VERSION,
            tabs: vec![tab(1, split), tab(2, Node::Leaf(agent))],
            detached: vec![SavedTab { name: Some("Notes".into()), detached_at: Some(now_ms()), ..tab(3, Node::Leaf(notes)) }],
        };
        let second = Layout { version: VERSION, tabs: vec![tab(4, Node::Leaf(other))], detached: vec![] };
        w.add_space(UID, "Weather".into(), &main);
        w.add_space(SECOND, "Homelab".into(), &second);
        w.spaces[0].info.active += 1;
        w
    }

    fn add_space(&mut self, uid: WorkspaceUid, name: String, layout: &Layout) -> usize {
        let id = self.next;
        self.next += 1;
        self.spaces.push(Space {
            info: WorkspaceInfo {
                id,
                uid,
                name,
                name_updated_at: now_ms(),
                revision: 1,
                tabs: layout.tabs.len() as u32,
                sessions: layout.sessions(),
                views: 0,
                active: now_ms(),
                peers: vec![],
            },
            json: serde_json::to_string(layout).unwrap_or_default(),
        });
        self.spaces.len() - 1
    }

    fn start(&mut self, title_text: &str, process: &'static str, cwd: String, program: Program) -> SessionId {
        let id = self.next;
        self.next += 1;
        let due = matches!(program, Program::Tests(_)).then(|| Instant::now() + Duration::from_secs(1));
        self.sessions.push(Session {
            id,
            title: title_text.into(),
            cwd,
            process,
            size: WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 },
            log: title(title_text).into_bytes(),
            attached: false,
            created: now_unix(),
            program,
            due,
        });
        id
    }

    fn start_shell(&mut self, cwd: String) -> SessionId {
        self.start("Shell", "bash", cwd, Program::Shell { line: String::new(), last: None, escape: 0 })
    }

    fn send(&self, msg: &ServerMsg) {
        if let (Some(out), Ok(frame)) = (&self.out, encode(msg)) {
            let _ = out.send(frame);
        }
    }

    fn session(&mut self, id: SessionId) -> Option<&mut Session> {
        self.sessions.iter_mut().find(|s| s.id == id)
    }

    fn write(&mut self, id: SessionId, text: &str) {
        let Some(s) = self.session(id) else { return };
        s.log.extend_from_slice(text.as_bytes());
        // Enough for a screen and some scrolling.
        if s.log.len() > 256 << 10 {
            let from = s.log.len() - (128 << 10);
            let cut = s.log[from..].iter().position(|&b| b == b'\n').map_or(from, |n| from + n + 1);
            s.log.drain(..cut);
        }
        if s.attached {
            self.send(&ServerMsg::Output { session: id, data: text.as_bytes().to_vec() });
        }
    }

    fn end(&mut self, id: SessionId, code: u32) {
        self.sessions.retain(|s| s.id != id);
        for s in &mut self.spaces {
            s.info.sessions.retain(|&s| s != id);
        }
        self.send(&ServerMsg::Exited { session: id, code: Some(code) });
        self.changed();
    }

    fn list(&self) -> Vec<WorkspaceInfo> {
        self.spaces.iter().map(|s| s.info.clone()).collect()
    }

    fn changed(&mut self) {
        self.seq += 1;
        self.send(&ServerMsg::WorkspacesChanged { seq: self.seq, list: self.list() });
    }

    fn layout(&self, at: usize) -> WorkspaceLayout {
        let s = &self.spaces[at];
        WorkspaceLayout { id: s.info.id, revision: s.info.revision, json: s.json.clone(), sessions: s.info.sessions.clone() }
    }

    fn attached(&mut self, req: u32, id: SessionId, size: WinSize) {
        let Some(s) = self.session(id) else {
            return self.send(&ServerMsg::Error { req: Some(req), message: format!("no session {id}") });
        };
        (s.attached, s.size) = (true, size);
        let mut snapshot = b"\x1bc".to_vec();
        snapshot.extend_from_slice(&s.log);
        let (name, cwd) = (s.process.to_string(), s.cwd.clone());
        self.send(&ServerMsg::SizeControl { session: id, size: WinSize { cell_width: 0, cell_height: 0, ..size }, controlling: true });
        self.send(&ServerMsg::Attached { req, session: id, snapshot });
        self.send(&ServerMsg::Process { session: id, name: Some(name) });
        self.send(&ServerMsg::Cwd { session: id, cwd: Some(cwd) });
    }

    // ---- the programs ----

    fn input(&mut self, id: SessionId, data: &[u8]) {
        for c in String::from_utf8_lossy(data).chars() {
            let Some(s) = self.session(id) else { return };
            match &mut s.program {
                Program::Shell { .. } => self.shell_key(id, c),
                Program::Tests(_) if c == '\x03' => return self.end(id, 130),
                Program::Tests(_) => {}
                Program::Agent(_) => self.agent_key(id, c),
            }
        }
    }

    fn shell_key(&mut self, id: SessionId, c: char) {
        let Some(s) = self.session(id) else { return };
        let cwd = s.cwd.clone();
        let Program::Shell { line, last, escape } = &mut s.program else { return };
        // Arrow keys: only "up" does something.
        match (*escape, c) {
            (0, '\x1b') => return *escape = 1,
            (1, '[' | 'O') => return *escape = 2,
            (1, _) => return *escape = 0,
            (2, 'A') => {
                *escape = 0;
                let Some(old) = last.clone() else { return };
                let text = format!("{}{old}", "\x08 \x08".repeat(line.chars().count()));
                *line = old;
                return self.write(id, &text);
            }
            (2, c) => {
                if c.is_ascii_alphabetic() || c == '~' {
                    *escape = 0;
                }
                return;
            }
            _ => {}
        }
        match c {
            '\r' | '\n' => {
                let command = std::mem::take(line);
                if !command.trim().is_empty() {
                    *last = Some(command.clone());
                }
                self.write(id, "\r\n");
                self.command(id, command.trim());
            }
            '\x7f' | '\x08' => {
                if line.pop().is_some() {
                    self.write(id, "\x08 \x08");
                }
            }
            // To the end of the line, where it is already.
            '\x05' => {}
            '\x15' => {
                let text = "\x08 \x08".repeat(line.chars().count());
                line.clear();
                self.write(id, &text);
            }
            '\x03' => {
                line.clear();
                self.write(id, &format!("^C\r\n{}", prompt(&cwd)));
            }
            '\x0c' => {
                let text = format!("\x1b[2J\x1b[H{}{line}", prompt(&cwd));
                self.write(id, &text);
            }
            '\x04' if line.is_empty() => {
                self.write(id, "exit\r\n");
                self.end(id, 0);
            }
            c if !c.is_control() => {
                line.push(c);
                self.write(id, &c.to_string());
            }
            _ => {}
        }
    }

    fn command(&mut self, id: SessionId, command: &str) {
        let Some(cwd) = self.session(id).map(|s| s.cwd.clone()) else { return };
        let (name, rest) = command.split_once(' ').map_or((command, ""), |(n, r)| (n, r.trim()));
        let inside = cwd.ends_with("/weather");
        let out = match name {
            "" => String::new(),
            "help" => "ls, cd, cat, echo, pwd, whoami, colors, clear, exit\r\nOn a real host it's your own shell, with everything you have there.\r\n".into(),
            "pwd" => format!("{cwd}\r\n"),
            "whoami" => "guest\r\n".into(),
            "echo" => format!("{}\r\n", rest.trim_matches(['"', '\''])),
            "clear" => "\x1b[2J\x1b[3J\x1b[H".into(),
            "ls" if inside => format!("{}  \x1b[1;34msrc\x1b[0m\r\n", FILES.iter().map(|(n, _)| *n).collect::<Vec<_>>().join("  ")),
            "ls" => "\x1b[1;34mweather\x1b[0m\r\n".into(),
            "cd" => {
                let to = match rest.trim_end_matches('/') {
                    "" | "~" | ".." => Some(HOME.to_string()),
                    "weather" | "~/weather" => Some(format!("{HOME}/weather")),
                    _ => None,
                };
                match to {
                    Some(to) => {
                        if let Some(s) = self.session(id) {
                            s.cwd.clone_from(&to);
                        }
                        self.send(&ServerMsg::Cwd { session: id, cwd: Some(to) });
                        String::new()
                    }
                    None => format!("cd: {rest}: No such directory\r\n"),
                }
            }
            "cat" => match FILES.iter().find(|(n, _)| inside && *n == rest) {
                Some((_, text)) => (*text).into(),
                None => format!("cat: {rest}: No such file\r\n"),
            },
            "colors" => {
                let row = |from: u32| (from..from + 8).map(|c| format!("\x1b[48;5;{c}m    ")).collect::<String>();
                format!("{}\x1b[0m\r\n{}\x1b[0m\r\n", row(0), row(8))
            }
            "exit" => return self.end(id, 0),
            _ => format!("{name}: this demo doesn't know that. Try \x1b[33mhelp\x1b[0m.\r\n"),
        };
        let cwd = self.session(id).map(|s| s.cwd.clone()).unwrap_or(cwd);
        self.write(id, &format!("{out}{}", prompt(&cwd)));
    }

    fn agent_key(&mut self, id: SessionId, c: char) {
        const NEXT: &str = "\r\n> ";
        let Some(s) = self.session(id) else { return };
        let Program::Agent(agent) = &mut s.program else { return };
        match agent {
            Agent::Asks if matches!(c, '1' | 'y' | '\r') => {
                *agent = Agent::Works(0);
                s.due = Some(Instant::now() + Duration::from_millis(400));
                self.write(id, "\x1b[36m*\x1b[0m Changed src/units.rs\r\n\x1b[36m*\x1b[0m Running the tests\r\n\x1b]7501;state=working:app=claude-code\x07");
            }
            Agent::Asks if matches!(c, '2' | 'n' | '\x1b' | '\x03') => {
                *agent = Agent::Waits(String::new());
                self.write(id, &format!("I left the file as it was.\r\n{NEXT}\x1b]7501;state=idle:app=claude-code\x07"));
            }
            Agent::Waits(line) => match c {
                '\r' if !line.trim().is_empty() => {
                    *agent = Agent::Thinks;
                    s.due = Some(Instant::now() + Duration::from_secs(2));
                    self.write(id, "\r\n\r\n\x1b[36m*\x1b[0m Thinking\r\n\x1b]7501;state=working:app=claude-code\x07");
                }
                '\x7f' | '\x08' => {
                    if line.pop().is_some() {
                        self.write(id, "\x08 \x08");
                    }
                }
                c if !c.is_control() => {
                    line.push(c);
                    self.write(id, &c.to_string());
                }
                _ => {}
            },
            _ => {}
        }
    }

    /// Whatever is due by now. Returns when the next thing is.
    fn go_on(&mut self) -> Option<Instant> {
        let now = Instant::now();
        let due: Vec<SessionId> = self.sessions.iter().filter(|s| s.due.is_some_and(|t| t <= now)).map(|s| s.id).collect();
        for id in due {
            let Some(s) = self.session(id) else { continue };
            let (text, next) = match &mut s.program {
                Program::Tests(n) => {
                    let i = *n as usize;
                    *n += 1;
                    match TESTS.get(i) {
                        Some(t) => (format!("test {t} ... \x1b[32mok\x1b[0m\r\n"), Some(700)),
                        None => (format!("\r\ntest result: \x1b[32mok\x1b[0m. {} passed\r\n", TESTS.len()), None),
                    }
                }
                Program::Agent(a @ Agent::Works(_)) => {
                    let Agent::Works(percent) = a else { continue };
                    *percent += 5;
                    if *percent >= 100 {
                        *a = Agent::Waits(String::new());
                        ("\x1b]9;4;0\x07\x1b[36m*\x1b[0m All 8 tests pass.\r\n\r\n> \x1b]7501;state=done:app=claude-code\x07".into(), None)
                    } else {
                        (format!("\x1b]9;4;1;{percent}\x07"), Some(250))
                    }
                }
                Program::Agent(a) => {
                    *a = Agent::Waits(String::new());
                    ("I'm only part of this demo. On your own host, the agent you use there answers.\r\n\r\n> \x1b]7501;state=done:app=claude-code\x07".into(), None)
                }
                Program::Shell { .. } => (String::new(), None),
            };
            s.due = next.map(|ms| now + Duration::from_millis(ms));
            self.write(id, &text);
        }
        self.sessions.iter().filter_map(|s| s.due).min()
    }

    // ---- the protocol ----

    fn answer(&mut self, msg: ClientMsg) {
        match msg {
            ClientMsg::Hello { version, .. } => self.send(&ServerMsg::Hello {
                // Demo is an in-process fake host that doesn't implement v21
                // StateSync/StatusOnly/WatchSessions/streaming-zstd; speak v20.
                version: version.min(goatty_proto::LOW_NET_SINCE - 1),
                daemon_pid: std::process::id(),
                host: HostInfo {
                    hostname: "demo".into(),
                    user: "guest".into(),
                    os: "linux".into(),
                    daemon_version: crate::DAEMON_VERSION.into(),
                },
            }),
            ClientMsg::Ping { nonce } => self.send(&ServerMsg::Pong { nonce }),
            ClientMsg::ListSessions { req } => {
                let info = |s: &Session| SessionInfo {
                    id: s.id,
                    pid: None,
                    title: s.title.clone(),
                    cwd: Some(s.cwd.clone()),
                    cols: s.size.cols,
                    rows: s.size.rows,
                    attached: s.attached.into(),
                    created_unix: s.created,
                    process: Some(s.process.into()),
                };
                let list = self.sessions.iter().map(info).collect();
                self.send(&ServerMsg::Sessions { req, list });
            }
            ClientMsg::Create { req, size, cwd, .. } => {
                let id = self.start_shell(cwd.unwrap_or_else(|| HOME.into()));
                let text = self.session(id).map(|s| prompt(&s.cwd)).unwrap_or_default();
                self.write(id, &text);
                self.attached(req, id, size);
            }
            ClientMsg::Attach { req, session, size, .. } => self.attached(req, session, size),
            ClientMsg::Detach { session } => {
                if let Some(s) = self.session(session) {
                    s.attached = false;
                }
            }
            ClientMsg::Input { session, data } => self.input(session, &data),
            ClientMsg::InputV2 { session, seq, data, .. } => {
                self.input(session, &data);
                self.send(&ServerMsg::InputAck { session, ack_seq: seq });
            }
            ClientMsg::Resize { session, size } => {
                if let Some(s) = self.session(session) {
                    s.size = size;
                }
            }
            ClientMsg::Kill { req, session } => {
                self.send(&ServerMsg::Ok { req });
                self.end(session, 0);
            }
            ClientMsg::FetchHistory { req, session, before, .. } => {
                self.send(&ServerMsg::History { req, session, before, first: before, oldest: before, data: vec![] });
            }
            ClientMsg::StatPath { req, .. } => self.send(&ServerMsg::PathStat { req, info: None }),
            ClientMsg::ListWorkspaces { req } => self.send(&ServerMsg::Workspaces { req, seq: self.seq, list: self.list() }),
            ClientMsg::JoinWorkspace { req, id, .. } => {
                let last = || self.spaces.iter().enumerate().max_by_key(|(_, s)| s.info.active).map(|(i, _)| i);
                let Some(at) = self.spaces.iter().position(|s| Some(s.info.id) == id).or_else(last) else { return };
                self.joined(req, at);
            }
            ClientMsg::CreateWorkspace { req, uid, name, .. } => {
                let uid = uid.unwrap_or_else(WorkspaceUid::random);
                let at = self.spaces.iter().position(|s| s.info.uid == uid).unwrap_or_else(|| {
                    let name = name.unwrap_or_else(|| format!("Workspace {}", self.spaces.len() + 1));
                    self.add_space(uid, name, &Layout { version: VERSION, ..Layout::default() })
                });
                self.joined(req, at);
            }
            ClientMsg::SaveWorkspace { req, id, base, tabs, sessions, json, .. } => {
                let only = self.spaces.len() == 1;
                let outcome = match self.spaces.iter().position(|s| s.info.id == id) {
                    None => SaveOutcome::Gone,
                    Some(at) if self.spaces[at].info.revision != base => SaveOutcome::Conflict(self.layout(at)),
                    Some(at) => {
                        let s = &mut self.spaces[at];
                        s.info.revision += 1;
                        (s.info.tabs, s.info.sessions, s.json, s.info.active) = (tabs, sessions, json, now_ms());
                        let revision = s.info.revision;
                        if s.info.sessions.is_empty() && !only {
                            self.spaces.remove(at);
                        }
                        SaveOutcome::Saved { revision }
                    }
                };
                self.send(&ServerMsg::WorkspaceSaved { req, outcome });
                self.changed();
            }
            ClientMsg::RenameWorkspace { req, id, name, updated_at } => {
                if let Some(s) = self.spaces.iter_mut().find(|s| s.info.id == id) {
                    (s.info.name, s.info.name_updated_at) = (name, updated_at);
                }
                self.send(&ServerMsg::Ok { req });
                self.changed();
            }
            ClientMsg::CloseWorkspace { req, id } => {
                if self.spaces.len() > 1 {
                    self.spaces.retain(|s| s.info.id != id);
                }
                self.send(&ServerMsg::Ok { req });
                self.changed();
            }
            ClientMsg::GetWorkspace { req, id } => {
                let layout = self.spaces.iter().position(|s| s.info.id == id).map(|at| self.layout(at));
                self.send(&ServerMsg::WorkspaceLayout { req, layout });
            }
            ClientMsg::SetWorkspacePeers { req, .. } => self.send(&ServerMsg::Ok { req }),
            ClientMsg::ReadFile { req, .. } => {
                self.send(&ServerMsg::Error { req: Some(req), message: "The demo has no files to send.".into() });
            }
            ClientMsg::Run { req, size, cwd, argv, .. } => {
                let id = self.start(&argv.join(" "), "demo", cwd.unwrap_or_else(|| HOME.into()), Program::Tests(0));
                let text = format!("This is where \x1b[1m{}\x1b[0m would run.\r\n\r\n", argv.join(" "));
                self.write(id, &text);
                self.attached(req, id, size);
            }
            ClientMsg::GetHostSettings { req } => self.send_settings(req),
            ClientMsg::SetHostSettings { req, json, apply } => {
                let issues = self.setup.set(&json, apply);
                let generation = self.setup.generation();
                self.send(&ServerMsg::HostSettingsApplied { req, issues, diff: vec![], applied: apply, generation });
            }
            ClientMsg::Rollback { req, generation } => {
                self.setup.roll_back(generation);
                self.send_settings(req);
            }
            ClientMsg::ReloadShells { req } => {
                let count = self.sessions.iter().filter(|s| matches!(s.program, Program::Shell { .. })).count() as u32;
                self.send(&ServerMsg::ShellsReloaded { req, count });
            }
            ClientMsg::Plugin { req, request } => {
                let reply = self.setup.plugin(&request);
                self.send(&match reply {
                    Ok(reply) => ServerMsg::Plugin { req, reply },
                    Err(message) => ServerMsg::Error { req: Some(req), message },
                });
            }
            ClientMsg::Shell { req, request } => {
                let reply = self.setup.shell(&request);
                self.send(&match reply {
                    Ok(reply) => ServerMsg::Shell { req, reply },
                    Err(message) => ServerMsg::Error { req: Some(req), message },
                });
            }
            ClientMsg::Shared { req, .. } => {
                self.send(&ServerMsg::Error { req: Some(req), message: "The demo shares nothing.".into() });
            }
            _ => {}
        }
    }

    fn send_settings(&self, req: u32) {
        let (json, generation) = (self.setup.json(), self.setup.generation());
        self.send(&ServerMsg::HostSettings { req, json, issues: vec![], env_overrides: vec![], generation });
    }

    fn joined(&mut self, req: u32, at: usize) {
        self.spaces[at].info.active = now_ms();
        let (info, layout) = (self.spaces[at].info.clone(), self.layout(at));
        self.send(&ServerMsg::Joined { req, info, layout });
        self.changed();
    }
}

#[derive(Debug)]
struct Demo(u64);

struct Control(u64);

impl RemoteProcessControl for Control {
    fn wait(&mut self, _timeout: Duration) -> Option<i32> {
        None
    }

    fn kill(&mut self) {
        let mut w = WORLD.world.lock();
        if w.link == self.0 {
            w.out = None;
        }
        WORLD.news.notify_all();
    }
}

fn write_out(frames: &flume::Receiver<Frame>, mut to: PipeWriter) {
    for f in frames {
        if to.write_all(&f).is_err() {
            return;
        }
    }
}

fn serve(mut from: PipeReader, link: u64) {
    while let Ok(msg) = read_msg::<_, ClientMsg>(&mut from) {
        let mut w = WORLD.world.lock();
        // Another connection took over.
        if w.link != link || w.out.is_none() {
            return;
        }
        w.answer(msg);
        WORLD.news.notify_all();
    }
}

fn run(link: u64) {
    let mut w = WORLD.world.lock();
    while w.link == link && w.out.is_some() {
        match w.go_on() {
            Some(t) => drop(WORLD.news.wait_until(&mut w, t)),
            None => WORLD.news.wait(&mut w),
        }
    }
}

impl RemoteShell for Demo {
    fn exec(&self, _command: &str, _interactive: bool) -> anyhow::Result<RemoteProcess> {
        let (from, stdin) = io::pipe()?;
        let (stdout, to) = io::pipe()?;
        let (out, frames) = flume::unbounded();
        let link = {
            let mut w = WORLD.world.lock();
            anyhow::ensure!(w.visit == self.0, "the demo is over");
            w.sessions.iter_mut().for_each(|s| s.attached = false);
            w.out = Some(out);
            w.link += 1;
            WORLD.news.notify_all();
            w.link
        };
        std::thread::Builder::new().name("goatty-demo".into()).spawn(move || run(link))?;
        std::thread::Builder::new().name("goatty-demo-in".into()).spawn(move || serve(from, link))?;
        std::thread::Builder::new().name("goatty-demo-out".into()).spawn(move || write_out(&frames, to))?;
        Ok(RemoteProcess {
            stdin: Box::new(stdin),
            stdout: Box::new(stdout),
            stderr: Box::new(io::empty()),
            control: Box::new(Control(link)),
        })
    }
}
