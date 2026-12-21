//! Moving a tab into a window of its own (#463), the way browsers do: drag
//! it out of its window and let go anywhere outside it, or pick "Move to new
//! window" (the tab's menu, the palette). A tab let go over another goatty
//! window tears off the same way: tabs don't move into a window that's open
//! already (#660). A tab let go on a row of the workspace switcher moves to
//! that workspace instead (`multi.rs`).
//!
//! - **The drag.** GPUI keeps a drag inside its window, so the window it
//!   started in sees the button come up outside itself
//!   ([`Workspace::on_mouse_up_outside`]). That holds on Wayland too, where
//!   the window's implicit pointer grab keeps the pointer's events there
//!   until the button comes up. Escape cancels the drag ([`cancel_drag`]).
//! - **Where the window opens.** With the pointer about over its tab where
//!   the platform says where windows are (X11, macOS, Windows), else
//!   centered (Wayland, where the compositor places it), as big as the old
//!   window. A window's only tab stays where it is.
//! - **What moves.** The tab, its splits, floating panes, name and focus,
//!   with its sessions: the panes of the new window take over the old
//!   panes' claims on them ([`MovedTab`]), so a goattyd session is never
//!   detached on the way and nothing is attached again.
//! - **Workspaces** (`docs/workspaces.md`). A tab on a goattyd belongs to
//!   the workspace its window shows there. The new window joins the tab's
//!   workspace when the tab was the last one the old window had there (the
//!   old window leaves it), else it gets a new workspace with just this tab.
//!   Tabs not on a goattyd (`--local`, plain SSH from a local PTY) just move.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use goatty_client::Connection;
use goatty_proto::{SessionId, WorkspaceId, WorkspaceInfo, WorkspaceLayout};
use gpui::{App, Bounds, Context, MouseUpEvent, Pixels, Point, Size, Window, WindowHandle, point, px};

use super::layout::{Node, PaneId};
use super::saved::{Joined, Layout};
use super::switcher::WorkspaceDropTarget;
use super::{FloatingSlot, Tab, Workspace, sync};
use crate::session::{Session, Spawner};
use crate::terminal::Activity;
use crate::toast::{self, Toast};

/// Where a torn-off window opens, from the pointer: about over its first tab.
const TEAR_OFF_GRIP: (f32, f32) = (80.0, 18.0);

/// Capture-phase `MouseUpEvent` on the `Workspace` root, for a tab dragged
/// in this window and let go inside it: the chip's drag hover ends and a
/// switcher it opened closes. Let go on a workspace row of the switcher, the
/// tab moves to that workspace (before the panes or the tabs see the drop).
pub(super) fn on_capture_mouse_up(ws: &mut Workspace, ev: &MouseUpEvent, window: &mut Window, cx: &mut Context<'_, Workspace>) {
    if ev.button != gpui::MouseButton::Left || !cx.has_active_drag() {
        return;
    }
    let Some(tab_id) = ws.drag_tab.or(ws.dragging) else { return };
    if !Bounds::new(Point::default(), window.viewport_size()).contains(&ev.position) {
        return;
    }
    let switcher_target = ws.switcher_drag_target_at(ev.position, cx);
    ws.dragging = None;
    ws.drag_tab = None;
    ws.clear_drag_chip_and_switcher(window, cx);
    if let Some(target) = switcher_target {
        cx.stop_active_drag(window);
        cx.stop_propagation();
        let dst = match target {
            WorkspaceDropTarget::Existing(uid) => Some(uid),
            WorkspaceDropTarget::New => None,
        };
        ws.move_tab_to_workspace_uid(tab_id, dst, window, cx);
    }
    cx.notify();
}

/// Cancel a tab drag of this window on Escape. Returns `true` if one was
/// cancelled.
pub(super) fn cancel_drag(ws: &mut Workspace, window: &mut Window, cx: &mut Context<'_, Workspace>) -> bool {
    if !cx.has_active_drag() || ws.drag_tab.or(ws.dragging).is_none() {
        return false;
    }
    ws.dragging = None;
    ws.drag_tab = None;
    ws.clear_drag_chip_and_switcher(window, cx);
    cx.stop_active_drag(window);
    cx.notify();
    true
}

