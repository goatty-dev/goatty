//! Moving a tab to another window or workspace (#463), the way browsers do:
//! drag it out of its window and drop it on another goatty window's tabs (with
//! live drop-slot opening and a floating tab preview), onto its panes, onto its
//! workspace switcher, or onto empty space for a window of its own. "Move to
//! new window" (the tab's menu, the palette) tears off without a drag.
//!
//! - **Cross-window tracking & live feedback.**
//!   - On **Wayland**, GPUI cannot observe global window coordinates and holds
//!     an implicit pointer grab on the source window while the button is down.
//!     As soon as the pointer leaves the source window, we promote the drag to
//!     a real Wayland `wl_data_device::start_drag` session via GPUI's
//!     `external_drag_payload` using an in-memory sentinel path
//!     (`/.goatty-tab-drag/<pid>/<token>`). Other goatty windows receive live
//!     `Enter` / `Motion` / `Leave` / `Drop` events directly from the
//!     compositor, render a live animated drop slot and floating tab preview,
//!     and claim the tab on drop. If the drag ends without being claimed by a
//!     goatty window (`FileDropEvent::Ended`), the tab tears off into a new
//!     window.
//!   - On **X11, macOS, and Windows**, the source window keeps receiving drag
//!     motion outside its bounds and has global window coordinates via
//!     `window_stack()`. Each drag move forwards the local pointer position to
//!     whichever goatty window is under the cursor so that window renders the
//!     exact same live drop slot, workspace-switcher hover, and floating tab
//!     preview.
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
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goatty_client::Connection;
use goatty_proto::{SessionId, WorkspaceId, WorkspaceInfo, WorkspaceLayout};
use gpui::{
    App, Bounds, Context, ExternalDragPayload, ExternalPaths, FileDragPaths, Global, MouseUpEvent, Pixels, Point, Size, Window,
    WindowHandle, WindowId, point, px,
};

use super::gestures::{TabSlide, TabSpan, drop_slot_in_strip, drop_slot_slide_deltas};
use super::groups::HostKey;
use super::layout::{Node, PaneId};
use super::saved::{Joined, Layout};
use super::switcher::WorkspaceDropTarget;
use super::tab_bar::Axis;
use super::{DraggedTab, FloatingSlot, Tab, Workspace, sync};
use crate::session::{Session, Spawner};
use crate::terminal::Activity;
use crate::toast::{self, Toast};

/// How long a Wayland compositor gets to report hover on a fallback check if
/// `FileDropEvent::Exited` and `Ended` arrived back-to-back.
const WAYLAND_FALLBACK_WINDOW: Duration = Duration::from_millis(45);
const WAYLAND_FALLBACK_SETTLE: Duration = Duration::from_millis(25);

/// Where a torn-off window opens, from the pointer: about over its first tab.
const TEAR_OFF_GRIP: (f32, f32) = (80.0, 18.0);

/// In-memory sentinel URI prefix used to carry an internal tab drag across
/// Wayland `wl_data_device` without touching the filesystem.
const SENTINEL_PREFIX: &str = "/.goatty-tab-drag/";

/// True when `paths` is an internal goatty tab drag sentinel (never pasted
/// into a terminal).
pub(crate) fn is_tab_drag_paths(paths: &ExternalPaths) -> bool {
    is_tab_drag_slice(paths.paths())
}

fn is_tab_drag_slice(paths: &[PathBuf]) -> bool {
    paths.iter().any(|p| p.to_string_lossy().starts_with(SENTINEL_PREFIX))
}

fn sentinel_path_for(pid: u32, token: u64) -> PathBuf {
    PathBuf::from(format!("{SENTINEL_PREFIX}{pid}/{token}"))
}

fn parse_sentinel_token_for(paths: &[PathBuf], expected_pid: u32) -> Option<u64> {
    let path = paths.first()?;
    let raw = path.to_string_lossy();
    let rest = raw.strip_prefix(SENTINEL_PREFIX)?;
    let (pid_str, token_str) = rest.split_once('/')?;
    if pid_str.parse::<u32>().ok()? != expected_pid {
        return None;
    }
    token_str.parse::<u64>().ok()
}

