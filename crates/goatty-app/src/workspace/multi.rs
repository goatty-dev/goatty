//! Multi-host workspaces: a window shows one workspace (by [`WorkspaceUid`])
//! across every host that participates in it.
//!
//! Each `goattyd` keeps its own slice of a workspace (`sync.rs`: tabs, splits,
//! detached tabs, live sessions), keyed by a stable cross-host [`WorkspaceUid`].
//! The app-global [`store::Store`] (`workspaces.json`) remembers every
//! workspace's UID, latest LWW name, and host memberships across windows and
//! restarts.
//!
//! This module coordinates multi-host operations:
//! * **Switching** ([`Workspace::switch_workspace_uid`]): parks every host not
//!   in the target workspace (keeping its sessions attached for activity marks)
//!   and joins/wakes every host that is.
//! * **Renaming & closing** ([`Workspace::rename_workspace_uid`],
//!   [`Workspace::close_workspace_uid`]): acts across every live host (including
//!   background/dormant hosts without needing to show them first), and updates
//!   `Store` so offline hosts converge via LWW on reconnect.
//! * **Cross-machine peer discovery** ([`Workspace::publish_peers`],
//!   [`Workspace::refresh_peers`]): publishes each workspace's participating
//!   hosts to its daemons (`SetWorkspacePeers`), auto-connects local /
//!   already-pooled / paired Tailnet peers, and exposes unconnected SSH or
//!   offline peers as click-to-connect [`GhostPeer`] pills.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use goatty_client::{Connection, Endpoint, WorkspaceEvent, WorkspaceSink};
use goatty_proto::{SessionId, WorkspaceId, WorkspaceInfo, WorkspacePeer, WorkspaceUid};
use gpui::{Context, Window};

use super::reopen::{HostRecord, SavedHost, WindowRecord};
use super::saved::{self, Layout, Startup, WorkspaceTarget};
use super::store::{self, Store, WorkspaceSummary};
use super::{Workspace, sync};
use crate::connect::ConnectPlan;
use crate::hosts::{self, HostRef};
use crate::session::{AttachMode, Spawner};
use crate::settings_window::HostLink;
use crate::tailnet::TailnetList;
use crate::toast::{self, Toast};

/// A peer host advertised by this workspace that isn't connected in this
/// window yet, rendered as a click-to-connect ghost chip in the tab bar /
/// sidebar.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct GhostPeer {
    pub key: String,
    pub peer: WorkspacePeer,
    /// True when an automatic Tailnet connect attempt failed/timed out.
    pub offline: bool,
}

/// No-op sink used for transient background workspace operations (like
/// creating a destination slice on a dormant host when moving tabs during close).
struct NoopSink;
impl WorkspaceSink for NoopSink {
    fn workspace(&self, _: usize, _: WorkspaceEvent) {}
}

/// How a discovered [`WorkspacePeer`] resolves on this computer.
enum PeerTarget {
    /// This computer's own local daemon.
    Local,
    /// An already-open daemon connection in the process pool.
    Live(Arc<Connection>),
    /// A paired Tailnet host (safe to auto-connect without prompts).
    PairedTailnet(Endpoint),
    /// An SSH host alias (never blind-connected; click-to-connect ghost pill).
    ClickSsh(String),
    /// A configured host matched by label (click-to-connect ghost pill).
    ClickHost(HostRef),
    /// Unknown/unconfigured peer on this machine (ghost pill opens Host Switcher).
    Manual,
}

/// This computer's own Tailscale MagicDNS name, when Tailnet discovery ran.
fn my_tailnet_dns(cx: &gpui::App) -> Option<String> {
    let list = cx.try_global::<TailnetList>()?;
    let status = list.discovery.as_ref()?.tailscale.running()?;
    let dns = status.me.host_id().trim();
    (!dns.is_empty()).then(|| dns.to_string())
}

/// Resolve how this computer can reach `peer`.
fn resolve_peer(peer: &WorkspacePeer, cx: &gpui::App) -> PeerTarget {
    // 1. Is it this computer?
    if !peer.host_id.is_empty() && crate::shared_sync::state(cx).and_then(|s| s.me.as_deref()) == Some(peer.host_id.as_str()) {
        return PeerTarget::Local;
    }
    if let (Some(my_dns), Some(p_dns)) = (my_tailnet_dns(cx), peer.tailnet_dns.as_deref())
        && my_dns == p_dns
    {
        return PeerTarget::Local;
    }

    // 2. Does it match an already-live daemon connection in the pool?
    let shared = crate::shared_sync::state(cx);
    for conn in hosts::pool::all() {
        if !peer.host_id.is_empty()
            && shared.and_then(|s| s.id_of(&HostLink::Daemon(conn.clone()))).as_deref() == Some(peer.host_id.as_str())
        {
            return PeerTarget::Live(conn);
        }
        if reaches(&conn, peer) {
            return PeerTarget::Live(conn);
        }
    }

    // 3. Does it match a paired Tailnet host? (Auto-connectable without prompts.)
    if let Some(tailnet) = cx.try_global::<TailnetList>() {
        let matched = tailnet
            .known
            .iter()
            .find(|kh| (!peer.host_id.is_empty() && kh.key == peer.host_id) || peer.tailnet_dns.as_deref() == Some(kh.dns.as_str()));
        if let Some(kh) = matched {
            return PeerTarget::PairedTailnet(HostRef::Tailnet { dns: kh.dns.clone(), name: kh.name.clone() }.endpoint());
        }
    }

    // 4. SSH host hint (never blind-connected — click-to-connect ghost pill).
    if let Some(ssh) = &peer.ssh_host {
        return PeerTarget::ClickSsh(ssh.clone());
    }

    // 5. Does its label match a known SSH host configured on this machine?
    for entry in hosts::current(cx) {
        if entry.host.eq_ignore_ascii_case(&peer.label) {
            return PeerTarget::ClickHost(HostRef::Ssh(entry.host));
        }
    }

    PeerTarget::Manual
}

/// Whether one of `conn`'s routes is how `peer` says it can be reached.
fn reaches(conn: &Connection, peer: &WorkspacePeer) -> bool {
    std::iter::once(conn.endpoint().clone()).chain(conn.routes()).any(|r| match r {
        Endpoint::Tailnet(t) => peer.tailnet_dns.as_deref() == Some(t.dns.as_str()),
        Endpoint::Ssh(s) => peer.ssh_host.as_deref() == Some(s.host.as_str()),
        _ => false,
    })
}

