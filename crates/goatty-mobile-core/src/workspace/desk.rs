//! The open workspace on the network: joining it on its hosts, saving, taking
//! what others changed, and attaching its terminals.
//!
//! State changes happen under [`Shared::desk`], which is never held while
//! waiting for a host. What waits runs on threads of its own and checks
//! afterwards that the same workspace is still open ([`Desk::turn`]).

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use goatty_client::{Connection, ReplyLost, WorkspaceEvent, WorkspaceSink};
use goatty_proto::{SaveOutcome, SessionId, ViewId, WorkspaceInfo, WorkspaceLayout, WorkspacePeer, WorkspaceUid};
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use super::Event;
use super::catalog::{KnownWorkspace, is_peer};
use super::saved;
use super::slice::{After, SaveFailure, Slice};
use super::tabs::{HostTabs, Open, Placement};
use crate::computers::Searches;
use crate::conn::HostConn;
use crate::hosts::{Host, Way};
use crate::icons::ProgramIcon;
use crate::notices::Notices;
use crate::pane::{CellSize, Pane};
use crate::platform::Topic;
use crate::settings::SizeOnOpen;
use crate::setup::Setups;
use crate::sync::Sync;
use crate::{CoreError, Ctx, files, now_unix};

/// Where data is dear, a pane keeps its place for this long after leaving
/// the screen: people switch back and forth.
const GRACE: Duration = Duration::from_secs(15);
/// After this long in the background, another window may have the size.
const YIELD_AFTER: Duration = Duration::from_secs(30);
/// Tries to save on top of somebody else's changes when leaving.
const LAST_SAVES: usize = 5;

type Session = (String, SessionId);

/// What to do once the workspace is there.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Then {
    /// Show it; an empty one gets a shell.
    Show,
    Tab(u64),
    Session(SessionId),
    Shell {
        cwd: Option<String>,
    },
}

/// Where the user wants to go, until they are there.
#[derive(Debug, Clone)]
pub(crate) struct Goal {
    pub host: String,
    /// `None`: whichever the host used last.
    pub uid: Option<WorkspaceUid>,
    pub then: Then,
    pub error: Option<String>,
    /// Its shell is being started.
    running: bool,
    /// Tells it from the next one.
    n: u64,
}

impl Goal {
    pub fn new(host: String, uid: Option<WorkspaceUid>, then: Then) -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        Self { host, uid, then, error: None, running: false, n: NEXT.fetch_add(1, Ordering::Relaxed) }
    }
}

/// `recent.json`: where the user was.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub(crate) struct Recent {
    pub uid: Option<WorkspaceUid>,
    pub name: String,
    pub host: String,
    pub tab: u64,
    pub session: SessionId,
    pub at: u64,
    /// The terminal's size, to ask for the right one before anything is drawn.
    pub area: Option<(u32, u32, u32, u32)>,
}

#[derive(Default)]
pub(crate) struct Desk {
    pub open: Option<Open>,
    pub goal: Option<Goal>,
    /// Counts the workspaces opened and left.
    turn: u64,
    /// The terminal's whole area, and whether splits show side by side in it.
    area: Option<CellSize>,
    splits: bool,
    visible: Vec<Session>,
    /// When a pane left the screen.
    left: HashMap<Session, Instant>,
    sizes: HashMap<Session, CellSize>,
    attaching: HashSet<Session>,
    /// Panes this file attached, and may drop.
    managed: HashSet<u64>,
    /// Hosts whose part is still being made: empty isn't over yet.
    fresh: HashSet<String>,
    pub note: Option<String>,
    recent: Recent,
    background_since: Option<Instant>,
    yielded: bool,
}

pub(crate) struct Shared {
    pub ctx: Arc<Ctx>,
    pub conns: Mutex<HashMap<String, Arc<HostConn>>>,
    /// Open terminals, in the order they were opened.
    pub panes: Mutex<Vec<Arc<Pane>>>,
    pub desk: Mutex<Desk>,
    pub notices: Mutex<Notices>,
    /// The settings the user's hosts share.
    pub sync: Sync,
    pub setups: Setups,
    pub searches: Searches,
    recent_file: PathBuf,
    /// This app's one view, to goattyd.
    view: ViewId,
}

struct Sink {
    ctx: Arc<Ctx>,
    host: String,
}

impl WorkspaceSink for Sink {
    fn workspace(&self, conn: usize, event: WorkspaceEvent) {
        self.ctx.send(Event::Workspace { host: self.host.clone(), conn, event });
    }
}

enum Join {
    There(u64),
    Make { uid: WorkspaceUid, name: String, at: u64 },
}

pub(crate) fn spawn(name: &str, f: impl FnOnce() + Send + 'static) {
    if let Err(e) = std::thread::Builder::new().name(name.into()).spawn(f) {
        log::error!("starting a thread: {e}");
    }
}

/// Whether asking again later may help: the host itself said nothing.
fn is_link_trouble(e: &anyhow::Error, conn: &Connection) -> bool {
    e.downcast_ref::<ReplyLost>().is_some() || !conn.is_connected()
}

impl Desk {
    fn size_for(&self, host: &str, session: SessionId) -> CellSize {
        let key = (host.to_string(), session);
        if let Some(&size) = self.sizes.get(&key) {
            return size;
        }
        let area = self.area();
        if !self.splits {
            return area;
        }
        let tab = self.open.as_ref().and_then(|o| o.tab(o.tab_of(host, session)?)).map(|(_, t)| t);
        let floating = tab.and_then(|t| t.floating.iter().find(|f| f.session == session)).map(|f| f.rect());
        let tiled = || tab?.tree.layout(super::layout::Rect::FULL).0.into_iter().find(|(s, _)| *s == session).map(|(_, r)| r);
        floating.or_else(tiled).map_or(area, |r| area.part(r.w, r.h))
    }

    pub fn area(&self) -> CellSize {
        self.area.unwrap_or(CellSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 })
    }

    fn part(&mut self, host: &str) -> Option<&mut HostTabs> {
        self.open.as_mut()?.host_mut(host)
    }

    pub fn is_visible(&self, host: &str, session: SessionId) -> bool {
        self.visible.iter().any(|(h, s)| h == host && *s == session)
    }

    /// The panes on screen, or the one that will be.
    fn wanted_first(&self) -> Vec<Session> {
        if !self.visible.is_empty() {
            return self.visible.clone();
        }
        self.open.as_ref().and_then(Open::front).map(|(h, _, s)| (h, s)).into_iter().collect()
    }
}

impl Shared {
    pub fn new(ctx: Arc<Ctx>, events: flume::Receiver<Event>) -> Arc<Self> {
        let recent_file = ctx.dir.join("recent.json");
        let mut recent: Recent = files::load(&recent_file);
        // From before every host's Main had an id of its own.
        if recent.uid.is_some_and(WorkspaceUid::is_main) {
            recent.uid = Some(ctx.catalog.lock().uid_on(&recent.host, WorkspaceUid::MAIN));
        }
        let area = recent.area.map(|(cols, rows, cell_width, cell_height)| CellSize { cols, rows, cell_width, cell_height });
        let me = Arc::new(Self {
            sync: Sync::load(&ctx.dir),
            setups: Setups::default(),
            searches: Searches::default(),
            ctx,
            conns: Mutex::default(),
            panes: Mutex::default(),
            desk: Mutex::new(Desk { recent, area, ..Desk::default() }),
            notices: Mutex::default(),
            recent_file,
            view: saved::new_id(),
        });
        let weak = Arc::downgrade(&me);
        spawn("goatty-workspace", move || look_after(&weak, &events));
        me
    }

