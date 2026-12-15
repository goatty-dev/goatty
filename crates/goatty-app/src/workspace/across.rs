//! Workspaces across hosts: a window's workspace is a **name**, and each
//! host the window has tabs on shows its workspace with that name.
//!
//! Each goattyd keeps its own workspaces (`sync.rs`). This module makes
//! them into one workspace per window:
//!
//! * The window's workspace name lives in its [`saved::Join`], so a host the
//!   window connects to without asking for a workspace shows (or makes) the
//!   one with that name (`saved::startup`).
//! * Switching ([`Workspace::switch_group`]) moves every host. A host with a
//!   workspace of that name shows it. A host without one goes **dormant**:
//!   its tabs are parked and it shows nothing until the window switches to a
//!   name it has, or a tab is opened there (which makes the workspace).
//! * Renaming and closing act on the workspace of that name on every host
//!   the window knows ([`Workspace::rename_group`],
//!   [`Workspace::close_workspace`]).
//!
//! The switcher lists [`Group`]s: a name, with its workspace on each host.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use goatty_client::Connection;
use goatty_proto::{SessionId, WorkspaceId, WorkspaceInfo};
use gpui::{Context, Window};

use super::Workspace;
use super::saved::{self, Startup};
use crate::connect::ConnectPlan;
use crate::session::{AttachMode, Spawner};
use crate::toast::{self, Toast};

/// A host's workspaces as last heard, kept also while the window shows
/// none of them (a dormant host).
pub(super) struct HostList {
    pub conn: Arc<Connection>,
    pub seq: u64,
    pub list: Vec<WorkspaceInfo>,
}

/// One of the window's workspaces: a name, and the workspace with that name
/// on each host the window knows.
#[derive(Clone)]
pub(super) struct Group<C = Arc<Connection>> {
    pub name: String,
    pub members: Vec<(C, WorkspaceInfo)>,
}

impl<C> Group<C> {
    /// A stable id for the switcher's rows.
    pub fn key(&self) -> u64 {
        group_key(&self.name)
    }

    /// When something last happened in it (larger is more recent; each
    /// host counts its own, so this only orders roughly).
    pub fn active(&self) -> u64 {
        self.members.iter().map(|(_, w)| w.active).max().unwrap_or(0)
    }

    /// Whether nothing is in it on any host.
    fn is_empty(&self) -> bool {
        self.members.iter().all(|(_, w)| w.tabs == 0 && w.sessions.is_empty())
    }
}

/// The switcher's id for the workspace named `name`.
pub(super) fn group_key(name: &str) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    name.hash(&mut h);
    h.finish()
}

/// The names in `lists` grouped, in the order they first appear.
/// Workspaces with nothing in them are left out, unless named `keep`.
fn group<C: Clone>(lists: Vec<(C, Vec<WorkspaceInfo>)>, keep: Option<&str>) -> Vec<Group<C>> {
    let mut groups: Vec<Group<C>> = Vec::new();
    for (conn, list) in lists {
        for w in list {
            match groups.iter_mut().find(|g| g.name == w.name) {
                Some(g) => g.members.push((conn.clone(), w)),
                None => groups.push(Group { name: w.name.clone(), members: vec![(conn.clone(), w)] }),
            }
        }
    }
    groups.retain(|g| Some(g.name.as_str()) == keep || !g.is_empty());
    groups
}

/// "Workspace N" with the smallest N ≥ 2 that no name in `taken` uses.
fn next_name<'a>(taken: impl Iterator<Item = &'a str> + Clone) -> String {
    (2..).map(|n| format!("Workspace {n}")).find(|name| !taken.clone().any(|t| t == name)).expect("unbounded")
}

impl Workspace {
    // ---- the window's workspace -------------------------------------------

    /// The window's workspace: its name, else what the active tab's host shows.
    pub(super) fn current_name(&self) -> Option<String> {
        self.join.name().or_else(|| self.active_shown().map(|i| self.shown[i].name()))
    }

    pub(super) fn set_current_name(&mut self, name: Option<String>) {
        *self.join.name.lock() = name;
    }