/// Build a [`WorkspacePeer`] describing a live daemon connection `conn` so
/// other machines can identify and reach it.
pub(super) fn peer_for_conn(conn: &Arc<Connection>, tabs: u32, cx: &gpui::App) -> WorkspacePeer {
    let shared = crate::shared_sync::state(cx);
    let tailnet = cx.try_global::<TailnetList>();
    let mut host_id = shared.and_then(|s| s.id_of(&HostLink::Daemon(conn.clone()))).unwrap_or_default();

    let (label, mut tailnet_dns, ssh_host) = match conn.endpoint() {
        Endpoint::Local => {
            let hostname = conn.host().hostname;
            let label = if !hostname.is_empty() { hostname } else { "local".into() };
            if host_id.is_empty()
                && let Some(me) = shared.and_then(|s| s.me.clone())
            {
                host_id = me;
            }
            (label, my_tailnet_dns(cx), None)
        }
        Endpoint::Tailnet(t) => {
            if host_id.is_empty()
                && let Some(kh) = tailnet.and_then(|l| l.known.iter().find(|k| k.dns == t.dns))
            {
                host_id = kh.key.clone();
            }
            (t.name.clone(), Some(t.dns.clone()), None)
        }
        Endpoint::Ssh(s) => {
            let ssh = s.remote_daemon.is_none().then(|| s.host.clone());
            (s.host.clone(), None, ssh)
        }
        Endpoint::Wsl(w) => (w.host.clone(), None, None),
        Endpoint::Command { label, .. } => (label.clone(), None, None),
    };

    // If connected over SSH to a host that is ALSO paired on Tailscale, attach
    // its Tailnet DNS so other machines on the tailnet can auto-connect to it.
    if tailnet_dns.is_none()
        && !host_id.is_empty()
        && let Some(kh) = tailnet.and_then(|l| l.known.iter().find(|k| k.key == host_id))
    {
        tailnet_dns = Some(kh.dns.clone());
    }

    WorkspacePeer { host_id, label, tailnet_dns, ssh_host, tabs }
}

/// Build a [`WorkspacePeer`] hint from a persisted [`SavedHost`] (for SSH hosts
/// remembered in `workspaces.json` that aren't connected yet).
fn peer_for_saved_host(host: &SavedHost) -> Option<WorkspacePeer> {
    // Its key tells it apart from a peer another host names differently.
    let host_id = crate::routes::computer(&host.host_ref()).and_then(|c| c.key.clone()).unwrap_or_default();
    match host {
        SavedHost::Ssh { host } => {
            Some(WorkspacePeer { host_id, label: host.clone(), tailnet_dns: None, ssh_host: Some(host.clone()), tabs: 0 })
        }
        SavedHost::Tailnet { dns, name } => {
            Some(WorkspacePeer { host_id, label: name.clone(), tailnet_dns: Some(dns.clone()), ssh_host: None, tabs: 0 })
        }
        SavedHost::Local | SavedHost::Wsl { .. } => None,
    }
}

/// Whether `conn` matches `peer` (so we don't list a host as a peer of itself
/// or as a ghost peer when it's already shown).
fn conn_matches_peer(conn: &Arc<Connection>, peer: &WorkspacePeer, cx: &gpui::App) -> bool {
    let mine = peer_for_conn(conn, 0, cx);
    mine.same_host(peer) || reaches(conn, peer)
}

impl Workspace {
    // ---- which hosts belong to it -------------------------------------------

    /// `conn` shows its part of `uid` in this window now.
    pub(super) fn host_came(&mut self, conn: &Arc<Connection>, uid: WorkspaceUid, cx: &gpui::App) {
        if uid.is_main() {
            self.main_hosts.insert(conn.key());
        }
        self.left_peers.retain(|(u, p)| *u != uid || !conn_matches_peer(conn, p, cx));
    }

    /// The window is done with `sh`'s host in that workspace: its last tab
    /// there was closed or detached. The hosts forget each other, or they'd
    /// bring each other back the next time one of them opens it.
    pub(super) fn host_left(&mut self, sh: &sync::Shown, cx: &mut Context<'_, Self>) {
        if sh.uid.is_main() {
            self.main_hosts.remove(&sh.conn.key());
        }
        self.left_peers.push((sh.uid, peer_for_conn(&sh.conn, 0, cx)));
        let (conn, id) = (sh.conn.clone(), sh.id);
        cx.background_executor()
            .spawn(async move {
                // It may have ended with its last tab.
                if let Err(e) = conn.set_workspace_peers(id, Vec::new()) {
                    log::debug!("clearing workspace peers on {}: {e:#}", conn.endpoint().label());
                }
            })
            .detach();
    }

    /// Whether `conn`'s slice of `uid` is part of the workspace this window
    /// shows. Only a question for Main, which every goattyd has: it is if it
    /// was shown here, or if a host that is (or `lead`) names it.
    fn belongs(&self, conn: &Arc<Connection>, uid: WorkspaceUid, lead: Option<&Arc<Connection>>, cx: &gpui::App) -> bool {
        if !uid.is_main() || self.main_hosts.contains(&conn.key()) {
            return true;
        }
        let Some(store) = cx.try_global::<Store>() else { return false };
        let shown = self.shown.iter().filter(|sh| sh.uid == uid).map(|sh| &sh.conn);
        let peers = shown.chain(lead).filter_map(|c| store.find_on_conn(c, uid)).flat_map(|w| w.peers);
        peers.filter(|p| p.tabs > 0).any(|p| conn_matches_peer(conn, &p, cx))
    }

    // ---- current workspace identity -----------------------------------------

    /// The UID of the workspace this window currently shows.
    pub(super) fn current_uid(&self) -> Option<WorkspaceUid> {
        self.join.uid().or_else(|| self.active_shown().map(|i| self.shown[i].uid))
    }

    /// The display name of the workspace this window currently shows.
    pub(super) fn current_name(&self, cx: &gpui::App) -> Option<String> {
        if let Some(uid) = self.current_uid() {
            if let Some(rec) = cx.try_global::<Store>().and_then(|s| s.record(uid))
                && !rec.name.is_empty()
            {
                return Some(rec.name.clone());
            }
            if let Some(t) = self.join.target()
                && t.uid == uid
                && !t.name.is_empty()
            {
                return Some(t.name);
            }
            if let Some(sh) = self.shown.iter().find(|s| s.uid == uid) {
                return Some(sh.name());
            }
        }
        self.active_shown().map(|i| self.shown[i].name())
    }

    /// Update this window's active multi-host workspace identity.
    pub(super) fn set_current_workspace(&mut self, uid: WorkspaceUid, name: String, name_updated_at: u64) {
        self.join.set(Some(WorkspaceTarget { uid, name, name_updated_at }));
    }

    /// Record a daemon's workspace list in the global `Store`, push any stale
    /// LWW renames back to that daemon, and keep `self.join`'s name fresh.
    pub(super) fn ingest_host_list(&mut self, conn: &Arc<Connection>, seq: u64, list: &[WorkspaceInfo], cx: &mut Context<'_, Self>) {
        let stale = store::ingest_host_list(cx, conn, seq, list);
        store::push_stale_renames(cx, stale);
        // If our active workspace's LWW name moved forward in the store, keep
        // `self.join` up to date for future connecting tabs.
        if let Some(cur) = self.join.target()
            && let Some(rec) = cx.try_global::<Store>().and_then(|s| s.record(cur.uid))
            && rec.name_updated_at >= cur.name_updated_at
            && !rec.name.is_empty()
            && (rec.name != cur.name || rec.name_updated_at != cur.name_updated_at)
        {
            self.set_current_workspace(cur.uid, rec.name.clone(), rec.name_updated_at);
        }
    }

    /// All multi-host workspaces visible to this window (across `Store` and
    /// every live connection), omitting empty ones except the current one.
    pub(super) fn workspace_summaries(&self, cx: &gpui::App) -> Vec<WorkspaceSummary> {
        let cur = self.current_uid();
        let mut out = cx.try_global::<Store>().map(|s| s.summaries(cur)).unwrap_or_default();
        out.iter_mut().for_each(|s| self.keep_own_main(s, cx));
        out
    }