    pub fn conn(&self, id: &str) -> Arc<HostConn> {
        self.conns.lock().entry(id.to_string()).or_insert_with(|| HostConn::new(self.ctx.clone(), id)).clone()
    }

    pub fn pane_of(&self, host: &str, session: SessionId) -> Option<Arc<Pane>> {
        self.panes.lock().iter().find(|p| p.host.id == host && p.session() == session).cloned()
    }

    /// The saved hosts, only one for each goattyd: `first`, or else the one
    /// that's connected, or was last.
    pub fn one_way(&self, first: Option<&str>) -> Vec<String> {
        let saved = self.ctx.hosts.lock().all().iter().map(|h| (h.id.clone(), h.last_used)).collect::<Vec<_>>();
        let open: Vec<String> = self.desk.lock().open.iter().flat_map(|o| o.hosts.iter().map(|h| h.host.clone())).collect();
        // A new way knows nothing yet that another one could tell.
        let known = |id: &str| self.ctx.catalog.lock().host(id).is_some_and(|h| h.at > 0);
        let rank = |id: &str, used| (Some(id) == first, known(id), self.is_linked(id), open.iter().any(|o| o == id), used);
        let mut hosts: Vec<_> = saved.into_iter().map(|(id, used)| (rank(&id, used), id)).collect();
        hosts.sort_by_key(|h| std::cmp::Reverse(h.0));
        self.ctx.one_of_each(hosts.into_iter().map(|h| h.1).collect())
    }

    pub(super) fn is_linked(&self, host: &str) -> bool {
        self.conns.lock().get(host).and_then(|c| c.connection()).is_some_and(|c| c.is_connected())
    }

    /// Whether that's the open workspace.
    pub(super) fn is_workspace(&self, open: &Open, uid: WorkspaceUid) -> bool {
        let catalog = self.ctx.catalog.lock();
        catalog.canonical(open.uid) == catalog.canonical(uid)
    }

    /// The Main workspace may be named after a host that left it.
    fn rename_main(&self, d: &mut Desk) {
        let Some(open) = &mut d.open else { return };
        let catalog = self.ctx.catalog.lock();
        if let Some(first) = open.hosts.first().filter(|_| catalog.wire_uid(open.uid).is_main()) {
            let uid = catalog.uid_on(&first.host, WorkspaceUid::MAIN);
            if let Some(g) = d.goal.as_mut().filter(|g| g.uid == Some(open.uid)) {
                g.uid = Some(uid);
            }
            open.uid = uid;
        }
    }

    /// A host of the open workspace that leads to the same goattyd as `host`.
    fn twin(&self, open: &Open, host: &str) -> Option<String> {
        open.hosts.iter().find(|h| h.host != host && self.ctx.is_same(&h.host, host)).map(|h| h.host.clone())
    }

    /// The other way to a host of the open workspace takes over when the one
    /// in use is gone.
    fn change_ways(self: &Arc<Self>) {
        let lost: Vec<String> = {
            let d = self.desk.lock();
            d.open.iter().flat_map(|o| o.hosts.iter().map(|h| h.host.clone())).collect()
        };
        for host in lost.iter().filter(|h| !self.is_linked(h)) {
            let others: Vec<String> = self.conns.lock().keys().filter(|h| !lost.contains(h)).cloned().collect();
            let twin = others.into_iter().find(|o| self.is_linked(o) && self.ctx.is_same(host, o));
            if let Some(twin) = twin {
                self.join(&twin);
            }
        }
    }

    fn saved_host(&self, id: &str) -> Option<Host> {
        self.ctx.hosts.lock().get(id).cloned()
    }

    pub fn host_label(&self, id: &str) -> String {
        self.saved_host(id).map(|h| h.label().to_string()).unwrap_or_default()
    }

    fn told(&self) {
        self.ctx.changed(Topic::Workspaces);
    }

    /// The start screen and the next start know what's open now.
    fn follow(&self) {
        let d = self.desk.lock();
        let Some(open) = &d.open else { return };
        for part in open.hosts.iter().filter(|h| h.joined) {
            self.note(open, part);
        }
    }

    fn note(&self, open: &Open, part: &HostTabs) {
        let mut catalog = self.ctx.catalog.lock();
        let known = KnownWorkspace {
            id: part.slice.id,
            uid: catalog.wire_uid(open.uid),
            name: open.name.clone(),
            name_updated_at: open.name_updated_at,
            active: saved::now_ms(),
            revision: part.slice.revision,
            layout: part.slice.mine.clone(),
            peers: vec![],
        };
        catalog.follow(&part.host, known);
    }

    // ---- opening ----

    /// The workspace somebody used last on `host`.
    fn last_used_on(&self, host: &str) -> Option<WorkspaceUid> {
        let catalog = self.ctx.catalog.lock();
        catalog.host(host)?.workspaces.iter().max_by_key(|w| (w.active, std::cmp::Reverse(w.id))).map(|w| catalog.uid_on(host, w.uid))
    }

    fn holding(&self, host: &str, session: SessionId) -> Option<WorkspaceUid> {
        let catalog = self.ctx.catalog.lock();
        catalog.host(host)?.workspaces.iter().find(|w| w.layout.sessions().contains(&session)).map(|w| catalog.uid_on(host, w.uid))
    }

    /// Go somewhere. Returns at once.
    pub fn go(self: &Arc<Self>, mut goal: Goal) {
        if let Some(way) = self.way_in_use(&goal.host) {
            goal.host = way;
        }
        let host = goal.host.clone();
        {
            let mut d = self.desk.lock();
            d.note = None;
            d.goal = Some(goal);
        }
        self.reach(&host, true);
        self.proceed();
        self.told();
    }