fn parse_sentinel_token(paths: &ExternalPaths) -> Option<u64> {
    parse_sentinel_token_for(paths.paths(), std::process::id())
}

/// Snapshot of an incoming cross-window tab drag hovering over a target window,
/// read during `Workspace::render` to draw the animated drop slot, pane drop
/// overlay, and floating dragged tab card.
#[derive(Clone)]
pub(super) struct IncomingHover {
    pub dragged: DraggedTab,
    pub cursor_offset: Point<Pixels>,
    pub pos: Point<Pixels>,
    /// Tab insertion slot when hovering over the target window's tab strip or
    /// sidebar (`None` when over panes or the workspace switcher).
    pub slot: Option<usize>,
    /// When the drop slot opened (for smooth expansion).
    pub slot_entered: Option<Instant>,
    /// True when the pointer is over the workspace chip or switcher popover
    /// (suppresses the panes drop overlay).
    pub over_switcher: bool,
}

#[derive(Clone)]
struct CrossWindowHover {
    target: WindowId,
    target_handle: WindowHandle<Workspace>,
    pos: Point<Pixels>,
    slot: Option<usize>,
    slot_entered: Option<Instant>,
    over_switcher: bool,
}

struct CrossWindowDrag {
    token: u64,
    source: WindowHandle<Workspace>,
    source_window_id: WindowId,
    source_size: Size<Pixels>,
    tab_id: u64,
    dragged: DraggedTab,
    cursor_offset: Point<Pixels>,
    platform_promoted: bool,
    claimed: bool,
    cancelled: bool,
    hover: Option<CrossWindowHover>,
    last_hover: Option<(WindowHandle<Workspace>, Point<Pixels>, Instant)>,
}

#[derive(Default)]
struct CrossWindowDragState {
    next_token: u64,
    active: Option<CrossWindowDrag>,
}

impl Global for CrossWindowDragState {}

/// Start tracking a tab drag when GPUI initiates `.on_drag`.
pub(super) fn begin_drag(dragged: DraggedTab, cursor_offset: Point<Pixels>, window: &mut Window, cx: &mut App) {
    let Some(source) = window.window_handle().downcast::<Workspace>() else { return };
    let source_window_id = window.window_handle().window_id();
    let source_size = window.bounds().size;
    let tab_id = dragged.id;

    let old_target = cx.try_global::<CrossWindowDragState>().and_then(|s| s.active.as_ref()?.hover.as_ref().map(|h| h.target_handle));
    let state = cx.default_global::<CrossWindowDragState>();
    state.next_token = state.next_token.wrapping_add(1).max(1);
    let token = state.next_token;
    state.active = Some(CrossWindowDrag {
        token,
        source,
        source_window_id,
        source_size,
        tab_id,
        dragged,
        cursor_offset,
        platform_promoted: false,
        claimed: false,
        cancelled: false,
        hover: None,
        last_hover: None,
    });
    if let Some(old) = old_target {
        let _ = old.update(cx, |ws, window, cx| {
            ws.clear_drag_chip_and_switcher(window, cx);
            cx.notify();
        });
    }
}

/// Provide a Wayland `wl_data_device` sentinel payload when the drag leaves the
/// source window. On X11, macOS, and Windows we return `None` so GPUI stays on
/// its clean internal drag (no generic OS file icon) while we forward live
/// hover coordinates via `window_stack()`.
pub(super) fn wayland_external_payload(drag: &DraggedTab, window: &mut Window, cx: &mut App) -> Option<ExternalDragPayload> {
    if cx.compositor_name() != "Wayland" || !drag.can_move_cross_window {
        return None;
    }
    let window_id = window.window_handle().window_id();
    let size = window.bounds().size;
    let state = cx.default_global::<CrossWindowDragState>();
    let active = state.active.as_mut()?;
    if active.source_window_id != window_id || active.tab_id != drag.id {
        return None;
    }
    active.platform_promoted = true;
    active.source_size = size;
    let path = sentinel_path_for(std::process::id(), active.token);
    Some(ExternalDragPayload::Files(FileDragPaths::new([(path, false)])))
}