    /// Leave the Main workspaces of unrelated hosts out of `s`: renaming or
    /// closing this window's is none of theirs.
    fn keep_own_main(&self, s: &mut WorkspaceSummary, cx: &gpui::App) {
        let own: Vec<bool> = s.live_members.iter().map(|(c, _)| self.belongs(c, s.uid, None, cx)).collect();
        if own.contains(&true) {
            let mut own = own.into_iter();
            s.live_members.retain(|_| own.next().unwrap_or_default());
        }
    }

    /// Host `conn` is on its way to a workspace (a connecting tab or a
    /// background join): leave it alone until it's there.
    fn host_busy(&self, endpoint: &Endpoint, cx: &gpui::App) -> bool {
        self.tabs.iter().any(|t| t.connecting.as_ref().is_some_and(|(v, _)| crate::routes::same_host(v.read(cx).endpoint(), endpoint)))
    }

    fn conn_busy(&self, conn: &Arc<Connection>, cx: &gpui::App) -> bool {
        self.joining.contains(&conn.key()) || self.host_busy(conn.endpoint(), cx)
    }

    /// The workspace on `conn` belonging to `uid`, if it has tabs to show
    /// (or this window already shows it).
    fn slice_on(&self, conn: &Arc<Connection>, uid: WorkspaceUid, cx: &gpui::App) -> Option<WorkspaceId> {
        if let Some(i) = self.shown_index(conn)
            && self.shown[i].uid == uid
        {
            return Some(self.shown[i].id);
        }
        cx.try_global::<Store>().and_then(|s| s.find_on_conn(conn, uid)).filter(|w| w.tabs > 0 || !w.sessions.is_empty()).map(|w| w.id)
    }

    /// The next most recently active workspace after `exclude` (by real unix-ms
    /// `active` timestamp across all hosts).
    pub(super) fn next_workspace_uid(&self, exclude: Option<WorkspaceUid>, cx: &gpui::App) -> Option<WorkspaceUid> {
        self.workspace_summaries(cx).into_iter().filter(|s| Some(s.uid) != exclude && !s.is_empty()).max_by_key(|s| s.active).map(|s| s.uid)
    }

    /// Every live connection currently relevant to this window (shown, parked,
    /// or tracked in `Store`).
    fn all_live_conns(&self, cx: &gpui::App) -> Vec<Arc<Connection>> {
        let mut conns: Vec<Arc<Connection>> = Vec::new();
        let mut push = |c: Arc<Connection>| {
            if !conns.iter().any(|k| Arc::ptr_eq(k, &c)) {
                conns.push(c);
            }
        };
        for sh in &self.shown {
            push(sh.conn.clone());
        }
        for p in &self.parked {
            push(p.conn.clone());
        }
        if let Some(store) = cx.try_global::<Store>() {
            for c in store.live_conns() {
                push(c);
            }
        }
        conns
    }

    // ---- switching ----------------------------------------------------------

    /// Switch this window to multi-host workspace `uid`: every host in `uid`
    /// shows its slice (joining in background / waking parked tabs), and every
    /// host not in `uid` goes dormant (its tabs parked, still attached for
    /// activity marks).
    pub(super) fn switch_workspace_uid(&mut self, uid: WorkspaceUid, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.close_switcher(window, cx);
        let Some(summary) = cx.try_global::<Store>().and_then(|s| s.summary(uid)) else {
            let toast = Toast::info("That workspace is gone").body("Its tabs closed meanwhile.");
            toast::show_in(window, cx, toast.key("workspace.switch"));
            return;
        };

        let conns = self.all_live_conns(cx);
        let active_conn = self.active_tab().and_then(|t| t.host.as_ref()).and_then(Spawner::connection).cloned();
        // Main: the one this window showed before, else this computer's, not
        // whichever the active tab's host has.
        let near = |c: &&Arc<Connection>| !uid.is_main() || self.main_hosts.contains(&c.key());
        let local = |c: &&Arc<Connection>| uid.is_main() && c.endpoint().is_local();
        let has = |c: &&Arc<Connection>| self.slice_on(c, uid, cx).is_some();
        let lead_conn = active_conn
            .iter()
            .filter(near)
            .chain(conns.iter().filter(near))
            .chain(conns.iter().filter(local))
            .chain(&active_conn)
            .chain(&conns)
            .find(has)
            .cloned();

        // Find a saved host to connect if no live connection currently has tabs for `uid`.
        let lead_saved = if lead_conn.is_none() { summary.saved_hosts.first().cloned() } else { None };

        if lead_conn.is_none() && lead_saved.is_none() {
            let toast = Toast::info(format!("Nothing to show in “{}”", summary.name)).body("Its tabs closed meanwhile.");
            toast::show_in(window, cx, toast.key("workspace.switch"));
            return;
        }

        let now = saved::now_ms();
        self.set_current_workspace(uid, summary.name.clone(), summary.name_updated_at);
        cx.default_global::<Store>().touch_active(uid, now);
        self.ghost_peers.clear();

        if let Some(lead) = lead_conn {
            let id = self.slice_on(&lead, uid, cx).expect("checked");
            match self.shown_index(&lead) {
                Some(i) if self.shown[i].id == id => {
                    if let Some(at) = self.tabs.iter().position(|t| sync::on_conn(t, &lead)) {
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
                        cwd: None,
                    };
                    let at = self.tabs.len();
                    self.open_connect_tab_at(plan, at, window, cx);
                }
            }
            self.align_hosts_to_current(Some(&lead), window, cx);
        } else if let Some(saved_host) = lead_saved {
            // No live connection has `uid` yet (e.g. a remote-only workspace
            // remembered in `workspaces.json` after restart): open a connect
            // tab first, then park all currently shown hosts so the window
            // never goes momentarily empty.
            let plan = ConnectPlan {
                endpoint: saved_host.host_ref().endpoint(),
                mode: AttachMode::JoinUid(uid),
                initial_links: Vec::new(),
                plain: false,
                conn: None,
                join: None,
                active_tab: None,
                run: None,
                cwd: None,
            };
            let at = self.tabs.len();
            self.open_connect_tab_at(plan, at, window, cx);
            self.align_hosts_to_current(None, window, cx);
        }

        self.refresh_peers(window, cx);
        self.record_window(cx);
        cx.notify();
    }

    /// Bring every host (except `except`) in line with the window's active
    /// workspace `current_uid`: hosts with a slice for `current_uid` join it in
    /// the background; hosts without one go dormant (parked).
    pub(super) fn align_hosts_to_current(&mut self, except: Option<&Arc<Connection>>, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(uid) = self.current_uid() else { return };
        let active = self.active_tab().map(|t| t.id);
        let mut changed = false;
        for conn in self.all_live_conns(cx) {
            if except.is_some_and(|e| Arc::ptr_eq(e, &conn)) {
                continue;
            }
            changed |= self.align_host(&conn, uid, except, window, cx);
        }
        if changed && !self.tabs.is_empty() {
            let at = active.and_then(|id| self.tab_index(id)).unwrap_or(self.active).min(self.tabs.len() - 1);
            self.activate(at, window, cx);
        }
    }