    /// A new workspace, on `host` at first.
    pub fn go_new(self: &Arc<Self>, host: String, name: Option<String>) {
        let host = self.way_in_use(&host).unwrap_or(host);
        self.leave();
        let uid = WorkspaceUid::random();
        let name = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()).unwrap_or_else(|| self.ctx.catalog.lock().next_name());
        {
            let mut d = self.desk.lock();
            d.turn += 1;
            d.fresh.insert(host.clone());
            let part = HostTabs { host: host.clone(), slice: Slice::default(), joined: false, joining: false };
            d.open = Some(Open::new(uid, name, saved::now_ms(), vec![part]));
        }
        self.go(Goal::new(host.clone(), Some(uid), Then::Shell { cwd: None }));
        self.join(&host);
    }

    /// Bring another host into the open workspace, with a shell there.
    pub fn go_add(self: &Arc<Self>, mut host: String) {
        host = self.way_in_use(&host).unwrap_or(host);
        let uid = {
            let mut d = self.desk.lock();
            let Some(open) = &d.open else { return };
            let uid = open.uid;
            if let Some(twin) = self.twin(open, &host) {
                host = twin;
            }
            if d.part(&host).is_none() {
                d.fresh.insert(host.clone());
                let part = HostTabs { host: host.clone(), slice: Slice::default(), joined: false, joining: false };
                if let Some(o) = &mut d.open {
                    o.hosts.push(part);
                }
            }
            uid
        };
        self.go(Goal::new(host.clone(), Some(uid), Then::Shell { cwd: None }));
        self.join(&host);
    }

    pub fn stop_going(&self) {
        let mut d = self.desk.lock();
        d.goal = None;
        // A part that was only being made, and never was.
        let unmade: Vec<String> = d.fresh.drain().collect();
        if let Some(o) = &mut d.open {
            o.hosts.retain(|h| h.joined || !unmade.contains(&h.host));
            if o.hosts.is_empty() {
                d.open = None;
                d.turn += 1;
            }
        }
        drop(d);
        self.told();
    }

    /// Show workspace `uid` as far as it's known, and join it where it's
    /// connected.
    fn show(self: &Arc<Self>, uid: WorkspaceUid, first: &str) {
        {
            let mut d = self.desk.lock();
            if let Some(open) = d.open.as_mut().filter(|o| self.is_workspace(o, uid)) {
                // It has no tabs there yet, so it was left out.
                if open.host(first).is_none()
                    && self.twin(open, first).is_none()
                    && let Some(w) = self.ctx.catalog.lock().part(first, uid)
                {
                    let slice = Slice::cached(w.id, w.layout.clone());
                    open.hosts.push(HostTabs { host: first.into(), slice, joined: false, joining: false });
                }
                drop(d);
                self.connect_for(first);
                return;
            }
        }
        self.leave();
        let (parts, name): (Vec<(String, KnownWorkspace)>, _) = {
            let catalog = self.ctx.catalog.lock();
            (catalog.parts(uid).into_iter().map(|(h, w)| (h.clone(), w.clone())).collect(), catalog.name(uid))
        };
        let ways = self.one_way(Some(first));
        // Every goattyd has some workspace, also if there's nothing in it.
        let parts = parts.into_iter().filter(|(h, w)| ways.contains(h) && (h == first || !w.layout.tabs.is_empty()));
        let hosts = parts.map(|(host, w)| HostTabs { host, slice: Slice::cached(w.id, w.layout), joined: false, joining: false });
        let (name, name_updated_at) = name.unwrap_or_default();
        let mut open = Open::new(uid, name, name_updated_at, hosts.collect());
        {
            let mut d = self.desk.lock();
            if d.recent.uid == Some(uid) {
                open.select(d.recent.tab);
            }
            d.turn += 1;
            d.open = Some(open);
        }
        self.connect_for(first);
        self.told();
    }

    /// Connect the open workspace's hosts.
    pub fn connect_parts(self: &Arc<Self>) {
        let front = self.desk.lock().open.as_ref().and_then(|o| o.front());
        if let Some((host, ..)) = front {
            self.connect_for(&host);
        }
    }

    /// Only the host that's wanted may ask the user something. The others
    /// would ask for a password over a shell somewhere else.
    fn connect_for(self: &Arc<Self>, wanted: &str) {
        let hosts: Vec<String> = self.desk.lock().open.iter().flat_map(|o| o.hosts.iter().map(|h| h.host.clone())).collect();
        for host in hosts {
            self.reach(&host, host == wanted);
            self.join(&host);
        }
    }

    /// One step towards the goal; called whenever something changed.
    fn proceed(self: &Arc<Self>) {
        let Some(mut goal) = self.desk.lock().goal.clone().filter(|g| !g.running && g.error.is_none()) else { return };
        let conn = self.conn(&goal.host);
        let uid = match goal.uid {
            Some(uid) => Some(uid),
            None => {
                let open = {
                    let d = self.desk.lock();
                    d.open.as_ref().filter(|o| o.host(&goal.host).is_some()).map(|o| o.uid)
                };
                match goal.then {
                    // Where it is already; else where one works there anyway.
                    Then::Session(s) => {
                        self.holding(&goal.host, s).or_else(|| if conn.has_listed() { self.last_used_on(&goal.host) } else { None })
                    }
                    Then::Shell { .. } => open.or_else(|| self.last_used_on(&goal.host)),
                    _ => self.last_used_on(&goal.host),
                }
            }
        };
        let Some(uid) = uid else {
            if conn.has_listed() {
                self.fail_goal("This host has no workspace.".into());
            }
            return;
        };
        self.show(uid, &goal.host);
        let (asked, then) = (goal.host.clone(), goal.then.clone());
        // What's open came over the other way.
        if let Some(twin) = self.desk.lock().open.as_ref().filter(|o| o.host(&goal.host).is_none()).and_then(|o| self.twin(o, &goal.host)) {
            goal.host = twin;
        }
        let host = goal.host.clone();
        let mut shell = None;
        {
            let mut d = self.desk.lock();
            let d = &mut *d;
            let (Some(open), Some(goal)) = (&mut d.open, &mut d.goal) else { return };
            // Several threads come here. Another one may have started the
            // shell already, or the user wants something else by now.
            if goal.running || goal.then != then || ![&host, &asked].contains(&&goal.host) || goal.uid.is_some_and(|u| u != uid) {
                return;
            }
            goal.uid = Some(uid);
            goal.host = host;
            let joined = open.host(&goal.host).is_some_and(|h| h.joined);
            let anywhere = open.host(&goal.host).is_none();
            let done = match goal.then.clone() {
                Then::Show if open.active().is_some() => true,
                Then::Show if joined => {
                    shell = Some(None);
                    false
                }
                Then::Tab(tab) if open.select(tab) => true,
                Then::Tab(tab) if joined || anywhere => {
                    if !open.reattach(Some(tab)) {
                        d.note = Some("That tab was closed.".into());
                    }
                    true
                }
                Then::Session(s) => match open.tab_of(&goal.host, s) {
                    Some(tab) => {
                        open.select(tab);
                        open.focus(tab, s);
                        true
                    }
                    None if joined => {
                        let detached =
                            open.host(&goal.host).and_then(|h| h.slice.mine.detached.iter().find(|t| t.contains_session(s))).map(|t| t.id);
                        match detached {
                            Some(tab) => {
                                open.reattach(Some(tab));
                                open.focus(tab, s);
                            }
                            None => drop(open.insert(&goal.host, s, Placement::Tab { after: None })),
                        }
                        true
                    }
                    None => false,
                },
                Then::Shell { cwd } if joined => {
                    shell = Some(cwd);
                    false
                }
                _ => false,
            };
            if done {
                d.goal = None;
            } else if shell.is_some() {
                goal.running = true;
            }
        }
        if let Some(cwd) = shell {
            let me = self.clone();
            spawn("goatty-shell", move || {
                let made = me.new_session(&goal.host, cwd, Placement::Tab { after: None });
                me.shell_started(&goal, made);
            });
        }
        self.settle();
    }

    /// `made`: the new session, if it found no place.
    fn shell_started(self: &Arc<Self>, goal: &Goal, made: Result<Option<SessionId>, CoreError>) {
        {
            let mut d = self.desk.lock();
            // The user may want something else by now.
            let Some(now) = d.goal.as_mut().filter(|g| g.n == goal.n) else { return };
            now.running = false;
            // `None`: the workspace went away meanwhile (`part_gone`).
            match (made, now.uid) {
                (Ok(Some(session)), None) => now.then = Then::Session(session),
                (Ok(_), _) => d.goal = None,
                (Err(_), None) => {}
                (Err(e), Some(_)) => now.error = Some(e.to_string()),
            }
        }
        self.settle();
        self.proceed();
    }

    fn fail_goal(&self, why: String) {
        if let Some(g) = &mut self.desk.lock().goal {
            (g.error, g.running) = (Some(why), false);
        }
        self.told();
    }

    /// Start a shell and put it somewhere. Blocks. Returns the session if
    /// the workspace was gone by then.
    pub fn new_session(self: &Arc<Self>, host: &str, cwd: Option<String>, place: Placement) -> Result<Option<SessionId>, CoreError> {
        self.new_program(host, cwd, None, place)
    }

    /// The same with a program instead of the shell.
    pub fn new_program(
        self: &Arc<Self>,
        host: &str,
        cwd: Option<String>,
        argv: Option<Vec<String>>,
        place: Placement,
    ) -> Result<Option<SessionId>, CoreError> {
        let (size, turn) = {
            let d = self.desk.lock();
            if !d.open.as_ref().and_then(|o| o.host(host)).is_some_and(|h| h.joined) {
                return Err(CoreError::NotConnected);
            }
            let area = d.area();
            let size = match place {
                Placement::Split { dir, .. } if d.splits => match dir.axis() {
                    super::layout::Axis::Horizontal => area.part(0.5, 1.0),
                    super::layout::Axis::Vertical => area.part(1.0, 0.5),
                },
                Placement::Floating { width, height, .. } if d.splits => area.part(width as f32 / 1000.0, height as f32 / 1000.0),
                _ => area,
            };
            (size, d.turn)
        };
        let pane = Pane::create(&self.conn(host), &self.ctx, size, cwd, argv)?;
        let session = pane.session();
        {
            let mut d = self.desk.lock();
            let d = &mut *d;
            // Meanwhile another workspace was opened: the shell stays among
            // what still runs.
            if d.turn != turn {
                pane.detach();
                return Ok(Some(session));
            }
            if let Some(open) = &mut d.open {
                let there = open.insert(host, session, place);
                if there.is_none() {
                    open.insert(host, session, Placement::Tab { after: None });
                }
            }
            d.fresh.remove(host);
            d.managed.insert(pane.id());
            // Before anybody sees a session without a pane and attaches a
            // second one, which would then get all the output.
            self.panes.lock().push(pane);
        }
        self.ctx.changed(Topic::Panes);
        self.settle();
        Ok(None)
    }

    // ---- joining and leaving ----

    /// Join the open workspace on `host` if it's time to.
    pub fn join(self: &Arc<Self>, host: &str) {
        let conn = self.conn(host);
        if !conn.has_listed() {
            return;
        }
        let Some(link) = conn.connection().filter(|c| c.is_connected()) else { return };
        let (how, turn) = {
            let mut d = self.desk.lock();
            let d = &mut *d;
            let Some(open) = &mut d.open else { return };
            let (uid, id, has_tabs) = {
                let catalog = self.ctx.catalog.lock();
                let has_tabs = catalog.parts(open.uid).iter().any(|(h, w)| *h == host && !w.layout.tabs.is_empty());
                (catalog.wire_uid(open.uid), catalog.part(host, open.uid).map(|w| w.id), has_tabs)
            };
            let (name, at) = (open.name.clone(), open.name_updated_at);
            if let Some(twin) = self.twin(open, host) {
                if let Some(at) = open.hosts.iter().position(|h| h.host == host) {
                    // One way is enough.
                    let old = open.ids();
                    let part = open.hosts.remove(at);
                    open.settle_active(&old);
                    if part.joined {
                        link.leave_workspace(self.view);
                    }
                    self.told();
                }
                if self.is_linked(&twin) {
                    return;
                }
                // The tabs are the same, and so are changes that wait there.
                if let Some(part) = open.host_mut(&twin) {
                    (part.host, part.joined, part.joining) = (host.to_string(), false, false);
                }
                if d.fresh.remove(&twin) {
                    d.fresh.insert(host.to_string());
                }
                if let Some(g) = d.goal.as_mut().filter(|g| g.host == twin) {
                    g.host = host.to_string();
                }
            }
            if open.host(host).is_none() {
                // Somebody brought this host in, or it wasn't known before.
                // Without tabs it would only be left again, and joined again
                // as soon as goattyd tells about that.
                let Some(id) = id.filter(|_| has_tabs) else { return };
                open.hosts.push(HostTabs {
                    host: host.into(),
                    slice: Slice::cached(id, saved::Layout::default()),
                    joined: false,
                    joining: false,
                });
            }
            let Some(part) = open.host_mut(host) else { return };
            if part.joined || part.joining {
                return;
            }
            let how = match id {
                Some(id) => Join::There(id),
                None if d.fresh.contains(host) => Join::Make { uid, name, at },
                None => {
                    self.part_gone(d, host);
                    return;
                }
            };
            part.joining = true;
            (how, d.turn)
        };
        let me = self.clone();
        let host = host.to_string();
        spawn("goatty-join", move || {
            // One after another: a view shows what it joined last.
            let _order = conn.view_order.lock();
            if me.desk.lock().turn != turn {
                return;
            }
            let sink = Arc::new(Sink { ctx: me.ctx.clone(), host: host.clone() });
            let joined = match how {
                Join::There(id) => link.join_workspace(me.view, Some(id), sink),
                Join::Make { uid, name, at } => link.create_workspace(me.view, Some(uid), Some(name), at, sink),
            };
            me.joined(&host, &link, turn, joined);
        });
    }

    fn joined(self: &Arc<Self>, host: &str, link: &Arc<Connection>, turn: u64, joined: anyhow::Result<(WorkspaceInfo, WorkspaceLayout)>) {
        let mut rename = None;
        // Of a workspace that's gone, goattyd shows the one used last instead.
        // That isn't ours to change.
        let other = joined.as_ref().is_ok_and(|(info, _)| {
            let d = self.desk.lock();
            d.turn == turn && d.open.as_ref().is_some_and(|o| self.ctx.catalog.lock().wire_uid(o.uid) != info.uid)
        });
        if other {
            link.leave_workspace(self.view);
            self.conn(host).refresh();
            self.part_gone(&mut self.desk.lock(), host);
            return;
        }
        if joined.as_ref().is_err_and(|e| !is_link_trouble(e, link)) {
            // Most likely it was closed since the list was read.
            self.conn(host).refresh();
            let mut d = self.desk.lock();
            let uid = d.open.as_ref().filter(|_| d.turn == turn).map(|o| o.uid);
            let listed = |uid| self.ctx.catalog.lock().part(host, uid).is_some();
            if uid.is_some_and(|uid| !listed(uid)) && !d.fresh.contains(host) {
                self.part_gone(&mut d, host);
                return;
            }
        }
        {
            let mut d = self.desk.lock();
            if d.turn != turn {
                if d.part(host).is_none() {
                    link.leave_workspace(self.view);
                }
                return;
            }
            let d = &mut *d;
            let Some(open) = &mut d.open else { return };
            let old = open.ids();
            let Some(part) = open.host_mut(host) else { return };
            part.joining = false;
            match joined {
                Ok((info, layout)) => {
                    part.joined = true;
                    part.slice.rejoined(&layout);
                    if info.name_updated_at > open.name_updated_at {
                        (open.name, open.name_updated_at) = (info.name, info.name_updated_at);
                    } else if info.name_updated_at < open.name_updated_at && info.name != open.name {
                        rename = Some((layout.id, open.name.clone(), open.name_updated_at));
                    }
                    open.settle_active(&old);
                }
                Err(e) if is_link_trouble(&e, link) => {}
                Err(e) => {
                    log::warn!("joining a workspace: {e:#}");
                    if let Some(g) = d.goal.as_mut().filter(|g| g.host == host) {
                        g.error = Some(format!("{e:#}"));
                    }
                }
            }
        }
        if let Some((id, name, at)) = rename {
            let link = link.clone();
            spawn("goatty-rename", move || drop(link.rename_workspace(id, name, at)));
        }
        self.publish_peers();
        self.settle();
        self.proceed();
    }

    /// A list came without the workspace that is open here. It may be from
    /// before that was made, so ask again.
    fn missing(self: &Arc<Self>, host: &str, id: goatty_proto::WorkspaceId, turn: u64) {
        let Some(link) = self.conn(host).connection() else { return };
        let (me, host) = (self.clone(), host.to_string());
        spawn("goatty-missing", move || {
            if !link.list_workspaces().is_ok_and(|list| list.iter().all(|w| w.id != id)) {
                return;
            }
            {
                let mut d = me.desk.lock();
                if d.turn != turn || d.part(&host).is_none_or(|p| !p.joined || p.slice.id != id) {
                    return;
                }
                me.part_gone(&mut d, &host);
            }
            me.sync_panes();
        });
    }

    /// The workspace has no part on this host anymore.
    fn part_gone(self: &Arc<Self>, d: &mut Desk, host: &str) {
        let Some(open) = &mut d.open else { return };
        let old = open.ids();
        open.hosts.retain(|h| h.host != host);
        open.settle_active(&old);
        if open.hosts.is_empty() {
            d.open = None;
            d.turn += 1;
            // Who asked for a shell doesn't care in which workspace.
            d.goal = d.goal.take().filter(|g| matches!(g.then, Then::Shell { .. }) && g.error.is_none() && !d.fresh.contains(host));
            if let Some(goal) = &mut d.goal {
                goal.uid = None;
                let (me, conn) = (self.clone(), self.conn(&goal.host));
                spawn("goatty-refresh", move || {
                    conn.refresh();
                    me.proceed();
                });
            } else {
                d.note = Some("This workspace was closed.".into());
            }
        }
        self.rename_main(d);
        self.told();
    }

    /// Stop showing the open workspace. What wasn't saved yet still is.
    pub fn leave(self: &Arc<Self>) {
        let open = {
            let mut d = self.desk.lock();
            d.turn += 1;
            d.fresh.clear();
            d.visible.clear();
            d.left.clear();
            d.open.take()
        };
        let Some(open) = open else { return };
        for part in open.hosts.into_iter().filter(|h| h.joined) {
            let conn = self.conn(&part.host);
            let Some(link) = conn.connection() else { continue };
            let view = self.view;
            spawn("goatty-leave", move || {
                let _order = conn.view_order.lock();
                let mut slice = part.slice;
                for _ in 0..LAST_SAVES {
                    if !matches!(save_once(&link, view, &mut slice), Some(After::Continue)) {
                        break;
                    }
                }
                // Another one may be joined by now, which left this one.
                if link.shown_workspace(view) == Some(slice.id) {
                    link.leave_workspace(view);
                }
            });
        }
        let gone = self.take_managed(&mut self.desk.lock(), |_| true);
        self.let_go(gone);
        self.told();
    }

    /// Take away the terminals nobody needs, for [`Self::let_go`]. Which ones
    /// is found out under the same lock, or a new one could be among them.
    fn take_managed(&self, d: &mut Desk, which: impl Fn(&Pane) -> bool) -> Vec<Arc<Pane>> {
        let mut panes = self.panes.lock();
        let gone: Vec<_> = panes.iter().filter(|p| d.managed.contains(&p.id()) && which(p)).cloned().collect();
        panes.retain(|p| !gone.iter().any(|g| g.id() == p.id()));
        for p in &gone {
            d.managed.remove(&p.id());
            d.sizes.insert((p.host.id.clone(), p.session()), p.wanted_size());
        }
        gone
    }

    fn let_go(&self, gone: Vec<Arc<Pane>>) {
        for p in &gone {
            p.detach();
        }
        if !gone.is_empty() {
            self.ctx.changed(Topic::Panes);
        }
    }

    /// Every host tells the others' names to clients that don't know them,
    /// and forgets those that have no tabs in the workspace anymore.
    fn publish_peers(self: &Arc<Self>) {
        let uid;
        let parts: Vec<(String, u64, u32)> = {
            let d = self.desk.lock();
            let Some(open) = &d.open else { return };
            let parts = open.hosts.iter().filter(|h| h.joined).map(|h| (h.host.clone(), h.slice.id, h.slice.mine.tabs.len() as u32));
            uid = open.uid;
            parts.filter(|p| p.2 > 0).collect()
        };
        let saved = self.ctx.hosts.lock().all().to_vec();
        let is_over = |h: &Host| {
            self.is_linked(&h.id)
                && !parts.iter().any(|(p, _, _)| self.ctx.is_same(p, &h.id))
                && self.ctx.catalog.lock().part(&h.id, uid).is_none_or(|w| w.layout.tabs.is_empty())
        };
        let over: Vec<&Host> = saved.iter().filter(|h| is_over(h)).collect();
        let peer = |host: &str, tabs: u32| {
            let h = self.saved_host(host)?;
            let dns = h.address.ends_with(".ts.net").then(|| h.address.clone());
            Some(WorkspacePeer {
                host_id: String::new(),
                label: h.label().into(),
                tailnet_dns: dns,
                ssh_host: Some(format!("{}@{}", h.user, h.address)),
                tabs,
            })
        };
        for (host, id, _) in &parts {
            let known = {
                let catalog = self.ctx.catalog.lock();
                catalog.host(host).and_then(|h| h.workspaces.iter().find(|w| w.id == *id)).map(|w| w.peers.clone()).unwrap_or_default()
            };
            let mut peers = known.clone();
            peers.retain(|p| !over.iter().any(|h| is_peer(p, h)));
            for (other, _, tabs) in parts.iter().filter(|(o, _, _)| o != host) {
                let (Some(h), Some(new)) = (self.saved_host(other), peer(other, *tabs)) else { continue };
                match peers.iter_mut().find(|p| is_peer(p, &h)) {
                    Some(p) => p.tabs = *tabs,
                    None => peers.push(new),
                }
            }
            let (id, link) = (*id, self.conn(host).connection());
            if let Some(link) = link.filter(|_| peers != known) {
                spawn("goatty-peers", move || drop(link.set_workspace_peers(id, peers)));
            }
        }
    }

    // ---- saving, and what follows from changes ----

    /// After any change: save it, attach what's new, remember where the user
    /// is, and tell the UI.
    pub fn settle(self: &Arc<Self>) {
        let hosts: Vec<String> = {
            let mut d = self.desk.lock();
            let d = &mut *d;
            let hosts = d.open.iter().flat_map(|o| o.hosts.iter().filter(|h| h.joined).map(|h| h.host.clone())).collect();
            d.fresh.retain(|h| d.open.as_ref().and_then(|o| o.host(h)).is_some_and(|p| p.slice.mine.tabs.is_empty()));
            hosts
        };
        for host in &hosts {
            self.save(host);
        }
        self.close_if_over();
        self.sync_panes();
        self.remember();
        self.follow();
        self.told();
    }

    /// The last tab is closed: there's nothing left to show.
    fn close_if_over(self: &Arc<Self>) {
        let mut left = Vec::new();
        let over = {
            let mut d = self.desk.lock();
            let d = &mut *d;
            let Some(open) = &mut d.open else { return };
            let fresh = &d.fresh;
            let over = d.goal.is_none() && open.hosts.iter().all(|h| h.joined && h.slice.mine.tabs.is_empty() && !fresh.contains(&h.host));
            if d.goal.is_none() && !over {
                left = open.hosts.extract_if(.., |h| h.joined && h.slice.is_over() && !fresh.contains(&h.host)).collect();
                for part in &left {
                    // Or the next look at the catalog brings it back.
                    self.note(open, part);
                }
                if !left.is_empty() {
                    self.rename_main(d);
                }
            }
            over
        };
        if over {
            return self.leave();
        }
        if left.is_empty() {
            return;
        }
        for part in left {
            self.leave_part(part);
        }
        self.publish_peers();
    }

    /// The last tab on this host is closed, and there are some on others.
    fn leave_part(self: &Arc<Self>, part: HostTabs) {
        let me = self.clone();
        spawn("goatty-leave", move || {
            let conn = me.conn(&part.host);
            let _order = conn.view_order.lock();
            // It may be back already.
            let Some(link) = conn.connection().filter(|_| me.desk.lock().part(&part.host).is_none()) else { return };
            if link.shown_workspace(me.view) == Some(part.slice.id) {
                link.leave_workspace(me.view);
            }
            // What's opened there later has nothing to do with the others.
            // goattyd may have ended the workspace, and them with it.
            let _ = link.set_workspace_peers(part.slice.id, vec![]);
        });
    }

    fn save(self: &Arc<Self>, host: &str) {
        let Some(link) = self.conn(host).connection() else { return };
        let turn = {
            let mut d = self.desk.lock();
            let turn = d.turn;
            let Some(open) = d.open.as_mut().filter(|o| !o.dragging) else { return };
            let Some(part) = open.host_mut(host).filter(|p| p.joined && !p.slice.is_saved()) else { return };
            // Only one save at a time.
            if part.slice.is_saving() {
                return;
            }
            turn
        };
        let (me, host) = (self.clone(), host.to_string());
        spawn("goatty-save", move || me.save_all(&host, &link, turn));
    }

    fn save_all(self: &Arc<Self>, host: &str, link: &Connection, turn: u64) {
        loop {
            let save = {
                let mut d = self.desk.lock();
                if d.turn != turn {
                    return;
                }
                let Some(save) = d.part(host).filter(|p| p.joined).and_then(|p| p.slice.next_save()) else { break };
                save
            };
            let result = send_save(link, self.view, &save);
            let mut d = self.desk.lock();
            if d.turn != turn {
                return;
            }
            let Some(open) = &mut d.open else { return };
            let old = open.ids();
            let Some(part) = open.host_mut(host) else { return };
            let after = part.slice.saved(result);
            open.settle_active(&old);
            match after {
                After::Continue => {}
                After::Retry => {
                    drop(d);
                    std::thread::sleep(Duration::from_secs(1));
                }
                After::Wait => return,
                After::Refused => break,
                After::Gone => {
                    self.part_gone(&mut d, host);
                    drop(d);
                    self.sync_panes();
                    return;
                }
            }
        }
        self.close_if_over();
        self.publish_peers();
        self.sync_panes();
        self.follow();
        self.told();
    }

    fn remember(&self) {
        let mut d = self.desk.lock();
        let Some((host, tab, session)) = d.open.as_ref().and_then(Open::front) else {
            // Its session ended while the user looked: nothing to return to.
            if d.open.is_none() && d.goal.is_none() && d.recent.uid.is_some() && self.ctx.foreground.load(Ordering::Acquire) {
                d.recent.uid = None;
                self.write_recent(&d.recent);
            }
            return;
        };
        let (uid, name) = d.open.as_ref().map(|o| (o.uid, o.name.clone())).unwrap_or_default();
        let area = d.area.map(|a| (a.cols, a.rows, a.cell_width, a.cell_height));
        let new = Recent { uid: Some(uid), name, host, tab, session, at: d.recent.at, area };
        if new != d.recent {
            d.recent = Recent { at: now_unix(), ..new };
            self.write_recent(&d.recent);
        }
    }

    fn write_recent(&self, recent: &Recent) {
        if let Err(e) = files::save(&self.recent_file, recent) {
            log::warn!("saving where the user was: {e}");
        }
    }

    pub fn recent(&self) -> Recent {
        self.desk.lock().recent.clone()
    }

    // ---- the terminals ----

    pub fn set_area(self: &Arc<Self>, area: CellSize, splits: bool) {
        {
            let mut d = self.desk.lock();
            if d.area == Some(area) && d.splits == splits {
                return;
            }
            // What was asked for in another window is no use in this one.
            d.sizes.clear();
            (d.area, d.splits) = (Some(area), splits);
        }
        self.remember();
        self.sync_panes();
    }

    /// The panes the user sees now.
    pub fn set_visible(self: &Arc<Self>, now: Vec<Session>) {
        let (gone, new) = {
            let mut d = self.desk.lock();
            let old = std::mem::replace(&mut d.visible, now.clone());
            let gone: Vec<Session> = old.iter().filter(|s| !now.contains(s)).cloned().collect();
            for s in &gone {
                d.left.insert(s.clone(), Instant::now());
            }
            let new: Vec<Session> = now.iter().filter(|s| !old.contains(s)).cloned().collect();
            (gone, new)
        };
        let mut changed = false;
        for (host, session) in &gone {
            if let Some(p) = self.pane_of(host, *session) {
                changed |= p.set_on_screen(false);
            }
        }
        for (host, session) in &now {
            if let Some(p) = self.pane_of(host, *session) {
                changed |= p.set_on_screen(true);
                if new.iter().any(|(h, s)| h == host && s == session) {
                    self.first_look(&p);
                }
            }
            self.notice_seen(host, *session);
        }
        self.sync_panes();
        if changed {
            self.told();
        }
    }

    fn first_look(&self, pane: &Pane) {
        let take = self.ctx.settings.read().mobile.size_on_open == SizeOnOpen::Take;
        if take {
            pane.claim_size();
        }
    }

    /// Attach the sessions the open workspace needs here, and let go of the
    /// others.
    pub fn sync_panes(self: &Arc<Self>) {
        let saves = self.ctx.saves_data();
        let away = {
            let since = self.desk.lock().background_since;
            since.is_some_and(|t| t.elapsed() >= YIELD_AFTER)
        };
        let mut wanted: HashSet<Session> = HashSet::new();
        let mut jobs: HashMap<String, Vec<(SessionId, CellSize)>> = HashMap::new();
        let gone = {
            let mut d = self.desk.lock();
            let d = &mut *d;
            // Under the lock, or a new session's pane could be missing here.
            let panes = self.panes.lock().clone();
            let find = |s: &Session| panes.iter().find(|p| p.host.id == s.0 && p.session() == s.1);
            d.left.retain(|_, t| t.elapsed() < GRACE);
            let first = d.wanted_first();
            let mut mode_updates: Vec<(Arc<Pane>, goatty_client::StreamMode)> = Vec::new();
            for (open, s) in d.open.iter().flat_map(|o| o.sessions().into_iter().map(move |s| (o, s))) {
                let joined = open.host(&s.0).is_some_and(|h| h.joined);
                let shown = first.contains(&s);
                let low_net = self.conns.lock().get(&s.0).and_then(|c| c.connection()).is_some_and(|l| l.supports_low_net());
                let agent = || {
                    find(&s)
                        .is_some_and(|p| matches!(p.view().icon, ProgramIcon::Agent { .. } | ProgramIcon::Bot) || p.view().report.is_some())
                };
                if low_net {
                    // v21 (U3 + StateSync):
                    // - Normal mode (`!saves`): keep all workspace panes
                    //   attached, streaming the visible foreground pane in
                    //   `StateSync` and hidden/background panes in `StatusOnly`
                    //   (0 B/s output, live agent alerts/bells/titles).
                    // - Data Saver (`saves`): detach aged-out non-agent hidden
                    //   tabs completely, keeping visible panes in `StateSync`
                    //   and grace-period / agent panes in `StatusOnly`.
                    let keep = !saves || if away { agent() } else { shown || d.left.contains_key(&s) || agent() };
                    if keep && (joined || shown || find(&s).is_some()) {
                        wanted.insert(s.clone());
                        if let Some(p) = find(&s) {
                            let mode =
                                if !away && shown { goatty_client::StreamMode::StateSync } else { goatty_client::StreamMode::StatusOnly };
                            mode_updates.push((p.clone(), mode));
                        }
                    }
                } else {
                    // v20 fallback: detach hidden tabs on data saver / background.
                    let keep = !saves || if away { agent() } else { shown || d.left.contains_key(&s) };
                    if keep && (joined || shown || find(&s).is_some()) {
                        wanted.insert(s);
                    }
                }
            }
            for (pane, mode) in mode_updates {
                pane.set_stream_mode(mode);
            }
            for s in &wanted {
                let Some(link) = self.conns.lock().get(&s.0).and_then(|c| c.connection()).filter(|l| l.is_connected()) else { continue };
                // One of an earlier connection shows nothing new anymore.
                let there = find(s).is_some_and(|p| p.is_on(&link));
                if there || d.attaching.contains(s) {
                    continue;
                }
                let size = d.size_for(&s.0, s.1);
                d.attaching.insert(s.clone());
                let list = jobs.entry(s.0.clone()).or_default();
                // What's on screen comes first over a slow link.
                if first.contains(s) { list.insert(0, (s.1, size)) } else { list.push((s.1, size)) }
            }
            self.take_managed(d, |p| !wanted.contains(&(p.host.id.clone(), p.session())))
        };
        self.let_go(gone);
        for (host, list) in jobs {
            let me = self.clone();
            spawn("goatty-attach", move || me.attach(&host, &list));
        }
    }

    fn attach(self: &Arc<Self>, host: &str, list: &[(SessionId, CellSize)]) {
        let conn = self.conn(host);
        let done = match conn.connection() {
            Some(link) => {
                let done = Pane::attach_all(&conn, &self.ctx, &link, list);
                Some((link, done))
            }
            None => None,
        };
        let mut ended = Vec::new();
        {
            let mut d = self.desk.lock();
            for (session, _) in list {
                d.attaching.remove(&(host.to_string(), *session));
            }
            let Some((link, done)) = done else { return };
            let mut panes = self.panes.lock();
            for (session, result) in done {
                match result {
                    Ok(pane) => {
                        let old = panes.iter().position(|p| p.host.id == host && p.session() == session);
                        if let Some(i) = old {
                            let old = panes.remove(i);
                            d.managed.remove(&old.id());
                        }
                        d.managed.insert(pane.id());
                        let visible = d.is_visible(host, session);
                        pane.set_on_screen(visible);
                        // Immediately enter StateSync (visible fg) or StatusOnly
                        // (hidden/bg) on v21 daemons instead of waiting up to
                        // 5–30 s for the next sync pass (M-h).
                        if link.supports_low_net() {
                            let mode = if self.ctx.foreground.load(Ordering::Acquire) && visible {
                                goatty_client::StreamMode::StateSync
                            } else {
                                goatty_client::StreamMode::StatusOnly
                            };
                            pane.set_stream_mode(mode);
                        }
                        if visible {
                            self.first_look(&pane);
                        }
                        panes.push(pane);
                    }
                    Err(e) if is_link_trouble(&e, &link) => {}
                    Err(e) => {
                        log::info!("session {session}: {e:#}");
                        ended.push(session);
                    }
                }
            }
            // Before joining, the tabs are only what was there last time.
            let joined = d.part(host).is_some_and(|p| p.joined);
            if let Some(open) = d.open.as_mut().filter(|_| joined && !ended.is_empty()) {
                open.remove_sessions(host, &ended);
            }
        }
        self.ctx.changed(Topic::Panes);
        if ended.is_empty() {
            self.told()
        } else {
            self.settle()
        }
        // Another workspace may be open by now.
        self.sync_panes_once_more();
    }

    fn sync_panes_once_more(self: &Arc<Self>) {
        let gone = {
            let mut d = self.desk.lock();
            let wanted: HashSet<Session> = d.open.iter().flat_map(Open::sessions).collect();
            self.take_managed(&mut d, |p| !wanted.contains(&(p.host.id.clone(), p.session())))
        };
        self.let_go(gone);
    }

    // ---- what happens ----

    fn handle(self: &Arc<Self>, event: Event) {
        match event {
            // The pane on screen can come before the lists.
            Event::Up { host } => {
                if self.sync.joined() && host != crate::demo::ID {
                    self.sync_soon(&host);
                }
                self.keep_only(&host);
                self.join(&host);
                self.sync_panes();
                self.told();
            }
            Event::Lists { host } => {
                self.merge_links(&host);
                let (sessions, at) = self.conn(&host).sessions();
                let twins: Vec<_> = {
                    let (conns, catalog) = (self.conns.lock(), self.ctx.catalog.lock());
                    conns.iter().filter(|(id, _)| catalog.is_twin(&host, id)).map(|(_, c)| c.clone()).collect()
                };
                for twin in twins {
                    twin.hear_sessions(sessions.clone(), at);
                }
                // It may have named another one that's connected already.
                let others: Vec<String> = self.conns.lock().keys().filter(|h| **h != host).cloned().collect();
                for host in std::iter::once(host).chain(others) {
                    self.join(&host);
                }
                self.proceed();
                self.told();
            }
            Event::Workspace { host, conn, event } => self.workspace_event(&host, conn, event),
            Event::PaneEnded { pane, code } => self.pane_ended(pane, code),
            Event::Status { pane, news } => self.status(pane, news.as_ref()),
            Event::Asked { pane, title, body } => self.asked(pane, &title, &body),
            Event::Foreground(on) => {
                {
                    let mut d = self.desk.lock();
                    d.background_since = if on { None } else { Some(Instant::now()) };
                    d.yielded = false;
                    if d.recent.uid.is_some() && d.open.is_some() {
                        d.recent.at = now_unix();
                        self.write_recent(&d.recent);
                    }
                }
                if on {
                    let shown: Vec<Session> = self.desk.lock().visible.clone();
                    for (host, session) in shown {
                        if let Some(p) = self.pane_of(&host, session) {
                            p.set_on_screen(true);
                        }
                        self.notice_seen(&host, session);
                    }
                    self.sync_panes();
                } else {
                    self.keep();
                }
            }
        }
    }

    fn workspace_event(self: &Arc<Self>, host: &str, conn: usize, event: WorkspaceEvent) {
        if self.conn(host).connection().is_none_or(|c| c.key() != conn) {
            return;
        }
        match event {
            WorkspaceEvent::Changed(layout) => {
                let mut d = self.desk.lock();
                let Some(open) = &mut d.open else { return };
                let (old, hold) = (open.ids(), open.dragging);
                let changed = open.host_mut(host).is_some_and(|p| p.joined && p.slice.remote(layout, hold));
                open.settle_active(&old);
                drop(d);
                if changed {
                    self.settle();
                } else {
                    self.save(host);
                }
            }
            WorkspaceEvent::List { list, .. } => {
                let mut d = self.desk.lock();
                let id = d.part(host).filter(|p| p.joined).map(|p| p.slice.id);
                match (id, id.and_then(|id| list.iter().find(|w| w.id == id))) {
                    (Some(id), None) => {
                        let turn = d.turn;
                        drop(d);
                        self.missing(host, id, turn);
                    }
                    (Some(_), Some(info)) => {
                        if let Some(open) = d.open.as_mut().filter(|o| info.name_updated_at > o.name_updated_at) {
                            (open.name, open.name_updated_at) = (info.name.clone(), info.name_updated_at);
                        }
                    }
                    _ => {}
                }
                let conn = self.conn(host);
                spawn("goatty-refresh", move || conn.refresh());
                self.told();
            }
            WorkspaceEvent::Rejoined { info, layout } => {
                let mut d = self.desk.lock();
                let Some(open) = &mut d.open else { return };
                if info.uid != self.ctx.catalog.lock().wire_uid(open.uid) {
                    // It was closed meanwhile, and goattyd gave us another.
                    self.part_gone(&mut d, host);
                    if d.open.is_some()
                        && let Some(link) = self.conn(host).connection()
                    {
                        link.leave_workspace(self.view);
                    }
                } else {
                    let old = open.ids();
                    if info.name_updated_at > open.name_updated_at {
                        (open.name, open.name_updated_at) = (info.name, info.name_updated_at);
                    }
                    if let Some(part) = open.host_mut(host) {
                        part.joined = true;
                        part.slice.rejoined(&layout);
                    }
                    open.settle_active(&old);
                }
                drop(d);
                self.settle();
            }
        }
    }

    fn pane_ended(self: &Arc<Self>, pane: u64, code: Option<u32>) {
        let Some(p) = self.panes.lock().iter().find(|p| p.id() == pane).cloned() else { return };
        let (host, session) = (p.host.id.clone(), p.session());
        self.notice_seen(&host, session);
        // One that failed stays with its last words until it's closed.
        if code.is_some_and(|c| c != 0) {
            return self.told();
        }
        let removed = {
            let mut d = self.desk.lock();
            let removed = d.open.as_mut().is_some_and(|o| o.remove_sessions(&host, &[session]));
            if removed && code.is_none() && self.saved_host(&host).is_some_and(|h| h.way == Way::Shell) {
                // Nothing kept it when the login ended.
                d.note = Some(format!("Shells on {} were cut off.", self.host_label(&host)));
            }
            removed
        };
        if removed {
            self.settle();
        }
        let conn = p.host.clone();
        spawn("goatty-refresh", move || conn.refresh());
    }

    /// The host was disconnected by the user, or its connection replaced.
    /// Its connection is closed for now, and its tabs stay.
    pub fn host_rests(self: &Arc<Self>, host: &str) {
        if let Some(part) = self.desk.lock().part(host) {
            (part.joined, part.joining) = (false, false);
        }
        self.told();
    }

    pub fn host_left(self: &Arc<Self>, host: &str) {
        {
            let mut d = self.desk.lock();
            if let Some(part) = d.part(host) {
                (part.joined, part.joining) = (false, false);
            }
            if d.goal.as_ref().is_some_and(|g| g.host == host) {
                d.goal = None;
            }
            let shown = d.open.as_ref().is_some_and(|o| o.hosts.iter().any(|h| h.host != host));
            if !shown && d.open.as_ref().is_some_and(|o| o.host(host).is_some()) {
                // It was the only one: there's nothing to come back to.
                d.open = None;
                d.turn += 1;
            }
        }
        self.told();
    }

    /// Write what's worth keeping: the app may be gone any moment.
    fn keep(&self) {
        self.ctx.usage.save();
        self.ctx.catalog.lock().save_if_changed();
    }

    fn tick(self: &Arc<Self>) {
        self.look_for_other_ways();
        self.change_ways();
        self.sync_panes();
        self.keep();
        let time = {
            let mut d = self.desk.lock();
            let time = !d.yielded && d.background_since.is_some_and(|t| t.elapsed() >= YIELD_AFTER);
            d.yielded |= time;
            time
        };
        if time {
            self.yield_sizes();
        }
    }

    /// Nobody looks at this phone: others may have the size of what they show.
    fn yield_sizes(&self) {
        let mut on: HashMap<String, Vec<Arc<Pane>>> = HashMap::new();
        for p in self.panes.lock().iter() {
            on.entry(p.host.id.clone()).or_default().push(p.clone());
        }
        for panes in on.into_values() {
            let ctx = self.ctx.clone();
            spawn("goatty-yield", move || {
                // In the background nobody keeps the list of who watches up to date.
                panes[0].host.refresh();
                for p in panes.iter().filter(|p| p.host.others_watch(p.session())) {
                    if ctx.foreground.load(Ordering::Acquire) {
                        return;
                    }
                    p.yield_size();
                }
            });
        }
    }
}