/// True while a Wayland platform drag started from `window_id` is still in
/// flight (during which `cx.has_active_drag()` is false on the source window
/// while the pointer is outside it).
pub(super) fn is_platform_drag_active_for(window_id: WindowId, cx: &App) -> bool {
    cx.try_global::<CrossWindowDragState>()
        .and_then(|s| s.active.as_ref())
        .is_some_and(|d| d.source_window_id == window_id && d.platform_promoted && !d.claimed && !d.cancelled)
}

/// The tab currently being dragged from `window_id`, if any.
pub(super) fn dragged_tab_id_for(window_id: WindowId, cx: &App) -> Option<u64> {
    let active = cx.try_global::<CrossWindowDragState>()?.active.as_ref()?;
    if active.source_window_id != window_id || active.claimed || active.cancelled {
        return None;
    }
    if cx.has_active_drag() || active.platform_promoted { Some(active.tab_id) } else { None }
}

/// If a tab from another window is currently hovering over `window_id`, return
/// its snapshot for rendering live drop feedback.
pub(super) fn incoming_hover_for(window_id: WindowId, cx: &App) -> Option<IncomingHover> {
    let active = cx.try_global::<CrossWindowDragState>()?.active.as_ref()?;
    if active.claimed || active.cancelled || active.source_window_id == window_id {
        return None;
    }
    let hover = active.hover.as_ref()?;
    if hover.target != window_id {
        return None;
    }
    Some(IncomingHover {
        dragged: active.dragged.clone(),
        cursor_offset: active.cursor_offset,
        pos: hover.pos,
        slot: hover.slot,
        slot_entered: hover.slot_entered,
        over_switcher: hover.over_switcher,
    })
}

/// Clear any active cross-window hover when the pointer returns inside the
/// source window (X11 / macOS / Windows).
pub(super) fn clear_source_hover(cx: &mut App) {
    let old = cx.default_global::<CrossWindowDragState>().active.as_mut().and_then(|d| d.hover.take());
    if let Some(old) = old {
        let _ = old.target_handle.update(cx, |ws, window, cx| {
            ws.clear_drag_chip_and_switcher(window, cx);
            cx.notify();
        });
    }
}

/// Clear all drag state when a normal same-window drag ended cleanly.
pub(super) fn clear_if_inactive_for(window_id: WindowId, cx: &mut App) {
    let should_clear = cx
        .try_global::<CrossWindowDragState>()
        .and_then(|s| s.active.as_ref())
        .is_some_and(|d| d.source_window_id == window_id && !d.platform_promoted && !cx.has_active_drag());
    if !should_clear {
        return;
    }
    let old_hover = cx.default_global::<CrossWindowDragState>().active.take().and_then(|d| d.hover);
    if let Some(old) = old_hover {
        let _ = old.target_handle.update(cx, |ws, window, cx| {
            ws.clear_drag_chip_and_switcher(window, cx);
            cx.notify();
        });
    }
}