    /// Remember host `conn`'s list (version `seq`) unless a newer one was heard.
    pub(super) fn note_list(&mut self, conn: &Arc<Connection>, seq: u64, list: &[WorkspaceInfo]) {
        match self.host_lists.iter_mut().find(|h| Arc::ptr_eq(&h.conn, conn)) {
            Some(h) if seq >= h.seq => {
                h.seq = seq;
                h.list = list.to_vec();
            }
            Some(_) => {}
            None => self.host_lists.push(HostList { conn: conn.clone(), seq, list: list.to_vec() }),
        }
    }

    /// Host `conn`'s workspaces as this window last heard.
    pub(super) fn host_list(&self, conn: &Arc<Connection>) -> Vec<WorkspaceInfo> {
        match self.shown_index(conn) {
            Some(i) => self.shown[i].list.clone(),
            None => self.host_lists.iter().find(|h| Arc::ptr_eq(&h.conn, conn)).map(|h| h.list.clone()).unwrap_or_default(),
        }
    }

    /// Every goattyd this window has tabs on, shown or parked.
    pub(super) fn known_conns(&self) -> Vec<Arc<Connection>> {
        let mut conns: Vec<Arc<Connection>> = Vec::new();
        for c in self.shown.iter().map(|s| &s.conn).chain(self.parked.iter().map(|p| &p.conn)) {
            if !conns.iter().any(|k| Arc::ptr_eq(k, c)) {
                conns.push(c.clone());
            }
        }
        conns
    }

    /// The window's workspaces (each name once, over every host it knows).
    pub(super) fn named_workspaces(&self) -> Vec<Group> {
        let lists = self.known_conns().into_iter().map(|c| (c.clone(), self.host_list(&c))).collect();
        group(lists, self.current_name().as_deref())
    }

    /// The workspace named `name` on host `conn`, if it has tabs to show
    /// (or this window shows it already).
    fn target_on(&self, conn: &Arc<Connection>, name: &str) -> Option<WorkspaceId> {
        if let Some(i) = self.shown_index(conn)
            && self.shown[i].name() == name
        {
            return Some(self.shown[i].id);
        }
        let list = self.host_list(conn);
        list.iter().filter(|w| w.name == name && w.tabs > 0).max_by_key(|w| w.active).map(|w| w.id)
    }

    /// Host `conn` is on its way to a workspace (a connecting tab or a
    /// background join): leave it alone until it's there.
    fn host_busy(&self, conn: &Arc<Connection>, cx: &gpui::App) -> bool {
        self.joining.contains(&conn.key())
            || self
                .tabs
                .iter()
                .any(|t| t.connecting.as_ref().is_some_and(|(v, _)| super::same_endpoint(v.read(cx).endpoint(), conn.endpoint())))
    }

    /// A name for a new workspace that none of the hosts uses yet.
    pub(super) fn next_workspace_name(&self) -> String {
        let names: Vec<String> = self.known_conns().iter().flat_map(|c| self.host_list(c)).map(|w| w.name).collect();
        next_name(names.iter().map(String::as_str))
    }

    // ---- switching ----------------------------------------------------------

    /// Show workspace `name` on every host: the active tab's host (or the
    /// first that has it) switches in front, the others follow in the
    /// background, and hosts without it go dormant.
    pub(super) fn switch_group(&mut self, name: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.close_switcher(window, cx);
        let conns = self.known_conns();
        let active = self.active_tab().and_then(|t| t.host.as_ref()).and_then(Spawner::connection).cloned();
        let lead = active
            .filter(|c| self.target_on(c, name).is_some())
            .or_else(|| conns.iter().find(|c| self.target_on(c, name).is_some()).cloned());
        let Some(lead) = lead else {
            let toast = Toast::info(format!("Nothing to show in “{name}”")).body("Its tabs closed meanwhile.");
            toast::show_in(window, cx, toast.key("workspace.switch"));
            return;
        };
        self.set_current_name(Some(name.to_string()));
        let id = self.target_on(&lead, name).expect("checked");
        match self.shown_index(&lead) {
            Some(i) if self.shown[i].id == id => {
                if let Some(at) = self.tabs.iter().position(|t| super::sync::on_conn(t, &lead)) {
                    self.activate(at, window, cx);
                }
            }
            Some(_) => self.switch_workspace(&lead, id, window, cx),
            None => {
                let plan = ConnectPlan {
                    endpoint: lead.endpoint().clone(),
                    mode: AttachMode::Join(Some(id)),
                    initial_links: Vec::new(),
                    plain: false,
                    conn: Some(lead.clone()),
                    join: None,
                    active_tab: None,
                    run: None,
                };
                let at = self.tabs.len();
                self.open_connect_tab_at(plan, at, window, cx);
            }
        }
        self.align_hosts(Some(&lead), window, cx);
        self.record_window(cx);
        cx.notify();
    }