/// A tab on its way from one window to another: everything about it, and its
/// sessions, each with a view claim the new window's panes take over (or
/// that's let go if the tab never arrives).
pub struct MovedTab {
    id: u64,
    name: Option<String>,
    host: Spawner,
    tree: Node,
    floating: Vec<FloatingSlot>,
    focused: PaneId,
    last_tiled_focused: Option<PaneId>,
    zoomed: bool,
    activity: Option<Activity>,
    /// Its panes, by their id in the old window: the session and the
    /// newest program status seen there.
    panes: Vec<(PaneId, Arc<Session>, u64)>,
    /// The old window left this workspace with the tab still in it (its
    /// last tab there): the new window shows it.
    join: Option<WorkspaceId>,
}

impl MovedTab {
    /// `tab`, taken out of its window (its panes' views are dropped, their
    /// claims kept).
    fn take(tab: Tab, cx: &App) -> Self {
        let panes = tab.panes.iter().map(|p| (p.id, p.view.read(cx).session().clone(), p.seen)).collect();
        Self {
            id: tab.id,
            name: tab.name,
            host: tab.host.expect("only connected tabs move"),
            tree: tab.tree,
            floating: tab.floating,
            focused: tab.focused,
            last_tiled_focused: tab.last_tiled_focused,
            zoomed: tab.zoomed,
            activity: tab.activity,
            panes,
            join: None,
        }
    }
}

impl Drop for MovedTab {
    /// It never arrived (its window closed meanwhile): a goattyd session is
    /// let go (it keeps running, detached); a local one has nowhere else to
    /// be and ends.
    fn drop(&mut self) {
        for (_, session, _) in self.panes.drain(..) {
            if session.daemon_id().is_some() {
                session.release_view();
            } else {
                log::info!("a moved tab's window went away: ending its local shell");
                std::thread::spawn(move || session.kill());
            }
        }
    }
}

impl Workspace {
    /// The button came up outside the root view: a tab dragged out of the
    /// window and let go goes to a window of its own, wherever it was let go.
    pub(super) fn on_mouse_up_outside(&mut self, ev: &MouseUpEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(id) = self.drag_tab.take() else { return };
        if !cx.has_active_drag() || Bounds::new(Point::default(), window.viewport_size()).contains(&ev.position) {
            return;
        }
        self.dragging = None;
        self.clear_drag_chip_and_switcher(window, cx);
        let Some(source) = window.window_handle().downcast::<Workspace>() else { return };
        let bounds = window.bounds();
        // A Wayland window doesn't know where it is on screen.
        let screen = (cx.compositor_name() != "Wayland").then(|| point(bounds.origin.x + ev.position.x, bounds.origin.y + ev.position.y));
        let size = bounds.size;
        cx.defer(move |cx| tear_off(cx, source, id, screen, size));
    }

    /// "Move to new window" for the tab at `index`.
    pub(super) fn move_tab_to_new_window(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(id) = self.tabs.get(index).map(|t| t.id) else { return };
        if let Some(why) = self.cannot_move_to_new_window(index) {
            toast::show_in(window, cx, Toast::info("Can't move the tab").body(why).key("tab.move_window"));
            return;
        }
        let Some(source) = window.window_handle().downcast::<Workspace>() else { return };
        let size = window.bounds().size;
        cx.defer(move |cx| tear_off(cx, source, id, None, size));
    }