    /// Bring `conn` to workspace `uid`: show its slice if it has one, else
    /// park its tabs and leave its workspace so it goes dormant.
    /// Returns `true` when tabs left the visible strip.
    pub(super) fn align_host_to_uid(
        &mut self,
        conn: &Arc<Connection>,
        uid: WorkspaceUid,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        self.align_host(conn, uid, None, window, cx)
    }

    fn align_host(
        &mut self,
        conn: &Arc<Connection>,
        uid: WorkspaceUid,
        lead: Option<&Arc<Connection>>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        if self.conn_busy(conn, cx) {
            return false;
        }
        let target = self.slice_on(conn, uid, cx).filter(|_| self.belongs(conn, uid, lead, cx));
        match (self.shown_index(conn), target) {
            (Some(i), _) if self.shown[i].uid == uid => false,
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

    /// Put host `i`'s tabs away (still attached in `self.parked` for activity
    /// marks and instant switching back) and stop showing a workspace on that
    /// daemon.
    pub(super) fn make_dormant(&mut self, i: usize, cx: &mut Context<'_, Self>) {
        let conn = self.shown[i].conn.clone();
        self.park(i, cx);
        conn.leave_workspace(self.join.view);
    }

    /// Show workspace `id` on `conn` (its tabs at `at`) without a connecting
    /// tab and without stealing focus.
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
                    Ok(Startup::Joined(j))
                        if !j.is_empty() && this.shown_index(&conn).is_none() && this.current_uid() == Some(j.info.uid) =>
                    {
                        let at = at.min(this.tabs.len());
                        this.show_joined(at, j, Spawner::Daemon(conn.clone()), None, false, window, cx);
                    }
                    Ok(Startup::Joined(j)) => {
                        release_joined(&j);
                        match this.shown_index(&conn).map(|i| this.shown[i].id) {
                            Some(shown) => {
                                let (c, sink) = (conn.clone(), this.join.sink.clone());
                                cx.background_executor()
                                    .spawn(async move {
                                        let _ = c.join_workspace(view, Some(shown), sink);
                                    })
                                    .detach();
                            }
                            None => conn.leave_workspace(view),
                        }
                    }
                    Ok(Startup::Session(s)) => {
                        s.release_view();
                    }
                    Ok(Startup::Nothing) => {}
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

    /// Cycle to the next (or previous) multi-host workspace.
    pub(super) fn cycle_workspace(&mut self, forward: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        let summaries = self.workspace_summaries(cx);
        if summaries.len() < 2 {
            cx.propagate();
            return;
        }
        let current = self.current_uid();
        let at = summaries.iter().position(|s| Some(s.uid) == current).unwrap_or(0);
        let n = summaries.len();
        let next = if forward { (at + 1) % n } else { (at + n - 1) % n };
        let uid = summaries[next].uid;
        self.switch_workspace_uid(uid, window, cx);
    }

    // ---- renaming, closing --------------------------------------------------

    /// Rename workspace `uid` to `new` across `Store` and every connected
    /// daemon that holds a slice for `uid`. Offline hosts converge via LWW on
    /// reconnect.
    pub(super) fn rename_workspace_uid(&mut self, uid: WorkspaceUid, new: String, window: &mut Window, cx: &mut Context<'_, Self>) {
        let new = new.trim().to_string();
        if new.is_empty() {
            return;
        }
        let summaries = self.workspace_summaries(cx);
        let Some(target) = summaries.iter().find(|s| s.uid == uid).cloned() else { return };
        if target.name == new {
            return;
        }
        if summaries.iter().any(|s| s.uid != uid && s.name == new) {
            let toast = Toast::info(format!("There's a workspace named “{new}” already")).body("Pick another name.");
            toast::show_in(window, cx, toast.key("workspace.rename"));
            return;
        }
        let updated_at = saved::now_ms().max(target.name_updated_at.saturating_add(1));
        cx.default_global::<Store>().rename(uid, &new, updated_at);
        if self.current_uid() == Some(uid) {
            self.set_current_workspace(uid, new.clone(), updated_at);
        }
        for (conn, w) in target.live_members {
            self.rename_workspace(&conn, w.id, new.clone(), updated_at, cx);
        }
        self.refresh_switcher(cx);
        cx.notify();
    }

    /// Close workspace `uid` across every host: an empty one goes right away;
    /// one with running shells (including detached tabs) asks once whether to
    /// move its tabs to another workspace or end them.
    pub(super) fn close_workspace_uid(&mut self, uid: WorkspaceUid, window: &mut Window, cx: &mut Context<'_, Self>) {
        let summaries = self.workspace_summaries(cx);
        let Some(target) = summaries.iter().find(|s| s.uid == uid).cloned() else { return };
        let current = self.current_uid();
        let into_uid = if current == Some(uid) { self.next_workspace_uid(Some(uid), cx) } else { current };
        let Some(into_uid) = into_uid else {
            let toast = Toast::info("This is the only workspace").body("Close its tabs instead; there's always one workspace.");
            toast::show_in(window, cx, toast.key("workspace.close"));
            return;
        };
        let into_name = summaries.iter().find(|s| s.uid == into_uid).map(|s| s.name.clone()).unwrap_or_else(|| "Main".into());

        let mut tabs = 0usize;
        let mut shells: HashMap<usize, Vec<SessionId>> = HashMap::new();
        for (conn, w) in &target.live_members {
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
            self.finish_close_uid(uid, into_uid, false, HashMap::new(), window, cx);
            return;
        }
        let shells_text = if total == 1 { "1 shell".to_string() } else { format!("{total} shells") };
        let (move_label, move_help, question) = if tabs == 0 {
            (
                format!("Move detached tabs to {into_name}"),
                "Nothing ends; they stay detached there".to_string(),
                format!("Close “{}”: what about its detached tabs?", target.name),
            )
        } else {
            let tabs_text = if tabs == 1 { "1 tab".to_string() } else { format!("{tabs} tabs") };
            (
                format!("Move {tabs_text} to {into_name}"),
                "Nothing ends; they show up there".to_string(),
                format!("Close “{}”: what about its tabs?", target.name),
            )
        };
        let choices = vec![
            ("move".to_string(), move_label, move_help),
            ("close".to_string(), format!("Close them (ends {shells_text})"), "Whatever runs in them stops".to_string()),
        ];
        let mut field = crate::command_palette::Field::choice("what", &question, choices);
        field.spec.default = Some("move".into());
        let me = cx.entity().downgrade();
        let ask = crate::command_palette::Ask::new("Close workspace", vec![field], move |answers, window, cx| {
            let kill = answers.get("what").is_some_and(|a| a == "close");
            let shells = shells.clone();
            let _ = me.update(cx, |this, cx| this.finish_close_uid(uid, into_uid, kill, shells, window, cx));
        });
        self.open_ask(ask, window, cx);
    }

    /// Complete closing workspace `uid` across every host: move its tabs into
    /// `into_uid` (including on dormant/background hosts!), or kill confirmed
    /// shells.
    fn finish_close_uid(
        &mut self,
        uid: WorkspaceUid,
        into_uid: WorkspaceUid,
        kill: bool,
        confirmed: HashMap<usize, Vec<SessionId>>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(mut target) = cx.try_global::<Store>().and_then(|s| s.summary(uid)) else { return };
        self.keep_own_main(&mut target, cx);
        let into_rec = cx.try_global::<Store>().and_then(|s| s.summary(into_uid));
        let (into_name, into_updated_at) =
            into_rec.as_ref().map(|r| (r.name.clone(), r.name_updated_at)).unwrap_or_else(|| ("Main".into(), 0));

        let closing_current = self.current_uid() == Some(uid);
        if closing_current {
            self.set_current_workspace(into_uid, into_name.clone(), into_updated_at);
        }

        // Migrate saved hosts from `uid` into `into_uid` when moving tabs.
        if !kill {
            let store = cx.default_global::<Store>();
            for h in &target.saved_hosts {
                store.add_host(into_uid, h.clone());
            }
        }
        cx.default_global::<Store>().remove(uid);

        for (conn, w) in target.live_members {
            let id = w.id;
            if !kill && into_uid.is_main() {
                // What moves there comes along.
                self.main_hosts.insert(conn.key());
            }
            let dest = cx.try_global::<Store>().and_then(|s| s.find_on_conn(&conn, into_uid)).filter(|d| d.id != id);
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

            let shows_dest = dest.as_ref().is_some_and(|d| self.shown_index(&conn).is_some_and(|i| self.shown[i].id == d.id));
            match dest {
                Some(d) if here || shows_dest => {
                    self.finish_close(&conn, id, Some(d.id), false, confirmed, window, cx);
                }
                _ => {
                    // Either `into_uid` doesn't exist yet on `conn`, or neither
                    // `uid` nor `into_uid` is currently shown here (dormant host).
                    // Move its tabs cleanly on the daemon off the UI thread!
                    if here {
                        // Park/leave `id` on this window before background move,
                        // then `align_hosts_to_current` will show `into_uid` once moved.
                        if let Some(i) = self.shown_index(&conn) {
                            self.save_shown_now(i, cx);
                            self.make_dormant(i, cx);
                        }
                    }
                    self.move_background_slice(conn, id, into_uid, into_name.clone(), into_updated_at, window, cx);
                }
            }
        }

        self.align_hosts_to_current(None, window, cx);
        self.refresh_peers(window, cx);
        self.refresh_switcher(cx);
        cx.notify();
    }

    /// Move all tabs and detached tabs of workspace `src_id` into workspace
    /// `dst_uid` on `conn` entirely in the background (without requiring either
    /// workspace to be shown in this window), then close `src_id`.
    #[allow(clippy::too_many_arguments)]
    fn move_background_slice(
        &mut self,
        conn: Arc<Connection>,
        src_id: WorkspaceId,
        dst_uid: WorkspaceUid,
        dst_name: String,
        dst_updated_at: u64,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let task = cx.background_executor().spawn({
            let conn = conn.clone();
            async move {
                let Some(src_wl) = conn.get_workspace(src_id)? else {
                    return anyhow::Ok(conn.list_workspaces_seq()?);
                };
                let src_alive: HashSet<SessionId> = src_wl.sessions.iter().copied().collect();
                let src_layout = Layout::parse(&src_wl.json, &src_alive);

                // Find or create `dst_uid` on `conn` using a transient view id
                // so this window's own `ViewId` membership isn't disturbed.
                let list = conn.list_workspaces()?;
                let (dst_id, mut dst_wl) = match list.iter().find(|w| w.uid == dst_uid && w.id != src_id) {
                    Some(w) => {
                        let wl = conn.get_workspace(w.id)?.ok_or_else(|| anyhow::anyhow!("destination workspace vanished"))?;
                        (w.id, wl)
                    }
                    None => {
                        let temp_view = saved::new_id();
                        let (info, wl) =
                            conn.create_workspace(temp_view, Some(dst_uid), Some(dst_name), dst_updated_at, Arc::new(NoopSink))?;
                        conn.leave_workspace(temp_view);
                        (info.id, wl)
                    }
                };

                // Merge `src_layout` into `dst_id` with optimistic conflict retry.
                let empty = Layout::new(Vec::new(), Vec::new());
                for _ in 0..8 {
                    let dst_alive: HashSet<SessionId> = dst_wl.sessions.iter().copied().collect();
                    let dst_layout = Layout::parse(&dst_wl.json, &dst_alive);
                    let merged = saved::merge(&empty, &src_layout, &dst_layout);
                    let json = merged.to_json();
                    let tabs = u32::try_from(merged.tabs.len()).unwrap_or(u32::MAX);
                    let sessions = merged.sessions();
                    match conn.save_workspace(0, dst_id, dst_wl.revision, tabs, sessions, json)? {
                        goatty_proto::SaveOutcome::Saved { .. } => break,
                        goatty_proto::SaveOutcome::Conflict(latest) => dst_wl = latest,
                        goatty_proto::SaveOutcome::Gone => anyhow::bail!("destination workspace was closed"),
                    }
                }

                if let Err(e) = conn.close_workspace(src_id) {
                    log::info!("closing moved source workspace {src_id}: {e:#}");
                }
                conn.list_workspaces_seq()
            }
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((seq, list)) => {
                    this.ingest_host_list(&conn, seq, &list, cx);
                    if let Some(uid) = this.current_uid() {
                        this.align_host_to_uid(&conn, uid, window, cx);
                    }
                    this.refresh_switcher(cx);
                    cx.notify();
                }
                Err(e) => {
                    let host = super::groups::host_label(&Spawner::Daemon(conn.clone()));
                    let toast = Toast::error(format!("Couldn't move tabs on {host}")).body(format!("{e:#}"));
                    toast::show_in(window, cx, toast.key(format!("workspace.close:{}", conn.key())));
                }
            });
        })
        .detach();
    }

