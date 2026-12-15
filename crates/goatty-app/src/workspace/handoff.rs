//! Moving a tab to another window (#463), the way browsers do: drag it out
//! of its window and drop it on another goatty window's tabs (or anywhere
//! on that window), or drop it where there's no goatty window for a window
//! of its own. "Move to new window" (the tab's menu, the palette) does the
//! latter without a drag.
//!
//! - **Where it was dropped.** GPUI keeps a drag inside its window, so the
//!   window the drag started in sees the button come up outside itself
//!   (`Workspace::on_mouse_up_outside`). Where the platform says where
//!   windows are (X11, macOS, Windows), the window under the pointer is the
//!   front-most one containing it. Wayland doesn't tell, so goatty waits a
//!   moment for the compositor to say which window the pointer entered
//!   (`HOVER_SETTLE`). A drop on another goatty window that isn't a terminal
//!   window (settings) does nothing. Windows of another goatty process
//!   don't count: the tab gets a window of its own.
//! - **What moves.** The tab, its splits, floating panes, name and focus,
//!   with its sessions: the panes of the new window take over the old
//!   panes' claims on them ([`MovedTab`]), so a goattyd session is never
//!   detached on the way and nothing is attached again.
//! - **Workspaces** (`docs/workspaces.md`). A tab on a goattyd belongs to
//!   the workspace its window shows there. Dropped on a window showing the
//!   same workspace, it's there already: it moves to where it was dropped
//!   and is shown. On a window showing another workspace of that host, it
//!   moves into that one. On a window (or a new window) showing none
//!   there, that window joins the tab's workspace when the tab was the last
//!   one the old window had there (the old window leaves it), else it gets
//!   a new workspace with just this tab. Tabs not on a goattyd (`--local`,
//!   plain SSH from a local PTY) just move.
//! - A window whose last tab moves away closes, like a browser's.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::Duration;

use goatty_client::Connection;
use goatty_proto::{SessionId, WorkspaceId, WorkspaceInfo, WorkspaceLayout};
use gpui::{App, Bounds, Context, MouseUpEvent, Pixels, Point, Size, Window, WindowHandle, point, px};

use super::gestures::{TabSpan, drop_slot};
use super::groups::HostKey;
use super::layout::{Node, PaneId};
use super::saved::{Joined, Layout};
use super::tab_bar::Axis;
use super::{FloatingSlot, Tab, Workspace, sync};
use crate::session::{Session, Spawner};
use crate::terminal::Activity;
use crate::toast::{self, Toast};

/// How long a Wayland compositor gets to say which window the pointer is
/// over after a drop outside the window (it does once the drag's implicit
/// grab ends).
const HOVER_SETTLE: Duration = Duration::from_millis(150);

/// Where a torn-off window opens, from the pointer: about over its first tab.
const TEAR_OFF_GRIP: (f32, f32) = (80.0, 18.0);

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

/// What the old window knows about a tab that may move.
struct Source {
    conn: Option<Arc<Connection>>,
    /// The workspace it's in, when it's on a goattyd.
    workspace: Option<WorkspaceId>,
    /// It's the old window's last tab on its goattyd.
    last_on_host: bool,
    /// How many tabs the old window has.
    tabs: usize,
}

/// What the window a tab is dropped on shows of the tab's host.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Shows {
    /// The tab's workspace: the tab is there already.
    Same,
    /// Another workspace there: the tab moves into it.
    Other,
    /// Nothing there (or the tab isn't on a goattyd).
    Nothing,
}

