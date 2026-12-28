//! What the UI shows of workspaces, as plain values.

use goatty_proto::{SessionId, WorkspaceUid};

use super::catalog::{Area, KnownSession, RunningCard, WorkspaceCard, is_peer, uid_text};
use super::desk::{Shared, Then};
use super::layout::{Axis, Divider, Rect};
use super::saved::SavedTab;
use super::tabs::{HostTabs, Open};
use crate::computers::same;
use crate::hosts::Host;
use crate::icons::ProgramIcon;
use crate::pane::{Activity, PaneLink, PaneView, ProgramReport, ProgramState};
use crate::{agent, now_unix};

/// One pane of a tab.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PaneSpot {
    pub host_id: String,
    pub session: u64,
    /// The open terminal, once it's attached.
    pub pane: Option<u64>,
    pub title: String,
    pub process: Option<String>,
    pub cwd: Option<String>,
    pub icon: ProgramIcon,
    pub report: Option<ProgramReport>,
    /// What happened in it while it wasn't on screen.
    pub mark: Option<Activity>,
    /// Something other than the shell runs in it.
    pub busy: bool,
    pub area: Area,
    pub floating: bool,
    /// A floating pane that's put away.
    pub hidden: bool,
    pub ended: bool,
    pub exit_code: Option<u32>,
}

/// A line between two panes that can be dragged.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct DividerView {
    pub path: Vec<u32>,
    pub index: u32,
    /// Between a left and a right part.
    pub upright: bool,
    /// Where it is in `split`, from 0 to 1 of the whole tab.
    pub at: f32,
    pub split: Area,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct TabView {
    pub id: u64,
    pub host_id: String,
    /// Set by renaming; else the UI makes one from the focused pane.
    pub name: Option<String>,
    /// Split panes in reading order, then floating ones, topmost last.
    pub panes: Vec<PaneSpot>,
    pub dividers: Vec<DividerView>,
    /// The session with the keyboard.
    pub focused: u64,
    pub zoomed: bool,
    /// The report that deserves the most attention, and the strongest mark.
    pub report: Option<ProgramReport>,
    pub mark: Option<Activity>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct WorkspaceHost {
    pub host_id: String,
    /// Otherwise the tabs are what was there last time.
    pub joined: bool,
    pub tabs: u32,
}

/// A host of the workspace that isn't part of it here.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Elsewhere {
    pub label: String,
    /// The saved host it is.
    pub host_id: Option<String>,
}

#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct WorkspaceView {
    pub uid: String,
    pub name: String,
    pub hosts: Vec<WorkspaceHost>,
    pub tabs: Vec<TabView>,
    /// Newest first.
    pub detached: Vec<TabView>,
    pub active: Option<u64>,
    pub elsewhere: Vec<Elsewhere>,
    /// The hosts have everything that's shown.
    pub saved: bool,
}

/// On the way to a workspace, a session or a new shell.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Opening {
    pub host_id: String,
    pub new_shell: bool,
    pub error: Option<String>,
}

/// An agent, or another program that reports what it does.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct AgentCard {
    pub host_id: String,
    pub session: u64,
    pub workspace: Option<String>,
    pub tab: Option<u64>,
    pub icon: ProgramIcon,
    pub name: String,
    pub title: String,
    pub cwd: Option<String>,
    /// `None`: it isn't open here, so nobody told.
    pub report: Option<ProgramReport>,
}

/// Everything on the start screen besides the hosts.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct StartView {
    pub workspaces: Vec<WorkspaceCard>,
    pub running: Vec<RunningCard>,
    /// The ones that wait come first.
    pub agents: Vec<AgentCard>,
}

/// The place to open right away.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Resume {
    pub uid: String,
    pub name: String,
    pub host_id: String,
    pub tab: Option<u64>,
    pub session: u64,
}

fn urgency(r: &ProgramReport) -> u8 {
    match r.state {
        ProgramState::Blocked => 4,
        ProgramState::Error => 3,
        ProgramState::Working => 2,
        ProgramState::Done => 1,
        ProgramState::Idle => 0,
    }
}

fn divider(d: Divider) -> DividerView {
    DividerView {
        path: d.path.into_iter().map(|p| p as u32).collect(),
        index: d.index as u32,
        upright: d.axis == Axis::Horizontal,
        at: d.at,
        split: d.split.into(),
    }
}

impl Shared {
    fn known_session(&self, host: &str, session: SessionId) -> Option<KnownSession> {
        self.ctx.catalog.lock().host(host)?.sessions.iter().find(|s| s.id == session).cloned()
    }