    /// Bring every host (but `except`) to the window's workspace.
    pub(super) fn align_hosts(&mut self, except: Option<&Arc<Connection>>, window: &mut Window, cx: &mut Context<'_, Self>) {
        let active = self.active_tab().map(|t| t.id);
        let mut changed = false;
        for conn in self.known_conns() {
            if except.is_some_and(|e| Arc::ptr_eq(e, &conn)) {
                continue;
            }
            changed |= self.align_host(&conn, window, cx);
        }
        if changed && !self.tabs.is_empty() {
            let at = active.and_then(|id| self.tab_index(id)).unwrap_or(self.active).min(self.tabs.len() - 1);
            self.activate(at, window, cx);
        }
    }

    /// Bring host `conn` to the window's workspace: show it there, or show
    /// nothing there when it has none. True when its tabs went away.
    pub(super) fn align_host(&mut self, conn: &Arc<Connection>, window: &mut Window, cx: &mut Context<'_, Self>) -> bool {
        let Some(name) = self.join.name() else { return false };
        if self.host_busy(conn, cx) {
            return false;
        }
        let target = self.target_on(conn, &name);
        match (self.shown_index(conn), target) {
            (Some(i), _) if self.shown[i].name() == name => false,
            (Some(i), Some(id)) => {
                let at = self.park(i, cx);
                self.join_in_background(conn.clone(), id, at, window, cx);
                true
            }
            (Some(i), None) => {
                self.make_dormant(i, cx);
                true
            }
            (None, Some(id)) => {
                let at = self.tabs.len();
                self.join_in_background(conn.clone(), id, at, window, cx);
                false
            }
            (None, None) => false,
        }
    }

    /// Host `i` has nothing in the window's workspace: its tabs are put
    /// away (still attached, as when switching) and the window shows no
    /// workspace there until it switches to one the host has.
    pub(super) fn make_dormant(&mut self, i: usize, cx: &mut Context<'_, Self>) {
        let conn = self.shown[i].conn.clone();
        let (seq, list) = (self.shown[i].seq, self.shown[i].list.clone());
        self.note_list(&conn, seq, &list);
        self.park(i, cx);
        conn.leave_workspace(self.join.view);
    }

    /// Show workspace `id` on `conn` (its tabs at `at`) without a connecting
    /// tab and without taking the focus: a host following the window.
    fn join_in_background(&mut self, conn: Arc<Connection>, id: WorkspaceId, at: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let key = conn.key();
        if !self.joining.insert(key) {
            return;
        }
        let (join, size) = (self.join.clone(), self.pane_size(cx));
        let task = cx.background_executor().spawn({
            let conn = conn.clone();
            async move { saved::startup(&conn, size, AttachMode::Restore(id), &join, None) }
        });
        let view = self.join.view;
        cx.spawn_in(window, async move |this, cx| {
            let mut result = Some(task.await);
            let delivered = this.update_in(cx, |this, window, cx| {
                this.joining.remove(&key);
                match result.take().expect("join result") {
                    Ok(Startup::Joined(j)) if !j.is_empty() && this.shown_index(&conn).is_none() => {
                        let at = at.min(this.tabs.len());
                        this.show_joined(at, j, Spawner::Daemon(conn.clone()), None, false, window, cx);
                    }
                    Ok(Startup::Joined(j)) => {
                        release_joined(&j);
                        match this.shown_index(&conn).map(|i| this.shown[i].id) {
                            // The window showed something there meanwhile: back to it.
                            Some(shown) => {
                                let (c, sink) = (conn.clone(), this.join.sink.clone());
                                cx.background_executor()
                                    .spawn(async move {
                                        let _ = c.join_workspace(view, Some(shown), sink);
                                    })
                                    .detach();
                            }
                            // Its shells ended meanwhile: nothing to show there.
                            None => conn.leave_workspace(view),
                        }
                    }
                    Ok(Startup::Session(s)) => {
                        s.release_view();
                    }
                    Err(e) => {
                        let host = super::groups::host_label(&Spawner::Daemon(conn.clone()));
                        let toast = Toast::error(format!("Couldn't show the workspace on {host}")).body(format!("{e:#}"));
                        toast::show_in(window, cx, toast.key(format!("workspace.join:{key}")));
                    }
                }
            });
            if delivered.is_err() {
                if let Some(Ok(Startup::Joined(j))) = &result {
                    release_joined(j);
                }
                conn.leave_workspace(view);
            }
        })
        .detach();
    }