    /// Workspace `id`, shown on `conn`, closes with its shells ended, and the
    /// window shows nothing more there (the host has no workspace for the
    /// window's new `uid`).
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
        if let Some(w) = cx.try_global::<Store>().and_then(|s| s.host_list(conn).into_iter().find(|w| w.id == id)) {
            self.close_workspace_uid(w.uid, window, cx);
        }
    }

    // ---- opening a multi-host workspace in a new window ---------------------

    /// Open multi-host workspace `uid` in a new window, with all its hosts.
    pub(super) fn open_workspace_in_new_window(&mut self, uid: WorkspaceUid, active_tab: Option<u64>, cx: &mut Context<'_, Self>) {
        let Some(mut summary) = cx.try_global::<Store>().and_then(|s| s.summary(uid)) else { return };
        self.keep_own_main(&mut summary, cx);
        let active_conn = self.active_tab().and_then(|t| t.host.as_ref()).and_then(Spawner::connection).cloned();

        let mut members: Vec<_> = summary.live_members.iter().filter(|(_, w)| w.tabs > 0 || !w.sessions.is_empty()).collect();
        if members.is_empty() {
            members = summary.live_members.iter().take(1).collect();
        }

        let mut hosts: Vec<HostRecord> = Vec::new();
        let mut active_idx = 0usize;
        for (c, w) in &members {
            let Some(saved) = SavedHost::of(c.endpoint()) else { continue };
            if !hosts.iter().any(|h| h.host == saved) {
                let is_active = active_conn.as_ref().is_some_and(|a| Arc::ptr_eq(a, c));
                if is_active {
                    active_idx = hosts.len();
                }
                hosts.push(HostRecord { host: saved, workspace: w.id, active_tab: is_active.then_some(active_tab).flatten() });
            }
        }
        // Also include persisted local/tailnet hosts from `Store` that aren't live yet.
        for saved in summary.returning_hosts() {
            if matches!(saved, SavedHost::Local | SavedHost::Tailnet { .. }) && !hosts.iter().any(|h| &h.host == saved) {
                hosts.push(HostRecord { host: saved.clone(), workspace: 0, active_tab: None });
            }
        }

        let initial = if !hosts.is_empty() && hosts.len() >= members.len() {
            let record = WindowRecord {
                pid: std::process::id(),
                key: super::reopen::new_key(),
                workspace: uid,
                hosts,
                active: active_idx,
                window: None,
                closed: false,
            };
            crate::app::Initial::Reopen(record, Vec::new())
        } else if let Some((conn, w)) = members.first() {
            crate::app::Initial::Connect(ConnectPlan {
                endpoint: conn.endpoint().clone(),
                mode: AttachMode::Join(Some(w.id)),
                initial_links: Vec::new(),
                plain: false,
                conn: Some((*conn).clone()),
                join: None,
                active_tab,
                run: None,
                cwd: None,
            })
        } else if let Some(saved) = summary.saved_hosts.first() {
            crate::app::Initial::Connect(ConnectPlan {
                endpoint: saved.host_ref().endpoint(),
                mode: AttachMode::JoinUid(uid),
                initial_links: Vec::new(),
                plain: false,
                conn: None,
                join: None,
                active_tab: None,
                run: None,
                cwd: None,
            })
        } else {
            return;
        };
        cx.defer(move |cx| crate::app::open_terminal_window(cx, initial, Vec::new()));
    }

    // ---- Phase 2: peer publishing, auto-connect & click-to-connect ghosts ---

    /// Publish this workspace's participating hosts to every connected daemon
    /// currently shown in this window (no-op when unchanged).
    pub(super) fn publish_peers(&mut self, cx: &mut Context<'_, Self>) {
        let Some(uid) = self.current_uid() else { return };
        let mut all_peers: Vec<WorkspacePeer> = Vec::new();
        for sh in &self.shown {
            if sh.uid != uid {
                continue;
            }
            let tabs = self.tabs.iter().filter(|t| sync::on_conn(t, &sh.conn)).count() as u32;
            if tabs == 0 {
                continue;
            }
            let p = peer_for_conn(&sh.conn, tabs, cx);
            if !all_peers.iter().any(|existing| existing.same_host(&p)) {
                all_peers.push(p);
            }
        }
        // Preserve un-dismissed ghost peers so a client connected to a subset
        // of hosts never erases another machine's peers from the daemon.
        for g in &self.ghost_peers {
            if !all_peers.iter().any(|existing| existing.same_host(&g.peer)) {
                all_peers.push(g.peer.clone());
            }
        }
        // So are the ones being connected to: they're neither yet.
        for p in &self.coming_peers {
            if !all_peers.iter().any(|existing| existing.same_host(p)) {
                all_peers.push(p.clone());
            }
        }
        for sh in &mut self.shown {
            if sh.uid != uid {
                continue;
            }
            let self_peer = peer_for_conn(&sh.conn, 0, cx);
            let others: Vec<WorkspacePeer> = all_peers.iter().filter(|p| !p.same_host(&self_peer)).cloned().collect();
            if sh.published_peers == others {
                continue;
            }
            sh.published_peers = others.clone();
            let (conn, id) = (sh.conn.clone(), sh.id);
            cx.background_executor()
                .spawn(async move {
                    if let Err(e) = conn.set_workspace_peers(id, others) {
                        log::debug!("publishing workspace peers on {}: {e:#}", conn.endpoint().label());
                    }
                })
                .detach();
        }
    }

    /// Inspect peer hints advertised on the current workspace (plus persisted
    /// unconnected hosts in `Store`):
    /// - Auto-connects Local, already-live pooled connections, and paired Tailnet hosts.
    /// - Populates `self.ghost_peers` for SSH / offline / unconfigured hosts so
    ///   they render as click-to-connect pills without blind SSH prompts.
    pub(super) fn refresh_peers(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.coming_peers.clear();
        let Some(uid) = self.current_uid() else {
            self.ghost_peers.clear();
            return;
        };
        let Some(summary) = cx.try_global::<Store>().and_then(|s| s.summary(uid)) else {
            self.ghost_peers.clear();
            return;
        };
        let dismissed: HashSet<String> =
            cx.try_global::<Store>().and_then(|s| s.record(uid)).map(|r| r.dismissed_peers.iter().cloned().collect()).unwrap_or_default();

        // Combine daemon-advertised peers with persisted hosts from `Store`.
        // An unrelated Main's peers are none of this window's business.
        let returning = summary.returning_hosts().to_vec();
        let mut candidates: Vec<WorkspacePeer> = if uid.is_main() {
            let shown = |c: &Arc<Connection>| self.shown.iter().any(|sh| sh.uid == uid && Arc::ptr_eq(&sh.conn, c));
            let mut peers: Vec<WorkspacePeer> = Vec::new();
            for p in summary.live_members.iter().filter(|(c, _)| shown(c)).flat_map(|(_, w)| &w.peers).filter(|p| p.tabs > 0) {
                if !peers.iter().any(|existing| existing.same_host(p)) {
                    peers.push(p.clone());
                }
            }
            peers
        } else {
            summary.peers
        };
        // Done with here, until every daemon has heard of it.
        self.left_peers.retain(|(u, left)| *u != uid || candidates.iter().any(|p| p.same_host(left)));
        candidates.retain(|p| !self.left_peers.iter().any(|(u, left)| *u == uid && left.same_host(p)));
        for sh in &returning {
            if let Some(p) = peer_for_saved_host(sh)
                && !candidates.iter().any(|existing| existing.same_host(&p))
            {
                candidates.push(p);
            }
        }

        let mut ghosts: Vec<GhostPeer> = Vec::new();
        for peer in candidates {
            let key = store::peer_key(&peer);
            if dismissed.contains(&key) {
                continue;
            }
            // Skip any host already shown in this window.
            if self.shown.iter().any(|sh| conn_matches_peer(&sh.conn, &peer, cx)) {
                continue;
            }

            match resolve_peer(&peer, cx) {
                PeerTarget::Local => {
                    let busy = self.host_busy(&Endpoint::Local, cx);
                    if !busy && self.auto_tried_peers.insert((uid, key.clone())) {
                        self.auto_connect_peer(uid, key.clone(), Endpoint::Local, window, cx);
                    }
                    if busy || self.connecting_peers.contains(&(uid, key)) {
                        self.coming_peers.push(peer);
                    }
                }
                PeerTarget::Live(conn) => {
                    if !self.conn_busy(&conn, cx)
                        && let Some(id) = self.slice_on(&conn, uid, cx)
                    {
                        let at = self.tabs.len();
                        self.join_in_background(conn.clone(), id, at, window, cx);
                    } else if !self.conn_busy(&conn, cx) && self.auto_tried_peers.insert((uid, key.clone())) {
                        self.auto_restore_on_conn(uid, key, conn.clone(), window, cx);
                    }
                    if self.conn_busy(&conn, cx) {
                        self.coming_peers.push(peer);
                    }
                }
                PeerTarget::PairedTailnet(endpoint) => {
                    let busy = self.host_busy(&endpoint, cx);
                    if !busy && self.auto_tried_peers.insert((uid, key.clone())) {
                        self.auto_connect_peer(uid, key.clone(), endpoint, window, cx);
                    }
                    if busy || self.connecting_peers.contains(&(uid, key.clone())) {
                        self.coming_peers.push(peer);
                    } else if self.offline_peers.contains(&(uid, key.clone())) {
                        ghosts.push(GhostPeer { key, peer, offline: true });
                    }
                }
                PeerTarget::ClickSsh(ref host) => {
                    let ep = Endpoint::ssh(host, None);
                    if self.host_busy(&ep, cx) {
                        self.coming_peers.push(peer);
                    } else {
                        ghosts.push(GhostPeer { key, peer, offline: false });
                    }
                }
                PeerTarget::ClickHost(ref host_ref) => {
                    let ep = host_ref.endpoint();
                    if self.host_busy(&ep, cx) {
                        self.coming_peers.push(peer);
                    } else {
                        ghosts.push(GhostPeer { key, peer, offline: false });
                    }
                }
                PeerTarget::Manual => {
                    ghosts.push(GhostPeer { key, peer, offline: false });
                }
            }
        }

        if self.ghost_peers != ghosts {
            self.ghost_peers = ghosts;
            cx.notify();
        }
    }

    /// Auto-connect a Local or paired Tailnet peer in the background and join
    /// its slice for `uid` (if it has tabs) without stealing focus.
    fn auto_connect_peer(
        &mut self,
        uid: WorkspaceUid,
        peer_key: String,
        endpoint: Endpoint,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.connecting_peers.insert((uid, peer_key.clone()));
        let (join, size) = (self.join.clone(), self.pane_size(cx));
        let view = self.join.view;
        let task = cx.background_executor().spawn(async move {
            let conn = hosts::pool::open(endpoint)?;
            let startup = saved::startup(&conn, size, AttachMode::RestoreUid(uid), &join, None)?;
            anyhow::Ok((conn, startup))
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut result = Some(task.await);
            let delivered = this.update_in(cx, |this, window, cx| {
                this.connecting_peers.remove(&(uid, peer_key.clone()));
                match result.take().expect("peer result") {
                    Ok((conn, Startup::Joined(j)))
                        if !j.is_empty() && this.shown_index(&conn).is_none() && this.current_uid() == Some(uid) =>
                    {
                        this.offline_peers.remove(&(uid, peer_key));
                        let at = this.tabs.len();
                        this.show_joined(at, j, Spawner::Daemon(conn), None, false, window, cx);
                    }
                    Ok((conn, Startup::Joined(j))) => {
                        release_joined(&j);
                        if this.shown_index(&conn).is_none() {
                            conn.leave_workspace(view);
                        }
                        this.refresh_peers(window, cx);
                        this.publish_peers(cx);
                    }
                    Ok((_, Startup::Session(s))) => {
                        s.release_view();
                    }
                    Ok((_, Startup::Nothing)) => {
                        // Peer is reachable but has no tabs in `uid` any more.
                        this.offline_peers.remove(&(uid, peer_key));
                        this.refresh_peers(window, cx);
                        this.publish_peers(cx);
                    }
                    Err(e) => {
                        log::info!("auto-connecting peer {peer_key} for workspace {}: {e:#}", uid.short());
                        this.offline_peers.insert((uid, peer_key));
                        this.refresh_peers(window, cx);
                    }
                }
            });
            if delivered.is_err()
                && let Some(Ok((conn, Startup::Joined(j)))) = &result
            {
                release_joined(j);
                conn.leave_workspace(view);
            }
        })
        .detach();
    }

    /// Restore `uid` on an already-live connection in the background.
    fn auto_restore_on_conn(
        &mut self,
        uid: WorkspaceUid,
        peer_key: String,
        conn: Arc<Connection>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let key = conn.key();
        if !self.joining.insert(key) {
            return;
        }
        let (join, size) = (self.join.clone(), self.pane_size(cx));
        let view = self.join.view;
        let task = cx.background_executor().spawn({
            let conn = conn.clone();
            async move { saved::startup(&conn, size, AttachMode::RestoreUid(uid), &join, None) }
        });
        cx.spawn_in(window, async move |this, cx| {
            let mut result = Some(task.await);
            let delivered = this.update_in(cx, |this, window, cx| {
                this.joining.remove(&key);
                match result.take().expect("peer restore") {
                    Ok(Startup::Joined(j)) if !j.is_empty() && this.shown_index(&conn).is_none() && this.current_uid() == Some(uid) => {
                        this.offline_peers.remove(&(uid, peer_key));
                        let at = this.tabs.len();
                        this.show_joined(at, j, Spawner::Daemon(conn.clone()), None, false, window, cx);
                    }
                    Ok(Startup::Joined(j)) => {
                        release_joined(&j);
                        if this.shown_index(&conn).is_none() {
                            conn.leave_workspace(view);
                        }
                    }
                    Ok(Startup::Session(s)) => {
                        s.release_view();
                    }
                    Ok(Startup::Nothing) => {}
                    Err(e) => {
                        log::info!("restoring workspace {} on {}: {e:#}", uid.short(), conn.endpoint().label());
                    }
                }
            });
            if delivered.is_err()
                && let Some(Ok(Startup::Joined(j))) = &result
            {
                release_joined(j);
                conn.leave_workspace(view);
            }
        })
        .detach();
    }

    /// User clicked a ghost peer pill: connect to that host and join the
    /// current workspace there.
    pub(super) fn connect_ghost_peer(&mut self, key: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(uid) = self.current_uid() else { return };
        let Some(pos) = self.ghost_peers.iter().position(|g| g.key == key) else { return };
        let ghost = self.ghost_peers.remove(pos);
        cx.default_global::<Store>().undismiss_peer(uid, key);
        self.offline_peers.remove(&(uid, ghost.key.clone()));

        let endpoint = match resolve_peer(&ghost.peer, cx) {
            PeerTarget::Local => Some(Endpoint::Local),
            PeerTarget::Live(conn) => Some(conn.endpoint().clone()),
            PeerTarget::PairedTailnet(ep) => Some(ep),
            PeerTarget::ClickSsh(host) => Some(Endpoint::ssh(&host, None)),
            PeerTarget::ClickHost(host_ref) => Some(host_ref.endpoint()),
            PeerTarget::Manual => None,
        };

        if let Some(endpoint) = endpoint {
            let plan = ConnectPlan {
                endpoint,
                mode: AttachMode::JoinUid(uid),
                initial_links: Vec::new(),
                plain: false,
                conn: None,
                join: None,
                active_tab: None,
                run: None,
                cwd: None,
            };
            self.open_connect_tab(plan, window, cx);
        } else {
            let label = ghost.peer.label.clone();
            let toast = Toast::info(format!("“{label}” isn't set up on this computer"))
                .body("Connect to it via SSH or pair it on your tailnet to bring its tabs into this workspace.");
            toast::show_in(window, cx, toast.key("workspace.peer"));
            self.open_palette(crate::command_palette::Scope::Hosts, window, cx);
        }
        cx.notify();
    }

    /// User dismissed a ghost peer pill: hide it for this workspace.
    pub(super) fn dismiss_ghost_peer(&mut self, key: &str, cx: &mut Context<'_, Self>) {
        let Some(uid) = self.current_uid() else { return };
        self.ghost_peers.retain(|g| g.key != key);
        cx.default_global::<Store>().dismiss_peer(uid, key.to_string());
        self.publish_peers(cx);
        cx.notify();
    }

    // ---- moving a tab to another workspace ----------------------------------

    /// Why tab `index` cannot be moved to another workspace, if any.
    pub(super) fn cannot_move_tab_to_workspace(&self, index: usize) -> Option<&'static str> {
        let tab = self.tabs.get(index)?;
        if tab.connecting.is_some() {
            Some("This tab is still connecting")
        } else if tab.host.as_ref().and_then(Spawner::connection).is_none() {
            Some("This tab isn't kept by a goattyd")
        } else {
            None
        }
    }

    /// Move tab `tab_id` into workspace `dst_uid` (`None`: create a brand-new
    /// workspace for it) on its goattyd, keeping its splits, floating panes,
    /// and live sessions running.
    pub(super) fn move_tab_to_workspace_uid(
        &mut self,
        tab_id: u64,
        dst_uid: Option<WorkspaceUid>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(index) = self.tab_index(tab_id) else { return };
        if let Some(why) = self.cannot_move_tab_to_workspace(index) {
            toast::show_in(window, cx, Toast::info("Can't move tab to another workspace").body(why).key("tab.move_workspace"));
            return;
        }
        if dst_uid.is_some() && dst_uid == self.current_uid() {
            return;
        }
        let Some(conn) = self.tabs[index].host.as_ref().and_then(Spawner::connection).cloned() else { return };
        let Some(saved_tab) = super::saved_tab(&self.tabs[index], cx) else { return };
        let tab_label = self.tab_label(&self.tabs[index], cx);
        let src_id = self.shown_index(&conn).map(|i| self.shown[i].id);

        let (target_uid, target_name, target_updated_at) = match dst_uid {
            Some(uid) => {
                let rec = cx.try_global::<Store>().and_then(|s| s.summary(uid));
                let (name, updated) = rec.map(|r| (r.name, r.name_updated_at)).unwrap_or_else(|| ("Workspace".into(), 0));
                (uid, name, updated)
            }
            None => {
                let uid = WorkspaceUid::random();
                let name = cx.default_global::<Store>().next_workspace_name();
                (uid, name, saved::now_ms())
            }
        };

        // Keep session view claims alive until the destination workspace owns
        // them on the daemon so no session is detached in transit.
        let was_only_tab = self.tabs.len() == 1;
        let held_sessions: Vec<Arc<crate::session::Session>> = if !was_only_tab {
            let tab = self.take_tab(index, window, cx);
            let sessions = tab.panes.iter().map(|p| p.view.read(cx).session().clone()).collect();
            self.finish_removing_tabs(window, cx);
            sessions
        } else {
            Vec::new()
        };

        let saved_host = super::reopen::SavedHost::of(conn.endpoint());
        let task = cx.background_executor().spawn({
            let conn = conn.clone();
            let target_name = target_name.clone();
            async move {
                let list = conn.list_workspaces()?;
                let (dst_id, mut dst_wl) = match list.iter().find(|w| w.uid == target_uid && Some(w.id) != src_id) {
                    Some(w) => {
                        let wl = conn.get_workspace(w.id)?.ok_or_else(|| anyhow::anyhow!("destination workspace vanished"))?;
                        (w.id, wl)
                    }
                    None => {
                        let temp_view = saved::new_id();
                        let (info, wl) =
                            conn.create_workspace(temp_view, Some(target_uid), Some(target_name), target_updated_at, Arc::new(NoopSink))?;
                        conn.leave_workspace(temp_view);
                        (info.id, wl)
                    }
                };

                let empty = Layout::new(Vec::new(), Vec::new());
                let addition = Layout::new(vec![saved_tab], Vec::new());
                for _ in 0..8 {
                    let dst_alive: HashSet<SessionId> = dst_wl.sessions.iter().copied().collect();
                    let dst_layout = Layout::parse(&dst_wl.json, &dst_alive);
                    let merged = saved::merge(&empty, &addition, &dst_layout);
                    let json = merged.to_json();
                    let tabs = u32::try_from(merged.tabs.len()).unwrap_or(u32::MAX);
                    let sessions = merged.sessions();
                    match conn.save_workspace(0, dst_id, dst_wl.revision, tabs, sessions, json)? {
                        goatty_proto::SaveOutcome::Saved { .. } => break,
                        goatty_proto::SaveOutcome::Conflict(latest) => dst_wl = latest,
                        goatty_proto::SaveOutcome::Gone => anyhow::bail!("destination workspace was closed"),
                    }
                }
                conn.list_workspaces_seq()
            }
        });

        let me = cx.entity().downgrade();
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            for s in held_sessions {
                s.release_view();
            }
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((seq, list)) => {
                    if target_uid.is_main() {
                        this.main_hosts.insert(conn.key());
                    }
                    cx.default_global::<Store>().ensure(target_uid, &target_name, target_updated_at, saved::now_ms(), saved_host);
                    this.ingest_host_list(&conn, seq, &list, cx);
                    if was_only_tab {
                        // Remove the moved tab from the old workspace before switching
                        // so the old workspace doesn't keep a duplicate copy.
                        if let Some(i) = this.tab_index(tab_id) {
                            let tab = this.take_tab(i, window, cx);
                            this.release_tabs(vec![tab], cx);
                        }
                        if let Some(i) = this.shown_index(&conn) {
                            this.save_shown_now(i, cx);
                            let sh = this.shown.remove(i);
                            if let Some(saved) = super::reopen::SavedHost::of(sh.conn.endpoint()) {
                                cx.default_global::<Store>().remove_host(sh.uid, &saved);
                            }
                            sh.conn.leave_workspace(this.join.view);
                        }
                        this.switch_workspace_uid(target_uid, window, cx);
                    } else {
                        let me = me.clone();
                        let toast = Toast::success(format!("Moved “{tab_label}” to {target_name}"))
                            .action("Switch", move |window, cx| {
                                let _ = me.update(cx, |this, cx| this.switch_workspace_uid(target_uid, window, cx));
                            })
                            .key("tab.move_workspace");
                        toast::show_in(window, cx, toast);
                    }
                    this.refresh_switcher(cx);
                    cx.notify();
                }
                Err(e) => {
                    let toast = Toast::error(format!("Couldn't move “{tab_label}” to {target_name}"))
                        .body(format!("{e:#}"))
                        .key("tab.move_workspace");
                    toast::show_in(window, cx, toast);
                }
            });
        })
        .detach();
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