    fn spot(&self, host: &str, session: SessionId, area: Rect, floating: bool, hidden: bool) -> PaneSpot {
        let pane = self.pane_of(host, session);
        let mut spot = PaneSpot {
            host_id: host.into(),
            session,
            pane: pane.as_ref().map(|p| p.id()),
            title: String::new(),
            process: None,
            cwd: None,
            icon: ProgramIcon::Terminal,
            report: None,
            mark: None,
            busy: false,
            area: area.into(),
            floating,
            hidden,
            ended: false,
            exit_code: None,
        };
        match pane {
            Some(p) => {
                let v: PaneView = p.view();
                (spot.report, spot.mark) = (p.news(&v), p.activity());
                if let PaneLink::Exited { code } = v.link {
                    (spot.ended, spot.exit_code) = (true, code);
                }
                (spot.title, spot.process, spot.cwd, spot.icon, spot.busy) = (v.title, v.process, v.cwd, v.icon, v.busy);
            }
            None => {
                if let Some(k) = self.known_session(host, session) {
                    spot.icon = agent::icon_of_process(k.process.as_deref());
                    spot.busy = k.process.as_deref().is_some_and(|p| !crate::icons::is_shell(p));
                    (spot.title, spot.process, spot.cwd) = (k.title, k.process, k.cwd);
                }
                if spot.title.trim().is_empty() {
                    spot.title = spot.process.clone().unwrap_or_else(|| "Shell".into());
                }
            }
        }
        spot
    }

    fn tab_view(&self, open: &Open, part: &HostTabs, tab: &SavedTab) -> TabView {
        let (leaves, dividers) = tab.tree.layout(Rect::FULL);
        let mut panes: Vec<PaneSpot> = leaves.into_iter().map(|(s, r)| self.spot(&part.host, s, r, false, false)).collect();
        panes.extend(tab.floating.iter().map(|f| self.spot(&part.host, f.session, f.rect(), true, open.is_hidden(tab.id, f.session))));
        TabView {
            id: tab.id,
            host_id: part.host.clone(),
            name: tab.name.clone(),
            report: panes.iter().filter_map(|p| p.report.clone()).max_by_key(urgency),
            mark: panes.iter().filter_map(|p| p.mark).max(),
            focused: open.focused(tab.id).or_else(|| tab.sessions().first().copied()).unwrap_or_default(),
            zoomed: open.zoomed(tab.id),
            dividers: dividers.into_iter().map(divider).collect(),
            panes,
        }
    }

    pub fn workspace(&self) -> Option<WorkspaceView> {
        // A copy, so nothing waits while the terminals are asked.
        let open = self.desk.lock().open.clone()?;
        let mut detached: Vec<(&HostTabs, &SavedTab)> =
            open.hosts.iter().flat_map(|h| h.slice.mine.detached.iter().map(move |t| (h, t))).collect();
        detached.sort_by_key(|(_, t)| std::cmp::Reverse(t.detached_at));
        let uid = self.ctx.catalog.lock().canonical(open.uid);
        Some(WorkspaceView {
            uid: uid_text(uid),
            name: open.name.clone(),
            hosts: open
                .hosts
                .iter()
                .map(|h| WorkspaceHost { host_id: h.host.clone(), joined: h.joined, tabs: h.slice.mine.tabs.len() as u32 })
                .collect(),
            tabs: open.tabs().map(|(h, t)| self.tab_view(&open, h, t)).collect(),
            detached: detached.into_iter().map(|(h, t)| self.tab_view(&open, h, t)).collect(),
            active: open.active(),
            elsewhere: self.elsewhere(&open),
            saved: open.hosts.iter().all(|h| !h.joined || h.slice.is_saved()),
        })
    }

    /// Only hosts that aren't connected: what the others have is known.
    fn elsewhere(&self, open: &Open) -> Vec<Elsewhere> {
        let saved = self.ctx.hosts.lock().all().to_vec();
        let linked: Vec<bool> = saved.iter().map(|h| self.is_linked(&h.id)).collect();
        let catalog = self.ctx.catalog.lock();
        let mut out: Vec<Elsewhere> = Vec::new();
        for w in open.hosts.iter().filter_map(|h| catalog.part(&h.host, open.uid)) {
            // Without tabs there's nothing to go there for.
            for peer in w.peers.iter().filter(|p| p.tabs > 0) {
                if saved.iter().zip(&linked).any(|(h, on)| *on && is_peer(peer, h)) {
                    continue;
                }
                let host = saved.iter().find(|h| is_peer(peer, h));
                let is_open = |h: &Host| saved.iter().filter(|s| open.host(&s.id).is_some()).any(|s| same(s, h, &catalog));
                if host.is_some_and(is_open) {
                    continue;
                }
                let new = Elsewhere { label: peer.label.clone(), host_id: host.map(|h| h.id.clone()) };
                if !out.iter().any(|e| e.label == new.label || e.host_id.is_some() && e.host_id == new.host_id) {
                    out.push(new);
                }
            }
        }
        out
    }