/// Forward global pointer coordinates from the source window to whichever other
/// goatty window lies underneath (X11, macOS, Windows).
pub(super) fn update_screen_hover(source_window_id: WindowId, screen_pos: Point<Pixels>, cx: &mut App) {
    let Some(dragged_size) = cx
        .try_global::<CrossWindowDragState>()
        .and_then(|s| s.active.as_ref())
        .filter(|d| d.source_window_id == source_window_id && !d.claimed && !d.cancelled && !d.platform_promoted)
        .map(|d| d.dragged.size())
    else {
        return;
    };

    let windows = cx.window_stack().unwrap_or_else(|| cx.windows());
    let mut found: Option<(WindowHandle<Workspace>, Point<Pixels>)> = None;
    for handle in windows.into_iter().filter(|w| w.window_id() != source_window_id) {
        let hit = handle
            .update(cx, |_, window, _| {
                let b = window.bounds();
                b.contains(&screen_pos).then(|| point(screen_pos.x - b.origin.x, screen_pos.y - b.origin.y))
            })
            .ok()
            .flatten();
        if let Some(local) = hit {
            // Another goatty window (e.g. settings) occludes windows behind it.
            if let Some(target) = handle.downcast::<Workspace>() {
                found = Some((target, local));
            }
            break;
        }
    }

    let prev = cx.try_global::<CrossWindowDragState>().and_then(|s| s.active.as_ref()?.hover.clone());
    match found {
        Some((target, local_pos)) => {
            let target_id = target.window_id();
            if let Some(old) = prev.as_ref().filter(|h| h.target != target_id) {
                let _ = old.target_handle.update(cx, |ws, window, cx| {
                    ws.clear_drag_chip_and_switcher(window, cx);
                    cx.notify();
                });
            }
            let prev_slot = prev.as_ref().filter(|h| h.target == target_id).and_then(|h| h.slot);
            let prev_slot_entered = prev.as_ref().filter(|h| h.target == target_id).and_then(|h| h.slot_entered);
            let Ok((slot, over_switcher)) = target.update(cx, |ws, window, cx| {
                let res = ws.update_incoming_hover_state(local_pos, dragged_size, prev_slot, window, cx);
                cx.notify();
                res
            }) else {
                return;
            };
            let slot_entered = slot.map(|_| prev_slot_entered.unwrap_or_else(Instant::now));
            if let Some(active) = cx.default_global::<CrossWindowDragState>().active.as_mut() {
                active.hover =
                    Some(CrossWindowHover { target: target_id, target_handle: target, pos: local_pos, slot, slot_entered, over_switcher });
            }
        }
        None => {
            if let Some(old) = cx.default_global::<CrossWindowDragState>().active.as_mut().and_then(|d| d.hover.take()) {
                let _ = old.target_handle.update(cx, |ws, window, cx| {
                    ws.clear_drag_chip_and_switcher(window, cx);
                    cx.notify();
                });
            }
        }
    }
}

/// Handle live Wayland `DragMoveEvent<ExternalPaths>` on a target `Workspace`
/// window while a tab from another goatty window hovers over it.
pub(super) fn on_external_drag_move(
    ws: &mut Workspace,
    paths: &ExternalPaths,
    pos: Point<Pixels>,
    window: &mut Window,
    cx: &mut Context<'_, Workspace>,
) {
    let Some(token) = parse_sentinel_token(paths) else { return };
    let target_id = window.window_handle().window_id();
    let Some(target_handle) = window.window_handle().downcast::<Workspace>() else { return };
    let Some((dragged_size, prev_slot, prev_slot_entered)) = cx
        .try_global::<CrossWindowDragState>()
        .and_then(|s| s.active.as_ref())
        .filter(|d| d.token == token && d.source_window_id != target_id && !d.claimed && !d.cancelled)
        .map(|d| {
            let prev = d.hover.as_ref().filter(|h| h.target == target_id);
            (d.dragged.size(), prev.and_then(|h| h.slot), prev.and_then(|h| h.slot_entered))
        })
    else {
        return;
    };

    let (slot, over_switcher) = ws.update_incoming_hover_state(pos, dragged_size, prev_slot, window, cx);
    let slot_entered = slot.map(|_| prev_slot_entered.unwrap_or_else(Instant::now));
    if let Some(active) = cx.default_global::<CrossWindowDragState>().active.as_mut() {
        active.hover = Some(CrossWindowHover { target: target_id, target_handle, pos, slot, slot_entered, over_switcher });
    }
    cx.notify();
}

/// Wayland `FileDropEvent::Exited` on a target window: clear its hover preview
/// and remember the hover briefly in case a strict compositor sent Leave +
/// Cancelled back-to-back on drop.
pub(super) fn on_file_drop_exited(ws: &mut Workspace, window: &mut Window, cx: &mut Context<'_, Workspace>) {
    let window_id = window.window_handle().window_id();
    let was_hovered = cx.default_global::<CrossWindowDragState>().active.as_mut().is_some_and(|active| {
        if active.hover.as_ref().is_some_and(|h| h.target == window_id) {
            if let Some(h) = active.hover.take() {
                active.last_hover = Some((h.target_handle, h.pos, Instant::now()));
            }
            true
        } else {
            false
        }
    });
    if was_hovered {
        ws.clear_drag_chip_and_switcher(window, cx);
        cx.notify();
    }
}