    /// The window's workspace after `name` is gone: the most recently
    /// active other one.
    pub(super) fn next_group(&self, name: Option<&str>) -> Option<String> {
        self.named_workspaces()
            .into_iter()
            .filter(|g| Some(g.name.as_str()) != name && g.members.iter().any(|(_, w)| w.tabs > 0))
            .max_by_key(Group::active)
            .map(|g| g.name)
    }

    /// The next (or previous) workspace.
    pub(super) fn cycle_workspace(&mut self, forward: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        let groups = self.named_workspaces();
        if groups.len() < 2 {
            cx.propagate();
            return;
        }
        let current = self.current_name();
        let at = groups.iter().position(|g| Some(&g.name) == current.as_ref()).unwrap_or(0);
        let n = groups.len();
        let next = if forward { (at + 1) % n } else { (at + n - 1) % n };
        let name = groups[next].name.clone();
        self.switch_group(&name, window, cx);
    }

    // ---- renaming, closing --------------------------------------------------

    /// Rename workspace `name` to `new` on every host.
    pub(super) fn rename_group(&mut self, name: &str, new: String, window: &mut Window, cx: &mut Context<'_, Self>) {
        let new = new.trim().to_string();
        if new.is_empty() || new == name {
            return;
        }
        let groups = self.named_workspaces();
        if groups.iter().any(|g| g.name == new) {
            let toast = Toast::info(format!("There's a workspace named “{new}” already")).body("Pick another name.");
            toast::show_in(window, cx, toast.key("workspace.rename"));
            return;
        }
        let Some(g) = groups.into_iter().find(|g| g.name == name) else { return };
        if self.join.name().as_deref() == Some(name) {
            self.set_current_name(Some(new.clone()));
        }
        for (conn, w) in g.members {
            self.rename_workspace(&conn, w.id, new.clone(), cx);
        }
        self.refresh_switcher(cx);
    }

    /// Close workspace `name` on every host: an empty one right away; one
    /// with running shells (including detached tabs) asks first whether to
    /// move its tabs to another workspace or end them.
    pub(super) fn close_workspace(&mut self, name: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let groups = self.named_workspaces();
        let Some(g) = groups.iter().find(|g| g.name == name).cloned() else { return };
        let current = self.current_name();
        // Where its tabs go: the window's workspace, or (closing that one)
        // the most recently active other one.
        let into = if current.as_deref() == Some(name) { self.next_group(Some(name)) } else { current };
        let Some(into) = into else {
            let toast = Toast::info("This is the only workspace").body("Close its tabs instead; there's always one workspace.");
            toast::show_in(window, cx, toast.key("workspace.close"));
            return;
        };
        let mut tabs = 0;
        let mut shells: HashMap<usize, Vec<SessionId>> = HashMap::new();
        for (conn, w) in &g.members {
            let (n, s) = match self.shown_index(conn).filter(|&i| self.shown[i].id == w.id) {
                Some(i) => {
                    let local = self.local_target(i, cx);
                    (local.tabs.len(), local.sessions())
                }
                None => (w.tabs as usize, w.sessions.clone()),
            };
            tabs += n;
            shells.entry(conn.key()).or_default().extend(s);
        }
        self.close_switcher(window, cx);
        let total: usize = shells.values().map(Vec::len).sum();
        if total == 0 {
            self.finish_close_group(name.to_string(), into, false, HashMap::new(), window, cx);
            return;
        }
        let shells_text = if total == 1 { "1 shell".to_string() } else { format!("{total} shells") };
        let (move_label, move_help, question) = if tabs == 0 {
            (
                format!("Move detached tabs to {into}"),
                "Nothing ends; they stay detached there".to_string(),
                format!("Close “{name}”: what about its detached tabs?"),
            )
        } else {
            let tabs_text = if tabs == 1 { "1 tab".to_string() } else { format!("{tabs} tabs") };
            (
                format!("Move {tabs_text} to {into}"),
                "Nothing ends; they show up there".to_string(),
                format!("Close “{name}”: what about its tabs?"),
            )
        };
        let choices = vec![
            ("move".to_string(), move_label, move_help),
            ("close".to_string(), format!("Close them (ends {shells_text})"), "Whatever runs in them stops".to_string()),
        ];
        let mut field = crate::command_palette::Field::choice("what", &question, choices);
        field.spec.default = Some("move".into());
        let me = cx.entity().downgrade();
        let name = name.to_string();
        let ask = crate::command_palette::Ask::new("Close workspace", vec![field], move |answers, window, cx| {
            let kill = answers.get("what").is_some_and(|a| a == "close");
            let (name, into, shells) = (name.clone(), into.clone(), shells.clone());
            let _ = me.update(cx, |this, cx| this.finish_close_group(name, into, kill, shells, window, cx));
        });
        self.open_ask(ask, window, cx);
    }