impl Workspace {
    /// The button came up outside the root view: a tab dragged out of the
    /// window and dropped goes to the window under the pointer.
    pub(super) fn on_mouse_up_outside(&mut self, ev: &MouseUpEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(id) = self.drag_tab.take() else { return };
        if !cx.has_active_drag() || Bounds::new(Point::default(), window.viewport_size()).contains(&ev.position) {
            return;
        }
        if self.move_source(id).is_none() {
            return;
        }
        let Some(source) = window.window_handle().downcast::<Workspace>() else { return };
        let wayland = cx.compositor_name() == "Wayland";
        let bounds = window.bounds();
        let screen = (!wayland).then(|| point(bounds.origin.x + ev.position.x, bounds.origin.y + ev.position.y));
        let size = bounds.size;
        cx.spawn(async move |_, cx| {
            if wayland {
                cx.background_executor().timer(HOVER_SETTLE).await;
            }
            cx.update(|cx| dropped(cx, source, id, screen, size));
        })
        .detach();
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

    /// Tab `id`, if it can move.
    fn move_source(&self, id: u64) -> Option<Source> {
        let t = self.tabs.get(self.tab_index(id)?)?;
        if t.connecting.is_some() {
            return None;
        }
        let conn = t.host.as_ref()?.connection().cloned();
        let shown = conn.as_ref().and_then(|c| self.shown_index(c));
        let last_on_host = conn.as_ref().is_some_and(|c| {
            self.tabs.iter().filter(|o| sync::on_conn(o, c)).count() == 1 && shown.is_none_or(|i| self.shown[i].attaching.is_empty())
        });
        Some(Source { workspace: shown.map(|i| self.shown[i].id), conn, last_on_host, tabs: self.tabs.len() })
    }

    /// What this window shows of `source`'s host.
    fn shows(&self, source: &Source) -> Shows {
        let Some(conn) = &source.conn else { return Shows::Nothing };
        match self.shown_index(conn) {
            Some(i) if Some(self.shown[i].id) == source.workspace => Shows::Same,
            Some(_) => Shows::Other,
            // It's joining or making one there for another moved tab: this
            // one goes with it.
            None if self.adopting.iter().any(|(k, _)| *k == conn.key()) => Shows::Other,
            None => Shows::Nothing,
        }
    }

    /// Where among the tabs a tab dropped at `at` (in this window) goes:
    /// `None` when it wasn't dropped on the tab strip.
    fn drop_index(&self, at: Point<Pixels>) -> Option<usize> {
        let rects = self.tab_rects.borrow();
        let axis = rects.first()?.2;
        let spans: Vec<TabSpan> = rects
            .iter()
            .map(|(_, b, _)| match axis {
                Axis::Row => TabSpan { start: b.left().into(), end: b.right().into(), across: (b.top().into(), b.bottom().into()) },
                Axis::Column => TabSpan { start: b.top().into(), end: b.bottom().into(), across: (b.left().into(), b.right().into()) },
            })
            .collect();
        let (pos, across) = match axis {
            Axis::Row => (at.x, at.y),
            Axis::Column => (at.y, at.x),
        };
        let slot = drop_slot(&spans, pos.into(), across.into())?;
        match rects.get(slot) {
            Some((id, ..)) => self.tab_index(*id),
            None => rects.last().and_then(|(id, ..)| self.tab_index(*id)).map(|i| i + 1),
        }
    }

    /// Tab `id`, which this window shows already (another window of its
    /// workspace dropped it here): to `slot`, and shown.
    fn show_dropped(&mut self, id: u64, slot: Option<usize>, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(from) = self.tab_index(id) else { return };
        if let Some(to) = slot {
            // `to` counts the tab where it is now.
            let to = if to > from { to - 1 } else { to };
            self.move_tab_to(id, to, window, cx);
        }
        if let Some(i) = self.tab_index(id) {
            self.activate(i, window, cx);
        }
    }

    /// Take tab `id` out of this window to move it elsewhere. `join_after`:
    /// the window it goes to shows nothing on its goattyd, so when it's this
    /// window's last tab there, this window leaves the workspace with the tab
    /// in it for that window to join; otherwise this window's workspace is
    /// saved without it.
    fn take_for_move(&mut self, id: u64, join_after: bool, window: &mut Window, cx: &mut Context<'_, Self>) -> Option<MovedTab> {
        self.move_source(id)?;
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
            if join_after {
                moved.join = Some(self.shown[i].id);
            } else {
                // Without it: the workspace ends (unless it's the host's only one).
                self.save_shown_now(i, cx);
            }
            self.shown.remove(i);
            conn.leave_workspace(self.join.view);
            self.release_parked_of(&conn, cx);
        }
        self.finish_removing_tabs(window, cx);
        Some(moved)
    }