/// Wayland `FileDropEvent::Ended` on the source window: the OS drag session
/// finished or was cancelled. Tear off into a new window unless another goatty
/// window claimed it or Escape cancelled it.
pub(super) fn on_file_drop_ended(ws: &mut Workspace, window: &mut Window, cx: &mut Context<'_, Workspace>) {
    let window_id = window.window_handle().window_id();
    let taken = {
        let s = cx.default_global::<CrossWindowDragState>();
        if s.active.as_ref().is_some_and(|d| d.source_window_id == window_id) { s.active.take() } else { None }
    };
    let Some(drag) = taken else { return };
    ws.dragging = None;
    ws.drag_tab = None;
    ws.clear_drag_chip_and_switcher(window, cx);
    cx.notify();

    if let Some(h) = drag.hover {
        let _ = h.target_handle.update(cx, |tws, tw, tcx| {
            tws.clear_drag_chip_and_switcher(tw, tcx);
            tcx.notify();
        });
    }
    if drag.claimed || drag.cancelled {
        return;
    }

    let source = drag.source;
    let tab_id = drag.tab_id;
    let size = drag.source_size;

    // Safety fallback for compositors that send Leave + Cancelled instead of
    // Drop on the first wl_data_offer: if a goatty window was hovered right
    // before Ended and still owns the pointer, deliver the drop there.
    if let Some((target, pos, when)) = drag.last_hover
        && when.elapsed() <= WAYLAND_FALLBACK_WINDOW
    {
        cx.spawn(async move |_, cx| {
            cx.background_executor().timer(WAYLAND_FALLBACK_SETTLE).await;
            cx.update(|cx| {
                let hovered = target.update(cx, |_, w, _| w.is_window_hovered()).unwrap_or(false);
                if hovered {
                    move_to(cx, source, tab_id, target, pos);
                } else {
                    tear_off(cx, source, tab_id, None, size);
                }
            });
        })
        .detach();
        return;
    }

    cx.defer(move |cx| tear_off(cx, source, tab_id, None, size));
}