    /// Close workspace `name` on every host: its tabs move into workspace
    /// `into` there (a host without one renames it to `into`), or with
    /// `kill` the shells the user was asked about (`confirmed`, by host)
    /// end.
    fn finish_close_group(
        &mut self,
        name: String,
        into: String,
        kill: bool,
        confirmed: HashMap<usize, Vec<SessionId>>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(g) = self.named_workspaces().into_iter().find(|g| g.name == name) else { return };
        if self.current_name().as_deref() == Some(name.as_str()) {
            self.set_current_name(Some(into.clone()));
        }
        for (conn, w) in g.members {
            let id = w.id;
            let dest = saved::named(&self.host_list(&conn), &into).filter(|d| d.id != id).cloned();
            let here = self.shown_index(&conn).is_some_and(|i| self.shown[i].id == id);
            let confirmed = confirmed.get(&conn.key()).cloned().unwrap_or_default();
            if kill {
                match (here, dest) {
                    (true, Some(d)) => self.finish_close(&conn, id, Some(d.id), true, confirmed, window, cx),
                    (true, None) => self.close_here_and_leave(&conn, id, confirmed, window, cx),
                    (false, _) => self.finish_close(&conn, id, None, true, confirmed, window, cx),
                }
                continue;
            }
            let shows_dest = |this: &Self, d: WorkspaceId| this.shown_index(&conn).is_some_and(|i| this.shown[i].id == d);
            match dest {
                // Nothing to move into there: it becomes that workspace.
                None => self.rename_workspace(&conn, id, into.clone(), cx),
                Some(d) if here || shows_dest(self, d.id) => self.finish_close(&conn, id, Some(d.id), false, confirmed, window, cx),
                // An empty one there: this one takes its place.
                Some(d) if d.tabs == 0 && d.sessions.is_empty() => self.replace_empty(conn, d.id, id, into.clone(), window, cx),
                Some(_) => {
                    let host = super::groups::host_label(&Spawner::Daemon(conn.clone()));
                    let toast = Toast::info(format!("Kept “{name}” on {host}")).body(format!("Show “{into}” there, then close it again."));
                    toast::show_in(window, cx, toast.key(format!("workspace.close:{}", conn.key())));
                }
            }
        }
        self.align_hosts(None, window, cx);
        self.refresh_switcher(cx);
        cx.notify();
    }