fn send_save(link: &Connection, view: ViewId, save: &super::slice::Save) -> Result<SaveOutcome, SaveFailure> {
    let sessions = save.layout.sessions();
    link.save_workspace(view, save.id, save.base, save.layout.tabs.len() as u32, sessions, save.layout.to_json()).map_err(|e| {
        if !link.is_connected() {
            SaveFailure::Disconnected
        } else if e.downcast_ref::<ReplyLost>().is_some() {
            SaveFailure::NoReply
        } else {
            log::warn!("saving a workspace: {e:#}");
            SaveFailure::Refused
        }
    })
}

fn save_once(link: &Connection, view: ViewId, slice: &mut Slice) -> Option<After> {
    let save = slice.next_save()?;
    Some(slice.saved(send_save(link, view, &save)))
}

/// The thread behind [`Shared`]: ends with it.
fn look_after(shared: &Weak<Shared>, events: &flume::Receiver<Event>) {
    let mut ticked = Instant::now();
    loop {
        let every = match shared.upgrade() {
            Some(s) if s.ctx.foreground.load(Ordering::Acquire) => Duration::from_secs(5),
            Some(_) => Duration::from_secs(30),
            None => return,
        };
        match events.recv_timeout(every.saturating_sub(ticked.elapsed())) {
            Ok(event) => {
                let Some(s) = shared.upgrade() else { return };
                let left = matches!(event, Event::Foreground(false));
                s.handle(event);
                if left {
                    // The next look is right when sizes are to be let go.
                    ticked = Instant::now();
                }
            }
            Err(flume::RecvTimeoutError::Disconnected) => return,
            Err(flume::RecvTimeoutError::Timeout) => {
                let Some(s) = shared.upgrade() else { return };
                ticked = Instant::now();
                s.tick();
            }
        }
    }
}