    /// Show tab `moved` from another window at `at` (`None`: after its
    /// host's tabs, else after the active tab), with new panes over its
    /// sessions.
    pub(super) fn adopt(&mut self, mut moved: MovedTab, at: Option<usize>, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(i) = self.tab_index(moved.id) {
            // Here already (this window shows its workspace): `moved` lets
            // go of its claims, this window's panes have their own.
            self.activate(i, window, cx);
            return;
        }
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
        let key = HostKey::of(&host);
        let at = at
            .or_else(|| self.tabs.iter().rposition(|t| self.host_key(t) == key).map(|i| i + 1))
            .unwrap_or(if self.tabs.is_empty() { 0 } else { self.active + 1 })
            .min(self.tabs.len());
        let id = tab.id;
        self.tabs.insert(at, tab);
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
    /// window shows no workspace: join workspace `join`, else make one, and
    /// show the tab in it.
    fn adopt_workspace(
        &mut self,
        conn: Arc<Connection>,
        tab: u64,
        join: Option<WorkspaceId>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let key = conn.key();
        if let Some((_, tabs)) = self.adopting.iter_mut().find(|(k, _)| *k == key) {
            tabs.push(tab);
            return;
        }
        self.adopting.push((key, vec![tab]));
        let task = cx.background_executor().spawn({
            let (conn, join_as) = (conn.clone(), self.join.clone());
            async move {
                let target = join_as.target();
                let (view, sink) = (join_as.view, join_as.sink);
                // When this window already shows a multi-host workspace `target`,
                // the dropped tab joins (or creates) `target.uid` on `conn` so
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
            let shown = this.update_in(cx, |this, window, cx| this.adopted_workspace(&conn, result, window, cx));
            if shown.is_err() {
                // The window closed meanwhile.
                conn.leave_workspace(view);
            }
        })
        .detach();
    }

    /// The workspace for tabs moved here on `conn` was joined or made.
    fn adopted_workspace(
        &mut self,
        conn: &Arc<Connection>,
        result: anyhow::Result<Adopted>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let key = conn.key();
        let ids = self.adopting.iter().position(|(k, _)| *k == key).map(|p| self.adopting.remove(p).1).unwrap_or_default();
        let here: Vec<u64> = ids.into_iter().filter(|id| self.tab_index(*id).is_some_and(|i| sync::on_conn(&self.tabs[i], conn))).collect();
        let Adopted { info, layout, seq, list, made } = match result {
            Ok(a) => a,
            Err(e) => {
                let toast = Toast::error("Couldn't keep the moved tab in a workspace")
                    .body(format!("{e:#}\nIts shells keep running; it isn't saved with this window."));
                toast::show_in(window, cx, toast.key("tab.move_window"));
                return;
            }
        };
        if here.is_empty() && self.shown_index(conn).is_none() {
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
        for &id in &here {
            if !show.tabs.iter().any(|t| t.id == id)
                && let Some(st) = self.tab_index(id).and_then(|i| super::saved_tab(&self.tabs[i], cx))
            {
                show.tabs.push(st);
            }
        }
        let first = here.first().copied();
        let pos = first.and_then(|id| self.tab_index(id)).unwrap_or(self.tabs.len());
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
        self.show_joined(pos, Box::new(j), Spawner::Daemon(conn.clone()), first, true, window, cx);
    }
}

/// A workspace joined or made for tabs moved into a window.
struct Adopted {
    info: WorkspaceInfo,
    layout: WorkspaceLayout,
    seq: u64,
    list: Vec<WorkspaceInfo>,
    /// Made for them (rather than joined).
    made: bool,
}

/// Tab `id` of window `source` was dropped outside it: at `screen` (`None`
/// on Wayland, where the window the pointer entered says). `size`: the old
/// window's, for a new one.
fn dropped(cx: &mut App, source: WindowHandle<Workspace>, id: u64, screen: Option<Point<Pixels>>, size: Size<Pixels>) {
    let windows = cx.window_stack().unwrap_or_else(|| cx.windows());
    for handle in windows.into_iter().filter(|w| w.window_id() != source.window_id()) {
        let hit = handle
            .update(cx, |_, window, _| match screen {
                Some(p) => {
                    let b = window.bounds();
                    b.contains(&p).then(|| point(p.x - b.origin.x, p.y - b.origin.y))
                }
                None => window.is_window_hovered().then(|| window.mouse_position()),
            })
            .ok()
            .flatten();
        let Some(at) = hit else { continue };
        // Another of goatty's windows (settings): nothing to drop on.
        if let Some(target) = handle.downcast::<Workspace>() {
            move_to(cx, source, id, target, at);
        }
        return;
    }
    tear_off(cx, source, id, screen, size);
}

/// Tab `id` of window `source` into window `target`, dropped at `at` there.
fn move_to(cx: &mut App, source: WindowHandle<Workspace>, id: u64, target: WindowHandle<Workspace>, at: Point<Pixels>) {
    let Ok(Some(src)) = source.update(cx, |ws, _, _| ws.move_source(id)) else { return };
    let Ok((shows, slot)) = target.update(cx, |ws, _, _| (ws.shows(&src), ws.drop_index(at))) else { return };
    if shows == Shows::Same {
        let _ = target.update(cx, |ws, window, cx| {
            ws.show_dropped(id, slot, window, cx);
            window.activate_window();
        });
        return;
    }
    let join_after = src.last_on_host && shows == Shows::Nothing;
    let Ok(Some(moved)) = source.update(cx, |ws, window, cx| ws.take_for_move(id, join_after, window, cx)) else { return };
    let _ = target.update(cx, move |ws, window, cx| {
        ws.adopt(moved, slot, window, cx);
        window.activate_window();
    });
}

/// Tab `id` of window `source` into a window of its own, opened with the
/// pointer about over its tab at `screen` (else centered; Wayland places
/// it), as big as the old one (`size`).
fn tear_off(cx: &mut App, source: WindowHandle<Workspace>, id: u64, screen: Option<Point<Pixels>>, size: Size<Pixels>) {
    let Ok(Some(src)) = source.update(cx, |ws, _, _| ws.move_source(id)) else { return };
    // Its only tab: the window would just be another one like it.
    if src.tabs < 2 {
        return;
    }
    let Ok(Some(moved)) = source.update(cx, |ws, window, cx| ws.take_for_move(id, src.last_on_host, window, cx)) else { return };
    let bounds = match screen {
        Some(p) => Bounds::new(point(p.x - px(TEAR_OFF_GRIP.0), p.y - px(TEAR_OFF_GRIP.1)), size),
        None => Bounds::centered(None, size, cx),
    };
    crate::app::open_terminal_window(cx, crate::app::Initial::Moved(Box::new(moved), bounds), Vec::new());
}