    /// Why the tab at `index` can't go to a window of its own.
    pub(super) fn cannot_move_to_new_window(&self, index: usize) -> Option<&'static str> {
        if self.tabs.len() < 2 {
            Some("It's the only tab in this window")
        } else if self.tabs.get(index).is_none_or(|t| t.host.is_none()) {
            Some("This tab is still connecting")
        } else {
            None
        }
    }

    /// Tab `id` can go to a window of its own: it's here, connected, and
    /// not this window's only tab.
    fn can_tear_off(&self, id: u64) -> bool {
        self.tabs.len() > 1 && self.tab_index(id).is_some_and(|i| self.tabs[i].connecting.is_none() && self.tabs[i].host.is_some())
    }

    /// Take tab `id` out of this window for a window of its own. When it's
    /// this window's last tab on its goattyd, this window leaves the
    /// workspace with the tab in it, for the new window to join.
    fn take_for_move(&mut self, id: u64, window: &mut Window, cx: &mut Context<'_, Self>) -> Option<MovedTab> {
        if !self.can_tear_off(id) {
            return None;
        }
        let index = self.tab_index(id)?;
        if self.rename.as_ref().is_some_and(|(_, t, _)| *t == id) {
            self.rename = None;
        }
        let tab = self.take_tab(index, window, cx);
        let conn = tab.host.as_ref().and_then(Spawner::connection).cloned();
        let mut moved = MovedTab::take(tab, cx);
        // Its last tab on that host: this window is done with the host.
        if let Some(conn) = conn
            && let Some(i) = self.shown_index(&conn)
            && self.shown[i].attaching.is_empty()
            && !self.tabs.iter().any(|t| sync::on_conn(t, &conn))
        {
            moved.join = Some(self.shown[i].id);
            self.shown.remove(i);
            conn.leave_workspace(self.join.view);
            self.release_parked_of(&conn, cx);
        }
        self.finish_removing_tabs(window, cx);
        Some(moved)
    }

    /// Show tab `moved` from another window in this new window, with new
    /// panes over its sessions.
    pub(super) fn adopt(&mut self, mut moved: MovedTab, window: &mut Window, cx: &mut Context<'_, Self>) {
        let mut ids = HashMap::new();
        let mut panes = Vec::new();
        let plain_host = moved.host.plain_host().map(str::to_owned);
        for (old, session, seen) in std::mem::take(&mut moved.panes) {
            let mut pane = self.make_pane(session, plain_host.clone(), window, cx);
            pane.seen = seen;
            ids.insert(old, pane.id);
            panes.push(pane);
        }
        let map = |id: PaneId| ids.get(&id).copied();
        let floating: Vec<FloatingSlot> = moved.floating.iter().filter_map(|f| Some(FloatingSlot { id: map(f.id)?, ..*f })).collect();
        let Some(tree) = moved.tree.map_leaves(&mut |id| map(id)) else {
            // Can't happen: every leaf has a pane.
            for p in panes {
                p.view.read(cx).session().release_view();
            }
            return;
        };
        let focused = map(moved.focused).unwrap_or_else(|| tree.leaves()[0]);
        let host = moved.host.clone();
        let tab = Tab {
            id: moved.id,
            last_tiled_focused: moved.last_tiled_focused.and_then(map).or_else(|| tree.leaves().first().copied()),
            tree,
            panes,
            floating,
            focused,
            zoomed: moved.zoomed,
            name: moved.name.take(),
            host: Some(host.clone()),
            connecting: None,
            activity: moved.activity.take(),
        };
        let id = tab.id;
        self.tabs.push(tab);
        if self.home.is_none() {
            self.home = Some(host.clone());
        }
        let join = moved.join.take();
        drop(moved);
        if let Some(i) = self.tab_index(id) {
            self.activate(i, window, cx);
        }
        // A goattyd this window shows nothing on yet: the tab's workspace,
        // else a new one.
        if let Some(conn) = host.connection()
            && self.shown_index(conn).is_none()
        {
            self.adopt_workspace(conn.clone(), id, join, window, cx);
        }
    }

    /// Tab `tab` came from another window to goattyd `conn`, where this
    /// new window shows no workspace yet: join workspace `join`, else make
    /// one, and show the tab in it.
    fn adopt_workspace(
        &mut self,
        conn: Arc<Connection>,
        tab: u64,
        join: Option<WorkspaceId>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let task = cx.background_executor().spawn({
            let (conn, join_as) = (conn.clone(), self.join.clone());
            async move {
                let target = join_as.target();
                let (view, sink) = (join_as.view, join_as.sink);
                // When this window already shows a multi-host workspace `target`,
                // the moved tab joins (or creates) `target.uid` on `conn` so
                // the window always shows one workspace across every host.
                let made = match (&target, join) {
                    (Some(ws), _) => match conn.create_workspace_if_unchanged(
                        view,
                        conn.view_gen(view),
                        Some(ws.uid),
                        Some(ws.name.clone()),
                        ws.name_updated_at,
                        sink.clone(),
                    ) {
                        (_, Ok(Some(pair))) => Ok((pair, true)),
                        (_, Ok(None)) => Err(anyhow::anyhow!("the window joined a workspace there meanwhile")),
                        (_, Err(e)) => Err(e),
                    },
                    (None, Some(id)) => conn.join_workspace(view, Some(id), sink.clone()).map(|p| (p, false)),
                    (None, None) => match conn.create_workspace_if_unchanged(view, conn.view_gen(view), None, None, 0, sink.clone()) {
                        (_, Ok(Some(pair))) => Ok((pair, true)),
                        (_, Ok(None)) => Err(anyhow::anyhow!("the window joined a workspace there meanwhile")),
                        (_, Err(e)) => Err(e),
                    },
                };
                // Couldn't: the host's most recently active workspace takes it.
                let ((info, layout), made) = match made {
                    Ok(ok) => ok,
                    Err(e) => {
                        log::info!("a workspace for a moved tab: {e:#}");
                        (conn.join_workspace(view, None, sink)?, false)
                    }
                };
                let (seq, list) = conn.list_workspaces_seq().unwrap_or_else(|_| (0, vec![info.clone()]));
                anyhow::Ok(Adopted { info, layout, seq, list, made })
            }
        });
        let view = self.join.view;
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let shown = this.update_in(cx, |this, window, cx| this.adopted_workspace(&conn, tab, result, window, cx));
            if shown.is_err() {
                // The window closed meanwhile.
                conn.leave_workspace(view);
            }
        })
        .detach();
    }

    /// The workspace for tab `tab`, moved here on `conn`, was joined or made.
    fn adopted_workspace(
        &mut self,
        conn: &Arc<Connection>,
        tab: u64,
        result: anyhow::Result<Adopted>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        // Still here (it may have been closed meanwhile).
        let here = Some(tab).filter(|id| self.tab_index(*id).is_some_and(|i| sync::on_conn(&self.tabs[i], conn)));
        let Adopted { info, layout, seq, list, made } = match result {
            Ok(a) => a,
            Err(e) => {
                let toast = Toast::error("Couldn't keep the moved tab in a workspace")
                    .body(format!("{e:#}\nIts shells keep running; it isn't saved with this window."));
                toast::show_in(window, cx, toast.key("tab.move_window"));
                return;
            }
        };
        if here.is_none() && self.shown_index(conn).is_none() {
            // Closed meanwhile: nothing to show there.
            conn.leave_workspace(self.join.view);
            if made {
                let (conn, id) = (conn.clone(), info.id);
                cx.background_executor().spawn(async move { conn.close_workspace(id) }).detach();
            }
            return;
        }
        let alive: HashSet<SessionId> = layout.sessions.iter().copied().collect();
        let base = Layout::parse(&layout.json, &alive);
        let mut show = base.clone();
        if let Some(id) = here
            && !show.tabs.iter().any(|t| t.id == id)
            && let Some(st) = self.tab_index(id).and_then(|i| super::saved_tab(&self.tabs[i], cx))
        {
            show.tabs.push(st);
        }
        let pos = here.and_then(|id| self.tab_index(id)).unwrap_or(self.tabs.len());
        let j = Joined {
            info,
            seq,
            list,
            revision: layout.revision,
            base,
            show,
            sessions: HashMap::new(),
            extra: Vec::new(),
            restored_empty: false,
        };
        self.show_joined(pos, Box::new(j), Spawner::Daemon(conn.clone()), here, true, window, cx);
    }
}

/// A workspace joined or made for a tab moved into a new window.
struct Adopted {
    info: WorkspaceInfo,
    layout: WorkspaceLayout,
    seq: u64,
    list: Vec<WorkspaceInfo>,
    /// Made for it (rather than joined).
    made: bool,
}

/// Tab `id` of window `source` into a window of its own, opened with the
/// pointer about over its tab at `screen` (else centered; Wayland places
/// it), as big as the old one (`size`).
fn tear_off(cx: &mut App, source: WindowHandle<Workspace>, id: u64, screen: Option<Point<Pixels>>, size: Size<Pixels>) {
    // Its only tab stays: the window would just be another one like it.
    let Ok(Some(moved)) = source.update(cx, |ws, window, cx| ws.take_for_move(id, window, cx)) else { return };
    let bounds = match screen {
        Some(p) => Bounds::new(point(p.x - px(TEAR_OFF_GRIP.0), p.y - px(TEAR_OFF_GRIP.1)), size),
        None => Bounds::centered(None, size, cx),
    };
    crate::app::open_terminal_window(cx, crate::app::Initial::Moved(Box::new(moved), bounds), Vec::new());
}