    pub fn opening(&self) -> Option<Opening> {
        let d = self.desk.lock();
        let g = d.goal.as_ref()?;
        Some(Opening { host_id: g.host.clone(), new_shell: matches!(g.then, Then::Shell { .. }), error: g.error.clone() })
    }

    pub fn start(&self) -> StartView {
        let saved = self.one_way(None);
        let (mut workspaces, mut running, known) = {
            let c = self.ctx.catalog.lock();
            (
                c.cards(),
                c.running(),
                saved.iter().filter_map(|h| Some((h.clone(), c.host(h)?.clone(), c.uid_on(h, WorkspaceUid::MAIN)))).collect::<Vec<_>>(),
            )
        };
        for w in &mut workspaces {
            w.hosts.retain(|h| saved.contains(&h.host_id));
            w.tabs = w.hosts.iter().map(|h| h.tabs).sum();
        }
        workspaces.retain(|w| !w.hosts.is_empty());
        running.retain(|r| saved.contains(&r.host_id));
        let mut agents = Vec::new();
        for (host, k, main) in &known {
            for s in &k.sessions {
                let view = self.pane_of(host, s.id).map(|p| {
                    let v = p.view();
                    (p.news(&v), v)
                });
                let icon = view.as_ref().map_or_else(|| agent::icon_of_process(s.process.as_deref()), |(_, v)| v.icon.clone());
                let report = view.as_ref().and_then(|(r, _)| r.clone());
                let name = match (&icon, &report) {
                    (ProgramIcon::Agent { agent }, _) => agent.name().to_string(),
                    (_, Some(r)) if r.app.is_some() => r.app.clone().unwrap_or_default(),
                    _ => continue,
                };
                let place = k.workspaces.iter().find(|w| w.layout.sessions().contains(&s.id));
                agents.push(AgentCard {
                    host_id: host.clone(),
                    session: s.id,
                    workspace: place.map(|w| uid_text(if w.uid.is_main() { *main } else { w.uid })),
                    tab: place.and_then(|w| w.layout.tabs.iter().find(|t| t.contains_session(s.id))).map(|t| t.id),
                    icon,
                    name,
                    title: view.as_ref().map_or_else(|| s.title.clone(), |(_, v)| v.title.clone()),
                    cwd: view.and_then(|(_, v)| v.cwd).or_else(|| s.cwd.clone()),
                    report,
                });
            }
        }
        agents.sort_by_key(|a| std::cmp::Reverse(a.report.as_ref().map(|r| urgency(r) + 1)));
        StartView { workspaces, running, agents }
    }

    /// Where the app should open, as the settings say.
    pub fn resume(&self) -> Option<Resume> {
        let (within, pinned) = {
            let s = self.ctx.settings.read();
            (s.mobile.resume, s.mobile.pinned.clone())
        };
        let recent = self.recent();
        let saved = |id: &str| self.ctx.hosts.lock().get(id).is_some();
        if let Some(uid) = pinned.and_then(|p| p.parse::<WorkspaceUid>().ok()) {
            let ways = self.one_way(None);
            let catalog = self.ctx.catalog.lock();
            let host = catalog.parts(uid).into_iter().find(|(h, _)| ways.contains(h)).map(|(h, _)| h.clone());
            if let (Some(host_id), Some((name, _))) = (host, catalog.name(uid)) {
                let same = recent.uid.is_some_and(|r| catalog.canonical(r) == catalog.canonical(uid));
                let tab = same.then_some(recent.tab);
                return Some(Resume { uid: uid_text(uid), name, host_id, tab, session: if same { recent.session } else { 0 } });
            }
        }
        let uid = recent.uid?;
        let fresh = now_unix().saturating_sub(recent.at) < within.seconds();
        (fresh && saved(&recent.host)).then(|| Resume {
            uid: uid_text(uid),
            name: recent.name,
            host_id: recent.host,
            tab: Some(recent.tab),
            session: recent.session,
        })
    }
}