/// Capture-phase `MouseUpEvent` on `Workspace` root:
/// 1. Intercepts Wayland cross-window tab drops (`ExternalPaths` carrying our
///    sentinel) BEFORE `TerminalView::on_drop_paths` sees them.
/// 2. Handles dropping a tab onto a workspace row in an open switcher (both
///    same-window and cross-window).
/// 3. Marks same-window drops as claimed so a returned Wayland drag won't tear
///    off when `FileDropEvent::Ended` arrives right after.
pub(super) fn on_capture_mouse_up(ws: &mut Workspace, ev: &MouseUpEvent, window: &mut Window, cx: &mut Context<'_, Workspace>) {
    if ev.button != gpui::MouseButton::Left || !cx.has_active_drag() {
        return;
    }
    let window_id = window.window_handle().window_id();

    // Case 1: Wayland cross-window drop on target Window B (previously matched
    // via `on_external_drag_move`).
    let wayland_target_drop = cx.default_global::<CrossWindowDragState>().active.as_mut().and_then(|active| {
        if !active.platform_promoted
            || active.source_window_id == window_id
            || active.claimed
            || active.cancelled
            || !active.hover.as_ref().is_some_and(|h| h.target == window_id)
        {
            return None;
        }
        active.claimed = true;
        active.hover = None;
        Some((active.source, active.tab_id))
    });
    if let Some((source, tab_id)) = wayland_target_drop {
        cx.stop_active_drag(window);
        cx.stop_propagation();
        let switcher_target = ws.switcher_drag_target_at(ev.position, cx);
        let cur_uid = ws.current_uid();
        ws.clear_drag_chip_and_switcher(window, cx);
        cx.notify();
        let Some(target) = window.window_handle().downcast::<Workspace>() else { return };
        let pos = ev.position;
        cx.defer(move |cx| match switcher_target {
            Some(WorkspaceDropTarget::Existing(uid)) if cur_uid != Some(uid) => {
                let _ = source.update(cx, |src, w, cx| src.move_tab_to_workspace_uid(tab_id, Some(uid), w, cx));
            }
            Some(WorkspaceDropTarget::New) => {
                let _ = source.update(cx, |src, w, cx| src.move_tab_to_workspace_uid(tab_id, None, w, cx));
            }
            _ => move_to(cx, source, tab_id, target, pos),
        });
        return;
    }

    // Case 2: Same-window `DraggedTab` released inside this window's viewport
    // (including a Wayland drag that returned to its source window).
    if Bounds::new(Point::default(), window.viewport_size()).contains(&ev.position) {
        let same_window = {
            let s = cx.default_global::<CrossWindowDragState>();
            let res = s.active.as_mut().and_then(|active| {
                if active.source_window_id != window_id || active.claimed || active.cancelled {
                    return None;
                }
                active.claimed = true;
                let tab_id = active.tab_id;
                let hover = active.hover.take();
                Some((tab_id, hover, active.platform_promoted))
            });
            if let Some((tab_id, hover, promoted)) = res {
                if !promoted {
                    s.active = None;
                }
                Some((tab_id, hover))
            } else {
                None
            }
        };
        if let Some((tab_id, old_hover)) = same_window {
            if let Some(old) = old_hover {
                let _ = old.target_handle.update(cx, |tws, tw, tcx| {
                    tws.clear_drag_chip_and_switcher(tw, tcx);
                    tcx.notify();
                });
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
    }
}

/// Cancel an active tab drag on Escape. Returns `true` if a drag was cancelled.
pub(super) fn cancel_drag(ws: &mut Workspace, window: &mut Window, cx: &mut Context<'_, Workspace>) -> bool {
    let window_id = window.window_handle().window_id();
    let old_hover = {
        let s = cx.default_global::<CrossWindowDragState>();
        let res = s.active.as_mut().and_then(|active| {
            if active.source_window_id != window_id && active.hover.as_ref().is_none_or(|h| h.target != window_id) {
                return None;
            }
            active.cancelled = true;
            let hover = active.hover.take();
            Some((hover, active.platform_promoted))
        });
        if let Some((hover, promoted)) = res {
            if !promoted {
                s.active = None;
            }
            Some(hover)
        } else {
            None
        }
    };
    let Some(old_hover) = old_hover else { return false };
    ws.dragging = None;
    ws.drag_tab = None;
    ws.clear_drag_chip_and_switcher(window, cx);
    cx.stop_active_drag(window);
    if let Some(old) = old_hover {
        let _ = old.target_handle.update(cx, |tws, tw, tcx| {
            tws.clear_drag_chip_and_switcher(tw, tcx);
            tcx.notify();
        });
    }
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
    /// Update this target window's hover state (workspace chip/switcher, drop
    /// slot, FLIP slide animations) when a tab from another window hovers at
    /// `pos`. Returns `(tab_drop_slot, over_switcher)`.
    pub(super) fn update_incoming_hover_state(
        &mut self,
        pos: Point<Pixels>,
        dragged_size: (f32, f32),
        prev_slot: Option<usize>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> (Option<usize>, bool) {
        let over_switcher = self.update_workspace_chip_drag(pos, true, window, cx);
        if over_switcher {
            return (None, true);
        }
        let slot = self.drop_index(pos);
        if let (Some(old), Some(new)) = (prev_slot, slot)
            && old != new
        {
            let rects = self.tab_rects.borrow();
            let axis = rects.first().map(|(_, _, a)| *a).unwrap_or(self.current_tab_axis(cx));
            let gap = self.tab_gap(cx);
            let extent = match axis {
                Axis::Row => dragged_size.0,
                Axis::Column => dragged_size.1,
            };
            let tab_ids: Vec<u64> = self.tabs.iter().map(|t| t.id).collect();
            let now = Instant::now();
            for (id, delta) in drop_slot_slide_deltas(&tab_ids, old, new, extent + gap) {
                let current = self.tab_slides.get(&id).map_or(0.0, |s| s.offset(now));
                self.tab_slides.insert(id, TabSlide::new(current + delta, now));
            }
        }
        (slot, false)
    }

    /// The button came up outside the root view: a tab dragged out of the
    /// window and dropped goes to the window under the pointer (X11, macOS,
    /// Windows, or Wayland if `start_external_drag` did not promote).
    pub(super) fn on_mouse_up_outside(&mut self, ev: &MouseUpEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let window_id = window.window_handle().window_id();
        if is_platform_drag_active_for(window_id, cx) {
            return;
        }
        let Some(id) = self.drag_tab.take() else { return };
        if !cx.has_active_drag() || Bounds::new(Point::default(), window.viewport_size()).contains(&ev.position) {
            return;
        }
        let taken = {
            let s = cx.default_global::<CrossWindowDragState>();
            if s.active.as_ref().is_some_and(|d| d.source_window_id == window_id) { s.active.take() } else { None }
        };
        if let Some(d) = &taken
            && (d.claimed || d.cancelled)
        {
            return;
        }
        self.dragging = None;
        self.clear_drag_chip_and_switcher(window, cx);
        if self.move_source(id).is_none() {
            if let Some(h) = taken.and_then(|d| d.hover) {
                let _ = h.target_handle.update(cx, |tws, tw, tcx| {
                    tws.clear_drag_chip_and_switcher(tw, tcx);
                    tcx.notify();
                });
            }
            return;
        }
        let Some(source) = window.window_handle().downcast::<Workspace>() else { return };
        let wayland = cx.compositor_name() == "Wayland";
        let bounds = window.bounds();
        let screen = (!wayland).then(|| point(bounds.origin.x + ev.position.x, bounds.origin.y + ev.position.y));
        let size = bounds.size;

        // If live coordinate tracking already pinned a target window, check
        // whether its workspace switcher was targeted, then execute the drop.
        if let Some(hover) = taken.and_then(|d| d.hover) {
            let target = hover.target_handle;
            let local = hover.pos;
            let switcher_drop = target
                .update(cx, |tws, tw, tcx| {
                    let drop_target = tws.switcher_drag_target_at(local, tcx);
                    let cur_uid = tws.current_uid();
                    tws.clear_drag_chip_and_switcher(tw, tcx);
                    tcx.notify();
                    (drop_target, cur_uid)
                })
                .ok();
            cx.defer(move |cx| match switcher_drop {
                Some((Some(WorkspaceDropTarget::Existing(uid)), cur)) if cur != Some(uid) => {
                    let _ = source.update(cx, |src, w, cx| src.move_tab_to_workspace_uid(id, Some(uid), w, cx));
                }
                Some((Some(WorkspaceDropTarget::New), _)) => {
                    let _ = source.update(cx, |src, w, cx| src.move_tab_to_workspace_uid(id, None, w, cx));
                }
                _ => move_to(cx, source, id, target, local),
            });
            return;
        }

        cx.spawn(async move |_, cx| {
            if wayland {
                cx.background_executor().timer(Duration::from_millis(120)).await;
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
    /// `None` when it wasn't dropped on the tab strip / sidebar.
    pub(super) fn drop_index(&self, at: Point<Pixels>) -> Option<usize> {
        let rects = self.tab_rects.borrow();
        let axis = rects.first().map(|(_, _, a)| *a)?;
        let spans: Vec<TabSpan> = rects
            .iter()
            .map(|(_, b, _)| match axis {
                Axis::Row => TabSpan { start: b.left().into(), end: b.right().into(), across: (b.top().into(), b.bottom().into()) },
                Axis::Column => TabSpan { start: b.top().into(), end: b.bottom().into(), across: (b.left().into(), b.right().into()) },
            })
            .collect();
        let strip = self.tab_strip_bounds.get().map(|b| match axis {
            Axis::Row => (b.left().into(), b.right().into(), (b.top().into(), b.bottom().into())),
            Axis::Column => (b.top().into(), b.bottom().into(), (b.left().into(), b.right().into())),
        });
        let (pos, across) = match axis {
            Axis::Row => (at.x, at.y),
            Axis::Column => (at.y, at.x),
        };
        let slot = drop_slot_in_strip(&spans, strip, pos.into(), across.into())?;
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sentinel_path_roundtrips_for_same_pid_only() {
        let p = [sentinel_path_for(4242, 7)];
        assert!(is_tab_drag_slice(&p));
        assert_eq!(parse_sentinel_token_for(&p, 4242), Some(7));
        assert_eq!(parse_sentinel_token_for(&p, 9999), None);

        let normal = [PathBuf::from("/home/user/notes.txt")];
        assert!(!is_tab_drag_slice(&normal));
        assert_eq!(parse_sentinel_token_for(&normal, 4242), None);
    }
}