    /// On `conn`, close the empty workspace `empty` and rename `id` to
    /// `name` (closing `id` into `empty` would leave the same tabs under the
    /// same name), then show it if the window's workspace is `name`.
    fn replace_empty(
        &mut self,
        conn: Arc<Connection>,
        empty: WorkspaceId,
        id: WorkspaceId,
        name: String,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let task = cx.background_executor().spawn({
            let conn = conn.clone();
            async move {
                conn.close_workspace(empty)?;
                conn.rename_workspace(id, name)?;
                conn.list_workspaces_seq()
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((seq, list)) => {
                    this.note_list(&conn, seq, &list);
                    this.align_host(&conn, window, cx);
                    this.refresh_switcher(cx);
                }
                Err(e) => {
                    toast::show_in(window, cx, Toast::error("Couldn't close the workspace").body(format!("{e:#}")).key("workspace.close"));
                }
            });
        })
        .detach();
    }

    /// Workspace `id`, shown on `conn`, closes with its shells ended, and
    /// the window shows nothing more there (the host has no workspace with
    /// the window's new name).
    fn close_here_and_leave(
        &mut self,
        conn: &Arc<Connection>,
        id: WorkspaceId,
        confirmed: Vec<SessionId>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(i) = self.shown_index(conn) else { return };
        let full = self.local_target(i, cx);
        if full.sessions().iter().any(|s| !confirmed.contains(s)) {
            self.ask_close_again(conn, id, window, cx);
            return;
        }
        let only = self.shown[i].list.len() < 2;
        self.park_shown(i, false, cx);
        let Some(p) = self.parked.iter().position(|p| Arc::ptr_eq(&p.conn, conn) && p.id == id) else { return };
        let leaving = self.parked.remove(p);
        let sessions: Vec<_> = leaving.tabs.iter().flat_map(|t| t.panes.iter()).map(|p| p.view.read(cx).session().clone()).collect();
        let instantiated: HashSet<SessionId> = sessions.iter().filter_map(|s| s.daemon_id()).collect();
        let extra: Vec<SessionId> = full.sessions().into_iter().filter(|s| !instantiated.contains(s)).collect();
        self.release_tabs(leaving.tabs, cx);
        self.kill_sessions(sessions, cx).detach();
        conn.leave_workspace(self.join.view);
        let c = conn.clone();
        cx.background_executor()
            .spawn(async move {
                for s in extra {
                    if let Err(e) = c.kill(s) {
                        log::info!("ending session {s}: {e:#}");
                    }
                }
                // The host's only workspace stays (empty now).
                if !only && let Err(e) = c.close_workspace(id) {
                    log::info!("closing workspace {id}: {e:#}");
                }
            })
            .detach();
    }

    /// The workspace changed while its close was asked about: ask again.
    pub(super) fn ask_close_again(&mut self, conn: &Arc<Connection>, id: WorkspaceId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let toast = Toast::info("The workspace changed meanwhile").body("Nothing ended; here's the question again.");
        toast::show_in(window, cx, toast.key("workspace.close"));
        if let Some(w) = self.host_list(conn).into_iter().find(|w| w.id == id) {
            self.close_workspace(&w.name, window, cx);
        }
    }
}

/// Let go of what a join attached that the window won't show.
fn release_joined(j: &saved::Joined) {
    for s in j.sessions.values() {
        s.release_view();
    }
    for (s, _) in &j.extra {
        s.release_view();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn next_name_skips_taken_names() {
        assert_eq!(next_name(["Main"].into_iter()), "Workspace 2");
        assert_eq!(next_name(["Main", "Workspace 2", "Workspace 4"].into_iter()), "Workspace 3");
    }

    fn ws(id: WorkspaceId, name: &str, tabs: u32) -> WorkspaceInfo {
        WorkspaceInfo { id, name: name.into(), revision: 0, tabs, sessions: Vec::new(), views: 0, active: id }
    }

    #[test]
    fn one_workspace_per_name_across_hosts() {
        let lists =
            vec![("local", vec![ws(1, "Main", 2), ws(2, "api", 1)]), ("devbox", vec![ws(7, "Main", 0), ws(8, "api", 3), ws(9, "web", 1)])];
        let groups = group(lists, None);
        let names: Vec<&str> = groups.iter().map(|g| g.name.as_str()).collect();
        assert_eq!(names, ["Main", "api", "web"]);
        let api: Vec<(&str, WorkspaceId)> = groups[1].members.iter().map(|(h, w)| (*h, w.id)).collect();
        assert_eq!(api, [("local", 2), ("devbox", 8)]);
    }

    #[test]
    fn empty_workspaces_are_left_out_unless_shown() {
        let lists = vec![("devbox", vec![ws(7, "Main", 0), ws(8, "api", 3)])];
        assert_eq!(group(lists.clone(), None).len(), 1);
        assert_eq!(group(lists, Some("Main")).len(), 2);
    }

    #[test]
    fn group_key_follows_the_name() {
        assert_eq!(group_key("Main"), group_key("Main"));
        assert_ne!(group_key("Main"), group_key("Workspace 2"));
    }
}
