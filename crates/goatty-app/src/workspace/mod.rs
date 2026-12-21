//! The root view of a window: tabs, each holding a split layout of
//! terminal panes, plus everything window-level: the title (the focused
//! pane's), closing when the last shell exits, the command palette overlay,
//! paste and close confirmations (`crate::paste_confirm`,
//! `crate::close_confirm`), the window's toasts (`crate::toast`) and the
//! list of recent notifications (`crate::toast::recent`).
//!
//! - `layout`: the split tree of a tab (pure, unit-tested).
//! - `tab_bar`: the horizontal tab strip (`tabs.style` modern / compact)
//!   and what every style shares: switching, closing, renaming, dragging
//!   to reorder, the mouse wheel.
//! - `sidebar`: the vertical tab style, a resizable sidebar that folds into
//!   a rail of icons, next to the panes drawn as a rounded card.
//! - `menu`: the right-click menus of tabs, panes and dividers (#186).
//! - `arrange`: rearranging panes and tabs (#124): swap, rotate, move a
//!   pane to another tab, bring a tab into another one, the minimum pane
//!   size and resizing by cells.
//! - `handoff`: moving a tab to another window or a new one (#463), by
//!   dragging it out of the window or "Move to new window".
//! - `groups`: tabs grouped by host, with a colored label per host that
//!   folds its tabs away (once the window has a tab on another host).
//! - `gestures`: the pointer maths of the above (pure, unit-tested).
//! - `icons`: Nerd Font icons for the program running in a tab (coding
//!   agents get their logos, `crate::agent`).
//! - `notices`: what panes have to tell (an agent waiting, done; a
//!   program's notification) as toasts and desktop notifications (#205).
//! - `saved`: a workspace's layout as goattyd keeps it (#215), and
//!   merging two windows' edits of it.
//! - `sync`: the workspace each host shows in this window: saving,
//!   changes from other windows, switching, parking (#215).
//! - `switcher`: the workspace chip and its popover.
//! - `reopen`: which hosts each window has tabs on, so the next `goatty`
//!   reopens every window with its tabs on every host (#252).
//!
//! Naming: this module is the window's root view. A *workspace* in goatty's
//! model (#215) is the daemon's: a named set of tabs on one goattyd that
//! every window showing it shares (`goatty-daemon/src/workspaces.rs`,
//! `sync` here). Each host a window has tabs on shows one of its
//! workspaces.
//!
//! Each tab is on one host, and a window can hold tabs on several (a local
//! shell next to a few servers). A tab remembers its [`Spawner`]: new
//! panes and new tabs from it are new sessions there (another `create` on
//! the same goattyd connection, `ssh host` again for plain SSH, another
//! local PTY), started in the focused pane's directory. Closing a pane
//! ends its shell (after asking, when a program runs in it); closing the
//! window only detaches (the daemons keep the sessions).
//!
//! A tab whose session isn't there yet shows the connect screen
//! (`crate::connect`, #37): the window opens at once, and the tab gets its
//! panes when the connection is made (`open_connect_tab`).
//!
//! Each goattyd the window has tabs on keeps them in the workspace the
//! window shows there, and `reopen` remembers which goattyds and workspaces
//! those are, so `goatty` brings back every window with its tabs on every
//! host (`goatty --ssh host`: that host's). While a window is
//! active, the settings window and "reload shells" act on its active tab's
//! host (`settings_window::set_host_link`).

mod arrange;
mod backdrop;
mod chrome;
pub(crate) mod floating;
mod gestures;
pub(crate) mod groups;
pub(crate) mod handoff;
pub(crate) mod icons;
pub(crate) mod layout;
mod menu;
mod multi;
mod notices;
pub mod reopen;
pub mod saved;
pub mod store;
pub(crate) use chrome::observe as observe_chrome;
pub use chrome::requested as requested_decorations;
pub use chrome::titlebar_options;
pub(crate) use chrome::{Caption, caption};
pub(crate) use chrome::{
    ChromeState, Chromed, round_top, round_top_left, secondary_caption, secondary_window_options, title_strip, window_frame,
};
mod pane_motion;
mod sidebar;
mod switcher;
mod sync;
pub(crate) mod tab_bar;
mod tab_detail;
mod tab_motion;

pub use handoff::MovedTab;

use std::path::Path;
use std::sync::Arc;

use goatty_client::Connection;
use goatty_config::{CloseRunning, TabActivity, TabBarShow, TabSettings, TabStyle};
use goatty_term::TermSize;
use gpui::{
    AppContext, Context, DragMoveEvent, Entity, Focusable, InteractiveElement, IntoElement, ParentElement, Render, Styled, Subscription,
    Task, Window, div, prelude::*, px, relative,
};

use std::rc::Rc;

use crate::actions::*;
use crate::app::Initial;
use crate::close_confirm::{CloseChoice, CloseConfirm, CloseConfirmEvent, Closing};
use crate::command_palette::{Ask, CommandPalette, Field, PaletteEvent, Scope};
use crate::connect::{ConnectEvent, ConnectPlan, ConnectView, Preconnect, PreconnectResult};
use crate::hosts::HostRef;
use crate::paste_confirm::{PasteConfirm, PasteConfirmEvent};
use crate::session::AttachMode;
use crate::session::{Session, Spawner};
use crate::settings::AppSettings;
use crate::tab_rename::{TabRename, TabRenameChoice, TabRenameEvent};
use crate::terminal::{Activity, PasteRequest, TerminalEvent, TerminalView};
use crate::toast::recent::{RecentEvent, RecentNotifications};
use crate::toast::{self, Toast, ToastLayer};
use crate::ui::smooth_scroll::SmoothScroll;
use crate::ui::style::Ui;
use crate::ui::style::radius;
use gestures::{Sidebar, WheelSwitch};
use layout::{Axis, Direction, Node, PaneId, Rect};
use saved::{SavedTab, SavedWindow, Startup};

/// Width of the line between panes.
const DIVIDER: f32 = 1.0;
/// The grab area around it.
const DIVIDER_GRAB: f32 = 6.0;

/// Builds the final argv once the target host's `$HOME` (if requested) is resolved.
pub type BuildArgv = Box<dyn FnOnce(Option<&str>) -> Result<Vec<String>, String> + Send>;

/// A direct program launch into a split pane, floating pane or new tab (#241, #242).
pub struct LaunchCommand {
    /// Program name / label for error and exit toasts (e.g. `lazygit`).
    pub label: String,
    /// Where to place the pane (a split direction, `Floating` or `Tab`).
    pub open_in: goatty_config::CommandOpenIn,
    /// For plugin commands: the host the plugin belongs to. `None` for
    /// client-side custom commands (which run on whichever host is active).
    pub origin: Option<crate::settings_window::HostLink>,
    /// Whether `build_argv` needs the target host's `$HOME` for `~` expansion.
    pub needs_home: bool,
    /// Builds the final argv once `home` (if requested) has been resolved.
    pub build_argv: BuildArgv,
    /// Shell command line offered via "Copy the command" when direct launch
    /// isn't available (plain SSH tab or host mismatch).
    pub fallback_line: String,
}

struct InsertPaneOpts {
    return_focus: Option<PaneId>,
    launched: Option<(String, std::time::Instant)>,
    tab_title: Option<String>,
    keep_open: bool,
    focus: bool,
}

struct Pane {
    id: PaneId,
    view: Entity<TerminalView>,
    /// The newest program status report the user has seen (its tab was on
    /// screen in the focused window): `done`/`error` up to it aren't shown.
    seen: u64,
    /// Pane to focus again when this pane closes (set for launched splits).
    return_focus: Option<PaneId>,
    /// Set for panes opened directly for a command/program: `(label, started)`.
    /// If the process exits very quickly with a non-zero exit code, a toast
    /// explains why the split closed.
    launched: Option<(String, std::time::Instant)>,
    /// Keep the pane open after the process exits (`goatty run --keep-open`).
    keep_open: bool,
    _subscriptions: [Subscription; 2],
}

/// A floating pane's placement inside its tab's panes area.
#[derive(Debug, Clone, Copy)]
pub(super) struct FloatingSlot {
    pub id: PaneId,
    /// Normalized bounds (`0..1` of the panes area).
    pub rect: Rect,
    /// Normal bounds to return to while maximized via header double-click or zoom.
    pub restore: Option<Rect>,
    /// Whether this floating pane is minimized to a pill (per-window).
    pub hidden: bool,
    /// Whether this pane was hidden by `ToggleFloatingPanes` (`Ctrl+Alt+F`),
    /// so pressing the toggle again restores the same batch without popping
    /// open panes the user individually minimized.
    pub hidden_by_toggle: bool,
}

/// Active mouse drag moving or resizing a floating pane.
#[derive(Debug, Clone, Copy)]
enum FloatingDragKind {
    Move,
    Resize(floating::ResizeEdge),
}

#[derive(Debug, Clone)]
struct FloatingDrag {
    tab: u64,
    pane: PaneId,
    kind: FloatingDragKind,
    start_mouse: gpui::Point<gpui::Pixels>,
    start_rect: Rect,
}

struct Tab {
    id: u64,
    tree: Node,
    panes: Vec<Pane>,
    /// Floating panes overlaid on this tab, in z-order (last = topmost).
    /// Their [`Pane`] entries live in `panes`, not in `tree`.
    floating: Vec<FloatingSlot>,
    /// Most recently focused tiled pane, so hiding/closing floating panes
    /// returns focus where the user was working.
    last_tiled_focused: Option<PaneId>,
    focused: PaneId,
    /// The focused tiled pane fills the tab.
    zoomed: bool,
    /// Set by renaming; otherwise the focused pane's title.
    name: Option<String>,
    /// Where its sessions live; `None` while connecting.
    host: Option<Spawner>,
    /// The connect screen, until the tab's session is there (its tree is
    /// then a single placeholder leaf without a pane).
    connecting: Option<(Entity<ConnectView>, Subscription)>,
    /// The most important thing that happened in its panes while it was in
    /// the background (#122); cleared when it's shown.
    activity: Option<Activity>,
}

/// Whether two endpoints target the same goattyd transport.
fn same_endpoint(a: &goatty_client::Endpoint, b: &goatty_client::Endpoint) -> bool {
    use goatty_client::Endpoint;
    match (a, b) {
        (Endpoint::Local, Endpoint::Local) => true,
        (Endpoint::Ssh(a), Endpoint::Ssh(b)) | (Endpoint::Wsl(a), Endpoint::Wsl(b)) => a.host == b.host,
        (Endpoint::Tailnet(a), Endpoint::Tailnet(b)) => a.dns == b.dns,
        (Endpoint::Command { label: a, program: pa, args: aa }, Endpoint::Command { label: b, program: pb, args: ab }) => {
            a == b && pa == pb && aa == ab
        }
        _ => false,
    }
}

/// Do the tab settings show this kind of activity?
fn marks(tabs: &TabSettings, activity: Activity) -> bool {
    match activity {
        Activity::Bell => tabs.mark_bell,
        Activity::Finished | Activity::Failed => tabs.mark_activity != TabActivity::Off,
        Activity::Output => tabs.mark_activity == TabActivity::Output,
    }
}

impl Tab {
    fn pane(&self, id: PaneId) -> Option<&Pane> {
        self.panes.iter().find(|p| p.id == id)
    }

    fn focused_view(&self) -> Option<&Entity<TerminalView>> {
        self.pane(self.focused).map(|p| &p.view)
    }

    pub(super) fn is_floating(&self, id: PaneId) -> bool {
        self.floating.iter().any(|f| f.id == id)
    }

    pub(super) fn is_floating_visible(&self, id: PaneId) -> bool {
        self.floating.iter().any(|f| f.id == id && !f.hidden)
    }

    pub(super) fn has_visible_floating(&self) -> bool {
        self.floating.iter().any(|f| !f.hidden)
    }

    pub(super) fn has_hidden_floating(&self) -> bool {
        self.floating.iter().any(|f| f.hidden)
    }

    pub(super) fn top_visible_floating(&self) -> Option<PaneId> {
        self.floating.iter().rev().find(|f| !f.hidden).map(|f| f.id)
    }

    fn floating_slot(&self, id: PaneId) -> Option<&FloatingSlot> {
        self.floating.iter().find(|f| f.id == id)
    }

    pub(super) fn floating_slot_mut(&mut self, id: PaneId) -> Option<&mut FloatingSlot> {
        self.floating.iter_mut().find(|f| f.id == id)
    }

    /// Move floating pane `id` to the top of the z-order. Returns true if it moved.
    pub(super) fn bring_floating_to_front(&mut self, id: PaneId) -> bool {
        let Some(pos) = self.floating.iter().position(|f| f.id == id) else { return false };
        if pos + 1 == self.floating.len() {
            return false;
        }
        let slot = self.floating.remove(pos);
        self.floating.push(slot);
        true
    }

    /// The tiled pane that currently holds (or last held) focus in this tab.
    pub(super) fn tiled_focused(&self) -> PaneId {
        if let Some(id) = self.last_tiled_focused
            && self.tree.contains(id)
        {
            return id;
        }
        if self.tree.contains(self.focused) {
            return self.focused;
        }
        self.tree.leaves().into_iter().next().unwrap_or(self.focused)
    }

    /// Is pane `id` drawn when the tab is (not hidden by a zoomed pane or minimized)?
    fn shows(&self, id: PaneId) -> bool {
        if self.is_floating(id) { self.is_floating_visible(id) } else { !self.zoomed || self.tiled_focused() == id }
    }
}

/// Where a new pane goes.
#[derive(Debug, Clone, Copy)]
enum Placement {
    NewTab,
    /// Next to pane `of` in tab `tab`, on the `dir` side.
    Split {
        tab: u64,
        of: PaneId,
        dir: Direction,
    },
    /// As a floating pane overlaid on tab `tab`.
    Floating {
        tab: u64,
    },
}

/// What a close confirmation is about.
#[derive(Debug, Clone, PartialEq, Eq)]
enum CloseTarget {
    Pane(PaneId),
    /// By tab id.
    Tab(u64),
    /// Several tabs, by id ("Close the other tabs").
    Tabs(Vec<u64>),
}

/// The question from ssh on screen: the dialog, where its answer goes, and
/// the watch that closes it when ssh stops asking.
struct SshAsk {
    dialog: Entity<crate::askpass::Askpass>,
    reply: std::sync::mpsc::SyncSender<crate::askpass::Answer>,
    _subscription: Subscription,
    _watch: Task<()>,
}

/// Dragging a divider (a GPUI drag; see `on_drag_move`).
#[derive(Debug, Clone)]
struct DividerDrag {
    tab: u64,
    path: Vec<usize>,
    index: usize,
    axis: Axis,
    split: Rect,
}

/// Which style & exact rendered dimensions a dragged tab had when grabbed, so
/// the floating drag card matches the tab pixel-for-pixel with zero cursor
/// offset.
#[derive(Debug, Clone, Copy, PartialEq)]
enum TabDragLook {
    Modern { width: f32, height: f32 },
    Compact { width: f32, height: f32 },
    Sidebar { width: f32, height: f32 },
    Rail { size: f32 },
}

/// Dragging a tab to reorder it or move it to another workspace / window.
#[derive(Clone)]
struct DraggedTab {
    id: u64,
    index: usize,
    label: gpui::SharedString,
    /// The program's icon (glyph, color), when the tab shows one.
    icon: Option<(char, gpui::Hsla)>,
    /// The coding agent's logo instead, when it runs there.
    agent: Option<crate::agent::Identity>,
    connecting: bool,
    panes: usize,
    activity: Option<crate::terminal::Activity>,
    status: Option<crate::agent::AgentStatus>,
    detail: tab_detail::Detail,
    group: Option<gpui::Hsla>,
    look: TabDragLook,
    /// False while still connecting (cannot move to another window/workspace yet).
    can_move_cross_window: bool,
}

pub struct Workspace {
    /// Where new tabs go when the active tab has no host yet: the first
    /// host that connected.
    home: Option<Spawner>,
    tabs: Vec<Tab>,
    active: usize,
    /// The tab whose panes took their sessions' size from other clients
    /// when it came into view in the active window (#361); `None` makes
    /// the next render do it again (the window was activated).
    size_claimed: Option<u64>,
    next_id: u64,
    rename: Option<(Entity<TabRename>, u64, Subscription)>,
    palette: Option<(Entity<CommandPalette>, Subscription)>,
    /// The snippet picker (Ctrl+Shift+S).
    snippets: Option<(Entity<crate::snippets::picker::SnippetPicker>, Subscription)>,
    /// "Notifications: Show recent".
    recent: Option<(Entity<RecentNotifications>, Subscription)>,
    paste: Option<(Entity<PasteConfirm>, PaneId, Subscription)>,
    close: Option<(Entity<CloseConfirm>, CloseTarget, Subscription)>,
    /// A question from ssh shown over the window (`crate::askpass`), and the
    /// ones waiting behind it.
    ssh_ask: Option<SshAsk>,
    ssh_asks: std::collections::VecDeque<crate::askpass::PendingAsk>,
    /// A dialog that was just answered, playing its exit (`dialog::leaving`)
    /// until the task drops it.
    leaving_dialog: Option<(gpui::AnyView, &'static str, Task<()>)>,
    welcome: Option<(Entity<crate::welcome::Welcome>, Subscription)>,
    welcome_first_run: bool,
    toasts: Entity<ToastLayer>,
    /// The workspace each goattyd host shows in this window (#215).
    shown: Vec<sync::Shown>,
    /// Workspaces this window switched away from, their sessions still attached.
    parked: Vec<sync::Parked>,
    /// How this window joins workspaces (its view id, where it hears about them).
    join: saved::Join,
    /// This window, for work that needs it later (`sync`).
    window_handle: gpui::AnyWindowHandle,
    /// A divider is being dragged: split sizes are saved when it ends, and
    /// changes from other windows wait for it.
    divider_dragging: bool,
    /// A floating pane is being moved or resized with the mouse.
    floating_drag: Option<FloatingDrag>,
    /// Debounced save of `panes.floating_width` / `panes.floating_height` while resizing.
    save_floating_size: Option<Task<()>>,
    /// The workspace switcher's popover.
    switcher: Option<switcher::OpenSwitcher>,
    /// The window's size and state, recorded for reopening.
    window: SavedWindow,
    /// Recording the size waits for the window to stop resizing.
    save_window: Option<Task<()>>,
    /// The tab strip's or sidebar's scroll position; scrolls the active tab
    /// into view. It glides (#659): `tab_bar::STRIP_GLIDE`.
    tab_scroll: SmoothScroll,
    /// The active tab's highlight gliding there and its panes fading in
    /// (`tab_motion`), and the tab they were for on the last frame.
    tab_motion: tab_motion::Motion,
    shown_tab: Option<u64>,
    /// The active tab's floating panes zooming in, morphing to and from
    /// their pills, and new split panes sliding in (`pane_motion`).
    pane_motion: pane_motion::Motion,
    /// Mouse wheel over the tabs (`tabs.scroll_to_switch`).
    wheel: WheelSwitch,
    /// The tab being dragged, drawn faded where it is.
    dragging: Option<u64>,
    /// The tab being dragged, wherever the pointer is (also outside the
    /// window: dropped there, it moves to another window, `handoff`).
    drag_tab: Option<u64>,
    /// Where the tabs were drawn this frame (`handoff`: a tab dropped in
    /// from another window goes between them, and FLIP slide deltas).
    tab_rects: tab_bar::TabRects,
    /// Where the tab strip / sidebar list container was drawn this frame.
    tab_strip_bounds: Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    /// Active FLIP slide animations for displaced tabs (by tab id).
    tab_slides: std::collections::HashMap<u64, gestures::TabSlide>,
    /// Tabs moved in from another window on hosts whose workspace this window
    /// is joining or making for them (by connection key, `handoff`).
    adopting: Vec<(usize, Vec<u64>)>,
    /// A dragged tab moved and the tabs haven't been laid out again: their
    /// bounds are from before the move.
    moved_unpainted: bool,
    /// A dragged tab is hovering over the workspace chip.
    chip_drag_hovered: bool,
    /// Short hover timer to auto-open the workspace switcher while dragging a
    /// tab over the workspace chip.
    chip_drag_open: Option<Task<()>>,
    /// Where the open workspace switcher popover was drawn this frame.
    switcher_bounds: Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    /// goatty's title bar and frame, when it draws them (`chrome`).
    chrome: chrome::ChromeState,
    /// goatty's title bar with the system's buttons (Windows, macOS): decided
    /// when the window is created (`TitlebarOptions::appears_transparent`).
    caption: chrome::Caption,
    /// The vertical sidebar while its edge is being dragged (as it was when
    /// the drag started, and now); saved to the settings shortly after it
    /// stops and when the drag ends.
    sidebar_drag: Option<(Sidebar, Sidebar)>,
    save_sidebar: Option<Task<()>>,
    /// The open right-click menu (a tab's, a pane's or a divider's).
    menu: Option<menu::OpenMenu>,
    /// Where the panes were last painted, for sizes in cells.
    panes_bounds: Rc<std::cell::Cell<gpui::Bounds<gpui::Pixels>>>,
    /// Where the active tab was laid out this frame, for the see-through
    /// tab bar's fill (`backdrop`).
    active_tab_slot: backdrop::TabSlot,
    /// Where the workspace chip was laid out, for placing the switcher under it.
    chip_bounds: Rc<std::cell::Cell<Option<gpui::Bounds<gpui::Pixels>>>>,
    /// The host groups folded down to their label.
    folded: Vec<groups::HostKey>,
    /// The tab last active in each host's group (by id).
    group_focus: Vec<(groups::HostKey, u64)>,
    /// Incremented per host group whenever that group is detached or loses all
    /// its tabs, so an in-flight `spawn` for a departed group does not reopen it.
    host_epochs: Vec<(groups::HostKey, u64)>,
    /// What panes told (toasts, desktop notifications; `notices`).
    notices: notices::Notices,
    /// This window, for its `reopen` record.
    window_id: gpui::WindowId,
    reopen_key: u64,
    /// Tabs still connecting to restore a host's tabs (reopened windows,
    /// "Restore tabs" in the sessions picker): their host stays in the
    /// `reopen` record meanwhile, so quitting before they connect loses nothing.
    restoring: Vec<(u64, reopen::HostRecord)>,
    /// Connecting tabs that will replace an existing connection to the same
    /// daemon once joined (e.g. switching an SSH tab to Tailscale, #614).
    replacing: Vec<(u64, Arc<goatty_client::Connection>)>,
    /// Hosts (and plain SSH hosts on them) tabs were detached from, newest
    /// last: where Ctrl+Shift+R looks first.
    recently_detached: Vec<(HostRef, Option<String>)>,
    /// Activate the tab of this session once its pane exists (a tab being
    /// attached off the UI thread).
    /// (connection key, session).
    show_when_attached: Option<(usize, goatty_proto::SessionId)>,
    /// What hosts said about their workspaces before this window showed
    /// one there (it was still attaching): applied by `show_joined`.
    early_events: Vec<(usize, goatty_client::WorkspaceEvent)>,
    /// Workspaces to close once the tabs moved out of them are saved elsewhere.
    move_closes: Vec<sync::MoveClose>,
    /// Hosts with a `new_workspace` creation in flight (by connection key), so
    /// overlapping requests from action, menu, or switcher don't race.
    creating_workspace: std::collections::HashSet<usize>,
    /// Hosts whose workspace is being joined in the background to follow this
    /// window's active workspace (by connection key, `multi::align_host_to_uid`).
    joining: std::collections::HashSet<usize>,
    /// Peer hosts advertised on the current workspace that aren't connected
    /// here yet (rendered as click-to-connect ghost chips in the tab bar / sidebar).
    ghost_peers: Vec<multi::GhostPeer>,
    /// `(workspace_uid, peer_key)` pairs for which we already attempted an
    /// automatic background connect (Local / paired Tailnet), preventing retry loops.
    auto_tried_peers: std::collections::HashSet<(goatty_proto::WorkspaceUid, String)>,
    /// `(workspace_uid, peer_key)` pairs whose automatic Tailnet connect failed
    /// or timed out (shown as "Offline · click to retry" ghost pills).
    offline_peers: std::collections::HashSet<(goatty_proto::WorkspaceUid, String)>,
    _subscriptions: Vec<Subscription>,
}

/// How long the window's size has to settle before it's recorded (a resize
/// drag changes it every frame).
const SAVE_WINDOW_AFTER: std::time::Duration = std::time::Duration::from_millis(500);

/// Early workspace-event channel and in-flight daemon connection(s) started in
/// `main` before GPUI creates the window, so daemon startup overlaps GPU init.
pub struct PrestartedWindow {
    reopen_key: u64,
    join: saved::Join,
    events_rx: flume::Receiver<(usize, goatty_client::WorkspaceEvent)>,
    preconnects: Vec<Option<Preconnect>>,
}

impl PrestartedWindow {
    /// Start background daemon connections for `initial` before GPUI starts.
    pub fn start(initial: &Initial) -> Option<Self> {
        match initial {
            Initial::Ready { .. } | Initial::Moved(..) => None,
            Initial::Connect(plan) => {
                if plan.plain || plan.conn.is_some() || plan.run.is_some() {
                    return None;
                }
                let reopen_key = reopen::new_key();
                let (events_tx, events_rx) = flume::unbounded();
                let join = saved::Join::new(reopen_key, Arc::new(sync::WindowSink(events_tx)));
                let pre = Preconnect::start(plan.endpoint.clone(), plan.mode, Some(join.clone()));
                Some(Self { reopen_key, join, events_rx, preconnects: vec![Some(pre)] })
            }
            Initial::Reopen(record, _) => {
                if record.hosts.is_empty() {
                    return None;
                }
                let reopen_key = record.key;
                let (events_tx, events_rx) = flume::unbounded();
                let join = saved::Join::new(reopen_key, Arc::new(sync::WindowSink(events_tx)));
                if !record.workspace.is_unset() {
                    join.set(Some(saved::WorkspaceTarget { uid: record.workspace, name: String::new(), name_updated_at: 0 }));
                }
                let single_host = record.hosts.len() == 1;
                let preconnects = record
                    .hosts
                    .iter()
                    .map(|h| {
                        let mode = if h.workspace == 0 && !record.workspace.is_unset() {
                            if single_host { AttachMode::JoinUid(record.workspace) } else { AttachMode::RestoreUid(record.workspace) }
                        } else if single_host {
                            AttachMode::RestoreOrNew(h.workspace)
                        } else {
                            AttachMode::Restore(h.workspace)
                        };
                        Some(Preconnect::start(h.host.host_ref().endpoint(), mode, Some(join.clone())))
                    })
                    .collect();
                Some(Self { reopen_key, join, events_rx, preconnects })
            }
        }
    }
}

impl Workspace {
    pub fn new(
        initial: Initial,
        prestarted: Option<PrestartedWindow>,
        show_welcome: bool,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Self {
        // The desktop's light/dark switch (themes can follow it).
        // Also how the desktop decorates the window changed (Wayland).
        let appearance = cx.observe_window_appearance(window, |_, window, cx| {
            crate::settings::AppSettings::set_system_dark(cx, crate::settings::is_dark(window.appearance()));
            cx.notify();
        });
        let button_layout = cx.observe_button_layout_changed(window, |_, _, cx| cx.notify());
        let mut title_bar = cx.global::<AppSettings>().client.window.title_bar;
        let caption = chrome::caption(title_bar);
        // `terminal.opacity` / `terminal.blur`, live, gated by platform support (#377).
        let current_bg = |cx: &gpui::App| {
            crate::window_effects::WindowEffects::current(cx).background_appearance(&cx.global::<AppSettings>().client.terminal)
        };
        let background = Rc::new(std::cell::Cell::new(current_bg(cx)));
        let bg_for_settings = background.clone();
        let settings = cx.observe_global_in::<AppSettings>(window, move |_, window, cx| {
            let wanted = current_bg(cx);
            if wanted != bg_for_settings.get() {
                bg_for_settings.set(wanted);
                window.set_background_appearance(wanted);
            }
            let wanted = cx.global::<AppSettings>().client.window.title_bar;
            if wanted != title_bar {
                title_bar = wanted;
                if cfg!(any(target_os = "windows", target_os = "macos")) {
                    toast::show(
                        cx,
                        Toast::info("Title bar style updated").body("Open a new window to use the new title bar.").key("window.title_bar"),
                    );
                } else {
                    window.request_decorations(chrome::requested(wanted));
                }
            }
            cx.notify();
        });
        let bg_for_effects = background;
        let window_effects = cx.observe_global_in::<crate::window_effects::WindowEffects>(window, move |_, window, cx| {
            let wanted = current_bg(cx);
            if wanted != bg_for_effects.get() {
                bg_for_effects.set(wanted);
                window.set_background_appearance(wanted);
            }
            cx.notify();
        });
        // Settings and "reload shells" act on the active window's host, and
        // hosts opened in a tab go to the active window.
        let activation = cx.observe_window_activation(window, |this: &mut Self, window, cx| {
            if window.is_window_active() {
                this.window_activated(window, cx);
            } else if this.floating_drag.is_some() {
                this.finish_floating_drag(window, cx);
            }
        });
        let bounds = cx.observe_window_bounds(window, |this: &mut Self, window, cx| this.window_bounds_changed(window, cx));
        cx.set_global(crate::hosts::LastWorkspace(window.window_handle()));
        let toasts = cx.new(|cx| ToastLayer::new(window, cx));
        // What the hosts tell this window about its workspaces, handled in order.
        let (reopen_key, join, events_rx, mut preconnects) = match prestarted {
            Some(p) => (p.reopen_key, p.join, p.events_rx, p.preconnects),
            None => {
                let (events_tx, events_rx) = flume::unbounded::<(usize, goatty_client::WorkspaceEvent)>();
                let key = reopen::new_key();
                (key, saved::Join::new(key, Arc::new(sync::WindowSink(events_tx))), events_rx, Vec::new())
            }
        };
        cx.spawn_in(window, async move |this, cx| {
            while let Ok((conn, event)) = events_rx.recv_async().await {
                if this.update_in(cx, |this, window, cx| this.on_workspace_event(conn, event, window, cx)).is_err() {
                    break;
                }
            }
        })
        .detach();
        let mut this = Self {
            home: None,
            tabs: Vec::new(),
            active: 0,
            size_claimed: None,
            next_id: 1,
            rename: None,
            palette: None,
            snippets: None,
            recent: None,
            paste: None,
            leaving_dialog: None,
            close: None,
            ssh_ask: None,
            ssh_asks: std::collections::VecDeque::new(),
            welcome: None,
            welcome_first_run: false,
            toasts,
            shown: Vec::new(),
            parked: Vec::new(),
            join,
            window_handle: window.window_handle(),
            divider_dragging: false,
            floating_drag: None,
            save_floating_size: None,
            switcher: None,
            window: SavedWindow::from_bounds(window.window_bounds()),
            save_window: None,
            tab_scroll: SmoothScroll::timed(tab_bar::STRIP_GLIDE),
            tab_motion: tab_motion::Motion::default(),
            shown_tab: None,
            pane_motion: pane_motion::Motion::default(),
            wheel: WheelSwitch::default(),
            dragging: None,
            drag_tab: None,
            tab_rects: Rc::default(),
            tab_strip_bounds: Rc::default(),
            tab_slides: std::collections::HashMap::new(),
            adopting: Vec::new(),
            moved_unpainted: false,
            chip_drag_hovered: false,
            chip_drag_open: None,
            switcher_bounds: Rc::default(),
            chrome: chrome::ChromeState::default(),
            caption,
            sidebar_drag: None,
            save_sidebar: None,
            menu: None,
            panes_bounds: Rc::default(),
            active_tab_slot: Rc::default(),
            chip_bounds: Rc::default(),
            folded: Vec::new(),
            group_focus: Vec::new(),
            host_epochs: Vec::new(),
            notices: Default::default(),
            window_id: window.window_handle().window_id(),
            reopen_key,
            restoring: Vec::new(),
            replacing: Vec::new(),
            recently_detached: Vec::new(),
            show_when_attached: None,
            early_events: Vec::new(),
            move_closes: Vec::new(),
            creating_workspace: std::collections::HashSet::new(),
            joining: std::collections::HashSet::new(),
            ghost_peers: Vec::new(),
            auto_tried_peers: std::collections::HashSet::new(),
            offline_peers: std::collections::HashSet::new(),
            _subscriptions: vec![appearance, button_layout, settings, window_effects, activation, bounds],
        };
        this._subscriptions.push(cx.observe_global_in::<store::Store>(window, |this, _window, cx| {
            this.refresh_switcher(cx);
            cx.notify();
        }));
        this._subscriptions.push(cx.observe_global_in::<crate::tailnet::TailnetList>(window, |this, window, cx| {
            this.publish_peers(cx);
            this.refresh_peers(window, cx);
        }));
        reopen::window_opened(cx, this.window_id);
        this._subscriptions.push(cx.on_release(|this: &mut Self, cx| this.released(cx)));
        if show_welcome {
            this.open_welcome(true, window, cx);
        }
        match initial {
            Initial::Ready { startup, spawner } => {
                this.home = Some(spawner.clone());
                crate::shared_sync::on_connect(spawner.host_link(), crate::shared_sync::InstallSync::None, cx);
                match startup {
                    Startup::Session(session) => this.insert_pane(session, Placement::NewTab, spawner, None, window, cx),
                    Startup::Joined(j) => this.show_joined(0, j, spawner, None, true, window, cx),
                    Startup::Nothing => {}
                }
            }
            Initial::Connect(plan) => {
                let pre = preconnects.pop().flatten();
                let at = if this.tabs.is_empty() { 0 } else { this.active + 1 };
                this.open_connect_tab_with_preconnect(plan, pre, at, window, cx);
            }
            Initial::Reopen(record, initial_links) => this.reopen(record, initial_links, preconnects, window, cx),
            Initial::Moved(moved, _) => this.adopt(*moved, None, window, cx),
        }
        this
    }

    /// Open onboarding inside this window, replacing the tab strip and terminal
    /// panes while keeping background sessions intact.
    pub fn open_welcome(&mut self, first_run: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.welcome_first_run |= first_run;
        if let Some((view, _)) = &self.welcome {
            view.focus_handle(cx).focus(window, cx);
            return;
        }
        self.palette = None;
        self.snippets = None;
        self.recent = None;
        self.switcher = None;
        self.close_menu(window, cx);
        self.rename = None;
        if let Some(link) = self.active_host_link() {
            crate::settings_window::set_host_link(cx, Some(link));
        }
        let view = cx.new(|cx| crate::welcome::Welcome::new(window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev: &crate::welcome::WelcomeEvent, window, cx| match ev {
            crate::welcome::WelcomeEvent::Done => this.close_welcome(window, cx),
            crate::welcome::WelcomeEvent::OpenSettings(page) => {
                let page = *page;
                this.close_welcome(window, cx);
                crate::settings_window::open_at(cx, page);
            }
        });
        self.welcome = Some((view, sub));
        self.update_window_title(window, cx);
        cx.notify();
    }

    fn close_welcome(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((view, _)) = self.welcome.take() else { return };
        view.update(cx, |v, cx| v.on_close(cx));
        if std::mem::take(&mut self.welcome_first_run) {
            crate::welcome::mark_shown();
        }
        self.size_claimed = None;
        self.update_window_title(window, cx);
        self.focus_active(window, cx);
        self.notices_seen(window, cx);
        cx.notify();
    }

    pub(super) fn has_custom_title_bar(&self, window: &Window) -> bool {
        self.caption.native() || chrome::csd(window).is_some()
    }

    /// The window went away with its tabs (closed while goatty runs on, or
    /// goatty quit): its shells keep running, its workspaces stay on their
    /// hosts for the next window (or the next goatty) to show.
    fn released(&mut self, cx: &mut gpui::App) {
        if std::mem::take(&mut self.welcome_first_run) {
            crate::welcome::mark_shown();
        }
        if let Some((view, _)) = self.welcome.take() {
            view.update(cx, |v, cx| v.on_close(cx));
        }
        for p in self.tabs.iter().flat_map(|t| t.panes.iter()) {
            p.view.read(cx).session().release_view();
        }
        self.leave_all(cx);
    }

    /// Open a window from the last run (#252): a connecting tab per host
    /// that joins the workspace this window showed there, in the order of
    /// their tabs.
    fn reopen(
        &mut self,
        record: reopen::WindowRecord,
        mut initial_links: Vec<crate::links::Link>,
        mut preconnects: Vec<Option<Preconnect>>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if let Some(w) = record.window {
            w.apply(window);
            self.window = w;
        }
        self.reopen_key = record.key;
        self.join.view = record.key;
        if !record.workspace.is_unset() {
            let (name, updated_at) = cx
                .try_global::<store::Store>()
                .and_then(|s| s.record(record.workspace))
                .map(|r| (r.name.clone(), r.name_updated_at))
                .unwrap_or_default();
            self.set_current_workspace(record.workspace, name, updated_at);
        }
        let mut active = None;
        let single_host = record.hosts.len() == 1;
        let active_host = record.active.min(record.hosts.len().saturating_sub(1));
        for (i, h) in record.hosts.into_iter().enumerate() {
            let pre = preconnects.get_mut(i).and_then(Option::take);
            let mode = if h.workspace == 0 && !record.workspace.is_unset() {
                if single_host { AttachMode::JoinUid(record.workspace) } else { AttachMode::RestoreUid(record.workspace) }
            } else if single_host {
                AttachMode::RestoreOrNew(h.workspace)
            } else {
                AttachMode::Restore(h.workspace)
            };
            let plan = ConnectPlan {
                endpoint: h.host.host_ref().endpoint(),
                mode,
                // Initial links (`--settings`, `goatty open`): once the active tab's host is there.
                initial_links: if i == active_host { std::mem::take(&mut initial_links) } else { Vec::new() },
                plain: false,
                conn: None,
                join: None,
                active_tab: h.active_tab,
                run: None,
            };
            let before_len = self.tabs.len();
            let at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
            if let Some(tab) = self.open_connect_tab_with_preconnect(plan, pre, at, window, cx) {
                self.restoring.push((tab, h));
                if i == active_host {
                    active = Some(tab);
                }
            } else if i == active_host && self.tabs.len() > before_len {
                active = self.active_tab().map(|t| t.id);
            }
        }
        if let Some(i) = active.and_then(|id| self.tab_index(id)) {
            self.activate(i, window, cx);
        }
        self.record_window(cx);
    }

    /// Tell `reopen` which hosts this window has tabs on now.
    fn record_window(&self, cx: &mut Context<'_, Self>) {
        let mut hosts: Vec<reopen::HostRecord> = Vec::new();
        let mut active = 0;
        for (i, t) in self.tabs.iter().enumerate() {
            let record = match t.host.as_ref().and_then(Spawner::connection) {
                Some(conn) => {
                    let Some(shown) = self.shown.iter().find(|s| Arc::ptr_eq(&s.conn, conn)) else { continue };
                    let Some(host) = reopen::SavedHost::of(conn.endpoint()) else { continue };
                    // The tab to show there: the active one, else the host's last active one.
                    let key = self.host_key(t);
                    let last = self.group_focus.iter().find(|(k, _)| *k == key).map(|(_, id)| *id);
                    let active_tab = self.active_tab().filter(|a| sync::on_conn(a, conn)).map(|a| a.id).or(last);
                    reopen::HostRecord { host, workspace: shown.id, active_tab }
                }
                None => match self.restoring.iter().find(|(id, _)| *id == t.id) {
                    Some((_, r)) => r.clone(),
                    None => continue,
                },
            };
            let at = match hosts.iter().position(|h| h.host == record.host) {
                Some(at) => at,
                None => {
                    hosts.push(record);
                    hosts.len() - 1
                }
            };
            if i == self.active {
                active = at;
            }
        }
        let record = (!hosts.is_empty()).then(|| reopen::WindowRecord {
            pid: std::process::id(),
            key: self.reopen_key,
            workspace: self.current_uid().unwrap_or(goatty_proto::WorkspaceUid::MAIN),
            hosts,
            active,
            window: Some(self.window),
        });
        reopen::update(cx, self.window_id, self.reopen_key, record);
    }

    /// The window was resized, maximized or went fullscreen: record its
    /// size once it settles.
    fn window_bounds_changed(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let now = SavedWindow::capture(window, self.window);
        if now == self.window {
            return;
        }
        self.window = now;
        self.save_window = Some(cx.spawn(async move |this, cx| {
            cx.background_executor().timer(SAVE_WINDOW_AFTER).await;
            this.update(cx, |this, cx| this.record_window(cx)).ok();
        }));
    }

    fn window_activated(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        cx.set_global(crate::hosts::LastWorkspace(window.window_handle()));
        crate::links::mark_active(cx);
        // A connecting tab has no host yet: clear the link rather than keep
        // the previous tab's, so "sync", "reload shells" and the settings
        // window never act on a host the user isn't looking at.
        let link = self.active_tab().and_then(|t| t.host.as_ref()).map(Spawner::host_link);
        crate::settings_window::set_host_link(cx, link);
        if self.welcome.is_none() {
            // The active tab is being looked at again: it's used here now.
            self.size_claimed = None;
            self.notices_seen(window, cx);
        }
        cx.notify();
    }

    fn next_id(&mut self) -> u64 {
        let id = self.next_id;
        self.next_id += 1;
        id
    }

    // ---- lookups ------------------------------------------------------------

    fn active_tab(&self) -> Option<&Tab> {
        self.tabs.get(self.active)
    }

    fn active_tab_mut(&mut self) -> Option<&mut Tab> {
        self.tabs.get_mut(self.active)
    }

    fn focused_view(&self) -> Option<&Entity<TerminalView>> {
        self.active_tab()?.focused_view()
    }

    /// (tab index, pane) holding pane `id`.
    fn find_pane(&self, id: PaneId) -> Option<(usize, &Pane)> {
        self.tabs.iter().enumerate().find_map(|(i, t)| t.pane(id).map(|p| (i, p)))
    }

    fn tab_index(&self, id: u64) -> Option<usize> {
        self.tabs.iter().position(|t| t.id == id)
    }

    /// What a tab is called automatically: its connecting host, else what its
    /// focused pane shows.
    fn tab_auto_label(&self, tab: &Tab, cx: &gpui::App) -> String {
        if let Some((view, _)) = &tab.connecting {
            return view.read(cx).host_label().to_string();
        }
        tab.focused_view().map(|v| pane_label(v.read(cx))).unwrap_or_else(|| "goatty".into())
    }

    /// What a tab is called: its name, else what its focused pane shows.
    fn tab_label(&self, tab: &Tab, cx: &gpui::App) -> String {
        if let Some(name) = &tab.name {
            return name.clone();
        }
        self.tab_auto_label(tab, cx)
    }

    // ---- focus and titles ---------------------------------------------------

    /// Focus the active tab's pane (or connect screen); onboarding, an open
    /// palette, or list of recent notifications keeps the keyboard until it closes.
    fn focus_active(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some((welcome, _)) = &self.welcome {
            let handle = welcome.focus_handle(cx);
            if !handle.contains_focused(window, cx) {
                handle.focus(window, cx);
            }
        } else if let Some(menu) = self.menu_focus(cx) {
            menu.focus(window, cx);
        } else if let Some(s) = &self.switcher {
            s.view.focus_handle(cx).focus(window, cx);
        } else if let Some((view, _)) = &self.recent {
            view.focus_handle(cx).focus(window, cx);
        } else if let Some((picker, _)) = &self.snippets {
            picker.focus_handle(cx).focus(window, cx);
        } else if let Some((palette, _)) = &self.palette {
            palette.focus_handle(cx).focus(window, cx);
        } else if let Some((view, _)) = self.active_tab().and_then(|t| t.connecting.as_ref()) {
            view.focus_handle(cx).focus(window, cx);
        } else if let Some(view) = self.focused_view() {
            view.focus_handle(cx).focus(window, cx);
        }
    }

    fn update_window_title(&self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.welcome.is_some() {
            window.set_window_title(crate::welcome::TITLE);
            return;
        }
        let Some(tab) = self.active_tab() else { return };
        if let Some((view, _)) = &tab.connecting {
            window.set_window_title(&view.read(cx).title());
            return;
        }
        let Some(view) = tab.focused_view() else { return };
        let label = self.tab_label(tab, cx);
        window.set_window_title(&view.read(cx).session().decorate_title(&label));
    }

    /// A pane got focus (click, keyboard navigation, new pane).
    fn pane_focused(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((index, _)) = self.find_pane(id) else { return };
        let tab = &mut self.tabs[index];
        if tab.is_floating(id) {
            tab.bring_floating_to_front(id);
            tab.focused = id;
        } else {
            if tab.focused != id && !tab.is_floating(tab.focused) {
                tab.zoomed = false;
            }
            tab.focused = id;
            tab.last_tiled_focused = Some(id);
        }
        self.active = index;
        self.update_window_title(window, cx);
        self.notices_seen(window, cx);
        self.save_layout(cx);
        cx.notify();
    }

    fn activate(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        if index >= self.tabs.len() {
            return;
        }
        self.rename = None;
        // Each host's tabs stay together (a tab may just have joined a host).
        let id = self.tabs[index].id;
        self.active = index;
        self.regroup();
        let index = self.tab_index(id).unwrap_or(index);
        self.active = index;
        self.group_activated(index);
        self.scroll_tab_into_view(index, window, cx);
        self.focus_active(window, cx);
        self.update_window_title(window, cx);
        let is_last_workspace = cx.try_global::<crate::hosts::LastWorkspace>().is_some_and(|w| w.0 == window.window_handle());
        if window.is_window_active() || is_last_workspace {
            // None while the tab connects (see `window_activated`).
            crate::settings_window::set_host_link(cx, self.tabs[index].host.as_ref().map(Spawner::host_link));
        }
        self.notices_seen(window, cx);
        self.save_layout(cx);
        cx.notify();
    }

    // ---- connecting -----------------------------------------------------------

    /// A new tab (after the active one) that connects for `plan` and shows
    /// the connect screen until its session is there. A host this window
    /// shows a workspace on already gets what `plan` asks for there instead.
    pub fn open_connect_tab(&mut self, plan: ConnectPlan, window: &mut Window, cx: &mut Context<'_, Self>) {
        let at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
        self.open_connect_tab_at(plan, at, window, cx);
    }

    /// Whether this window currently shows a workspace on `conn`.
    pub fn shows_connection(&self, conn: &Arc<goatty_client::Connection>) -> bool {
        self.shown_index(conn).is_some()
    }

    /// Switch an already-shown connection (`old`) to `endpoint` (e.g. SSH to
    /// Tailscale for the same remote daemon, #614): connects to the same
    /// workspace and replaces `old`'s tabs in-place once connected, leaving
    /// `old` untouched if the new connection fails or is cancelled.
    pub fn replace_connection(
        &mut self,
        old: Arc<goatty_client::Connection>,
        endpoint: goatty_client::Endpoint,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(old_i) = self.shown_index(&old) else { return };
        if let Some(live) = crate::hosts::pool::live(&endpoint)
            && self.shown_index(&live).is_some()
        {
            if !Arc::ptr_eq(&live, &old) {
                let ws_id = self.shown[old_i].id;
                let (_, old_active_tab, old_was_active) =
                    self.leave_replaced_connection(&old, Some(Spawner::Daemon(live.clone())), window, cx);
                if let Some(new_i) = self.shown_index(&live) {
                    if self.shown[new_i].id != ws_id {
                        self.switch_workspace(&live, ws_id, window, cx);
                    } else if old_was_active
                        && let Some(at) = old_active_tab
                            .and_then(|id| self.tab_index(id))
                            .or_else(|| self.tabs.iter().position(|t| sync::on_conn(t, &live)))
                    {
                        self.activate(at, window, cx);
                    } else {
                        self.regroup();
                        self.save_layout(cx);
                        cx.notify();
                    }
                }
            }
            return;
        }
        // Already switching `old` to `endpoint`: focus that connecting tab.
        if let Some(existing) = self.replacing.iter().find_map(|(tab_id, c)| {
            Arc::ptr_eq(c, &old)
                .then(|| self.tab_index(*tab_id))
                .flatten()
                .filter(|&idx| self.tabs[idx].connecting.as_ref().is_some_and(|(v, _)| same_endpoint(v.read(cx).endpoint(), &endpoint)))
        }) {
            self.activate(existing, window, cx);
            return;
        }
        let ws_id = self.shown[old_i].id;
        let active_tab = self.active_tab_for_conn(&old);
        let at = self.tabs.iter().rposition(|t| sync::on_conn(t, &old)).map_or(self.tabs.len(), |p| p + 1);
        let plan = ConnectPlan {
            endpoint,
            mode: AttachMode::Join(Some(ws_id)),
            initial_links: Vec::new(),
            plain: false,
            conn: None,
            join: None,
            active_tab,
            run: None,
        };
        if let Some(tab_id) = self.open_connect_tab_with_preconnect(plan, None, at, window, cx) {
            self.replacing.push((tab_id, old));
        }
    }

    /// The active tab on `conn` (if `self.active` is one), else the last
    /// focused tab in `conn`'s host group.
    fn active_tab_for_conn(&self, conn: &Arc<goatty_client::Connection>) -> Option<u64> {
        if let Some(tab) = self.active_tab()
            && sync::on_conn(tab, conn)
        {
            return Some(tab.id);
        }
        self.tabs.iter().filter(|t| sync::on_conn(t, conn)).find(|t| self.group_focus.iter().any(|(_, id)| *id == t.id)).map(|t| t.id)
    }

    /// Remove `old` from this window without ending its remote sessions or
    /// closing the window, so its replacement connection can take its place.
    /// Returns `(first_tab_pos, active_tab_id, was_active)`.
    fn leave_replaced_connection(
        &mut self,
        old: &Arc<goatty_client::Connection>,
        replacement: Option<Spawner>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> (Option<usize>, Option<u64>, bool) {
        let old_was_active = self.active_tab().is_some_and(|t| sync::on_conn(t, old));
        let old_active_tab = self.active_tab_for_conn(old);
        let pos = self.tabs.iter().position(|t| sync::on_conn(t, old));
        if let Some(i) = self.shown_index(old) {
            let sh = self.shown.remove(i);
            sh.conn.leave_workspace(self.join.view);
        }
        self.release_parked_of(old, cx);
        let old_ids: Vec<u64> = self.tabs.iter().filter(|t| sync::on_conn(t, old)).map(|t| t.id).collect();
        let mut old_tabs = Vec::with_capacity(old_ids.len());
        for id in old_ids {
            if let Some(index) = self.tab_index(id) {
                old_tabs.push(self.take_tab(index, window, cx));
            }
        }
        self.release_tabs(old_tabs, cx);
        if self.home.as_ref().and_then(Spawner::connection).is_some_and(|c| Arc::ptr_eq(c, old)) {
            self.home = replacement.or_else(|| self.tabs.get(self.active).or_else(|| self.tabs.first()).and_then(|t| t.host.clone()));
        }
        (pos, old_active_tab, old_was_active)
    }

    /// [`Self::open_connect_tab`] at position `at`.
    fn open_connect_tab_at(&mut self, plan: ConnectPlan, at: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.open_connect_tab_with_preconnect(plan, None, at, window, cx);
    }

    /// Open a connecting tab at `at`, adopting an early [`Preconnect`]
    /// synchronously when it has already succeeded so Frame 1 renders the
    /// live terminal with no `ConnectView` flash. Returns `Some(tab_id)` when
    /// a connecting placeholder tab was created, or `None` when adopted
    /// immediately or handled on an already-shown host.
    fn open_connect_tab_with_preconnect(
        &mut self,
        mut plan: ConnectPlan,
        mut preconnect: Option<Preconnect>,
        at: usize,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Option<u64> {
        let local_program = plan.plain || plan.run.is_some();
        if !local_program
            && let Some(live) = crate::hosts::pool::live(&plan.endpoint)
            && let Some(i) = self.shown_index(&live)
        {
            self.open_on_shown(i, plan.mode, window, cx);
            return None;
        }
        // Plain SSH and programs (`ConnectPlan::run`) run in this computer's
        // goattyd: they join a workspace there only when the window shows
        // none yet.
        if local_program && crate::hosts::pool::live(&goatty_client::Endpoint::Local).is_some_and(|l| self.shown_index(&l).is_some()) {
            plan.join = None;
        } else if plan.join.is_none() {
            plan.join = Some(self.join.clone());
        }
        let at = at.min(self.tabs.len());
        if let Some(mut pre) = preconnect.take() {
            match pre.try_take() {
                Some(PreconnectResult { outcome: Ok((startup, spawner)), restarted }) if !matches!(&startup, Startup::Joined(j) if j.is_empty()) =>
                {
                    if let Some(r) = restarted {
                        toast::show(cx, crate::connect::restart_toast(r));
                    }
                    if self.home.is_none() {
                        self.home = Some(spawner.clone());
                    }
                    crate::shared_sync::on_connect(spawner.host_link(), crate::shared_sync::InstallSync::None, cx);
                    match startup {
                        Startup::Session(session) => self.insert_pane(session, Placement::NewTab, spawner, None, window, cx),
                        Startup::Joined(j) => {
                            let base = match &spawner {
                                Spawner::Plain { base, .. } => (**base).clone(),
                                other => other.clone(),
                            };
                            self.show_joined(at, j, base, plan.active_tab, true, window, cx);
                        }
                        Startup::Nothing => {}
                    }
                    for link in plan.initial_links {
                        crate::links::apply(cx, link);
                    }
                    return None;
                }
                Some(res) => {
                    // Error or empty restore: hand the already-ready result to
                    // `ConnectView` so it displays the exact prompt/fallback.
                    preconnect = Some(Preconnect::from_result(plan.join.as_ref().map(|j| j.view), res));
                }
                None => {
                    // Still connecting in the background: `ConnectView` awaits it.
                    preconnect = Some(pre);
                }
            }
        }
        let id = saved::new_id();
        let placeholder = self.next_id();
        let view = cx.new(|cx| ConnectView::new(plan, preconnect, window, cx));
        let sub = cx.subscribe_in(&view, window, move |this, _, ev: &ConnectEvent, window, cx| this.on_connect_event(id, ev, window, cx));
        let tab = Tab {
            id,
            tree: Node::Leaf(placeholder),
            panes: Vec::new(),
            floating: Vec::new(),
            last_tiled_focused: None,
            focused: placeholder,
            zoomed: false,
            name: None,
            host: None,
            connecting: Some((view, sub)),
            activity: None,
        };
        self.tabs.insert(at, tab);
        self.activate(at, window, cx);
        Some(id)
    }

    /// What `mode` asks for, on host `i`, whose workspace this window shows.
    fn open_on_shown(&mut self, i: usize, mode: AttachMode, window: &mut Window, cx: &mut Context<'_, Self>) {
        let conn = self.shown[i].conn.clone();
        let current = self.shown[i].id;
        let show_host = |this: &mut Self, window: &mut Window, cx: &mut Context<'_, Self>| {
            if let Some(at) = this.tabs.iter().position(|t| sync::on_conn(t, &conn)) {
                this.activate(at, window, cx);
            }
        };
        match mode {
            AttachMode::Join(Some(id)) | AttachMode::Restore(id) | AttachMode::RestoreOrNew(id) if id != current => {
                self.switch_workspace(&conn, id, window, cx)
            }
            AttachMode::JoinUid(uid) | AttachMode::RestoreUid(uid) if uid != self.shown[i].uid => {
                self.switch_workspace_uid(uid, window, cx)
            }
            // Another workspace's detached tabs: show it, with them back.
            AttachMode::Undetach(id) if id != current => self.switch_workspace_with(&conn, AttachMode::Undetach(id), window, cx),
            AttachMode::Join(_)
            | AttachMode::Restore(_)
            | AttachMode::RestoreOrNew(_)
            | AttachMode::JoinUid(_)
            | AttachMode::RestoreUid(_) => show_host(self, window, cx),
            AttachMode::Undetach(_) => {
                let all: Vec<u64> = self.shown[i].detached.iter().map(|t| t.id).collect();
                self.undetach_tabs(i, Some(all), window, cx);
            }
            AttachMode::New => {
                if let Some(at) = self.tabs.iter().position(|t| sync::on_conn(t, &conn)) {
                    let key = self.host_key(&self.tabs[at]);
                    self.new_tab_in_group(&key, window, cx);
                }
            }
            AttachMode::Id(session) => {
                // Shown already: that tab; one of this workspace's detached
                // tabs: back; in another workspace: that one; else a tab of
                // its own.
                let at = self.tabs.iter().position(|t| {
                    sync::on_conn(t, &conn) && t.panes.iter().any(|p| p.view.read(cx).session().daemon_id() == Some(session))
                });
                let detached = self.shown[i].detached.iter().find(|t| t.contains_session(session)).map(|t| t.id);
                let elsewhere = self.shown[i].list.iter().find(|w| w.id != current && w.sessions.contains(&session)).map(|w| w.id);
                match (at, detached, elsewhere) {
                    (Some(at), _, _) => self.activate(at, window, cx),
                    (None, Some(tab), _) => self.undetach_tabs(i, Some(vec![tab]), window, cx),
                    (None, None, Some(_)) => self.switch_workspace_with(&conn, AttachMode::Id(session), window, cx),
                    (None, None, None) => self.add_session_tabs(i, vec![session], window, cx),
                }
            }
            AttachMode::AllDetached => {
                let (epoch, workspace_id) = (self.shown[i].epoch, self.shown[i].id);
                let task = cx.background_executor().spawn({
                    let conn = conn.clone();
                    async move {
                        let list = conn.list_workspaces()?;
                        let shown: std::collections::HashSet<goatty_proto::SessionId> =
                            list.iter().flat_map(|w| w.sessions.iter().copied()).collect();
                        anyhow::Ok(saved::loose_detached(&conn.list_sessions()?, &shown))
                    }
                });
                cx.spawn_in(window, async move |this, cx| {
                    let result = task.await;
                    let _ = this.update_in(cx, |this, window, cx| match result {
                        Ok(ids) if ids.is_empty() => {
                            let toast = Toast::info("No detached sessions").body("Every shell there is in a workspace.");
                            toast::show_in(window, cx, toast.key("reattach"));
                        }
                        Ok(ids) => {
                            if let Some(i) =
                                this.shown_index(&conn).filter(|&i| this.shown[i].epoch == epoch && this.shown[i].id == workspace_id)
                            {
                                this.add_session_tabs(i, ids, window, cx);
                            } else {
                                let toast = Toast::info("Nothing was added").body("This window shows another workspace there now.");
                                toast::show_in(window, cx, toast.key("reattach"));
                            }
                        }
                        Err(e) => {
                            toast::show_in(window, cx, Toast::error("Couldn't list the sessions").body(format!("{e:#}")).key("reattach"));
                        }
                    });
                })
                .detach();
            }
        }
    }

    /// Show sessions `ids` on host `i` as a new tab each (attached off the
    /// UI thread), after its other tabs.
    fn add_session_tabs(&mut self, i: usize, ids: Vec<goatty_proto::SessionId>, window: &mut Window, cx: &mut Context<'_, Self>) {
        let mut target = self.local_target(i, cx);
        let first = ids.first().copied();
        target.tabs.extend(ids.into_iter().map(|s| SavedTab {
            id: saved::new_id(),
            name: None,
            tree: Node::Leaf(s),
            floating: Vec::new(),
            plain: None,
            detached_at: None,
        }));
        // The first one is shown once it's there (maybe right away).
        if let Some(s) = first {
            self.focus_session_when_shown(i, s);
        }
        self.reconcile(i, target, std::collections::HashMap::new(), None, window, cx);
    }

    /// Bring host `i`'s detached tabs back (`ids`; `None`: the ones detached last).
    fn undetach_tabs(&mut self, i: usize, ids: Option<Vec<u64>>, window: &mut Window, cx: &mut Context<'_, Self>) {
        let mut target = self.local_target(i, cx);
        let ids = ids.unwrap_or_else(|| target.last_detached());
        if ids.is_empty() {
            toast::show_in(window, cx, Toast::info("Nothing detached in this workspace").key("reattach"));
            return;
        }
        let first = target.detached.iter().find(|t| ids.contains(&t.id)).and_then(|t| t.tree.leaves().first().copied());
        target.undetach(&ids);
        if let Some(s) = first {
            self.focus_session_when_shown(i, s);
        }
        self.reconcile(i, target, std::collections::HashMap::new(), None, window, cx);
        self.save_layout(cx);
    }

    /// Show the tab with session `s` of host `i` once its pane exists
    /// (attaching is off the UI thread).
    fn focus_session_when_shown(&mut self, i: usize, s: goatty_proto::SessionId) {
        self.show_when_attached = Some((self.shown[i].conn.key(), s));
    }

    fn on_connect_event(&mut self, tab: u64, ev: &ConnectEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(index) = self.tab_index(tab) else { return };
        match ev {
            ConnectEvent::Changed => {
                if index == self.active {
                    self.update_window_title(window, cx);
                }
                cx.notify();
            }
            ConnectEvent::Cancelled => self.remove_tab(index, window, cx),
            ConnectEvent::Ready => {
                let Some((view, _)) = &self.tabs[index].connecting else { return };
                let (ready, initial_links, install_sync, active_tab) =
                    view.update(cx, |v, _| (v.take_ready(), v.take_initial_links(), v.take_install_sync(), v.active_tab()));
                let Some((startup, spawner)) = ready else { return };
                self.connected(index, startup, spawner, install_sync, active_tab, window, cx);
                for link in initial_links {
                    crate::links::apply(cx, link);
                }
            }
        }
    }

    /// The connecting tab at `index` got there: show what it brought (a
    /// joined workspace replaces the tab with its tabs).
    #[allow(clippy::too_many_arguments)]
    fn connected(
        &mut self,
        index: usize,
        startup: Startup,
        spawner: Spawner,
        install_sync: crate::shared_sync::InstallSync,
        active_tab: Option<u64>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if self.home.is_none() {
            self.home = Some(spawner.clone());
        }
        // Exchange the shared shell config with that host (asks once whether
        // it follows it; an older goattyd gets the push sync); offer
        // missing tools.
        crate::shared_sync::on_connect(spawner.host_link(), install_sync, cx);
        let was_active = index == self.active;
        let tab_id = self.tabs[index].id;
        let replace_conn = self.replacing.iter().position(|(id, _)| *id == tab_id).map(|p| self.replacing.remove(p).1);
        self.restoring.retain(|(id, _)| *id != tab_id);
        match startup {
            Startup::Session(session) => self.fill_connecting_tab(index, session, spawner, window, cx),
            Startup::Nothing => self.remove_tab(index, window, cx),
            Startup::Joined(j) if j.is_empty() => self.nothing_to_restore(index, j, spawner, window, cx),
            Startup::Joined(j) => {
                self.tabs.remove(index);
                if self.active > index {
                    self.active -= 1;
                }
                let base = match &spawner {
                    Spawner::Plain { base, .. } => (**base).clone(),
                    other => other.clone(),
                };
                let (insert_at, active_tab, focus) = if let Some(old) = replace_conn
                    && !base.connection().is_some_and(|c| Arc::ptr_eq(c, &old))
                {
                    let (pos, old_active_tab, old_was_active) = self.leave_replaced_connection(&old, Some(base.clone()), window, cx);
                    (pos.unwrap_or(index), active_tab.or(old_active_tab), was_active || old_was_active)
                } else {
                    (index, active_tab, was_active)
                };
                self.show_joined(insert_at, j, base, active_tab, focus, window, cx);
            }
        }
    }

    /// The connecting tab at `index` gets `session` (on `spawner`'s host).
    fn fill_connecting_tab(
        &mut self,
        index: usize,
        session: Arc<Session>,
        spawner: Spawner,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let was_active = index == self.active;
        let pane = self.make_pane(session, spawner.plain_host().map(str::to_owned), window, cx);
        let tab = &mut self.tabs[index];
        (tab.tree, tab.focused, tab.last_tiled_focused) = (Node::Leaf(pane.id), pane.id, Some(pane.id));
        tab.panes = vec![pane];
        tab.floating.clear();
        tab.connecting = None;
        tab.host = Some(spawner);
        if was_active {
            self.activate(index, window, cx);
        } else {
            self.regroup();
            self.save_layout(cx);
            cx.notify();
        }
    }

    /// The connecting tab at `index` found nothing left to restore in its
    /// host's workspace (`j`): it goes away with a note, and the window stops
    /// showing that workspace. The window's last tab gets a new shell there
    /// instead, so the window doesn't vanish.
    fn nothing_to_restore(
        &mut self,
        index: usize,
        j: Box<saved::Joined>,
        spawner: Spawner,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let host = groups::host_label(&spawner);
        if self.tabs.len() == 1 {
            let toast = Toast::info(format!("Nothing left to restore on {host}"))
                .body("Those tabs' shells ended meanwhile; here's a new one.")
                .key("workspace.restore");
            toast::show_in(window, cx, toast);
            // The connect screen stays until the shell is there.
            let placeholder = self.tabs[index].id;
            let view_id = self.join.view;
            let task = cx.background_executor().spawn({
                let spawner = spawner.clone();
                async move { spawner.spawn(TermSize::new(100, 30), None) }
            });
            cx.spawn_in(window, async move |this, cx| {
                let mut result = Some(task.await);
                let mut j = Some(j);
                let spawner_cleanup = spawner.clone();
                let delivered = this.update_in(cx, |this, window, cx| {
                    let result = result.take().expect("spawn result");
                    let j = j.take().expect("joined workspace");
                    // Nothing shows the joined workspace if this goes wrong.
                    let leave = |this: &Self| {
                        if let Some(conn) = spawner.connection()
                            && this.shown_index(conn).is_none()
                        {
                            conn.leave_workspace(this.join.view);
                        }
                    };
                    let Some(index) = this.tab_index(placeholder) else {
                        if let Ok(session) = result {
                            this.discard_spawned_session(session, cx);
                        }
                        leave(this);
                        return;
                    };
                    match result {
                        Ok(session) => {
                            this.tabs.remove(index);
                            let j = Box::new(saved::Joined { extra: vec![(session, None)], ..*j });
                            this.show_joined(index, j, spawner, None, true, window, cx);
                        }
                        Err(e) => {
                            let toast = Toast::error("Couldn't start a shell").body(format!("{e:#}")).key("workspace.spawn");
                            toast::show_in(window, cx, toast);
                            leave(this);
                            this.remove_tab(index, window, cx);
                        }
                    }
                });
                // The window went away meanwhile: release the shell and leave
                // the pending workspace join.
                if delivered.is_err() {
                    if let Some(Ok(session)) = result
                        && !session.release_view()
                    {
                        cx.background_executor().spawn(async move { session.kill() }).detach();
                    }
                    if let Some(conn) = spawner_cleanup.connection() {
                        conn.leave_workspace(view_id);
                    }
                }
            })
            .detach();
            cx.notify();
            return;
        }
        if let Some(conn) = spawner.connection() {
            conn.leave_workspace(self.join.view);
        }
        let toast = Toast::info(format!("Nothing left to restore on {host}"))
            .body("Those tabs' shells ended meanwhile.")
            .key(format!("workspace.restore:{host}"));
        toast::show_in(window, cx, toast);
        self.remove_tab(index, window, cx);
    }

    // ---- creating and closing panes -----------------------------------------

    fn host_epoch(&self, key: &groups::HostKey) -> u64 {
        self.host_epochs.iter().find(|(k, _)| k == key).map_or(0, |(_, e)| *e)
    }

    fn bump_host_epoch(&mut self, key: &groups::HostKey) {
        match self.host_epochs.iter_mut().find(|(k, _)| k == key) {
            Some((_, e)) => *e = e.wrapping_add(1),
            None => self.host_epochs.push((key.clone(), 1)),
        }
    }

    /// Cols/rows a new floating pane will get, estimated from the remembered
    /// floating size and `view`'s cell size and padding, so the program starts
    /// close to its final size. `None` before the first layout.
    fn floating_term_size(&self, view: &Entity<TerminalView>, cx: &gpui::App) -> Option<TermSize> {
        let panes = &cx.global::<AppSettings>().client.panes;
        let area = self.panes_bounds.get().size;
        let v = view.read(cx);
        let cell = v.cell_size()?;
        if area.width <= px(0.) || area.height <= px(0.) {
            return None;
        }
        let pad = v.padding();
        let fw = (f32::from(area.width) * panes.floating_width - f32::from(pad.left + pad.right) - 2.0).max(0.0);
        let fh =
            (f32::from(area.height) * panes.floating_height - floating::HEADER_HEIGHT - f32::from(pad.top + pad.bottom) - 2.0).max(0.0);
        let cols = ((fw / f32::from(cell.width)).floor() as u16).max(20);
        let rows = ((fh / f32::from(cell.height)).floor() as u16).max(5);
        Some(TermSize::new(cols, rows))
    }

    /// Start a session in the background and put it at `placement`: on the
    /// active tab's host (the window's first host while it connects).
    fn spawn(&mut self, placement: Placement, window: &mut Window, cx: &mut Context<'_, Self>) {
        let host = self.active_tab().and_then(|t| t.host.clone());
        let host = match placement {
            Placement::NewTab => host.or_else(|| self.home.clone()),
            Placement::Split { .. } | Placement::Floating { .. } => host,
        };
        let Some(spawner) = host else {
            let toast =
                Toast::info("Still connecting").body("New tabs and panes can open once this tab is connected.").key("workspace.spawn");
            toast::show_in(window, cx, toast);
            return;
        };
        let spawn_epoch = self.host_epoch(&groups::HostKey::of(&spawner));
        // Same size and directory as the focused pane; for floating panes,
        // estimate cols/rows from the remembered floating dimensions so the
        // shell opens close to its target size right away.
        let (mut size, cwd) = match self.focused_view() {
            Some(v) => {
                let v = v.read(cx);
                let (cols, rows) = v.session().terminal.size();
                (TermSize::new(cols, rows), v.cwd().map(|p| p.to_string_lossy().into_owned()))
            }
            None => (TermSize::new(100, 30), None),
        };
        if matches!(placement, Placement::Floating { .. })
            && let Some(fs) = self.focused_view().and_then(|v| self.floating_term_size(v, cx))
        {
            size = fs;
        }
        let task = {
            let spawner = spawner.clone();
            cx.background_executor().spawn(async move { spawner.spawn(size, cwd) })
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(session) => this.insert_pane(session, placement, spawner, Some(spawn_epoch), window, cx),
                Err(e) => {
                    let toast = Toast::error("Couldn't start a shell").body(format!("{e:#}")).key("workspace.spawn");
                    toast::show_in(window, cx, toast);
                }
            });
        })
        .detach();
    }

    /// Whether a tab of this window is connecting to a host.
    pub fn is_connecting(&self) -> bool {
        self.tabs.iter().any(|t| t.connecting.is_some())
    }

    /// Show a question from ssh (a password, a host key) over this window,
    /// after the one already shown.
    pub fn ask_ssh(&mut self, pending: crate::askpass::PendingAsk, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.ssh_asks.push_back(pending);
        if self.ssh_ask.is_none() {
            self.next_ssh_ask(window, cx);
        }
    }

    fn next_ssh_ask(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        use std::sync::atomic::Ordering;
        let Some(pending) = std::iter::from_fn(|| self.ssh_asks.pop_front()).find(|p| !p.gone.load(Ordering::Acquire)) else {
            return;
        };
        self.close_palette(window, cx);
        self.close_recent(window, cx);
        let dialog = cx.new(|cx| crate::askpass::Askpass::embedded(&pending.question, window, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, ev: &crate::askpass::AskEvent, window, cx| {
            let crate::askpass::AskEvent::Done(answer) = ev;
            let Some(ask) = this.ssh_ask.take() else { return };
            let _ = ask.reply.send(answer.clone());
            this.ssh_ask_closed(ask, window, cx);
        });
        // ssh gave up asking (timed out, or the connect was cancelled).
        let gone = pending.gone.clone();
        let watch = cx.spawn_in(window, async move |this, cx| {
            while !gone.load(Ordering::Acquire) {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
            }
            let _ = this.update_in(cx, |this, window, cx| {
                if let Some(ask) = this.ssh_ask.take() {
                    this.ssh_ask_closed(ask, window, cx);
                }
            });
        });
        self.ssh_ask = Some(SshAsk { dialog, reply: pending.reply, _subscription: sub, _watch: watch });
        cx.notify();
    }

    fn ssh_ask_closed(&mut self, ask: SshAsk, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.dialog_leaves(ask.dialog.into(), "ssh-ask-overlay", cx);
        if self.ssh_asks.is_empty() {
            self.focus_active(window, cx);
        } else {
            self.next_ssh_ask(window, cx);
        }
        cx.notify();
    }

    /// Whether any pane in this window currently shows daemon session `sid`.
    pub fn has_daemon_session(&self, sid: u64, cx: &gpui::App) -> bool {
        self.tabs.iter().any(|t| t.panes.iter().any(|p| p.view.read(cx).session().daemon_id() == Some(sid)))
    }

    /// Open a tab, split, or floating pane requested by `goatty run` over the
    /// local app socket, sending the created daemon session id back on `reply`.
    pub fn run_from_cli(
        &mut self,
        req: crate::links::PaneLaunch,
        reply: std::sync::mpsc::SyncSender<Result<Option<u64>, String>>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        use crate::links::PanePlacement;
        // Prefer the tab/pane matching `GOATTY_SESSION_ID`, else the active tab.
        let source = req.source_session.and_then(|sid| {
            self.tabs
                .iter()
                .enumerate()
                .find_map(|(ti, t)| t.panes.iter().find(|p| p.view.read(cx).session().daemon_id() == Some(sid)).map(|p| (ti, p.id)))
        });
        let tab_ix = source.map(|(ti, _)| ti).or_else(|| (!self.tabs.is_empty()).then_some(self.active));
        let tab = tab_ix.and_then(|i| self.tabs.get(i));
        let host = tab.and_then(|t| t.host.clone());
        let spawner = match req.placement {
            PanePlacement::Tab => host.or_else(|| self.home.clone()),
            _ => host,
        };
        let Some(spawner) = spawner else {
            let _ = reply.send(Err("the active goatty tab is still connecting".into()));
            return;
        };
        if !req.argv.is_empty()
            && let Spawner::Plain { host, .. } = &spawner
        {
            let _ = reply.send(Err(format!("can't run a command directly on plain SSH ({host}); install goattyd on that host")));
            return;
        }
        let min = self.min_pane_size(cx);
        let (placement, return_focus, ref_pane) = match (req.placement, tab) {
            (PanePlacement::Tab, _) => (Placement::NewTab, None, source.and_then(|(ti, pid)| self.tabs[ti].pane(pid))),
            (PanePlacement::Floating, Some(t)) => {
                if t.connecting.is_some() {
                    let _ = reply.send(Err("the target tab is still connecting".into()));
                    return;
                }
                let rf = Some(source.map(|(_, pid)| pid).unwrap_or(t.focused));
                (Placement::Floating { tab: t.id }, rf, source.and_then(|(ti, pid)| self.tabs[ti].pane(pid)))
            }
            (dir_choice, Some(t)) => {
                let dir = match dir_choice {
                    PanePlacement::SplitRight => Direction::Right,
                    PanePlacement::SplitDown => Direction::Down,
                    PanePlacement::SplitLeft => Direction::Left,
                    PanePlacement::SplitUp => Direction::Up,
                    _ => Direction::Right,
                };
                let split_of = source.map(|(_, pid)| pid).filter(|pid| t.tree.contains(*pid)).unwrap_or_else(|| t.tiled_focused());
                let pl = if t.connecting.is_none() && !t.tree.can_split(split_of, dir, min) {
                    Placement::NewTab
                } else {
                    Placement::Split { tab: t.id, of: split_of, dir }
                };
                (pl, Some(split_of), t.pane(split_of))
            }
            (_, None) => (Placement::NewTab, None, None),
        };
        let spawn_epoch = self.host_epoch(&groups::HostKey::of(&spawner));
        let ref_view = ref_pane.map(|p| &p.view).or_else(|| self.focused_view());
        let (mut size, fallback_cwd) = match ref_view {
            Some(v) => {
                let v = v.read(cx);
                let (cols, rows) = v.session().terminal.size();
                (TermSize::new(cols, rows), v.cwd().map(|p| p.to_string_lossy().into_owned()))
            }
            None => (TermSize::new(100, 30), None),
        };
        if matches!(placement, Placement::Floating { .. })
            && let Some(fs) = ref_view.and_then(|v| self.floating_term_size(v, cx))
        {
            size = fs;
        }
        let cwd = req.cwd.or(fallback_cwd);
        let argv = req.argv;
        let label = req.title.clone().or_else(|| argv.first().cloned());
        let tab_title = req.title;
        let keep_open = req.keep_open;
        let focus = !req.no_focus;
        let task = {
            let spawner = spawner.clone();
            cx.background_executor()
                .spawn(async move { if argv.is_empty() { spawner.spawn(size, cwd) } else { spawner.spawn_command(size, argv, cwd) } })
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(session) => {
                    let sid = session.daemon_id();
                    let inserted = this.insert_pane_opts(
                        session,
                        placement,
                        spawner,
                        Some(spawn_epoch),
                        InsertPaneOpts {
                            return_focus,
                            launched: label.map(|l| (l, std::time::Instant::now())),
                            tab_title,
                            keep_open,
                            focus,
                        },
                        window,
                        cx,
                    );
                    if inserted {
                        let _ = reply.send(Ok(sid));
                    } else {
                        let _ = reply.send(Err("the target tab or host was closed while starting the pane".into()));
                    }
                }
                Err(e) => {
                    let _ = reply.send(Err(format!("{e:#}")));
                }
            });
        })
        .detach();
    }

    /// Launch a program directly in a split pane, floating pane or new tab on
    /// the active tab's host, in the focused pane's working directory (#241, #242).
    pub fn open_command(&mut self, spec: LaunchCommand, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        let Some(spawner) = tab.host.clone() else {
            let toast = Toast::info("Still connecting")
                .body("Commands can open in a split, floating pane or tab once this tab is connected.")
                .key("workspace.command");
            toast::show_in(window, cx, toast);
            return;
        };
        if let Some(origin) = &spec.origin
            && !spawner.host_link().same(origin)
        {
            let copy = spec.fallback_line;
            let toast = Toast::info(format!("That command belongs to {}", origin.label()))
                .body(format!("Switch to a tab on {}, or copy the command to run it here.", origin.label()))
                .action("Copy the command", move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone())))
                .key("workspace.command");
            toast::show_in(window, cx, toast);
            return;
        }
        if let Spawner::Plain { host, .. } = &spawner {
            let copy = spec.fallback_line;
            let toast = Toast::info(format!("Can't launch programs directly on plain SSH ({host})"))
                .body("Install goattyd on that host to open programs in splits or tabs, or copy the command.")
                .action("Copy the command", move |_, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(copy.clone())))
                .key("workspace.command");
            toast::show_in(window, cx, toast);
            return;
        }
        let tab_id = tab.id;
        let focused_id = tab.focused;
        let split_of = tab.tiled_focused();
        let min = self.min_pane_size(cx);
        let return_focus = Some(focused_id);
        let placement = match spec.open_in {
            goatty_config::CommandOpenIn::Tab | goatty_config::CommandOpenIn::Current => Placement::NewTab,
            goatty_config::CommandOpenIn::Floating => Placement::Floating { tab: tab_id },
            dir_choice => {
                let dir = match dir_choice {
                    goatty_config::CommandOpenIn::SplitRight => Direction::Right,
                    goatty_config::CommandOpenIn::SplitDown => Direction::Down,
                    goatty_config::CommandOpenIn::SplitLeft => Direction::Left,
                    goatty_config::CommandOpenIn::SplitUp => Direction::Up,
                    _ => Direction::Right,
                };
                if tab.connecting.is_none() && !tab.tree.can_split(split_of, dir, min) {
                    let toast =
                        Toast::info("Opened in a new tab").body("Not enough room for another split pane here.").key("workspace.command");
                    toast::show_in(window, cx, toast);
                    Placement::NewTab
                } else {
                    Placement::Split { tab: tab_id, of: split_of, dir }
                }
            }
        };
        let spawn_epoch = self.host_epoch(&groups::HostKey::of(&spawner));
        let (mut size, cwd) = match self.focused_view() {
            Some(v) => {
                let v = v.read(cx);
                let (cols, rows) = v.session().terminal.size();
                (TermSize::new(cols, rows), v.cwd().map(|p| p.to_string_lossy().into_owned()))
            }
            None => (TermSize::new(100, 30), None),
        };
        if matches!(placement, Placement::Floating { .. })
            && let Some(fs) = self.focused_view().and_then(|v| self.floating_term_size(v, cx))
        {
            size = fs;
        }
        let label = spec.label;
        let needs_home = spec.needs_home;
        let build_argv = spec.build_argv;
        let task = {
            let spawner = spawner.clone();
            cx.background_executor().spawn(async move {
                let home = if needs_home { spawner.resolve_home() } else { None };
                let argv = build_argv(home.as_deref()).map_err(anyhow::Error::msg)?;
                spawner.spawn_command(size, argv, cwd)
            })
        };
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok(session) => this.insert_pane_launched(
                    session,
                    placement,
                    spawner,
                    Some(spawn_epoch),
                    return_focus,
                    Some((label, std::time::Instant::now())),
                    window,
                    cx,
                ),
                Err(e) => {
                    let toast = Toast::error(format!("Couldn't start {label}")).body(format!("{e:#}")).key("workspace.command");
                    toast::show_in(window, cx, toast);
                }
            });
        })
        .detach();
    }

    fn make_pane(
        &mut self,
        session: Arc<Session>,
        plain_ssh_host: Option<String>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> Pane {
        let id = self.next_id();
        // The pane takes over the session's view claim (another window of
        // this goatty may show it too: the last one to let go detaches it).
        let view = cx.new(|cx| {
            let mut view = TerminalView::new(session, window, cx);
            view.set_plain_ssh_host(plain_ssh_host);
            view
        });
        let events =
            cx.subscribe_in(&view, window, move |this, _, ev: &TerminalEvent, window, cx| this.on_terminal_event(id, ev, window, cx));
        let focus = view.focus_handle(cx);
        // Focus inside counts too: the output viewer covers the pane.
        let focused = cx.on_focus_in(&focus, window, move |this, window, cx| this.pane_focused(id, window, cx));
        Pane { id, view, seen: 0, return_focus: None, launched: None, keep_open: false, _subscriptions: [events, focused] }
    }

    /// Clean up a newly spawned `session` whose target host group or tab was
    /// detached or closed while the spawn was in flight.
    fn discard_spawned_session(&self, session: Arc<Session>, cx: &mut Context<'_, Self>) {
        toast::show(
            cx,
            Toast::info("New session not opened").body("The tab or host it was started for was closed or detached.").key("workspace.spawn"),
        );
        if !session.release_view() {
            cx.background_executor().spawn(async move { session.kill() }).detach();
        }
    }

    /// Put `session` (from `spawner`) at `placement`.
    fn insert_pane(
        &mut self,
        session: Arc<Session>,
        placement: Placement,
        spawner: Spawner,
        spawn_epoch: Option<u64>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.insert_pane_launched(session, placement, spawner, spawn_epoch, None, None, window, cx);
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_pane_launched(
        &mut self,
        session: Arc<Session>,
        placement: Placement,
        spawner: Spawner,
        spawn_epoch: Option<u64>,
        return_focus: Option<PaneId>,
        launched: Option<(String, std::time::Instant)>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        self.insert_pane_opts(
            session,
            placement,
            spawner,
            spawn_epoch,
            InsertPaneOpts { return_focus, launched, tab_title: None, keep_open: false, focus: true },
            window,
            cx,
        );
    }

    #[allow(clippy::too_many_arguments)]
    fn insert_pane_opts(
        &mut self,
        session: Arc<Session>,
        placement: Placement,
        spawner: Spawner,
        spawn_epoch: Option<u64>,
        opts: InsertPaneOpts,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) -> bool {
        let host_key = groups::HostKey::of(&spawner);
        if spawn_epoch.is_some_and(|e| self.host_epoch(&host_key) != e) {
            self.discard_spawned_session(session, cx);
            return false;
        }
        let min = self.min_pane_size(cx);

        // A split whose source tab still exists but no longer has room (or
        // whose target pane was removed from that tab's split) opens a tab; a
        // split or floating pane whose source tab was closed or detached is
        // discarded so it cannot reopen a departed tab or host group.
        enum Target {
            Split(usize, PaneId, Direction),
            Floating(usize),
            NewTab,
        }
        let target = match placement {
            Placement::Split { tab, of, dir } => {
                let Some(tab_ix) = self.tab_index(tab) else {
                    self.discard_spawned_session(session, cx);
                    return false;
                };
                let found = self.tabs[tab_ix].tree.contains(of).then_some(tab_ix);
                let fits = found.filter(|&i| self.tabs[i].tree.can_split(of, dir, min));
                if found.is_some() && fits.is_none() {
                    let toast = Toast::info("Opened in a new tab").body("There was no longer room for another pane there.");
                    toast::show_in(window, cx, toast.key("pane.split"));
                }
                match fits {
                    Some(i) => Target::Split(i, of, dir),
                    None => Target::NewTab,
                }
            }
            Placement::Floating { tab } => {
                let Some(tab_ix) = self.tab_index(tab) else {
                    self.discard_spawned_session(session, cx);
                    return false;
                };
                Target::Floating(tab_ix)
            }
            Placement::NewTab => Target::NewTab,
        };
        let mut pane = self.make_pane(session, spawner.plain_host().map(str::to_owned), window, cx);
        pane.return_focus = opts.return_focus;
        pane.launched = opts.launched;
        pane.keep_open = opts.keep_open;
        let id = pane.id;
        let index = match target {
            Target::Split(i, of, dir) => {
                let tab = &mut self.tabs[i];
                tab.tree.split(of, id, dir);
                tab.panes.push(pane);
                if opts.focus {
                    tab.focused = id;
                    tab.last_tiled_focused = Some(id);
                }
                tab.zoomed = false;
                i
            }
            Target::Floating(i) => {
                let (w, h) = {
                    let p = &cx.global::<AppSettings>().client.panes;
                    (p.floating_width, p.floating_height)
                };
                let area = self.panes_area_f32();
                let min_px = self.min_floating_px(cx);
                let tab = &mut self.tabs[i];
                let existing: Vec<Rect> = tab.floating.iter().filter(|f| !f.hidden).map(|f| f.rect).collect();
                let rect = floating::clamp_rect(floating::cascaded_rect(w, h, &existing), area, min_px);
                if opts.focus && !tab.is_floating(tab.focused) && tab.tree.contains(tab.focused) {
                    tab.last_tiled_focused = Some(tab.focused);
                }
                tab.panes.push(pane);
                tab.floating.push(FloatingSlot { id, rect, restore: None, hidden: false, hidden_by_toggle: false });
                if opts.focus {
                    tab.focused = id;
                }
                self.size_claimed = None;
                i
            }
            Target::NewTab => {
                let tab_id = saved::new_id();
                let tab = Tab {
                    id: tab_id,
                    tree: Node::Leaf(id),
                    panes: vec![pane],
                    floating: Vec::new(),
                    last_tiled_focused: Some(id),
                    focused: id,
                    zoomed: false,
                    name: opts.tab_title,
                    host: Some(spawner),
                    connecting: None,
                    activity: None,
                };
                // New tabs open after the current one, like browsers.
                let at = if self.tabs.is_empty() { 0 } else { self.active + 1 };
                self.tabs.insert(at, tab);
                at
            }
        };
        if opts.focus {
            self.activate(index, window, cx);
        } else {
            self.save_layout(cx);
            cx.notify();
        }
        true
    }

    /// Take pane `id` out (its shell ended or is being ended). The tab goes
    /// with its last pane, the window with its last tab.
    fn remove_pane(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((index, _)) = self.find_pane(id) else { return };
        // The tab's menus would act on a changed tree: a pane's items on
        // whatever pane has focus next, a divider's on a shifted split.
        let tab_id = self.tabs[index].id;
        self.close_menu_of_tab(tab_id, window, cx);
        if self.floating_drag.as_ref().is_some_and(|d| d.pane == id) {
            self.floating_drag = None;
        }
        let is_floating = self.tabs[index].is_floating(id);
        let return_focus = self.tabs[index].pane(id).and_then(|p| p.return_focus);
        if is_floating {
            let tab = &mut self.tabs[index];
            tab.floating.retain(|f| f.id != id);
            tab.panes.retain(|p| p.id != id);
            self.forget_notices(id, cx);
            if self.paste.as_ref().is_some_and(|(_, pane, _)| *pane == id) {
                self.paste = None;
            }
            if self.close.as_ref().is_some_and(|(_, target, _)| *target == CloseTarget::Pane(id)) {
                self.close = None;
            }
            let tab = &mut self.tabs[index];
            if tab.focused == id {
                tab.focused = return_focus
                    .filter(|&rf| tab.pane(rf).is_some() && tab.shows(rf))
                    .or_else(|| tab.top_visible_floating())
                    .unwrap_or_else(|| tab.tiled_focused());
            }
            if index == self.active {
                self.focus_active(window, cx);
                self.update_window_title(window, cx);
            }
            self.save_layout(cx);
            cx.notify();
            return;
        }
        if self.tabs[index].tree == Node::Leaf(id) {
            if let Some(promoted) = self.tabs[index].floating.pop() {
                let tab = &mut self.tabs[index];
                tab.tree = Node::Leaf(promoted.id);
                tab.panes.retain(|p| p.id != id);
                tab.last_tiled_focused = Some(promoted.id);
                tab.zoomed = false;
                if tab.focused == id {
                    tab.focused = promoted.id;
                }
                self.forget_notices(id, cx);
                if self.paste.as_ref().is_some_and(|(_, pane, _)| *pane == id) {
                    self.paste = None;
                }
                if self.close.as_ref().is_some_and(|(_, target, _)| *target == CloseTarget::Pane(id)) {
                    self.close = None;
                }
                if index == self.active {
                    self.focus_active(window, cx);
                    self.update_window_title(window, cx);
                }
                self.save_layout(cx);
                cx.notify();
                return;
            }
            self.remove_tab(index, window, cx);
            return;
        }
        let tab = &mut self.tabs[index];
        let order = tab.tree.leaves();
        let pos = order.iter().position(|&p| p == id).unwrap_or(0);
        tab.tree.remove(id);
        tab.panes.retain(|p| p.id != id);
        self.forget_notices(id, cx);
        let tab = &mut self.tabs[index];
        if self.paste.as_ref().is_some_and(|(_, pane, _)| *pane == id) {
            self.paste = None;
        }
        if self.close.as_ref().is_some_and(|(_, target, _)| *target == CloseTarget::Pane(id)) {
            self.close = None;
        }
        let left = tab.tree.leaves();
        let next_tiled = return_focus.filter(|rf| left.contains(rf)).unwrap_or_else(|| left[pos.saturating_sub(1).min(left.len() - 1)]);
        if tab.last_tiled_focused == Some(id) {
            tab.last_tiled_focused = Some(next_tiled);
        }
        if tab.focused == id {
            tab.focused = next_tiled;
            tab.zoomed = false;
        }
        if index == self.active {
            self.focus_active(window, cx);
            self.update_window_title(window, cx);
        }
        self.save_layout(cx);
        cx.notify();
    }

    /// Remove the tab at `index` and clean up overlays/notices for it,
    /// adjusting `self.active` without activating or saving the layout yet.
    fn take_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) -> Tab {
        if let Some(id) = self.tabs.get(index).map(|t| t.id) {
            self.close_menu_of_tab(id, window, cx);
        }
        let tab = self.tabs.remove(index);
        self.restoring.retain(|(id, _)| *id != tab.id);
        self.replacing.retain(|(id, _)| *id != tab.id);
        let key = self.host_key(&tab);
        if !self.tabs.iter().any(|t| self.host_key(t) == key) {
            self.bump_host_epoch(&key);
        }
        for pane in &tab.panes {
            self.forget_notices(pane.id, cx);
        }
        if self.rename.as_ref().is_some_and(|(_, t, _)| *t == tab.id) {
            self.rename = None;
        }
        if self.floating_drag.as_ref().is_some_and(|d| d.tab == tab.id) {
            self.floating_drag = None;
        }
        if self.paste.as_ref().is_some_and(|(_, pane, _)| tab.pane(*pane).is_some()) {
            self.paste = None;
        }
        if self.close.as_ref().is_some_and(|(_, target, _)| match target {
            CloseTarget::Tab(t) => *t == tab.id,
            CloseTarget::Pane(p) => tab.pane(*p).is_some(),
            // The others still get closed; this one is gone already.
            CloseTarget::Tabs(_) => false,
        }) {
            self.close = None;
        }
        if index < self.active || self.active >= self.tabs.len() {
            self.active = self.active.saturating_sub(1);
        }
        tab
    }

    fn finish_removing_tabs(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.home.as_ref().is_some_and(|h| !self.tabs.iter().any(|t| t.host.as_ref().is_some_and(|th| th.same_host(h)))) {
            self.home = self.tabs.get(self.active).or_else(|| self.tabs.first()).and_then(|t| t.host.clone());
        }
        // A host whose workspace lost its last tab here: the workspace ends
        // (unless it's the host's only one) and the window shows nothing more
        // on that host; its other workspaces stay parked and recorded in Store.
        // When that leaves the window without tabs, the most recently active
        // other workspace takes over (across hosts), else the window closes.
        // (One still attaching its tabs isn't empty.)
        let emptied: Vec<usize> = (0..self.shown.len())
            .filter(|&i| self.shown[i].attaching.is_empty() && !self.tabs.iter().any(|t| sync::on_conn(t, &self.shown[i].conn)))
            .collect();
        let mut left = Vec::new();
        let mut ended_uid = None;
        for &i in emptied.iter().rev() {
            self.save_shown_now(i, cx);
            let sh = self.shown.remove(i);
            let list: Vec<goatty_proto::WorkspaceInfo> = sh.list.iter().filter(|w| w.id != sh.id).cloned().collect();
            self.ingest_host_list(&sh.conn, sh.seq, &list, cx);
            if let Some(saved) = reopen::SavedHost::of(sh.conn.endpoint()) {
                cx.default_global::<store::Store>().remove_host(sh.uid, &saved);
            }
            ended_uid = Some(sh.uid);
            sh.conn.leave_workspace(self.join.view);
            left.push(sh.conn);
        }
        if !left.is_empty() {
            self.publish_peers(cx);
        }
        if self.tabs.is_empty()
            && let Some(uid) = ended_uid
        {
            match self.next_workspace_uid(Some(uid), cx) {
                Some(next) => self.switch_workspace_uid(next, window, cx),
                None => {
                    for conn in &left {
                        self.release_parked_of(conn, cx);
                    }
                }
            }
        }
        if self.tabs.is_empty() {
            log::info!("last session ended");
            self.forget_window(cx);
            if cx.try_global::<crate::hosts::LastWorkspace>().is_some_and(|w| w.0 == window.window_handle()) {
                crate::settings_window::set_host_link(cx, None);
            }
            // The last window closing quits the app (see `app::run`).
            window.remove_window();
            return;
        }
        self.activate(self.active, window, cx);
    }

    fn remove_tab(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        if index >= self.tabs.len() {
            return;
        }
        let return_focus = if index == self.active {
            let tab = &self.tabs[index];
            tab.pane(tab.focused).and_then(|p| p.return_focus)
        } else {
            None
        };
        self.take_tab(index, window, cx);
        if let Some(origin) = return_focus
            && let Some((origin_tab, _)) = self.find_pane(origin)
        {
            self.active = origin_tab;
            self.tabs[origin_tab].focused = origin;
        }
        self.finish_removing_tabs(window, cx);
    }

    fn remove_tabs(&mut self, ids: &[u64], window: &mut Window, cx: &mut Context<'_, Self>) {
        let mut removed = false;
        for &id in ids {
            if let Some(index) = self.tab_index(id) {
                self.take_tab(index, window, cx);
                removed = true;
            }
        }
        if removed {
            self.finish_removing_tabs(window, cx);
        }
    }

    /// End the shells of `panes` (off the UI thread: the daemon answers).
    fn kill_sessions(&self, panes: Vec<Arc<Session>>, cx: &mut Context<'_, Self>) -> gpui::Task<()> {
        cx.background_executor().spawn(async move {
            for s in panes {
                s.kill();
            }
        })
    }

    /// Close pane `id`, asking first when a program runs in it.
    fn close_pane_by_id(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((_, pane)) = self.find_pane(id) else { return };
        let busy = busy_programs(std::iter::once(pane), cx);
        self.close_running(CloseTarget::Pane(id), Closing::Pane, busy, window, cx);
    }

    /// Close the tab at `index`, asking first when a program runs in it.
    fn close_tab_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.tabs.get(index) else { return };
        let (id, panes) = (tab.id, tab.panes.len());
        let busy = busy_programs(tab.panes.iter(), cx);
        self.close_running(CloseTarget::Tab(id), Closing::Tab { panes }, busy, window, cx);
    }

    /// Close the tabs `ids` (by id), asking once first when programs run
    /// in them.
    fn close_tabs(&mut self, ids: Vec<u64>, window: &mut Window, cx: &mut Context<'_, Self>) {
        match ids[..] {
            [] => {}
            [id] => {
                if let Some(index) = self.tab_index(id) {
                    self.close_tab_at(index, window, cx);
                }
            }
            _ => {
                let panes = self.tabs.iter().filter(|t| ids.contains(&t.id)).flat_map(|t| t.panes.iter());
                let busy = busy_programs(panes, cx);
                let closing = Closing::Tabs { tabs: ids.len() };
                self.close_running(CloseTarget::Tabs(ids), closing, busy, window, cx);
            }
        }
    }

    /// Close `target`, whose busy panes run `busy`, as `panes.close_running`
    /// says: ask, detach or close. Idle shells just close. Detaching what
    /// can't be detached (a local shell) asks instead of ending it.
    fn close_running(&mut self, target: CloseTarget, closing: Closing, busy: Vec<String>, window: &mut Window, cx: &mut Context<'_, Self>) {
        if busy.is_empty() {
            return self.force_close(target, window, cx);
        }
        match cx.global::<AppSettings>().client.panes.close_running {
            CloseRunning::Close => self.force_close(target, window, cx),
            CloseRunning::Detach if self.can_detach_target(&target, cx) => self.detach_target(target, window, cx),
            CloseRunning::Ask | CloseRunning::Detach => self.confirm_close(target, closing, busy, window, cx),
        }
    }

    /// End the shells of `target` and take it out.
    fn force_close(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<'_, Self>) {
        let session_of = |p: &Pane| p.view.read(cx).session().clone();
        let (sessions, last): (Vec<_>, bool) = match &target {
            CloseTarget::Pane(id) => {
                let Some((index, pane)) = self.find_pane(*id) else { return };
                (vec![session_of(pane)], self.tabs.len() == 1 && self.tabs[index].panes.len() == 1)
            }
            CloseTarget::Tab(id) => {
                let Some(index) = self.tab_index(*id) else { return };
                (self.tabs[index].panes.iter().map(session_of).collect(), self.tabs.len() == 1)
            }
            CloseTarget::Tabs(ids) => {
                let closing = self.tabs.iter().filter(|t| ids.contains(&t.id));
                (closing.flat_map(|t| t.panes.iter()).map(session_of).collect(), self.tabs.iter().all(|t| ids.contains(&t.id)))
            }
        };
        let kill = self.kill_sessions(sessions, cx);
        // Closing the window's last tab may quit the app: the kills' replies
        // come first, so goattyd heard everything.
        let last = last && self.next_workspace_uid(self.current_uid(), cx).is_none();
        if !last {
            kill.detach();
            self.remove_target(target, window, cx);
            return;
        }
        cx.spawn_in(window, async move |this, cx| {
            kill.await;
            let _ = this.update_in(cx, |this, window, cx| this.remove_target(target, window, cx));
        })
        .detach();
    }

    fn remove_target(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<'_, Self>) {
        match target {
            CloseTarget::Pane(id) => self.remove_pane(id, window, cx),
            CloseTarget::Tab(id) => {
                if let Some(index) = self.tab_index(id) {
                    self.remove_tab(index, window, cx);
                }
            }
            CloseTarget::Tabs(ids) => self.remove_tabs(&ids, window, cx),
        }
    }

    // ---- detaching panes, tabs and hosts ------------------------------------

    /// Why pane `id` cannot be detached, or `None` when it can.
    fn cannot_detach_pane(&self, id: PaneId, cx: &gpui::App) -> Option<&'static str> {
        let (_, pane) = self.find_pane(id)?;
        (!pane.view.read(cx).session().can_detach()).then_some("No goattyd (--local)")
    }

    /// Why the tab at `index` cannot be detached, or `None` when it can.
    fn cannot_detach_tab(&self, index: usize, cx: &gpui::App) -> Option<&'static str> {
        let tab = self.tabs.get(index)?;
        if tab.connecting.is_some() {
            return Some("Still connecting");
        }
        if tab.panes.iter().any(|p| p.view.read(cx).session().can_detach()) { None } else { Some("No goattyd (--local)") }
    }

    /// Why none of the tabs in `ids` can be detached, or `None` when at least
    /// one can.
    fn cannot_detach_tabs(&self, ids: &[u64], cx: &gpui::App) -> Option<&'static str> {
        let mut any_connecting = false;
        for (i, t) in self.tabs.iter().enumerate().filter(|(_, t)| ids.contains(&t.id)) {
            self.cannot_detach_tab(i, cx)?;
            any_connecting |= t.connecting.is_some();
        }
        if any_connecting { Some("Still connecting") } else { Some("No goattyd (--local)") }
    }

    fn tab_all_panes_detachable(&self, index: usize, cx: &gpui::App) -> bool {
        let Some(tab) = self.tabs.get(index) else { return false };
        tab.connecting.is_none() && !tab.panes.is_empty() && tab.panes.iter().all(|p| p.view.read(cx).session().can_detach())
    }

    fn can_detach_target(&self, target: &CloseTarget, cx: &gpui::App) -> bool {
        match target {
            CloseTarget::Pane(id) => self.cannot_detach_pane(*id, cx).is_none(),
            CloseTarget::Tab(id) => self.tab_index(*id).is_some_and(|i| self.tab_all_panes_detachable(i, cx)),
            CloseTarget::Tabs(ids) => {
                !ids.is_empty() && ids.iter().all(|id| self.tab_index(*id).is_some_and(|i| self.tab_all_panes_detachable(i, cx)))
            }
        }
    }

    /// Let go of the sessions of `leaving_panes` (detached from this window;
    /// another pane of this goatty may still show one).
    fn detach_panes_by_id(&self, leaving_panes: &[PaneId], cx: &gpui::App) {
        for p in self.tabs.iter().flat_map(|t| t.panes.iter()).filter(|p| leaving_panes.contains(&p.id)) {
            p.view.read(cx).session().release_view();
        }
    }

    /// Detach pane `id` without ending its shell: out of a split, it
    /// becomes a detached tab of its workspace.
    fn detach_pane_by_id(&mut self, id: PaneId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((index, pane)) = self.find_pane(id) else { return };
        if !pane.view.read(cx).session().can_detach() {
            let toast = Toast::info("Can't detach a local shell")
                .body("This shell isn't running in goattyd (--local), so it can't keep running without the window.")
                .key("workspace.detach");
            toast::show_in(window, cx, toast);
            return;
        }
        if self.tabs[index].panes.len() == 1 && self.tabs[index].tree == Node::Leaf(id) {
            let tab = self.tabs[index].id;
            self.detach_tabs(vec![tab], window, cx);
            return;
        }
        let label = pane_label(pane.view.read(cx));
        let session = pane.view.read(cx).session().daemon_id();
        let conn = self.tabs[index].host.as_ref().and_then(Spawner::connection).cloned();
        let (Some(session), Some(conn)) = (session, conn) else { return };
        let Some(i) = self.shown_index(&conn) else { return };
        let plain = match &self.tabs[index].host {
            Some(Spawner::Plain { host, .. }) => Some(host.clone()),
            _ => None,
        };
        let tab = SavedTab {
            id: saved::new_id(),
            name: None,
            tree: Node::Leaf(session),
            floating: Vec::new(),
            plain,
            detached_at: Some(saved::now_ms()),
        };
        let undo = vec![Undo::Tabs { conn: conn.clone(), workspace: self.shown[i].id, ids: vec![tab.id] }];
        self.shown[i].detached.push(tab);
        self.note_detached(&undo);
        self.detach_panes_by_id(&[id], cx);
        self.remove_pane(id, window, cx);
        let toast = Toast::info(format!("Detached {label}")).body("Its session keeps running in the background.").key("workspace.detach");
        toast::show_in(window, cx, with_undo(toast, undo));
    }

    /// Undo a detach: the tabs come back from their workspace's detached
    /// tabs, or the window shows the host's workspace again.
    pub(super) fn undo_detach(&mut self, detached: Detached, window: &mut Window, cx: &mut Context<'_, Self>) {
        for undo in detached {
            let (conn, workspace, ids) = match undo {
                Undo::Tabs { conn, workspace, ids } => (conn, workspace, Some(ids)),
                Undo::Host { conn, workspace } => (conn, workspace, None),
            };
            match (self.shown_index(&conn), ids) {
                (Some(i), Some(ids)) if self.shown[i].id == workspace => self.undetach_tabs(i, Some(ids), window, cx),
                (_, ids) => {
                    let mode = if ids.is_some() { AttachMode::Undetach(workspace) } else { AttachMode::Join(Some(workspace)) };
                    let plan = ConnectPlan {
                        endpoint: conn.endpoint().clone(),
                        mode,
                        initial_links: Vec::new(),
                        plain: false,
                        conn: Some(conn),
                        join: None,
                        active_tab: None,
                        run: None,
                    };
                    self.open_connect_tab(plan, window, cx);
                }
            }
        }
    }

    /// Detach the tab at `index` without ending its shells.
    fn detach_tab_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.tabs.get(index) else { return };
        if tab.connecting.is_some() {
            let toast = Toast::info("Still connecting").body("This tab doesn't have a session to detach from yet.").key("workspace.detach");
            toast::show_in(window, cx, toast);
            return;
        }
        self.detach_tabs(vec![tab.id], window, cx);
    }

    /// Detach the tabs `ids` (by id) without ending their shells. Some of a
    /// host's tabs become detached tabs of its workspace (every window that
    /// shows it loses them); all of them: the window stops showing that
    /// workspace, which stays as it is on the host.
    fn detach_tabs(&mut self, ids: Vec<u64>, window: &mut Window, cx: &mut Context<'_, Self>) {
        if ids.is_empty() {
            return;
        }
        let mut detachable_ids = Vec::new();
        let mut pane_ids = Vec::new();
        let mut single_label = None;
        let mut any_connecting = false;
        for t in self.tabs.iter().filter(|t| ids.contains(&t.id)) {
            if t.connecting.is_some() {
                any_connecting = true;
                continue;
            }
            let tab_panes: Vec<PaneId> = t.panes.iter().filter(|p| p.view.read(cx).session().can_detach()).map(|p| p.id).collect();
            if !tab_panes.is_empty() && t.host.as_ref().and_then(Spawner::connection).is_some() {
                if detachable_ids.is_empty() {
                    single_label = Some(self.tab_label(t, cx));
                }
                detachable_ids.push(t.id);
                pane_ids.extend(tab_panes);
            }
        }
        if detachable_ids.is_empty() {
            let toast = if any_connecting {
                Toast::info("Still connecting").body("This tab doesn't have a session to detach from yet.")
            } else {
                Toast::info("Can't detach a local shell")
                    .body("This shell isn't running in goattyd (--local), so it can't keep running without the window.")
            };
            toast::show_in(window, cx, toast.key("workspace.detach"));
            return;
        }
        let mut undo: Detached = Vec::new();
        let mut deferred_tabs: std::collections::HashSet<u64> = std::collections::HashSet::new();
        let at = saved::now_ms();
        let conns: Vec<Arc<goatty_client::Connection>> = self.shown.iter().map(|s| s.conn.clone()).collect();
        for conn in conns.into_iter().rev() {
            let Some(i) = self.shown_index(&conn) else { continue };
            let leaving: Vec<u64> =
                self.tabs.iter().filter(|t| detachable_ids.contains(&t.id) && sync::on_conn(t, &conn)).map(|t| t.id).collect();
            if leaving.is_empty() {
                continue;
            }
            let all = self.tabs.iter().filter(|t| sync::on_conn(t, &conn)).all(|t| detachable_ids.contains(&t.id));
            if all {
                // Keep the workspace until any unsaved edit or pending rebase
                // finishes saving; on conflict it merges and retries, and on
                // failure the edits remain in this window.
                if self.shown_needs_save(i, cx) {
                    deferred_tabs.extend(&leaving);
                    self.save_then_detach(i, window, cx);
                    continue;
                }
                let sh = self.shown.remove(i);
                sh.conn.leave_workspace(self.join.view);
                undo.push(Undo::Host { conn: conn.clone(), workspace: sh.id });
                self.release_parked_of(&conn, cx);
            } else {
                let tabs: Vec<SavedTab> = self
                    .tabs
                    .iter()
                    .filter(|t| leaving.contains(&t.id))
                    .filter_map(|t| saved_tab(t, cx))
                    .map(|t| SavedTab { detached_at: Some(at), ..t })
                    .collect();
                undo.push(Undo::Tabs { conn: conn.clone(), workspace: self.shown[i].id, ids: tabs.iter().map(|t| t.id).collect() });
                self.shown[i].detached.extend(tabs);
            }
        }
        if !deferred_tabs.is_empty() {
            detachable_ids.retain(|id| !deferred_tabs.contains(id));
            pane_ids.clear();
            single_label = None;
            for t in self.tabs.iter().filter(|t| detachable_ids.contains(&t.id)) {
                if single_label.is_none() {
                    single_label = Some(self.tab_label(t, cx));
                }
                pane_ids.extend(t.panes.iter().filter(|p| p.view.read(cx).session().can_detach()).map(|p| p.id));
            }
        }
        if detachable_ids.is_empty() {
            return;
        }
        let n_tabs = detachable_ids.len();
        let n_sessions = pane_ids.len();
        self.note_detached(&undo);
        self.detach_panes_by_id(&pane_ids, cx);
        self.remove_tabs(&detachable_ids, window, cx);
        self.save_layout(cx);
        if !self.tabs.is_empty() {
            let title = match (n_tabs, single_label) {
                (1, Some(label)) => format!("Detached {label}"),
                (n, _) => format!("Detached {n} tabs"),
            };
            let body = if n_sessions == 1 {
                "Its session keeps running in the background.".to_string()
            } else {
                format!("Their {n_sessions} sessions keep running in the background.")
            };
            toast::show_in(window, cx, with_undo(Toast::info(title).body(body).key("workspace.detach"), undo));
        }
    }

    /// Complete a full-host detach that waited for its unsaved workspace edits
    /// to save cleanly.
    pub(super) fn finish_deferred_detach(&mut self, epoch: u64, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(i) = self.shown.iter().position(|s| s.epoch == epoch) else { return };
        let conn = self.shown[i].conn.clone();
        let ids: Vec<u64> = self.tabs.iter().filter(|t| sync::on_conn(t, &conn)).map(|t| t.id).collect();
        if !ids.is_empty() {
            self.detach_tabs(ids, window, cx);
        }
    }

    /// Detach all tabs of host group `key` without ending their shells.
    fn detach_group(&mut self, key: &groups::HostKey, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(g) = self.groups(cx).into_iter().find(|g| g.key == *key) else { return };
        if let Some(why) = self.cannot_detach_tabs(&g.ids, cx) {
            let toast = if matches!(key, groups::HostKey::Connecting(_)) {
                Toast::info("Still connecting").body("This tab doesn't have a session to detach from yet.")
            } else {
                Toast::info(format!("Can't detach from {}", g.label)).body(why)
            };
            toast::show_in(window, cx, toast.key("workspace.detach"));
            return;
        }
        self.detach_tabs(g.ids.clone(), window, cx);
    }

    fn detach_target(&mut self, target: CloseTarget, window: &mut Window, cx: &mut Context<'_, Self>) {
        match target {
            CloseTarget::Pane(id) => self.detach_pane_by_id(id, window, cx),
            CloseTarget::Tab(id) => {
                if let Some(index) = self.tab_index(id) {
                    self.detach_tab_at(index, window, cx);
                }
            }
            CloseTarget::Tabs(ids) => self.detach_tabs(ids, window, cx),
        }
    }

    /// "Tabs: Detach from a host…": pick which host in this window to detach from.
    pub fn ask_detach_host(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let groups: Vec<groups::Group> = self.groups(cx).into_iter().filter(|g| self.cannot_detach_tabs(&g.ids, cx).is_none()).collect();
        if groups.is_empty() {
            let any_connecting = self.tabs.iter().any(|t| t.connecting.is_some());
            let toast = if any_connecting {
                Toast::info("Still connecting").body("No connected host to detach from yet.")
            } else {
                Toast::info("Can't detach a local shell")
                    .body("This window's shells aren't running in goattyd (--local), so they can't keep running without the window.")
            };
            toast::show_in(window, cx, toast.key("workspace.detach"));
            return;
        }
        // When the active tab is on this computer and another host is open,
        // pre-select the other host so Enter detaches that server right away.
        let default_ix = groups
            .iter()
            .position(|g| g.active && !g.local)
            .or_else(|| groups.iter().position(|g| !g.local))
            .or_else(|| groups.iter().position(|g| g.active))
            .unwrap_or(0);
        let default_id = default_ix.to_string();
        let keys: Vec<groups::HostKey> = groups.iter().map(|g| g.key.clone()).collect();
        let choices: Vec<(String, String, String)> = groups
            .into_iter()
            .enumerate()
            .map(|(i, g)| {
                let n = g.tabs.len();
                let tabs = if n == 1 { "1 tab".to_string() } else { format!("{n} tabs") };
                let help = match g.detail {
                    Some(d) => format!("{d} · {tabs} (sessions keep running)"),
                    None => format!("{tabs} (sessions keep running)"),
                };
                (i.to_string(), g.label.to_string(), help)
            })
            .collect();
        let mut field = Field::choice("host", "Which host?", choices);
        field.spec.default = Some(default_id);
        let me = cx.entity().downgrade();
        let ask = Ask::new("Detach from a host", vec![field], move |answers, window, cx| {
            let Some(ix) = answers.get("host").and_then(|v| v.parse::<usize>().ok()) else { return };
            let Some(key) = keys.get(ix).cloned() else { return };
            let _ = me.update(cx, |this, cx| this.detach_group(&key, window, cx));
        });
        self.open_ask(ask, window, cx);
    }

    fn on_terminal_event(&mut self, id: PaneId, ev: &TerminalEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        // A pane of a workspace this window keeps in the background.
        if self.find_pane(id).is_none() && self.find_parked_pane(id).is_some() {
            match ev {
                TerminalEvent::Exited => self.remove_parked_pane(id, cx),
                TerminalEvent::Activity(activity) if marks(&cx.global::<AppSettings>().client.tabs, *activity) => {
                    self.mark_parked_activity(id, *activity, cx)
                }
                _ => {}
            }
            return;
        }
        match ev {
            TerminalEvent::TitleChanged => {
                if self.focused_view().is_some_and(|v| self.find_pane(id).is_some_and(|(_, p)| p.view == *v)) {
                    self.update_window_title(window, cx);
                }
                cx.notify();
            }
            TerminalEvent::Exited => {
                if let Some((_, pane)) = self.find_pane(id)
                    && pane.keep_open
                {
                    let session = pane.view.read(cx).session();
                    let status = match session.exit_code() {
                        Some(code) => format!("status {code}"),
                        None => "ended".into(),
                    };
                    let banner = format!("\r\n\x1b[2m[Process exited ({status}) — close this pane when done]\x1b[0m\r\n");
                    session.terminal.feed(banner.as_bytes());
                    pane.view.update(cx, |_, cx| cx.notify());
                    cx.notify();
                    return;
                }
                if let Some((_, pane)) = self.find_pane(id)
                    && let Some((label, started)) = pane.launched.clone()
                    && started.elapsed() < std::time::Duration::from_secs(2)
                {
                    let session = pane.view.read(cx).session();
                    if let Some(code) = session.exit_code()
                        && code != 0
                    {
                        let body = match last_non_empty_line(&session.terminal) {
                            Some(line) => format!("Exited with status {code}: {line}"),
                            None => format!("Exited immediately with status {code}."),
                        };
                        let toast = Toast::warning(format!("{label} exited")).body(body).key("workspace.command.exit");
                        toast::show_in(window, cx, toast);
                    }
                }
                self.remove_pane(id, window, cx);
            }
            TerminalEvent::ConfirmPaste(request) => self.confirm_paste(id, request.clone(), window, cx),
            TerminalEvent::Activity(activity) => self.mark_activity(id, *activity, cx),
            TerminalEvent::ContextMenu { at, keyboard } => self.open_pane_menu(id, *at, *keyboard, window, cx),
            TerminalEvent::StatusChanged => self.pane_status_changed(id, cx),
            TerminalEvent::Notice(notice) => self.notice(id, notice.clone(), window, cx),
        }
    }

    /// Mark the pane's tab if it's in the background and the settings
    /// want this kind of activity shown. A stronger mark (a bell over a
    /// finished command over output) replaces a weaker one.
    fn mark_activity(&mut self, pane: PaneId, activity: Activity, cx: &mut Context<'_, Self>) {
        let Some((index, _)) = self.find_pane(pane) else { return };
        if index == self.active || !marks(&cx.global::<AppSettings>().client.tabs, activity) {
            return;
        }
        let tab = &mut self.tabs[index];
        if tab.activity < Some(activity) {
            tab.activity = Some(activity);
            cx.notify();
        }
    }

    // ---- moving tabs ----------------------------------------------------------

    /// Put tab `id` at position `to`.
    fn move_tab_to(&mut self, id: u64, to: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(from) = self.tab_index(id) else { return };
        let to = to.min(self.tabs.len() - 1);
        if from == to {
            return;
        }
        // Snapshot current visual tab positions for smooth FLIP swap animation.
        let before: Vec<(u64, f32, f32)> = self
            .tab_rects
            .borrow()
            .iter()
            .map(|(tid, b, axis)| match axis {
                tab_bar::Axis::Row => (*tid, f32::from(b.left()), f32::from(b.right())),
                tab_bar::Axis::Column => (*tid, f32::from(b.top()), f32::from(b.bottom())),
            })
            .collect();
        let active_id = self.tabs[self.active].id;
        let tab = self.tabs.remove(from);
        self.tabs.insert(to, tab);
        self.active = self.tab_index(active_id).unwrap_or(0);
        if !before.is_empty() {
            let after: Vec<u64> = self
                .strip_items(cx)
                .into_iter()
                .filter_map(|item| match item {
                    groups::StripItem::Tab(t) if before.iter().any(|(bid, _, _)| *bid == t.id) => Some(t.id),
                    _ => None,
                })
                .collect();
            let now = std::time::Instant::now();
            let gap = self.tab_gap(cx);
            for (tid, delta) in gestures::reorder_slide_deltas(&before, &after, id, gap) {
                let current = self.tab_slides.get(&tid).map_or(0.0, |s| s.offset(now));
                self.tab_slides.insert(tid, gestures::TabSlide::new(current + delta, now));
            }
        }
        self.activate(self.active, window, cx);
    }

    fn move_active_tab(&mut self, delta: isize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        let to = (self.active as isize + delta).clamp(0, self.tabs.len() as isize - 1) as usize;
        self.move_tab_to(tab.id, to, window, cx);
    }

    // ---- renaming ---------------------------------------------------------------

    fn start_rename(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.tabs.get(index) else { return };
        let tab_id = tab.id;
        let custom_name = tab.name.clone();
        let auto_name = self.tab_auto_label(tab, cx);
        self.close_palette(window, cx);
        self.close_recent(window, cx);
        let dialog = cx.new(|cx| TabRename::new(custom_name, auto_name, window, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, ev: &TabRenameEvent, window, cx| {
            let Some((dialog, tab_id, _)) = this.rename.take() else { return };
            this.dialog_leaves(dialog.into(), "tab-rename-overlay", cx);
            match ev {
                TabRenameEvent::Done(TabRenameChoice::Cancel) => {}
                TabRenameEvent::Done(TabRenameChoice::UseAutomatic) => {
                    if let Some(i) = this.tab_index(tab_id) {
                        this.tabs[i].name = None;
                        this.update_window_title(window, cx);
                        this.save_layout(cx);
                    }
                }
                TabRenameEvent::Done(TabRenameChoice::Rename(name)) => {
                    if let Some(i) = this.tab_index(tab_id) {
                        let text = name.trim().to_string();
                        this.tabs[i].name = (!text.is_empty()).then_some(text);
                        this.update_window_title(window, cx);
                        this.save_layout(cx);
                    }
                }
            }
            this.focus_active(window, cx);
            cx.notify();
        });
        self.rename = Some((dialog, tab_id, sub));
        cx.notify();
    }

    // ---- actions: tabs --------------------------------------------------------

    fn new_tab(&mut self, _: &NewTab, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.spawn(Placement::NewTab, window, cx);
    }

    fn close_pane(&mut self, _: &ClosePane, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(tab) = self.active_tab() {
            self.close_pane_by_id(tab.focused, window, cx);
        }
    }

    fn detach_pane(&mut self, _: &DetachPane, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        if tab.connecting.is_some() {
            let toast = Toast::info("Still connecting").body("This tab doesn't have a session to detach from yet.").key("workspace.detach");
            toast::show_in(window, cx, toast);
            return;
        }
        self.detach_pane_by_id(tab.focused, window, cx);
    }

    fn close_tab(&mut self, _: &CloseTab, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.close_tab_at(self.active, window, cx);
    }

    fn detach_tab(&mut self, _: &DetachTab, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.detach_tab_at(self.active, window, cx);
    }

    fn next_tab(&mut self, _: &NextTab, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.cycle_tab(true, window, cx);
    }

    fn previous_tab(&mut self, _: &PreviousTab, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.cycle_tab(false, window, cx);
    }

    /// The next (or previous) tab, coming round at the ends and skipping
    /// folded host groups.
    fn cycle_tab(&mut self, forward: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        let hidden: Vec<bool> = (0..self.tabs.len()).map(|i| self.hidden(i, cx)).collect();
        if let Some(to) = groups::cycle_visible(self.active, forward, &hidden) {
            self.activate(to, window, cx);
        }
    }

    fn move_tab_left(&mut self, _: &MoveTabLeft, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_active_tab(-1, window, cx);
    }

    fn move_tab_right(&mut self, _: &MoveTabRight, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_active_tab(1, window, cx);
    }

    /// Alt+digit: tab `index` if it exists; otherwise the key goes to the
    /// shell (Alt+digit is a zsh digit argument), as it does with one tab.
    fn select_tab(&mut self, index: Option<usize>, window: &mut Window, cx: &mut Context<'_, Self>) {
        match index.filter(|&i| i < self.tabs.len() && self.tabs.len() > 1) {
            Some(i) => self.activate(i, window, cx),
            None => cx.propagate(),
        }
    }

    fn rename_tab(&mut self, _: &RenameTab, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.start_rename(self.active, window, cx);
    }

    /// A new tab next to tab `index`, on its host and in its focused pane's
    /// directory.
    fn duplicate_tab_at(&mut self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        if index < self.tabs.len() {
            self.activate(index, window, cx);
            self.spawn(Placement::NewTab, window, cx);
        }
    }

    fn duplicate_tab(&mut self, _: &DuplicateTab, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.duplicate_tab_at(self.active, window, cx);
    }

    /// The ids of every tab but the one at `index`.
    fn other_tabs(&self, index: usize) -> Vec<u64> {
        self.tabs.iter().enumerate().filter(|&(i, _)| i != index).map(|(_, t)| t.id).collect()
    }

    fn close_other_tabs(&mut self, _: &CloseOtherTabs, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.close_tabs(self.other_tabs(self.active), window, cx);
    }

    fn detach_other_tabs(&mut self, _: &DetachOtherTabs, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.tabs.len() < 2 {
            let toast = Toast::info("No other tabs to detach").body("This is the only tab in the window.").key("workspace.detach");
            toast::show_in(window, cx, toast);
            return;
        }
        self.detach_tabs(self.other_tabs(self.active), window, cx);
    }

    fn detach_host(&mut self, _: &DetachHost, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        let key = self.host_key(tab);
        self.detach_group(&key, window, cx);
    }

    /// Ctrl+Shift+R: like a browser's "reopen closed tab", the host
    /// detached from most recently in this window first, then the active
    /// tab's host.
    fn reattach_detached(&mut self, _: &ReattachDetached, window: &mut Window, cx: &mut Context<'_, Self>) {
        let mut candidates: Vec<(HostRef, Option<String>)> = self.recently_detached.iter().rev().cloned().collect();
        let here = self.active_tab().and_then(|t| t.host.as_ref()).and_then(|h| {
            let plain = match h {
                Spawner::Plain { host, .. } => Some(host.clone()),
                _ => None,
            };
            host_ref_of(h).map(|r| (r, plain))
        });
        if let Some(here) = here
            && !candidates.contains(&here)
        {
            candidates.push(here);
        }
        if candidates.is_empty() {
            let body = if self.active_tab().is_some_and(|t| t.host.is_none()) {
                "Try again once this tab is connected."
            } else {
                "This tab's shell isn't kept by a goattyd."
            };
            toast::show_in(window, cx, Toast::info("Nothing to reattach here").body(body).key("reattach"));
            return;
        }
        self.reattach_detached_from(candidates, window, cx);
    }

    /// Remember that tabs on these hosts were just detached (for Ctrl+Shift+R).
    fn note_detached(&mut self, detached: &Detached) {
        for undo in detached {
            let conn = match undo {
                Undo::Tabs { conn, .. } | Undo::Host { conn, .. } => conn,
            };
            let Some(host) = host_ref_of(&Spawner::Daemon(conn.clone())) else { continue };
            let entry = (host, None);
            self.recently_detached.retain(|e| *e != entry);
            self.recently_detached.push(entry);
        }
        const KEEP: usize = 8;
        let extra = self.recently_detached.len().saturating_sub(KEEP);
        self.recently_detached.drain(..extra);
    }

    /// Bring back what was detached last on `host` (#252): the newest saved
    /// layout no window holds (a detached host, tabs or a closed window), all
    /// its tabs at once; else the newest detached session. `plain`: only
    /// tabs of that plain SSH host (whose sessions live on `host`). Looked up
    /// off the UI thread; a note when there's nothing.
    pub(super) fn reattach_detached_on(&mut self, host: HostRef, plain: Option<String>, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.reattach_detached_from(vec![(host, plain)], window, cx);
    }

    /// [`Self::reattach_detached_on`] for the first of `candidates` that has
    /// something detached; the ones that had nothing are forgotten. The
    /// note for "nothing" names the last candidate (the active tab's host).
    ///
    /// On a host whose workspace the window shows: its tabs detached last
    /// (`plain`: that plain SSH host's), else the newest detached session
    /// no workspace shows. On another host: its most recently active
    /// workspace that no window shows, else the newest such session.
    fn reattach_detached_from(&mut self, candidates: Vec<(HostRef, Option<String>)>, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((host, plain)) = candidates.last().cloned() else { return };
        // A workspace shown here with detached tabs: right away.
        for (h, wanted) in &candidates {
            let Some(conn) = crate::hosts::pool::live(&h.endpoint()) else { continue };
            let Some(i) = self.shown_index(&conn) else { continue };
            let ids: Vec<u64> = match wanted {
                Some(p) => self.shown[i].detached.iter().filter(|t| t.plain.as_deref() == Some(p.as_str())).map(|t| t.id).collect(),
                None => saved::Layout::new(Vec::new(), self.shown[i].detached.clone()).last_detached(),
            };
            if !ids.is_empty() {
                self.undetach_tabs(i, Some(ids), window, cx);
                return;
            }
        }
        let shown: Vec<Arc<Connection>> = self.shown.iter().map(|s| s.conn.clone()).collect();
        let task = cx.background_executor().spawn(async move {
            let count = candidates.len();
            let mut misses = Vec::new();
            for (n, (host, wanted)) in candidates.into_iter().enumerate() {
                let conn = match crate::hosts::pool::open(host.endpoint()) {
                    Ok(c) => c,
                    // Unreachable now: try the next one; the last one says why.
                    Err(e) if n + 1 < count => {
                        log::info!("reattach: {}: {e:#}", host.label());
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                let here = shown.iter().any(|c| Arc::ptr_eq(c, &conn));
                let lookup = || -> anyhow::Result<Option<AttachMode>> {
                    let list = conn.list_workspaces()?;
                    if !here
                        && wanted.is_none()
                        && let Some(w) = list.iter().filter(|w| w.views == 0 && !w.sessions.is_empty()).max_by_key(|w| w.active)
                    {
                        return Ok(Some(AttachMode::Join(Some(w.id))));
                    }
                    // A plain SSH host's tabs only: a loose local shell isn't one.
                    if wanted.is_some() {
                        return Ok(None);
                    }
                    let in_workspace: std::collections::HashSet<goatty_proto::SessionId> =
                        list.iter().flat_map(|w| w.sessions.iter().copied()).collect();
                    Ok(saved::loose_detached(&conn.list_sessions()?, &in_workspace).last().map(|&id| AttachMode::Id(id)))
                };
                let mode = match lookup() {
                    Ok(mode) => mode,
                    // Its link is down: try the next one; the last one says why.
                    Err(e) if n + 1 < count => {
                        log::info!("reattach: {}: {e:#}", host.label());
                        continue;
                    }
                    Err(e) => return Err(e),
                };
                match mode {
                    Some(mode) => return anyhow::Ok((Some((conn, mode)), misses)),
                    None => misses.push((host, wanted)),
                }
            }
            anyhow::Ok((None, misses))
        });
        cx.spawn_in(window, async move |this, cx| {
            let result = task.await;
            let _ = this.update_in(cx, |this, window, cx| match result {
                Ok((found, misses)) => {
                    this.recently_detached.retain(|e| !misses.contains(e));
                    match found {
                        Some((conn, mode)) => {
                            let plan = ConnectPlan {
                                endpoint: conn.endpoint().clone(),
                                mode,
                                initial_links: Vec::new(),
                                plain: false,
                                conn: Some(conn),
                                join: None,
                                active_tab: None,
                                run: None,
                            };
                            this.open_connect_tab(plan, window, cx);
                        }
                        None => {
                            let label = plain.clone().unwrap_or_else(|| host.label().to_string());
                            let toast = Toast::info(format!("Nothing detached on {label}"))
                                .body("Every shell there is open in a window.")
                                .action("Sessions…", move |window, cx| {
                                    let host = host.clone();
                                    if let Some(Some(ws)) = window.root::<Workspace>() {
                                        ws.update(cx, |ws, cx| ws.open_palette(Scope::Sessions(host), window, cx));
                                    }
                                })
                                .key("reattach");
                            toast::show_in(window, cx, toast);
                        }
                    }
                }
                Err(e) => {
                    let toast = Toast::error("Couldn't reattach").body(format!("{e:#}")).key("reattach");
                    toast::show_in(window, cx, toast);
                }
            });
        })
        .detach();
    }

    /// A new window on the same multi-host workspace as this one (another view
    /// of it, #215), with all of its hosts. Tabs that aren't on a goattyd: a
    /// new shell there, as before.
    fn new_window(&mut self, _: &NewWindow, window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(uid) = self.current_uid() {
            self.open_workspace_in_new_window(uid, self.active_tab().map(|t| t.id), cx);
            return;
        }
        self.new_window_with_shell(window, cx);
    }

    /// A new window with a new shell on the active tab's host (this
    /// computer while it connects).
    fn new_window_with_shell(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(spawner) = self.active_tab().and_then(|t| t.host.clone()).or_else(|| self.home.clone()) else {
            // Nothing connected yet: this computer.
            let plan = ConnectPlan {
                endpoint: goatty_client::Endpoint::Local,
                mode: AttachMode::New,
                initial_links: Vec::new(),
                plain: false,
                conn: None,
                join: None,
                active_tab: None,
                run: None,
            };
            cx.defer(move |cx| crate::app::open_terminal_window(cx, Initial::Connect(plan), Vec::new()));
            return;
        };
        // The shell starts where the focused pane is, like a new tab.
        let (size, cwd) = match self.focused_view() {
            Some(v) => {
                let v = v.read(cx);
                let (cols, rows) = v.session().terminal.size();
                (TermSize::new(cols, rows), v.cwd().map(|p| p.to_string_lossy().into_owned()))
            }
            None => (TermSize::new(100, 30), None),
        };
        let task = cx.background_executor().spawn({
            let spawner = spawner.clone();
            async move { spawner.spawn(size, cwd) }
        });
        // Not tied to this window: it may close meanwhile.
        cx.spawn(async move |_, cx| {
            let result = task.await;
            cx.update(|cx| match result {
                Ok(session) => {
                    crate::app::open_terminal_window(cx, Initial::Ready { startup: Startup::Session(session), spawner }, Vec::new())
                }
                Err(e) => {
                    toast::show(cx, Toast::error("Couldn't open a window").body(format!("{e:#}")).key("workspace.spawn"));
                }
            });
        })
        .detach();
    }

    /// A new tab on `host` in this window: in its group when the window has
    /// one (`plain`: its plain SSH group), else connecting there.
    pub(super) fn new_tab_on_host(&mut self, host: HostRef, plain: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        let existing = self.tabs.iter().find(|t| match (&t.host, &host) {
            (Some(Spawner::Plain { host: h, .. }), HostRef::Ssh(want)) => plain && h == want,
            (Some(s @ Spawner::Daemon(_)), _) => !plain && host_ref_of(s).as_ref() == Some(&host),
            _ => false,
        });
        if let Some(t) = existing {
            let key = self.host_key(t);
            self.new_tab_in_group(&key, window, cx);
            return;
        }
        let plan = ConnectPlan {
            endpoint: host.endpoint(),
            mode: AttachMode::New,
            initial_links: Vec::new(),
            plain,
            conn: None,
            join: None,
            active_tab: None,
            run: None,
        };
        self.open_connect_tab(plan, window, cx);
    }

    /// A new tab on this computer running `argv` instead of a shell (Command
    /// Prompt, Windows PowerShell): a session of this computer's goattyd.
    pub fn new_program_tab(&mut self, argv: Vec<String>, window: &mut Window, cx: &mut Context<'_, Self>) {
        let plan = ConnectPlan {
            endpoint: goatty_client::Endpoint::Local,
            mode: AttachMode::New,
            initial_links: Vec::new(),
            plain: false,
            conn: None,
            join: None,
            active_tab: None,
            run: Some(argv),
        };
        self.open_connect_tab(plan, window, cx);
    }

    // ---- actions: workspaces ----------------------------------------------------

    fn on_switch_workspace(&mut self, _: &SwitchWorkspace, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.switcher.is_some() {
            self.close_switcher(window, cx);
        } else {
            self.open_switcher(None, window, cx);
        }
    }

    fn on_new_workspace(&mut self, _: &NewWorkspace, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.new_workspace(window, cx);
    }

    fn on_rename_workspace(&mut self, _: &RenameWorkspace, window: &mut Window, cx: &mut Context<'_, Self>) {
        let uid = self.current_uid();
        self.open_switcher(uid, window, cx);
    }

    fn on_close_workspace(&mut self, _: &CloseWorkspace, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(uid) = self.current_uid() else {
            let toast = Toast::info("No workspace here").body("This tab isn't kept by a goattyd (or is still connecting).");
            toast::show_in(window, cx, toast.key("workspace.close"));
            return;
        };
        self.close_workspace_uid(uid, window, cx);
    }

    /// Ctrl+Shift+B: fold or unfold the vertical sidebar. With horizontal
    /// tabs the key goes on to the shell.
    fn toggle_tab_sidebar(&mut self, _: &ToggleTabSidebar, _window: &mut Window, cx: &mut Context<'_, Self>) {
        if cx.global::<AppSettings>().client.tabs.style != TabStyle::Vertical {
            cx.propagate();
            return;
        }
        self.sidebar_drag = None;
        self.save_sidebar = None;
        AppSettings::update(cx, |s| s.tabs.sidebar_collapsed = !s.tabs.sidebar_collapsed);
    }

    fn toggle_vertical_tabs(&mut self, _: &ToggleVerticalTabs, _window: &mut Window, cx: &mut Context<'_, Self>) {
        AppSettings::update(cx, |s| {
            s.tabs.style = if s.tabs.style == TabStyle::Vertical { TabStyle::Modern } else { TabStyle::Vertical };
        });
    }

    /// Move `steps` tabs forward (negative: back), stopping at the ends.
    fn step_tab(&mut self, steps: isize, window: &mut Window, cx: &mut Context<'_, Self>) {
        // Folded host groups are skipped.
        let hidden: Vec<bool> = (0..self.tabs.len()).map(|i| self.hidden(i, cx)).collect();
        let to = groups::step_visible(self.active, steps, &hidden);
        if to != self.active {
            self.activate(to, window, cx);
        }
    }

    // ---- actions: panes ---------------------------------------------------------

    fn split(&mut self, dir: Direction, window: &mut Window, cx: &mut Context<'_, Self>) {
        let min = self.min_pane_size(cx);
        let Some(tab) = self.active_tab() else { return };
        if tab.is_floating(tab.focused) {
            let toast = Toast::info("Can't split a floating pane")
                .body(format!(
                    "Embed it into the tab first, or open another floating pane ({}).",
                    crate::ui::context_menu::shortcut_or("new_floating_pane", "command palette", cx)
                ))
                .key("pane.split");
            toast::show_in(window, cx, toast);
            return;
        }
        // A zoomed pane fills the tab, but splitting it goes back to the split.
        if tab.connecting.is_none() && !tab.tree.can_split(tab.focused, dir, min) {
            let way = if dir.axis() == Axis::Horizontal { "side by side" } else { "on top of each other" };
            let toast = Toast::info("Not enough room for another pane")
                .body(format!("Two panes {way} wouldn't fit here. Make the window bigger, close a pane, or split the other way."))
                .key("pane.split");
            toast::show_in(window, cx, toast);
            return;
        }
        self.spawn(Placement::Split { tab: tab.id, of: tab.focused, dir }, window, cx);
    }

    /// Alt+arrow: the neighbouring pane (or neighbouring visible floating pane,
    /// then the split pane past the floating pane's edge), or the key goes to
    /// the shell when there is none (so a single pane loses no shortcut).
    fn focus_pane(&mut self, dir: Direction, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        let next = if let Some(slot) = tab.floating_slot(tab.focused) {
            let rects: Vec<(PaneId, Rect)> = tab.floating.iter().filter(|f| !f.hidden).map(|f| (f.id, f.rect)).collect();
            floating::neighbor(&rects, tab.focused, dir).or_else(|| {
                let leaves = if tab.zoomed { vec![(tab.tiled_focused(), Rect::FULL)] } else { tab.tree.layout(Rect::FULL).0 };
                floating::tiled_beside(slot.rect, dir, &leaves)
            })
        } else {
            (!tab.zoomed).then(|| tab.tree.neighbor(tab.focused, dir)).flatten()
        };
        match next {
            Some(id) => {
                if let Some(p) = tab.pane(id) {
                    p.view.focus_handle(cx).focus(window, cx);
                }
            }
            None => cx.propagate(),
        }
    }

    fn resize_pane(&mut self, dir: Direction, cx: &mut Context<'_, Self>) {
        let step = self.resize_step(dir, cx);
        let min = self.min_pane_size(cx);
        let area = self.panes_area_f32();
        let min_px = self.min_floating_px(cx);
        let Some(tab) = self.active_tab_mut() else { return };
        let focused = tab.focused;
        if let Some(slot) = tab.floating_slot_mut(focused) {
            let next = floating::resize_keyboard(slot.rect, dir, step, area, min_px);
            slot.rect = next;
            slot.restore = None;
            self.persist_floating_size(next.w, next.h, cx);
            self.save_layout(cx);
            cx.notify();
            return;
        }
        if tab.zoomed || !tab.tree.resize(focused, dir, step, min) {
            cx.propagate();
            return;
        }
        self.save_layout(cx);
        cx.notify();
    }

    fn toggle_pane_zoom(&mut self, _: &TogglePaneZoom, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        let (tab_id, focused) = (tab.id, tab.focused);
        if tab.is_floating(focused) {
            self.toggle_floating_maximize(tab_id, focused, cx);
            return;
        }
        let Some(tab) = self.active_tab_mut() else { return };
        if matches!(tab.tree, Node::Leaf(_)) {
            toast::show_in(window, cx, Toast::info("Nothing to zoom").body("Zoom lets one pane of a split fill the tab.").key("pane.zoom"));
            return;
        }
        tab.zoomed = !tab.zoomed;
        // Unzoomed, the other panes are on screen again.
        self.notices_seen(window, cx);
        self.save_layout(cx);
        cx.notify();
    }

    // ---- actions: floating panes ------------------------------------------------

    fn panes_area_f32(&self) -> gpui::Size<f32> {
        let s = self.panes_bounds.get().size;
        gpui::size(f32::from(s.width), f32::from(s.height))
    }

    fn min_floating_px(&self, cx: &gpui::App) -> (f32, f32) {
        let min = self.min_pane_size(cx);
        let area = self.panes_area_f32();
        let w = (min.w * area.width).max(floating::MIN_WIDTH_PX);
        let h = (min.h * area.height + floating::HEADER_HEIGHT).max(floating::MIN_HEIGHT_PX);
        (w, h)
    }

    /// Persist a newly chosen floating pane size into client settings (`settings.json`).
    fn persist_floating_size(&self, w: f32, h: f32, cx: &mut gpui::App) {
        let w = floating::persisted_fraction(w);
        let h = floating::persisted_fraction(h);
        let panes = &cx.global::<AppSettings>().client.panes;
        if (panes.floating_width - w).abs() >= 1e-4 || (panes.floating_height - h).abs() >= 1e-4 {
            AppSettings::update(cx, |s| {
                s.panes.floating_width = w;
                s.panes.floating_height = h;
            });
        }
    }

    /// Ctrl+Alt+F: open a floating pane if this tab has none; with floating
    /// panes on screen, focus the topmost one when the split has focus (like
    /// an editor's panel toggle), else hide them all (remembering them as a
    /// batch); with none on screen, restore the hidden batch (or the topmost
    /// individually minimized floating pane).
    fn toggle_floating_panes(&mut self, _: &ToggleFloatingPanes, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        if tab.connecting.is_some() {
            let toast =
                Toast::info("Still connecting").body("Floating panes can open once this tab is connected.").key("workspace.floating");
            toast::show_in(window, cx, toast);
            return;
        }
        let tab_id = tab.id;
        if tab.floating.is_empty() {
            self.spawn(Placement::Floating { tab: tab_id }, window, cx);
        } else if let Some(top) = tab.top_visible_floating().filter(|_| !tab.is_floating(tab.focused)) {
            self.focus_floating_pane(tab_id, top, window, cx);
        } else if tab.has_visible_floating() {
            self.hide_visible_floating_panes(tab_id, true, window, cx);
        } else {
            self.restore_toggled_floating_panes(tab_id, window, cx);
        }
    }

    /// Ctrl+Alt+Shift+F: always open another floating pane in the active tab.
    fn new_floating_pane(&mut self, _: &NewFloatingPane, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        if tab.connecting.is_some() {
            let toast =
                Toast::info("Still connecting").body("Floating panes can open once this tab is connected.").key("workspace.floating");
            toast::show_in(window, cx, toast);
            return;
        }
        let tab_id = tab.id;
        self.spawn(Placement::Floating { tab: tab_id }, window, cx);
    }

    /// Turn the focused tiled pane into a floating pane, or embed the focused
    /// floating pane back into the tab's split layout.
    fn toggle_pane_floating(&mut self, _: &TogglePaneFloating, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        if tab.connecting.is_some() {
            return;
        }
        let (tab_id, focused) = (tab.id, tab.focused);
        if tab.is_floating(focused) {
            self.embed_floating_pane(tab_id, focused, window, cx);
        } else {
            self.float_tiled_pane(tab_id, focused, window, cx);
        }
    }

    /// Bring visible floating pane `pane_id` to the front and give it focus.
    pub(super) fn focus_floating_pane(&mut self, tab_id: u64, pane_id: PaneId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(i) = self.tab_index(tab_id) else { return };
        let tab = &mut self.tabs[i];
        if !tab.is_floating_visible(pane_id) {
            return;
        }
        tab.bring_floating_to_front(pane_id);
        tab.focused = pane_id;
        if let Some(p) = tab.pane(pane_id) {
            p.view.focus_handle(cx).focus(window, cx);
        }
        cx.notify();
    }

    /// Minimize the focused floating pane to its pill.
    fn minimize_floating_pane(&mut self, _: &MinimizeFloatingPane, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        let (tab_id, focused) = (tab.id, tab.focused);
        if tab.is_floating(focused) {
            self.hide_floating_pane(tab_id, focused, window, cx);
            return;
        }
        let body = if tab.has_visible_floating() {
            format!(
                "Only floating panes minimize. Focus one first ({}), or hide them all from the pane's menu.",
                crate::ui::context_menu::shortcut_or("toggle_floating_panes", "command palette", cx)
            )
        } else {
            "Only floating panes minimize.".to_string()
        };
        toast::show_in(window, cx, Toast::info("Nothing to minimize").body(body).key("workspace.floating"));
    }

    /// Show one minimized floating pane, bring it to front, and focus it.
    pub(super) fn show_floating_pane(&mut self, tab_id: u64, pane_id: PaneId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(i) = self.tab_index(tab_id) else { return };
        let tab = &mut self.tabs[i];
        let Some(slot) = tab.floating_slot_mut(pane_id) else { return };
        slot.hidden = false;
        slot.hidden_by_toggle = false;
        if !tab.is_floating(tab.focused) && tab.tree.contains(tab.focused) {
            tab.last_tiled_focused = Some(tab.focused);
        }
        tab.bring_floating_to_front(pane_id);
        tab.focused = pane_id;
        self.size_claimed = None;
        if i == self.active {
            self.focus_active(window, cx);
            self.update_window_title(window, cx);
            self.notices_seen(window, cx);
        }
        cx.notify();
    }

    /// Minimize one floating pane to its bottom-right pill without hiding others.
    pub(super) fn hide_floating_pane(&mut self, tab_id: u64, pane_id: PaneId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(i) = self.tab_index(tab_id) else { return };
        if self.floating_drag.as_ref().is_some_and(|d| d.tab == tab_id && d.pane == pane_id) {
            self.finish_floating_drag(window, cx);
        }
        let tab = &mut self.tabs[i];
        let Some(slot) = tab.floating_slot_mut(pane_id) else { return };
        if slot.hidden {
            return;
        }
        slot.hidden = true;
        slot.hidden_by_toggle = false;
        if tab.focused == pane_id {
            tab.focused = tab.top_visible_floating().unwrap_or_else(|| tab.tiled_focused());
        }
        if i == self.active {
            self.focus_active(window, cx);
            self.update_window_title(window, cx);
        }
        cx.notify();
    }

    /// Hide every currently visible floating pane in `tab_id`.
    pub(super) fn hide_visible_floating_panes(&mut self, tab_id: u64, mark_toggled: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(i) = self.tab_index(tab_id) else { return };
        if self.floating_drag.as_ref().is_some_and(|d| d.tab == tab_id) {
            self.finish_floating_drag(window, cx);
        }
        let tab = &mut self.tabs[i];
        let mut changed = false;
        for f in &mut tab.floating {
            if !f.hidden {
                f.hidden = true;
                f.hidden_by_toggle = mark_toggled;
                changed = true;
            }
        }
        if !changed {
            return;
        }
        if tab.is_floating(tab.focused) {
            tab.focused = tab.tiled_focused();
        }
        if i == self.active {
            self.focus_active(window, cx);
            self.update_window_title(window, cx);
        }
        cx.notify();
    }

    /// Restore floating panes hidden together by `ToggleFloatingPanes`, or if
    /// all floating panes were individually minimized, restore the topmost one.
    fn restore_toggled_floating_panes(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(i) = self.tab_index(tab_id) else { return };
        let tab = &mut self.tabs[i];
        let any_toggled = tab.floating.iter().any(|f| f.hidden && f.hidden_by_toggle);
        let mut top = None;
        if any_toggled {
            for f in &mut tab.floating {
                if f.hidden && f.hidden_by_toggle {
                    f.hidden = false;
                    f.hidden_by_toggle = false;
                    top = Some(f.id);
                }
            }
        } else if let Some(last) = tab.floating.last_mut() {
            last.hidden = false;
            last.hidden_by_toggle = false;
            top = Some(last.id);
        }
        let Some(top) = top else { return };
        if !tab.is_floating(tab.focused) && tab.tree.contains(tab.focused) {
            tab.last_tiled_focused = Some(tab.focused);
        }
        tab.focused = top;
        self.size_claimed = None;
        if i == self.active {
            self.focus_active(window, cx);
            self.update_window_title(window, cx);
            self.notices_seen(window, cx);
        }
        cx.notify();
    }

    /// Show every hidden floating pane in `tab_id` and focus the topmost one.
    pub(super) fn show_all_floating_panes(&mut self, tab_id: u64, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(i) = self.tab_index(tab_id) else { return };
        let tab = &mut self.tabs[i];
        let Some(top) = tab.floating.last().map(|f| f.id) else { return };
        for f in &mut tab.floating {
            f.hidden = false;
            f.hidden_by_toggle = false;
        }
        if !tab.is_floating(tab.focused) && tab.tree.contains(tab.focused) {
            tab.last_tiled_focused = Some(tab.focused);
        }
        tab.focused = top;
        self.size_claimed = None;
        if i == self.active {
            self.focus_active(window, cx);
            self.update_window_title(window, cx);
            self.notices_seen(window, cx);
        }
        cx.notify();
    }

    /// Move floating pane `pane_id` into its tab's tiled split tree.
    pub(super) fn embed_floating_pane(&mut self, tab_id: u64, pane_id: PaneId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(i) = self.tab_index(tab_id) else { return };
        let min = self.min_pane_size(cx);
        let tab = &mut self.tabs[i];
        let Some(pos) = tab.floating.iter().position(|f| f.id == pane_id) else { return };
        let anchor = tab.tiled_focused();
        let dir = [Direction::Right, Direction::Down].into_iter().find(|&d| tab.tree.can_split(anchor, d, min)).unwrap_or(Direction::Right);
        tab.floating.remove(pos);
        tab.tree.split(anchor, pane_id, dir);
        tab.focused = pane_id;
        tab.last_tiled_focused = Some(pane_id);
        tab.zoomed = false;
        if self.floating_drag.as_ref().is_some_and(|d| d.pane == pane_id) {
            self.floating_drag = None;
        }
        if i == self.active {
            self.focus_active(window, cx);
            self.update_window_title(window, cx);
        }
        self.save_layout(cx);
        cx.notify();
    }

    /// Move tiled pane `pane_id` out of its split into the floating layer.
    fn float_tiled_pane(&mut self, tab_id: u64, pane_id: PaneId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(i) = self.tab_index(tab_id) else { return };
        if self.tabs[i].tree == Node::Leaf(pane_id) {
            let toast = Toast::info("Can't float the only tiled pane")
                .body(format!(
                    "Open a new floating pane ({}) or split this tab first.",
                    crate::ui::context_menu::shortcut_or("new_floating_pane", "command palette", cx)
                ))
                .key("workspace.floating");
            toast::show_in(window, cx, toast);
            return;
        }
        let (w, h) = {
            let p = &cx.global::<AppSettings>().client.panes;
            (p.floating_width, p.floating_height)
        };
        let area = self.panes_area_f32();
        let min_px = self.min_floating_px(cx);
        let tab = &mut self.tabs[i];
        let order = tab.tree.leaves();
        let pos = order.iter().position(|&p| p == pane_id).unwrap_or(0);
        if !tab.tree.remove(pane_id) {
            return;
        }
        let left = tab.tree.leaves();
        let next_tiled = left[pos.saturating_sub(1).min(left.len() - 1)];
        tab.last_tiled_focused = Some(next_tiled);
        tab.zoomed = false;
        let existing: Vec<Rect> = tab.floating.iter().filter(|f| !f.hidden).map(|f| f.rect).collect();
        let rect = floating::clamp_rect(floating::cascaded_rect(w, h, &existing), area, min_px);
        tab.floating.push(FloatingSlot { id: pane_id, rect, restore: None, hidden: false, hidden_by_toggle: false });
        tab.focused = pane_id;
        if i == self.active {
            self.focus_active(window, cx);
            self.update_window_title(window, cx);
        }
        self.save_layout(cx);
        cx.notify();
    }

    /// Double-clicking a floating pane's header (or pressing `TogglePaneZoom` on it):
    /// toggle between maximized inside `#panes` and its normal size.
    fn toggle_floating_maximize(&mut self, tab_id: u64, pane_id: PaneId, cx: &mut Context<'_, Self>) {
        let Some(i) = self.tab_index(tab_id) else { return };
        let Some(slot) = self.tabs[i].floating_slot_mut(pane_id) else { return };
        if let Some(prev) = slot.restore.take() {
            slot.rect = prev;
        } else {
            slot.restore = Some(slot.rect);
            slot.rect = floating::MAXIMIZED_RECT;
        }
        self.save_layout(cx);
        cx.notify();
    }

    /// Begin dragging (moving or resizing) floating pane `pane_id`.
    fn start_floating_drag(
        &mut self,
        tab_id: u64,
        pane_id: PaneId,
        kind: FloatingDragKind,
        start_mouse: gpui::Point<gpui::Pixels>,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        let Some(i) = self.tab_index(tab_id) else { return };
        let Some(rect) = self.tabs[i].floating_slot(pane_id).map(|s| s.rect) else { return };
        self.focus_floating_pane(tab_id, pane_id, window, cx);
        self.floating_drag = Some(FloatingDrag { tab: tab_id, pane: pane_id, kind, start_mouse, start_rect: rect });
        cx.notify();
    }

    fn update_floating_drag(&mut self, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<'_, Self>) {
        let Some(drag) = self.floating_drag.clone() else { return };
        let Some(i) = self.tab_index(drag.tab) else {
            self.floating_drag = None;
            return;
        };
        let area = self.panes_area_f32();
        let delta = (f32::from(pos.x - drag.start_mouse.x), f32::from(pos.y - drag.start_mouse.y));
        let next = match drag.kind {
            FloatingDragKind::Move => floating::move_rect(drag.start_rect, delta, area),
            FloatingDragKind::Resize(edge) => {
                let min_px = self.min_floating_px(cx);
                floating::resize_rect(drag.start_rect, edge, delta, area, min_px)
            }
        };
        let Some(slot) = self.tabs[i].floating_slot_mut(drag.pane) else {
            self.floating_drag = None;
            return;
        };
        if slot.rect == next {
            return;
        }
        slot.rect = next;
        if matches!(drag.kind, FloatingDragKind::Resize(_)) {
            slot.restore = None;
            let (w, h) = (next.w, next.h);
            self.save_floating_size = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(400)).await;
                let _ = this.update(cx, |this, cx| this.persist_floating_size(w, h, cx));
            }));
        }
        cx.notify();
    }

    fn finish_floating_drag(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(drag) = self.floating_drag.take() else { return };
        self.save_floating_size = None;
        if matches!(drag.kind, FloatingDragKind::Resize(_))
            && let Some(i) = self.tab_index(drag.tab)
            && let Some(slot) = self.tabs[i].floating_slot(drag.pane)
        {
            let (w, h) = (slot.rect.w, slot.rect.h);
            self.persist_floating_size(w, h, cx);
        }
        let pending: Vec<(usize, goatty_proto::WorkspaceLayout)> =
            self.shown.iter_mut().filter_map(|s| s.pending.take().map(|p| (s.conn.key(), p))).collect();
        for (key, layout) in pending {
            self.on_workspace_event(key, goatty_client::WorkspaceEvent::Changed(layout), window, cx);
        }
        self.save_layout(cx);
        cx.notify();
    }

    fn equalize_panes(&mut self, _: &EqualizePanes, _window: &mut Window, cx: &mut Context<'_, Self>) {
        if let Some(tab) = self.active_tab_mut() {
            tab.tree.equalize();
            self.save_layout(cx);
            cx.notify();
        }
    }

    fn on_divider_drag(&mut self, ev: &DragMoveEvent<DividerDrag>, _window: &mut Window, cx: &mut Context<'_, Self>) {
        let d = ev.drag(cx).clone();
        let Some(i) = self.tab_index(d.tab) else { return };
        let b = ev.bounds;
        let (pos, start, len) = match d.axis {
            Axis::Horizontal => (ev.event.position.x - b.origin.x, d.split.x, d.split.w),
            Axis::Vertical => (ev.event.position.y - b.origin.y, d.split.y, d.split.h),
        };
        let total = match d.axis {
            Axis::Horizontal => b.size.width,
            Axis::Vertical => b.size.height,
        };
        if total <= px(0.) || len <= 0.0 {
            return;
        }
        let fraction = (pos / total - start) / len;
        let min = self.min_pane_size(cx);
        self.tabs[i].tree.set_divider(&d.path, d.index, fraction, min);
        // Saved when the drag ends (see `render`), not on every move.
        self.divider_dragging = true;
        cx.notify();
    }

    // ---- overlays -----------------------------------------------------------------

    fn confirm_close(&mut self, target: CloseTarget, closing: Closing, busy: Vec<String>, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.close_palette(window, cx);
        self.close_recent(window, cx);
        let can_detach = self.can_detach_target(&target, cx);
        let dialog = cx.new(|cx| CloseConfirm::new(closing, busy, can_detach, window, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, ev: &CloseConfirmEvent, window, cx| {
            let CloseConfirmEvent::Done(choice) = *ev;
            let Some((dialog, target, _)) = this.close.take() else { return };
            this.dialog_leaves(dialog.into(), "close-confirm-overlay", cx);
            match choice {
                CloseChoice::Close => this.force_close(target, window, cx),
                CloseChoice::Detach => this.detach_target(target, window, cx),
                CloseChoice::Cancel => {}
            }
            this.focus_active(window, cx);
            cx.notify();
        });
        self.close = Some((dialog, target, sub));
        cx.notify();
    }

    /// Keep an answered dialog on screen for its exit motion.
    fn dialog_leaves(&mut self, view: gpui::AnyView, id: &'static str, cx: &mut Context<'_, Self>) {
        if cx.reduce_motion() {
            return;
        }
        let task = cx.spawn(async move |this, cx| {
            cx.background_executor().timer(crate::ui::dialog::EXIT).await;
            let _ = this.update(cx, |this, cx| {
                this.leaving_dialog = None;
                cx.notify();
            });
        });
        self.leaving_dialog = Some((view, id, task));
    }

    fn confirm_paste(&mut self, pane: PaneId, request: PasteRequest, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.close_palette(window, cx);
        self.close_recent(window, cx);
        let dialog = cx.new(|cx| PasteConfirm::new(request, window, cx));
        let sub = cx.subscribe_in(&dialog, window, |this, _, ev: &PasteConfirmEvent, window, cx| {
            let PasteConfirmEvent::Done(text) = ev;
            let Some((dialog, pane, _)) = this.paste.take() else { return };
            this.dialog_leaves(dialog.into(), "paste-confirm-overlay", cx);
            if let Some((_, p)) = this.find_pane(pane) {
                let view = p.view.clone();
                view.focus_handle(cx).focus(window, cx);
                if let Some(text) = text {
                    view.update(cx, |pane, cx| pane.paste_text(text, cx));
                }
            } else {
                this.focus_active(window, cx);
            }
            cx.notify();
        });
        // A newer paste replaces one still waiting.
        self.paste = Some((dialog, pane, sub));
        cx.notify();
    }

    fn show_recent_notifications(&mut self, _: &ShowRecentNotifications, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.recent.is_some() {
            self.close_recent(window, cx);
            return;
        }
        self.close_palette(window, cx);
        let view = cx.new(|cx| RecentNotifications::new(window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev: &RecentEvent, window, cx| match ev {
            RecentEvent::Dismissed => this.close_recent(window, cx),
        });
        self.recent = Some((view, sub));
        cx.notify();
    }

    fn close_recent(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.recent.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    fn toggle_palette(&mut self, _: &ToggleCommandPalette, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.palette.is_some() {
            self.close_palette(window, cx);
            return;
        }
        self.open_palette(Scope::All, window, cx);
    }

    fn connect_to_host(&mut self, _: &ConnectToHost, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.open_palette(Scope::Hosts, window, cx);
    }

    /// The active tab's host's sessions. A plain SSH tab's live in this
    /// computer's goattyd; a tab whose sessions no goattyd keeps (a local
    /// PTY), or that reaches its daemon another way, says so instead.
    fn list_sessions(&mut self, _: &ListSessions, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(tab) = self.active_tab() else { return };
        let body = match tab.host.as_ref().map(host_ref_of) {
            Some(Some(host)) => return self.open_palette(Scope::Sessions(host), window, cx),
            Some(None) => "This tab's shell isn't kept by a goattyd goatty can list sessions of.",
            None => "This tab is still connecting.",
        };
        toast::show(cx, Toast::info("No sessions to list here").body(body).key("list-sessions"));
    }

    fn toggle_snippets(&mut self, _: &OpenSnippets, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.snippets.is_some() {
            self.close_snippets(window, cx);
            return;
        }
        self.open_snippets(crate::snippets::picker::Memory::default(), window, cx);
    }

    /// The snippet picker for the active tab's host, where `memory` left it.
    pub fn open_snippets(&mut self, memory: crate::snippets::picker::Memory, window: &mut Window, cx: &mut Context<'_, Self>) {
        use crate::snippets::picker::{PickerEvent, SnippetPicker};
        let Some(link) = self.active_host_link() else {
            toast::show(cx, Toast::info("No snippets yet").body("This tab is still connecting.").key("snippets.open"));
            return;
        };
        self.close_recent(window, cx);
        self.palette = None;
        let picker = cx.new(|cx| SnippetPicker::new(link.clone(), memory, window, cx));
        let sub = cx.subscribe_in(&picker, window, move |this, _, ev: &PickerEvent, window, cx| match ev {
            PickerEvent::Dismissed => this.close_snippets(window, cx),
            PickerEvent::Manage => {
                this.close_snippets(window, cx);
                crate::settings_window::open_at(cx, Some(crate::settings_window::Page::Snippets));
            }
            PickerEvent::Fill(s, memory) => {
                let (s, memory) = ((**s).clone(), memory.clone());
                this.close_snippets(window, cx);
                this.fill_snippet(&s, &link, memory, window, cx);
            }
        });
        self.snippets = Some((picker, sub));
        cx.notify();
    }

    fn close_snippets(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.snippets.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// Ask for `s`'s blanks (Esc on the first goes back to the picker), then
    /// put the line on the prompt. Without blanks it goes there right away.
    fn fill_snippet(
        &mut self,
        s: &goatty_plugin::api::HostSnippet,
        link: &crate::settings_window::HostLink,
        memory: crate::snippets::picker::Memory,
        window: &mut Window,
        cx: &mut Context<'_, Self>,
    ) {
        if s.snippet.inputs.is_empty() {
            crate::snippets::insert(&s.snippet.render(&Default::default()), link, window, cx);
            return;
        }
        // Sources run in the pane's directory (on the host it reports).
        let cwd = self.focused_view().and_then(|v| v.read(cx).cwd());
        let back: crate::command_palette::input::WindowAction = Rc::new(move |window: &mut Window, cx: &mut gpui::App| {
            let memory = memory.clone();
            window.defer(cx, move |window, cx| {
                if let Some(Some(ws)) = window.root::<Workspace>() {
                    ws.update(cx, |ws, cx| ws.open_snippets(memory, window, cx));
                }
            });
        });
        let ask = crate::snippets::ask_for(s, link, cwd, Some(back));
        self.open_ask(ask, window, cx);
    }

    fn open_palette(&mut self, scope: Scope, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.close_recent(window, cx);
        self.snippets = None;
        let pane = self.focused_view().map(|v| {
            let v = v.read(cx);
            (v.process().map(str::to_string), v.at_prompt())
        });
        let palette = cx.new(|cx| {
            let mut p = CommandPalette::new(scope, window, cx);
            if let Some((process, at_prompt)) = pane {
                p.set_pane(process, at_prompt, cx);
            }
            p
        });
        self.show_palette(palette, window, cx);
    }

    /// Ask for `ask`'s input in the palette (replacing an open one); see
    /// `command_palette::ask`.
    pub fn open_ask(&mut self, mut ask: crate::command_palette::Ask, window: &mut Window, cx: &mut Context<'_, Self>) {
        // Relative paths in the answers mean the focused pane's directory.
        if ask.local && ask.base.is_none() {
            ask.base = self.focused_view().and_then(|v| v.read(cx).cwd());
        }
        self.close_recent(window, cx);
        self.palette = None;
        self.snippets = None;
        let palette = cx.new(|cx| CommandPalette::asking(ask, window, cx));
        self.show_palette(palette, window, cx);
    }

    /// The focused pane's terminal, for commands that act on it.
    pub fn focused_terminal(&self) -> Option<Entity<TerminalView>> {
        self.focused_view().cloned()
    }

    /// The host of the active tab (`None` while it connects).
    pub fn active_host_link(&self) -> Option<crate::settings_window::HostLink> {
        self.active_tab()?.host.as_ref().map(Spawner::host_link)
    }

    fn show_palette(&mut self, palette: Entity<CommandPalette>, window: &mut Window, cx: &mut Context<'_, Self>) {
        let sub = cx.subscribe_in(&palette, window, |this, _, ev: &PaletteEvent, window, cx| match ev {
            PaletteEvent::Answered(then, answers) => {
                let (then, answers) = (then.clone(), answers.clone());
                this.close_palette(window, cx);
                // After this update: answers may update the workspace.
                window.defer(cx, move |window, cx| then(&answers, window, cx));
            }
            PaletteEvent::Dismissed => this.close_palette(window, cx),
            PaletteEvent::Back(back) => {
                let back = back.clone();
                this.close_palette(window, cx);
                window.defer(cx, move |window, cx| back(window, cx));
            }
            PaletteEvent::Run(command) => {
                let command = command.clone();
                // Focus the terminal first: actions go to the focused element.
                this.close_palette(window, cx);
                // After this update: commands may read or update the workspace.
                window.defer(cx, move |window, cx| command.run(window, cx));
            }
        });
        self.palette = Some((palette, sub));
        cx.notify();
    }

    fn close_palette(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.palette.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    // ---- rendering ------------------------------------------------------------------

    /// The panes area. `card_radius`: it's the sidebar layout's rounded
    /// card and the sidebar is see-through, so the panes round its corners
    /// themselves (nothing may paint over them, see `backdrop`).
    fn render_panes(&self, card_radius: Option<gpui::Pixels>, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let area = self.render_panes_area(card_radius, cx);
        let app = cx.global::<AppSettings>();
        let bg = gpui::Hsla::from(gpui::rgb(app.colors.background.0));
        let opacity = crate::window_effects::WindowEffects::current(cx).effective_opacity(&app.client.terminal);
        // A tab just switched to fades in. On a see-through window its
        // panes fade over their own background, so the text fades in and the
        // background stays as it is (a cover would darken it on the way).
        // Opaque, a cover does that (`render_panes_area`).
        let fade = self.tab_motion.cover_amount().filter(|_| opacity < 1.0).map(|cover| 1.0 - cover);
        div()
            .flex()
            .flex_col()
            .flex_1()
            .min_h_0()
            .min_w_0()
            .when_some(fade, |d, content| {
                d.bg(bg.opacity(pane_motion::under_fade(opacity, content))).when_some(card_radius, |d, r| d.rounded(r))
            })
            .child(area.when_some(fade, |d, content| d.opacity(content)))
    }

    /// The panes themselves (see [`Self::render_panes`]).
    fn render_panes_area(&self, card_radius: Option<gpui::Pixels>, cx: &mut Context<'_, Self>) -> gpui::Stateful<gpui::Div> {
        let ui = Ui::get(cx);
        let app = cx.global::<AppSettings>();
        let dim = app.client.panes.dim_inactive;
        let show_icons = app.client.tabs.icons;
        let ui_font = app.ui_font.clone();
        let mono_font = crate::fonts::terminal(app.client.font.family.as_deref().unwrap_or("monospace"));
        let bg = gpui::Hsla::from(gpui::rgb(app.colors.background.0));
        let opacity = crate::window_effects::WindowEffects::current(cx).effective_opacity(&app.client.terminal);
        let translucent = opacity < 1.0;
        let mut area =
            div().id("panes").flex_1().min_h_0().min_w_0().relative().overflow_hidden().on_drag_move(cx.listener(Self::on_divider_drag));
        let bounds = self.panes_bounds.clone();
        area = area.child(gpui::canvas(move |b, _, _| bounds.set(b), |_, _, _, _| {}).absolute().size_full());
        let Some(tab) = self.active_tab() else {
            return area.bg(bg.opacity(opacity)).when_some(card_radius, |d, r| d.rounded(r));
        };
        // A connecting tab shows its spinner (or question) on the terminal's
        // own background, so it looks like the tab it becomes.
        if let Some((view, _)) = &tab.connecting {
            return area.bg(bg.opacity(opacity)).when_some(card_radius, |d, r| d.rounded(r)).child(view.clone());
        }
        let motion = &self.pane_motion;
        // A minimized pane is drawn until it reaches its pill.
        let visible_floating: Vec<FloatingSlot> = tab.floating.iter().copied().filter(|f| !f.hidden || motion.leaving(f.id)).collect();
        // Pills keep the order the panes were opened in (pane ids only grow),
        // not the z-order, which changes whenever a pane is shown or clicked.
        let mut hidden_floating: Vec<FloatingSlot> = tab.floating.iter().copied().filter(|f| f.hidden).collect();
        hidden_floating.sort_by_key(|f| f.id);
        let panes_size = self.panes_bounds.get().size;
        let has_panes_size = panes_size.width > px(0.) && panes_size.height > px(0.);
        // Where morphing floating panes are drawn this frame.
        let panes_px = self.panes_bounds.get();
        let placed: std::collections::HashMap<PaneId, pane_motion::Placed> = if has_panes_size {
            visible_floating.iter().filter_map(|f| Some((f.id, motion.place(f.id, floating::to_pixel_bounds(f.rect, panes_px))?))).collect()
        } else {
            std::collections::HashMap::new()
        };
        // Panes under a see-through floating pane cut a hole for it, where
        // it's drawn.
        let cut_rect = |f: &FloatingSlot| match placed.get(&f.id) {
            Some(p) => p.cuts().then(|| floating::to_rect(p.at, panes_px)),
            None => Some(f.rect),
        };
        let all_floating_rects: Vec<Rect> = if translucent { visible_floating.iter().filter_map(cut_rect).collect() } else { Vec::new() };
        let tiled_focused = tab.tiled_focused();
        let (leaves, dividers) = if tab.zoomed { (vec![(tiled_focused, Rect::FULL)], Vec::new()) } else { tab.tree.layout(Rect::FULL) };
        let split = leaves.len() > 1;
        let multi_pane = leaves.len() + visible_floating.iter().filter(|f| !f.hidden).count() > 1;
        let clip_tiled_dividers = translucent && !all_floating_rects.is_empty();
        // A split pane sliding in brings the divider it arrives at with it:
        // that divider isn't drawn where it ends up until it's there.
        let arriving: Vec<(PaneId, Rect, (f32, f32))> =
            leaves.iter().filter_map(|&(id, r)| Some((id, r, motion.slide(id).filter(|_| has_panes_size)?.dir))).collect();
        for (id, r) in leaves {
            let Some(pane) = tab.pane(id) else { continue };
            let faded = multi_pane && dim > 0.0 && id != tab.focused;
            // Update surface hints: tiled panes are square (but round the
            // see-through card's corners they touch), punch out visible
            // floating panes above them when translucent/blurred, and paint any
            // inactive-pane fade inside the same mask so it never bleeds into
            // floating panes above.
            {
                let surface = pane.view.read(cx).surface();
                let mut s = surface.borrow_mut();
                s.corners = card_radius.map_or_else(gpui::Corners::default, |radius| card_corners(r, radius));
                s.cutouts.clone_from(&all_floating_rects);
                s.panes_bounds = (!all_floating_rects.is_empty()).then(|| self.panes_bounds.clone());
                s.dim = motion.dim(id, if faded { dim } else { 0.0 });
            }
            // In a split, the pane whose agent waits for the user says so.
            let waiting =
                split.then(|| pane.view.read(cx).agent_status(u64::MAX)).flatten().filter(|s| s.state == goatty_term::StatusState::Blocked);
            let has_left = r.x > 1e-4;
            let has_top = r.y > 1e-4;
            // Its left (`vertical`) or top edge is where a sliding pane arrives:
            // its own, or the one past it.
            let arrives_at = |vertical: bool| {
                arriving.iter().any(|&(sid, sr, dir)| match (sid == id, vertical) {
                    (true, true) => dir == (-1.0, 0.0),
                    (true, false) => dir == (0.0, -1.0),
                    (false, true) => dir == (1.0, 0.0) && (sr.x + sr.w - r.x).abs() < 1e-4 && sr.y < r.y + r.h && r.y < sr.y + sr.h,
                    (false, false) => dir == (0.0, 1.0) && (sr.y + sr.h - r.y).abs() < 1e-4 && sr.x < r.x + r.w && r.x < sr.x + sr.w,
                })
            };
            let line_left = has_left && !arrives_at(true);
            let line_top = has_top && !arrives_at(false);
            // Lines drawn by hand: clipped around see-through floating panes,
            // or one left out (the room for it stays, so nothing resizes).
            let manual = clip_tiled_dividers || line_left != has_left || line_top != has_top;
            // A new split pane slides in from the far edge, clipped to its slot.
            let slide = motion.slide(id).filter(|_| has_panes_size).map(|s| {
                let (w, h) = (f32::from(panes_size.width) * r.w, f32::from(panes_size.height) * r.h);
                (gpui::point(px(-s.dir.0 * w * s.left), px(-s.dir.1 * h * s.left)), s.left)
            });
            let content = div()
                .size_full()
                .relative()
                .when_some(slide, |d, (offset, _)| d.left(offset.x).top(offset.y))
                .child(pane.view.clone())
                .when_some(waiting, |d, status| d.child(waiting_badge(&status, ui, ui_font.clone())));
            let content = match slide {
                Some((offset, left)) => div()
                    .size_full()
                    .relative()
                    .overflow_hidden()
                    .child(content)
                    .child(slide_edge(offset, left, bg.opacity(opacity), ui.border, ui.dark))
                    .into_any_element(),
                None => content.into_any_element(),
            };
            let mut tiled = div()
                .id(gpui::ElementId::NamedInteger("pane".into(), id))
                .absolute()
                .left(relative(r.x))
                .top(relative(r.y))
                .w(relative(r.w))
                .h(relative(r.h))
                // Paint only the 1 px split divider edges so the pane area
                // stays clear behind translucent terminals (#377). When
                // translucent floating panes sit above, clip those 1 px lines
                // around the floating panes too so they never bleed through.
                .when(!manual, |d| {
                    d.border_color(ui.border).when(has_left, |d| d.border_l(px(DIVIDER))).when(has_top, |d| d.border_t(px(DIVIDER)))
                })
                .when(manual, |d| d.when(has_left, |d| d.pl(px(DIVIDER))).when(has_top, |d| d.pt(px(DIVIDER))))
                .child(content);
            if manual && (has_left || has_top) {
                let pb = self.panes_bounds.clone();
                let rects = all_floating_rects.clone();
                let border = ui.border;
                // A line left out is the terminal's background meanwhile:
                // nothing there would show through a see-through window.
                let pane_bg = bg.opacity(opacity);
                let color = move |drawn: bool| if drawn { border } else { pane_bg };
                tiled = tiled.child(
                    gpui::canvas(
                        |_, _, _| (),
                        move |pane_bounds, _, window, _| {
                            let panes = pb.get();
                            let holes = floating::rounded_cutout_holes(&rects, panes);
                            let scale = window.scale_factor();
                            if has_left {
                                let line = gpui::Bounds::new(pane_bounds.origin, gpui::size(px(DIVIDER), pane_bounds.size.height));
                                for strip in floating::subtract_bounds_snapped(line, &holes, scale) {
                                    window.with_content_mask(Some(gpui::ContentMask { bounds: strip }), |window| {
                                        window.paint_quad(gpui::fill(line, color(line_left)));
                                    });
                                }
                            }
                            if has_top {
                                let line = gpui::Bounds::new(pane_bounds.origin, gpui::size(pane_bounds.size.width, px(DIVIDER)));
                                for strip in floating::subtract_bounds_snapped(line, &holes, scale) {
                                    window.with_content_mask(Some(gpui::ContentMask { bounds: strip }), |window| {
                                        window.paint_quad(gpui::fill(line, color(line_top)));
                                    });
                                }
                            }
                        },
                    )
                    .absolute()
                    .inset_0(),
                );
            }
            area = area.child(tiled);
        }
        for (n, d) in dividers.into_iter().enumerate() {
            let drag = DividerDrag { tab: tab.id, path: d.path.clone(), index: d.index, axis: d.axis, split: d.split };
            let handle = div().id(gpui::ElementId::NamedInteger("divider".into(), n as u64)).absolute().occlude();
            let handle = match d.axis {
                Axis::Horizontal => handle
                    .left(relative(d.at))
                    .ml(px(-DIVIDER_GRAB / 2.0))
                    .w(px(DIVIDER_GRAB))
                    .top(relative(d.split.y))
                    .h(relative(d.split.h))
                    .cursor_col_resize(),
                Axis::Vertical => handle
                    .top(relative(d.at))
                    .mt(px(-DIVIDER_GRAB / 2.0))
                    .h(px(DIVIDER_GRAB))
                    .left(relative(d.split.x))
                    .w(relative(d.split.w))
                    .cursor_row_resize(),
            };
            let (tab_id, path) = (tab.id, d.path.clone());
            let handle = handle
                .tooltip(crate::ui::controls::tooltip("Drag to resize · double-click to even out · right-click for more"))
                .on_click(cx.listener({
                    let path = path.clone();
                    move |this, ev: &gpui::ClickEvent, _, cx| {
                        if ev.click_count() == 2 {
                            this.equalize_split(tab_id, &path, cx);
                        }
                    }
                }))
                .on_mouse_down(
                    gpui::MouseButton::Right,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                        this.open_divider_menu(tab_id, path.clone(), ev.position, window, cx);
                        cx.stop_propagation();
                    }),
                );
            area = area.child(handle.on_drag(drag, |_, _, _, cx| cx.new(|_| gpui::EmptyView)));
        }

        // Floating panes, drawn back-to-front above tiled panes and dividers.
        let tab_id = tab.id;
        let colors = tab_bar::Colors::get(cx);
        let pill_bg = if translucent { ui.menu.opacity((opacity + 0.08).min(0.95)) } else { ui.menu };
        if !visible_floating.is_empty() {
            let inner_radius = px((floating::corner_radius() - floating::BORDER_WIDTH).max(0.));
            for (z, slot) in visible_floating.iter().enumerate() {
                let Some(pane) = tab.pane(slot.id) else { continue };
                let pane_id = slot.id;
                let r = slot.rect;
                let is_focused = tab.focused == pane_id;
                let faded = multi_pane && dim > 0.0 && !is_focused;
                let morph = placed.get(&pane_id).copied();
                let morphing = morph.is_some();
                let leaving = slot.hidden;
                if leaving && !morphing {
                    continue;
                }
                let above: Vec<Rect> =
                    if translucent { visible_floating[z + 1..].iter().filter_map(cut_rect).collect() } else { Vec::new() };
                let has_above = translucent && !above.is_empty();
                {
                    let surface = pane.view.read(cx).surface();
                    let mut s = surface.borrow_mut();
                    s.corners = gpui::Corners { bottom_left: inner_radius, bottom_right: inner_radius, ..Default::default() };
                    s.cutouts.clone_from(&above);
                    s.panes_bounds = has_above.then(|| self.panes_bounds.clone());
                    s.dim = motion.dim(pane_id, if faded { dim } else { 0.0 });
                }
                let shadows = floating_shadows(ui.dark, is_focused);
                // While it morphs, its frame draws the shadow.
                if translucent && !morphing {
                    // Paint drop shadow only OUTSIDE this floating pane AND
                    // outside every floating pane stacked above it (snapped in
                    // device pixels so clip strips never overlap or bleed
                    // through upper translucent panes).
                    let pb = self.panes_bounds.clone();
                    let sh = shadows.clone();
                    let above_for_shadow = above.clone();
                    area = area.child(
                        gpui::canvas(
                            |_, _, _| (),
                            move |_, _, window, _| {
                                let panes = pb.get();
                                if panes.size.width <= px(0.) || panes.size.height <= px(0.) {
                                    return;
                                }
                                let card = floating::to_pixel_bounds(r, panes);
                                let mut holes = Vec::with_capacity(3 + above_for_shadow.len() * 3);
                                holes.extend(floating::rounded_interior_rects(card, floating::BORDER_WIDTH, floating::corner_radius()));
                                holes.extend(floating::rounded_cutout_holes(&above_for_shadow, panes));
                                let outer = card.dilate(px(28.));
                                let radii = gpui::Corners::all(px(floating::corner_radius()));
                                for strip in floating::subtract_bounds_snapped(outer, &holes, window.scale_factor()) {
                                    window.with_content_mask(Some(gpui::ContentMask { bounds: strip }), |window| {
                                        window.paint_drop_shadows(card, radii, &sh);
                                    });
                                }
                            },
                        )
                        .absolute()
                        .size_full(),
                    );
                }

                let view_ref = pane.view.read(cx);
                let label = pane_label(view_ref);
                let (cols, rows) = view_ref.session().terminal.size();
                let header_agent = view_ref.agent().filter(|_| show_icons);
                let header_glyph = if header_agent.is_none() { self.process_glyph(view_ref.process(), colors, cx) } else { None };
                let resizing_this =
                    self.floating_drag.as_ref().is_some_and(|d| d.pane == pane_id && matches!(d.kind, FloatingDragKind::Resize(_)));
                let moving_this =
                    self.floating_drag.as_ref().is_some_and(|d| d.pane == pane_id && matches!(d.kind, FloatingDragKind::Move));
                let waiting = view_ref.agent_status(u64::MAX).filter(|s| s.state == goatty_term::StatusState::Blocked);
                let close_tip =
                    if view_ref.session().can_detach() { "Close floating pane (Shift+click: detach)" } else { "Close floating pane" };

                let header_bg = if translucent { ui.surface.opacity((opacity + 0.06).min(0.96)) } else { ui.surface };
                let border_color = if is_focused { ui.accent.opacity(if ui.dark { 0.55 } else { 0.65 }) } else { ui.border.opacity(0.85) };
                let morph_look = pane_motion::Look {
                    card_fill: bg.opacity(opacity),
                    card_border: border_color,
                    card_radius: floating::corner_radius(),
                    pill_fill: pill_bg,
                    pill_border: ui.border,
                    pill_radius: radius::pill(),
                    shadows: shadows.clone(),
                };
                let ws_header = cx.entity().downgrade();
                let ui_font_header = ui_font.clone();
                let mono_font_header = mono_font.clone();
                let build_header = move |strip_ix: usize| -> gpui::AnyElement {
                    let id_key = pane_id.wrapping_mul(32) + strip_ix as u64;
                    let icon: gpui::AnyElement = if let Some(agent) = &header_agent {
                        agent.logo().element(13.0, ui.text)
                    } else if let Some((glyph, own)) = header_glyph {
                        div()
                            .flex_none()
                            .w(px(15.))
                            .flex()
                            .justify_center()
                            .font(crate::fonts::icons())
                            .text_size(px(13.))
                            .line_height(px(15.))
                            .text_color(own)
                            .child(gpui::SharedString::from(glyph.to_string()))
                            .into_any_element()
                    } else {
                        crate::ui::icons::Icon::Terminal.svg().size(px(13.)).text_color(ui.muted).into_any_element()
                    };

                    let ws_l = ws_header.clone();
                    let ws_m = ws_header.clone();
                    let ws_r = ws_header.clone();
                    let header_drag = div()
                        .id(gpui::ElementId::NamedInteger("floating-drag".into(), id_key))
                        .flex_1()
                        .min_w_0()
                        .h_full()
                        .flex()
                        .items_center()
                        .gap(px(7.))
                        .pl(px(10.))
                        .pr(px(6.))
                        .cursor(if moving_this { gpui::CursorStyle::ClosedHand } else { gpui::CursorStyle::OpenHand })
                        .tooltip(crate::ui::controls::tooltip(
                            "Drag to move (or Alt+drag anywhere) · double-click to maximize · middle-click to close",
                        ))
                        .child(icon)
                        .child(
                            div()
                                .flex_1()
                                .min_w_0()
                                .truncate()
                                .text_size(px(crate::ui::style::text::CAPTION))
                                .font_weight(if is_focused { gpui::FontWeight::MEDIUM } else { gpui::FontWeight::NORMAL })
                                .text_color(if is_focused { ui.text } else { ui.muted })
                                .child(label.clone()),
                        )
                        .when(resizing_this, |d| {
                            d.child(
                                div()
                                    .flex_none()
                                    .px(px(6.))
                                    .py(px(1.))
                                    .rounded(px(radius::of(radius::SMALL)))
                                    .bg(ui.accent_soft)
                                    .font(mono_font_header.clone())
                                    .text_size(px(11.0))
                                    .text_color(ui.accent_text)
                                    .child(format!("{cols} × {rows}")),
                            )
                        })
                        .on_mouse_down(gpui::MouseButton::Left, move |ev: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let _ = ws_l.update(cx, |this, cx| {
                                if ev.click_count == 2 {
                                    this.toggle_floating_maximize(tab_id, pane_id, cx);
                                } else {
                                    this.start_floating_drag(tab_id, pane_id, FloatingDragKind::Move, ev.position, window, cx);
                                }
                            });
                        })
                        .on_mouse_down(gpui::MouseButton::Middle, move |_, window, cx| {
                            cx.stop_propagation();
                            let _ = ws_m.update(cx, |this, cx| this.close_pane_by_id(pane_id, window, cx));
                        })
                        .on_mouse_down(gpui::MouseButton::Right, move |ev: &gpui::MouseDownEvent, window, cx| {
                            cx.stop_propagation();
                            let _ = ws_r.update(cx, |this, cx| {
                                // Like a window's title bar: the pane the menu is about gets focus,
                                // so its terminal items (copy, paste, find) act on it.
                                this.focus_floating_pane(tab_id, pane_id, window, cx);
                                this.open_pane_menu(pane_id, ev.position, false, window, cx);
                            });
                        });

                    let ws_embed = ws_header.clone();
                    let ws_hide = ws_header.clone();
                    let ws_close = ws_header.clone();
                    let actions = div()
                        .flex_none()
                        .flex()
                        .items_center()
                        .gap(px(2.))
                        .pr(px(6.))
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .child(
                            floating_header_button(
                                gpui::ElementId::NamedInteger("floating-embed".into(), id_key),
                                crate::ui::icons::Icon::SquareArrowInDownLeft,
                                "Dock into tab split",
                                ui,
                                false,
                            )
                            .on_click(move |_, window, cx| {
                                let _ = ws_embed.update(cx, |this, cx| this.embed_floating_pane(tab_id, pane_id, window, cx));
                            }),
                        )
                        .child(
                            floating_header_button(
                                gpui::ElementId::NamedInteger("floating-hide".into(), id_key),
                                crate::ui::icons::Icon::WindowMinimize,
                                "Minimize floating pane",
                                ui,
                                false,
                            )
                            .on_click(move |_, window, cx| {
                                let _ = ws_hide.update(cx, |this, cx| this.hide_floating_pane(tab_id, pane_id, window, cx));
                            }),
                        )
                        .child(
                            floating_header_button(
                                gpui::ElementId::NamedInteger("floating-close".into(), id_key),
                                crate::ui::icons::Icon::Close,
                                close_tip,
                                ui,
                                true,
                            )
                            .on_click(move |ev: &gpui::ClickEvent, window, cx| {
                                let _ = ws_close.update(cx, |this, cx| {
                                    if ev.modifiers().shift {
                                        this.detach_pane_by_id(pane_id, window, cx);
                                    } else {
                                        this.close_pane_by_id(pane_id, window, cx);
                                    }
                                });
                            }),
                        );

                    div()
                        .flex_none()
                        .w_full()
                        .h(px(floating::HEADER_HEIGHT))
                        .flex()
                        .items_center()
                        .rounded_t(inner_radius)
                        .bg(header_bg)
                        .border_b_1()
                        .border_color(ui.divider.opacity(0.9))
                        .font_family(ui_font_header.clone())
                        .child(header_drag)
                        .child(actions)
                        .into_any_element()
                };

                let header: gpui::AnyElement = if has_above {
                    floating::cutout_box(px(floating::HEADER_HEIGHT), self.panes_bounds.clone(), above.clone(), build_header)
                        .into_any_element()
                } else {
                    build_header(0)
                };

                let body = div()
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .relative()
                    .child(pane.view.clone())
                    .when_some(waiting, |d, status| d.child(waiting_badge(&status, ui, ui_font.clone())));

                let card = div().id(gpui::ElementId::NamedInteger("floating-pane".into(), pane_id)).absolute();
                let card = if has_panes_size {
                    let b = floating::to_local_pixel_rect(r, panes_size);
                    card.left(b.origin.x).top(b.origin.y).w(b.size.width).h(b.size.height)
                } else {
                    card.left(relative(r.x)).top(relative(r.y)).w(relative(r.w)).h(relative(r.h))
                };
                let mut card = card
                    .flex()
                    .flex_col()
                    .rounded(px(floating::corner_radius()))
                    // When translucent floating panes sit above this one, reserve
                    // the 1 px border space with padding and paint the border
                    // clipped around upper panes so outlines never bleed through.
                    .when(!has_above, |d| d.border_1().border_color(border_color))
                    .when(has_above, |d| d.p(px(floating::BORDER_WIDTH)))
                    .when(!translucent, |d| d.shadow(shadows))
                    .occlude()
                    .capture_any_mouse_down(cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                        if let Some(i) = this.tab_index(tab_id)
                            && this.tabs[i].bring_floating_to_front(pane_id)
                        {
                            cx.notify();
                        }
                        if ev.button == gpui::MouseButton::Left && ev.modifiers.alt && !ev.modifiers.control && !ev.modifiers.platform {
                            this.start_floating_drag(tab_id, pane_id, FloatingDragKind::Move, ev.position, window, cx);
                            cx.stop_propagation();
                        }
                    }))
                    .child(header)
                    .child(body);
                if has_above {
                    let pb = self.panes_bounds.clone();
                    let above_for_border = above;
                    card = card.child(
                        gpui::canvas(
                            |_, _, _| (),
                            move |card_bounds, _, window, _| {
                                let panes = pb.get();
                                let holes = floating::rounded_cutout_holes(&above_for_border, panes);
                                let radii = gpui::Corners::all(px(floating::corner_radius()));
                                for strip in floating::subtract_bounds_snapped(card_bounds, &holes, window.scale_factor()) {
                                    window.with_content_mask(Some(gpui::ContentMask { bounds: strip }), |window| {
                                        window.paint_quad(gpui::quad(
                                            card_bounds,
                                            radii,
                                            gpui::Hsla::transparent_black(),
                                            gpui::Edges::all(px(floating::BORDER_WIDTH)),
                                            border_color,
                                            gpui::BorderStyle::Solid,
                                        ));
                                    });
                                }
                            },
                        )
                        .absolute()
                        .inset_0(),
                    );
                }
                // One on its way to its pill has nothing to grab.
                let card = if leaving { card } else { card.children(self.floating_resize_handles(tab_id, pane_id, cx)) };
                match morph {
                    Some(p) => area = area.child(pane_motion::morph(p, card.opacity(p.content).into_any_element(), morph_look)),
                    None => area = area.child(card),
                }
            }
        }

        // A tab just switched to fades in (see-through: `render_panes`).
        if !translucent {
            area = area.children(self.tab_motion.cover(bg, opacity));
        }

        // Minimized floating panes: one compact pill per pane in the bottom-right
        // corner (left-click to reopen, middle-click to close, right-click for menu).
        if !hidden_floating.is_empty() {
            let mut tray = div()
                .id("floating-hidden-tray")
                .absolute()
                .bottom(px(10.))
                .right(px(12.))
                .flex()
                .items_center()
                .gap(px(6.))
                .font_family(ui_font);
            for slot in hidden_floating {
                let Some(pane) = tab.pane(slot.id) else { continue };
                let pane_id = slot.id;
                let view_ref = pane.view.read(cx);
                let label = pane_label(view_ref);
                let icon = if let Some(agent) = view_ref.agent().filter(|_| show_icons) {
                    agent.logo().element(12.0, ui.accent_text)
                } else {
                    self.process_icon(view_ref.process(), 12.0, None, colors, cx).unwrap_or_else(|| {
                        crate::ui::icons::Icon::AppWindow.svg().size(px(12.)).text_color(ui.accent_text).into_any_element()
                    })
                };
                let waiting = view_ref.agent_status(u64::MAX).is_some_and(|s| s.state == goatty_term::StatusState::Blocked);
                tray = tray.child(
                    div()
                        .id(gpui::ElementId::NamedInteger("floating-pill".into(), pane_id))
                        .relative()
                        .when_some(motion.pill_opacity(pane_id), |d, o| d.opacity(o))
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .px(px(10.))
                        .py(px(4.))
                        .rounded(px(radius::pill()))
                        .bg(pill_bg)
                        .border_1()
                        .border_color(if waiting { ui.warning.opacity(0.7) } else { ui.border })
                        .shadow_sm()
                        .cursor_pointer()
                        .text_size(px(crate::ui::style::text::CAPTION))
                        .text_color(ui.muted)
                        .hover(|s| s.bg(ui.surface_hover).text_color(ui.text).border_color(ui.accent.opacity(0.5)))
                        .tooltip(crate::ui::controls::tooltip(format!(
                            "{label} · click to open, middle-click to close, right-click for more"
                        )))
                        .occlude()
                        .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
                        .on_click(cx.listener(move |this, _, window, cx| this.show_floating_pane(tab_id, pane_id, window, cx)))
                        .on_mouse_down(
                            gpui::MouseButton::Middle,
                            cx.listener(move |this, _, window, cx| {
                                cx.stop_propagation();
                                this.close_pane_by_id(pane_id, window, cx);
                            }),
                        )
                        .on_mouse_down(
                            gpui::MouseButton::Right,
                            cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                                cx.stop_propagation();
                                this.open_pane_menu(pane_id, ev.position, false, window, cx);
                            }),
                        )
                        .child(icon)
                        .child(div().max_w(px(140.)).truncate().child(label.clone()))
                        .when(waiting, |d| d.child(div().size(px(6.)).rounded(px(radius::pill())).bg(ui.warning)))
                        .child(motion.record_pill(pane_id)),
                );
            }
            area = area.child(tray);
        }

        // Window-wide pointer tracking while moving or resizing a floating pane.
        if let Some(drag) = &self.floating_drag {
            let ws = cx.entity().downgrade();
            let cursor = match drag.kind {
                FloatingDragKind::Move => gpui::CursorStyle::ClosedHand,
                FloatingDragKind::Resize(edge) => edge.cursor(),
            };
            area = area.child(
                gpui::canvas(
                    |_, window, _| {
                        window
                            .insert_hitbox(gpui::Bounds::new(gpui::Point::default(), window.viewport_size()), gpui::HitboxBehavior::Normal)
                    },
                    move |_, hitbox, window, _| {
                        window.set_cursor_style(cursor, &hitbox);
                        let ws_move = ws.clone();
                        window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, window, cx| {
                            if phase != gpui::DispatchPhase::Capture {
                                return;
                            }
                            let _ = ws_move.update(cx, |this, cx| {
                                if ev.pressed_button == Some(gpui::MouseButton::Left) {
                                    this.update_floating_drag(ev.position, cx);
                                } else {
                                    this.finish_floating_drag(window, cx);
                                }
                            });
                            cx.stop_propagation();
                        });
                        let ws_up = ws.clone();
                        window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, window, cx| {
                            if phase != gpui::DispatchPhase::Capture || ev.button != gpui::MouseButton::Left {
                                return;
                            }
                            let _ = ws_up.update(cx, |this, cx| this.finish_floating_drag(window, cx));
                            cx.stop_propagation();
                        });
                    },
                )
                .absolute()
                .size_full(),
            );
        }

        area
    }

    /// 8 invisible edge and corner resize grab strips straddling a floating pane's outer rim.
    fn floating_resize_handles(&self, tab_id: u64, pane_id: PaneId, cx: &mut Context<'_, Self>) -> Vec<gpui::AnyElement> {
        use floating::{CORNER_GRAB, RESIZE_INNER, RESIZE_OUTER, ResizeEdge};
        let band = RESIZE_OUTER + RESIZE_INNER;
        let corner_inset = CORNER_GRAB - RESIZE_OUTER;
        ResizeEdge::ALL
            .into_iter()
            .enumerate()
            .map(|(ix, edge)| {
                let id = gpui::ElementId::NamedInteger("floating-resize".into(), pane_id.wrapping_mul(16) + ix as u64);
                let mut el = div().id(id).absolute().cursor(edge.cursor()).occlude();
                el = match edge {
                    ResizeEdge::Top => el.top(px(-RESIZE_OUTER)).left(px(corner_inset)).right(px(corner_inset)).h(px(band)),
                    ResizeEdge::Bottom => el.bottom(px(-RESIZE_OUTER)).left(px(corner_inset)).right(px(corner_inset)).h(px(band)),
                    ResizeEdge::Left => el.left(px(-RESIZE_OUTER)).top(px(corner_inset)).bottom(px(corner_inset)).w(px(band)),
                    ResizeEdge::Right => el.right(px(-RESIZE_OUTER)).top(px(corner_inset)).bottom(px(corner_inset)).w(px(band)),
                    ResizeEdge::TopLeft => el.top(px(-RESIZE_OUTER)).left(px(-RESIZE_OUTER)).size(px(CORNER_GRAB)),
                    ResizeEdge::TopRight => el.top(px(-RESIZE_OUTER)).right(px(-RESIZE_OUTER)).size(px(CORNER_GRAB)),
                    ResizeEdge::BottomLeft => el.bottom(px(-RESIZE_OUTER)).left(px(-RESIZE_OUTER)).size(px(CORNER_GRAB)),
                    ResizeEdge::BottomRight => el.bottom(px(-RESIZE_OUTER)).right(px(-RESIZE_OUTER)).size(px(CORNER_GRAB)),
                };
                el.on_mouse_down(
                    gpui::MouseButton::Left,
                    cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                        cx.stop_propagation();
                        this.start_floating_drag(tab_id, pane_id, FloatingDragKind::Resize(edge), ev.position, window, cx);
                    }),
                )
                .into_any_element()
            })
            .collect()
    }
}

/// Over a new split pane's slot while it slides in, its content moved by
/// `offset` (`left` of the way still to go): the terminal's background
/// (`bg`) where the content has yet to come, and its leading edge drawn as
/// the divider arriving, with a shadow that fades as it lands.
fn slide_edge(offset: gpui::Point<gpui::Pixels>, left: f32, bg: gpui::Hsla, line: gpui::Hsla, dark: bool) -> impl IntoElement {
    gpui::canvas(
        |_, _, _| (),
        move |b, _, window, _| {
            let content = gpui::Bounds::new(gpui::point(b.origin.x + offset.x, b.origin.y + offset.y), b.size);
            // As f32: `Pixels` orders -0 before 0, and the axis it doesn't
            // slide on is often -0.
            let (dx, dy) = (offset.x, offset.y);
            let (x, y) = (f32::from(dx), f32::from(dy));
            let (gap, edge) = if x > 0.0 {
                let gap = gpui::Bounds::new(b.origin, gpui::size(dx, b.size.height));
                (gap, gpui::Bounds::new(gpui::point(content.left() - px(DIVIDER), b.top()), gpui::size(px(DIVIDER), b.size.height)))
            } else if x < 0.0 {
                let gap = gpui::Bounds::new(gpui::point(content.right(), b.top()), gpui::size(-dx, b.size.height));
                (gap, gpui::Bounds::new(gpui::point(content.right(), b.top()), gpui::size(px(DIVIDER), b.size.height)))
            } else if y > 0.0 {
                let gap = gpui::Bounds::new(b.origin, gpui::size(b.size.width, dy));
                (gap, gpui::Bounds::new(gpui::point(b.left(), content.top() - px(DIVIDER)), gpui::size(b.size.width, px(DIVIDER))))
            } else if y < 0.0 {
                let gap = gpui::Bounds::new(gpui::point(b.left(), content.bottom()), gpui::size(b.size.width, -dy));
                (gap, gpui::Bounds::new(gpui::point(b.left(), content.bottom()), gpui::size(b.size.width, px(DIVIDER))))
            } else {
                return;
            };
            window.paint_quad(gpui::fill(gap, bg));
            let shadow = gpui::BoxShadow {
                color: gpui::black().opacity(if dark { 0.32 } else { 0.12 } * left),
                offset: gpui::point(px(0.), px(0.)),
                blur_radius: px(14.),
                spread_radius: px(0.),
                inset: false,
            };
            window.with_content_mask(Some(gpui::ContentMask { bounds: gap }), |window| {
                window.paint_drop_shadows(content, gpui::Corners::default(), &[shadow]);
                window.paint_quad(gpui::fill(edge, line));
            });
        },
    )
    .absolute()
    .inset_0()
}

/// The corners of the panes card that the tiled pane at `r` touches,
/// rounded by `radius`.
fn card_corners(r: Rect, radius: gpui::Pixels) -> gpui::Corners<gpui::Pixels> {
    const EDGE: f32 = 1e-4;
    let (left, top) = (r.x <= EDGE, r.y <= EDGE);
    let (right, bottom) = (r.x + r.w >= 1.0 - EDGE, r.y + r.h >= 1.0 - EDGE);
    let at = |touches: bool| if touches { radius } else { px(0.) };
    gpui::Corners {
        top_left: at(top && left),
        top_right: at(top && right),
        bottom_left: at(bottom && left),
        bottom_right: at(bottom && right),
    }
}

/// Subtle multi-layer elevation shadow for a floating pane card.
fn floating_shadows(dark: bool, focused: bool) -> Vec<gpui::BoxShadow> {
    let (contact, ambient) = match (dark, focused) {
        (true, true) => (0.20, 0.24),
        (true, false) => (0.12, 0.14),
        (false, true) => (0.07, 0.11),
        (false, false) => (0.04, 0.06),
    };
    vec![
        gpui::BoxShadow {
            color: gpui::black().opacity(contact),
            offset: gpui::point(px(0.), px(1.)),
            blur_radius: px(4.),
            spread_radius: px(0.),
            inset: false,
        },
        gpui::BoxShadow {
            color: gpui::black().opacity(ambient),
            offset: gpui::point(px(0.), px(5.)),
            blur_radius: px(14.),
            spread_radius: px(-2.),
            inset: false,
        },
    ]
}

fn floating_header_button(
    id: gpui::ElementId,
    icon: crate::ui::icons::Icon,
    tip: &'static str,
    ui: Ui,
    danger: bool,
) -> gpui::Stateful<gpui::Div> {
    let group: gpui::SharedString = format!("{id:?}").into();
    let hover_bg = if danger { ui.danger.opacity(0.16) } else { ui.surface_hover };
    let hover_fg = if danger { ui.danger } else { ui.text };
    div()
        .id(id)
        .group(group.clone())
        .size(px(20.))
        .rounded(px(radius::of(radius::SMALL)))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .hover(move |s| s.bg(hover_bg))
        .tooltip(crate::ui::controls::tooltip(tip))
        .child(icon.svg().size(px(12.)).text_color(ui.muted).group_hover(group, move |s| s.text_color(hover_fg)))
}

/// A ring around a split pane whose agent waits for the user, and a pill
/// in its corner saying what for.
/// What a detach did, to undo it.
#[derive(Clone)]
pub(super) enum Undo {
    /// These tabs became detached tabs of the workspace.
    Tabs { conn: Arc<Connection>, workspace: goatty_proto::WorkspaceId, ids: Vec<u64> },
    /// The window stopped showing the host's workspace.
    Host { conn: Arc<Connection>, workspace: goatty_proto::WorkspaceId },
}

/// What a detach did, per host.
pub(super) type Detached = Vec<Undo>;

/// `toast` with an "Undo" button that reattaches `detached` (when there's
/// anything to reattach).
fn with_undo(toast: Toast, detached: Detached) -> Toast {
    if detached.is_empty() {
        return toast;
    }
    toast.action("Undo", move |window, cx| {
        let detached = detached.clone();
        if let Some(Some(ws)) = window.root::<Workspace>() {
            ws.update(cx, |ws, cx| ws.undo_detach(detached, window, cx));
        }
    })
}

/// The goattyd host behind `spawner` (plain SSH: the goattyd it runs on).
fn host_ref_of(spawner: &Spawner) -> Option<HostRef> {
    match spawner {
        Spawner::Daemon(conn) => match conn.endpoint() {
            goatty_client::Endpoint::Local => Some(HostRef::Local),
            goatty_client::Endpoint::Ssh(t) => Some(HostRef::Ssh(t.host.clone())),
            goatty_client::Endpoint::Wsl(t) => Some(HostRef::Wsl(t.host.clone())),
            goatty_client::Endpoint::Tailnet(t) => Some(HostRef::Tailnet { dns: t.dns.clone(), name: t.name.clone() }),
            goatty_client::Endpoint::Command { .. } => None,
        },
        Spawner::Plain { base, .. } => host_ref_of(base),
        Spawner::Local(_) => None,
    }
}

/// Tab `t` as goattyd keeps it: session ids for leaves (`None` while it
/// has no daemon session).
fn saved_tab(t: &Tab, cx: &gpui::App) -> Option<SavedTab> {
    let session_of = |id: PaneId| t.pane(id).and_then(|p| p.view.read(cx).session().daemon_id());
    let tree = t.tree.map_leaves(&mut |id| session_of(id))?;
    let floating: Vec<saved::SavedFloatingPane> =
        t.floating.iter().filter_map(|f| session_of(f.id).map(|sid| saved::SavedFloatingPane::from_rect(sid, f.rect))).collect();
    let plain = match &t.host {
        Some(Spawner::Plain { host, .. }) => Some(host.clone()),
        _ => None,
    };
    Some(SavedTab { id: t.id, name: t.name.clone(), tree, floating, plain, detached_at: None })
}

fn waiting_badge(status: &crate::agent::AgentStatus, ui: Ui, font: gpui::SharedString) -> impl IntoElement {
    let icon = status.icon().unwrap_or(crate::ui::icons::Icon::Hand);
    let pill = div()
        .absolute()
        .top(px(8.))
        .right(px(10.))
        .flex()
        .items_center()
        .gap(px(6.))
        .px(px(9.))
        .py(px(3.))
        .rounded(px(radius::pill()))
        .bg(ui.menu)
        .shadow(crate::ui::style::Elevation::Menu.shadow(ui))
        .font_family(font)
        .text_size(px(crate::ui::style::text::CAPTION))
        .text_color(ui.text)
        .child(icon.show(|s| s.size(px(12.)).text_color(ui.warning)))
        .child(format!("{} · {}", status.who(), status.summary()));
    div().absolute().inset_0().border_2().border_color(ui.warning.opacity(0.7)).child(pill)
}

/// Last non-empty line on a terminal screen, trimmed and truncated for a toast.
fn last_non_empty_line(term: &goatty_term::Terminal) -> Option<String> {
    let tr = term.transcript();
    tr.lines.iter().rev().map(|l| l.text.trim()).find(|l| !l.is_empty()).map(|s| {
        let mut out: String = s.chars().take(160).collect();
        if s.chars().count() > 160 {
            out.push('…');
        }
        out
    })
}

/// The programs running in `panes`, other than shells (one entry per busy
/// pane). Panes whose program isn't known yet count as idle.
fn busy_programs<'a>(panes: impl Iterator<Item = &'a Pane>, cx: &gpui::App) -> Vec<String> {
    panes.filter_map(|p| p.view.read(cx).process().filter(|name| !icons::is_shell(name)).map(str::to_string)).collect()
}

/// What a pane is called when its tab has no name: the application's
/// title, else the coding agent in it, else the running program, else the
/// directory's name.
fn pane_label(view: &TerminalView) -> String {
    pane_title(view).0
}

/// [`pane_label`], and whether it's the directory's name (an idle shell).
fn pane_title(view: &TerminalView) -> (String, bool) {
    if let Some(t) = view.app_title().and_then(shown_title) {
        return (t.to_string(), false);
    }
    if let Some(agent) = view.agent() {
        return (agent.name().to_string(), false);
    }
    if let Some(p) = view.process().filter(|p| !icons::is_shell(p)) {
        return (p.to_string(), false);
    }
    if let Some(cwd) = view.cwd() {
        return (dir_label(&cwd, std::env::var_os("HOME").as_deref().map(Path::new)), true);
    }
    (view.process().unwrap_or("goatty").to_string(), false)
}

/// A title a program set, when it's worth showing as the tab's name: not
/// blank (`OSC 2 ;` with nothing after it, as programs set on exit, would
/// leave the tab nameless) and not only an executable's path.
fn shown_title(title: &str) -> Option<&str> {
    let t = title.trim();
    (!t.is_empty() && !is_program_path(t)).then_some(t)
}

/// Whether a title a program set is only the path of an executable: a
/// Windows console's default title (pwsh's, cmd's, #445), which says less
/// than the program's own name.
fn is_program_path(title: &str) -> bool {
    let t = title.trim();
    let has_dir = t.contains(['\\', '/']);
    has_dir && t.len() > 4 && t.get(t.len() - 4..).is_some_and(|ext| ext.eq_ignore_ascii_case(".exe"))
}

/// `~` for the home directory, else the last path component.
fn dir_label(dir: &Path, home: Option<&Path>) -> String {
    if Some(dir) == home {
        return "~".into();
    }
    dir.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| dir.to_string_lossy().into_owned())
}

impl Chromed for Workspace {
    fn chrome(&mut self) -> &mut ChromeState {
        &mut self.chrome
    }
}

impl Render for Workspace {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        // However a tab became the active one, it's being looked at now
        // (its agents' results too, while the window has focus).
        if self.welcome.is_none() {
            let looking = window.is_window_active();
            if let Some(tab) = self.tabs.get_mut(self.active) {
                tab.activity = None;
                if looking {
                    let visible_ids: Vec<PaneId> = tab.panes.iter().map(|p| p.id).filter(|&id| tab.shows(id)).collect();
                    for pane in tab.panes.iter_mut().filter(|p| visible_ids.contains(&p.id)) {
                        pane.seen = pane.view.read(cx).program_status().latest;
                    }
                    // The window in use sizes the sessions it shows (#361): its
                    // panes take the size from another client, which keeps the
                    // "Take over" chip. Once per tab shown or window activation,
                    // and only for the panes there then: a pane another window
                    // adds later stays sized by it.
                    if tab.connecting.is_some() || tab.panes.is_empty() {
                        // Nothing to size yet: claim once its panes are there,
                        // and again for the tab shown before when it's back.
                        self.size_claimed = None;
                    } else if self.size_claimed != Some(tab.id) {
                        self.size_claimed = Some(tab.id);
                        for pane in tab.panes.iter().filter(|p| visible_ids.contains(&p.id)) {
                            pane.view.update(cx, |view, _| view.claim_size());
                        }
                    }
                }
            }
        }
        self.tab_rects.borrow_mut().clear();
        self.tab_strip_bounds.set(None);
        let now = std::time::Instant::now();
        // Another tab is active than on the last frame, however it got there:
        // its highlight glides there and its panes fade in (#659).
        let active_id = self.tabs.get(self.active).map(|t| t.id);
        let before = std::mem::replace(&mut self.shown_tab, active_id);
        let switched = before.is_some() && active_id.is_some() && before != active_id;
        let glide = before.is_some_and(|id| self.tab_index(id).is_some());
        self.tab_motion.begin(switched, glide, cx.reduce_motion(), now);
        // Floating panes opening, minimized or shown, and new split panes.
        let shows = self.tabs.get(self.active).filter(|t| t.connecting.is_none() && !t.panes.is_empty()).map(|t| {
            let tiled = if t.zoomed { vec![(t.tiled_focused(), Rect::FULL)] } else { t.tree.layout(Rect::FULL).0 };
            pane_motion::Snapshot {
                tab: t.id,
                zoomed: t.zoomed,
                focused: t.focused,
                floating: t.floating.iter().map(|f| (f.id, f.hidden)).collect(),
                tiled,
            }
        });
        self.pane_motion.begin(shows, cx.reduce_motion(), now);
        if self.tab_motion.animating() || self.pane_motion.animating() {
            window.request_animation_frame();
        }
        self.tab_slides.retain(|_, s| !s.done(now));
        let platform_drag = handoff::is_platform_drag_active_for(self.window_id, cx);
        let incoming_hover = handoff::incoming_hover_for(self.window_id, cx);
        let slot_animating =
            incoming_hover.as_ref().and_then(|h| h.slot_entered).is_some_and(|t| gestures::drop_slot_progress(t, now) < 1.0);
        if !self.tab_slides.is_empty() || slot_animating {
            window.request_animation_frame();
        }
        // A drag that ended anywhere (even outside the window) is over.
        if !cx.has_active_drag() {
            if !platform_drag {
                self.dragging = None;
                self.drag_tab = None;
                handoff::clear_if_inactive_for(self.window_id, cx);
                if incoming_hover.is_none() {
                    self.chip_drag_hovered = false;
                    self.chip_drag_open = None;
                }
            }
            if self.sidebar_drag.is_some() {
                self.save_sidebar = None;
                cx.defer_in(window, |this, _, cx| this.save_sidebar_size(false, cx));
            }
            if self.divider_dragging {
                // The split's sizes are saved now; changes from other
                // windows that waited for it apply.
                self.divider_dragging = false;
                cx.defer_in(window, |this, window, cx| {
                    let pending: Vec<(usize, goatty_proto::WorkspaceLayout)> =
                        this.shown.iter_mut().filter_map(|s| s.pending.take().map(|p| (s.conn.key(), p))).collect();
                    for (key, layout) in pending {
                        this.on_workspace_event(key, goatty_client::WorkspaceEvent::Changed(layout), window, cx);
                    }
                    this.save_layout(cx);
                });
            }
        } else if let Some(id) = handoff::dragged_tab_id_for(self.window_id, cx) {
            self.dragging = Some(id);
            self.drag_tab = Some(id);
        }
        self.moved_unpainted = false;
        if self.welcome.is_some() {
            chrome::place_traffic_lights(self, self.caption, chrome::HEADER_HEIGHT, window);
        }
        if let Some((welcome, _)) = &self.welcome {
            let header = self.has_custom_title_bar(window);
            let root = div()
                .id("workspace-welcome")
                .size_full()
                .relative()
                .flex()
                .flex_col()
                .when(header, |d| d.child(self.render_title_header(window, cx)))
                .child(div().flex_1().min_h_0().child(welcome.clone()))
                .child(self.toasts.clone())
                .into_any_element();
            return chrome::window_frame(self, root, window, cx);
        }
        let ui = Ui::get(cx);
        let tabs = &cx.global::<AppSettings>().client.tabs;
        // The workspace chip and ghost peer pills live in the tab bar: show it
        // whenever there are two+ workspaces or unconnected peer hosts to click.
        let show_bar = tabs.show == TabBarShow::Always || self.tabs.len() > 1 || self.shows_workspaces(cx) || !self.ghost_peers.is_empty();
        let vertical = show_bar && tabs.style == TabStyle::Vertical;
        let custom = self.has_custom_title_bar(window);
        // Vertical tabs run to the top, their window buttons floating (#445);
        // not on macOS, whose traffic lights can't hide.
        let floating = custom && vertical && self.caption != chrome::Caption::Mac;
        // goatty draws the title bar, and the tab bar can't be it.
        let header = custom && !floating && (vertical || !show_bar);
        let bar_height = if header { chrome::HEADER_HEIGHT } else { tab_bar::bar_height(tabs.style) };
        chrome::place_traffic_lights(self, self.caption, bar_height, window);
        // Where the panes start: the palette centers over them.
        let panes_left = if vertical { self.sidebar_width(window, cx) } else { 0.0 };
        let root = div().id("workspace").size_full().relative().flex();
        let root = if vertical {
            let sidebar = self.render_sidebar(floating, window, cx);
            let card = self.render_card(floating, window, cx);
            let handle = self.render_sidebar_handle(window, cx);
            if header {
                let row = div().id("workspace-row").relative().flex().w_full().flex_1().min_h_0();
                let row = self.sidebar_frame(row, cx).child(sidebar).child(card).child(handle);
                root.flex_col().child(self.render_title_header(window, cx)).child(row)
            } else {
                let caption = if floating { self.render_floating_caption(window, cx) } else { Vec::new() };
                self.sidebar_frame(root, cx).child(sidebar).child(card).child(handle).children(caption)
            }
        } else {
            root.flex_col()
                .when(header, |d| d.child(self.render_title_header(window, cx)))
                .when(show_bar, |d| d.child(self.render_tab_bar(window, cx)))
                .child(self.render_panes(None, cx))
        };
        // An inactive pane fading starts while the panes render.
        if self.pane_motion.animating() {
            window.request_animation_frame();
        }
        let root = root
            // Capture-phase listeners for Wayland FileDropEvent, cross-window /
            // workspace-switcher drops (before TerminalView sees ExternalPaths),
            // and Escape drag cancellation.
            .child(self.render_drag_event_hook(cx))
            // A tab dragged within or out of this window: workspace chip hover,
            // live cross-window hover forwarding (X11/macOS/Windows), and drop.
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<DraggedTab>, window, cx| {
                let id = ev.drag(cx).id;
                this.drag_tab = Some(id);
                if this.dragging != Some(id) {
                    this.dragging = Some(id);
                    cx.notify();
                }
                let pos = ev.event.position;
                let inside = gpui::Bounds::new(gpui::Point::default(), window.viewport_size()).contains(&pos);
                if inside {
                    handoff::clear_source_hover(cx);
                    this.update_workspace_chip_drag(pos, false, window, cx);
                } else {
                    this.clear_drag_chip_and_switcher(window, cx);
                    if cx.compositor_name() != "Wayland" {
                        let origin = window.bounds().origin;
                        let screen = gpui::point(origin.x + pos.x, origin.y + pos.y);
                        handoff::update_screen_hover(this.window_id, screen, cx);
                    }
                }
            }))
            // A tab dragged over this window from another goatty window on Wayland.
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<gpui::ExternalPaths>, window, cx| {
                let paths = ev.drag(cx).clone();
                handoff::on_external_drag_move(this, &paths, ev.event.position, window, cx);
            }))
            .on_mouse_up_out(gpui::MouseButton::Left, cx.listener(Self::on_mouse_up_outside))
            .on_action(cx.listener(Self::toggle_palette))
            .on_action(cx.listener(Self::show_recent_notifications))
            .on_action(|_: &DismissNotifications, _, cx| toast::dismiss_all(cx))
            .on_action(|_: &PressNotificationButton, window, cx| {
                toast::press_primary(window, cx);
            })
            .on_action(cx.listener(Self::connect_to_host))
            .on_action(cx.listener(Self::toggle_snippets))
            .on_action(cx.listener(Self::list_sessions))
            .on_action(cx.listener(Self::new_tab))
            .on_action(cx.listener(Self::close_pane))
            .on_action(cx.listener(Self::detach_pane))
            .on_action(cx.listener(Self::close_tab))
            .on_action(cx.listener(Self::detach_tab))
            .on_action(cx.listener(Self::next_tab))
            .on_action(cx.listener(Self::previous_tab))
            .on_action(cx.listener(Self::move_tab_left))
            .on_action(cx.listener(Self::move_tab_right))
            .on_action(cx.listener(|this, _: &SelectTab1, w, cx| this.select_tab(Some(0), w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab2, w, cx| this.select_tab(Some(1), w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab3, w, cx| this.select_tab(Some(2), w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab4, w, cx| this.select_tab(Some(3), w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab5, w, cx| this.select_tab(Some(4), w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab6, w, cx| this.select_tab(Some(5), w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab7, w, cx| this.select_tab(Some(6), w, cx)))
            .on_action(cx.listener(|this, _: &SelectTab8, w, cx| this.select_tab(Some(7), w, cx)))
            .on_action(cx.listener(|this, _: &SelectLastTab, w, cx| this.select_tab(this.tabs.len().checked_sub(1), w, cx)))
            .on_action(cx.listener(Self::rename_tab))
            .on_action(cx.listener(Self::duplicate_tab))
            .on_action(cx.listener(|this, _: &MoveTabToNewWindow, w, cx| this.move_tab_to_new_window(this.active, w, cx)))
            .on_action(cx.listener(Self::close_other_tabs))
            .on_action(cx.listener(Self::detach_other_tabs))
            .on_action(cx.listener(Self::detach_host))
            .on_action(cx.listener(Self::reattach_detached))
            .on_action(cx.listener(Self::new_window))
            .on_action(cx.listener(Self::on_switch_workspace))
            .on_action(cx.listener(|this, _: &NextWorkspace, w, cx| this.cycle_workspace(true, w, cx)))
            .on_action(cx.listener(|this, _: &PreviousWorkspace, w, cx| this.cycle_workspace(false, w, cx)))
            .on_action(cx.listener(Self::on_new_workspace))
            .on_action(cx.listener(Self::on_rename_workspace))
            .on_action(cx.listener(Self::on_close_workspace))
            .on_action(cx.listener(Self::toggle_tab_sidebar))
            .on_action(cx.listener(Self::toggle_vertical_tabs))
            .on_action(cx.listener(|this, _: &SplitRight, w, cx| this.split(Direction::Right, w, cx)))
            .on_action(cx.listener(|this, _: &SplitDown, w, cx| this.split(Direction::Down, w, cx)))
            .on_action(cx.listener(|this, _: &SplitLeft, w, cx| this.split(Direction::Left, w, cx)))
            .on_action(cx.listener(|this, _: &SplitUp, w, cx| this.split(Direction::Up, w, cx)))
            .on_action(cx.listener(|this, _: &FocusPaneLeft, w, cx| this.focus_pane(Direction::Left, w, cx)))
            .on_action(cx.listener(|this, _: &FocusPaneRight, w, cx| this.focus_pane(Direction::Right, w, cx)))
            .on_action(cx.listener(|this, _: &FocusPaneUp, w, cx| this.focus_pane(Direction::Up, w, cx)))
            .on_action(cx.listener(|this, _: &FocusPaneDown, w, cx| this.focus_pane(Direction::Down, w, cx)))
            .on_action(cx.listener(|this, _: &ResizePaneLeft, _, cx| this.resize_pane(Direction::Left, cx)))
            .on_action(cx.listener(|this, _: &ResizePaneRight, _, cx| this.resize_pane(Direction::Right, cx)))
            .on_action(cx.listener(|this, _: &ResizePaneUp, _, cx| this.resize_pane(Direction::Up, cx)))
            .on_action(cx.listener(|this, _: &ResizePaneDown, _, cx| this.resize_pane(Direction::Down, cx)))
            .on_action(cx.listener(Self::toggle_pane_zoom))
            .on_action(cx.listener(Self::equalize_panes))
            .on_action(cx.listener(|this, _: &SwapPaneLeft, _, cx| this.swap_pane(Direction::Left, cx)))
            .on_action(cx.listener(|this, _: &SwapPaneRight, _, cx| this.swap_pane(Direction::Right, cx)))
            .on_action(cx.listener(|this, _: &SwapPaneUp, _, cx| this.swap_pane(Direction::Up, cx)))
            .on_action(cx.listener(|this, _: &SwapPaneDown, _, cx| this.swap_pane(Direction::Down, cx)))
            .on_action(cx.listener(|this, _: &MovePaneToNewTab, w, cx| this.move_pane_to_new_tab(w, cx)))
            .on_action(cx.listener(|this, _: &MovePaneToTab, w, cx| this.ask_move_pane(w, cx)))
            .on_action(cx.listener(|this, _: &MergeTab, w, cx| this.ask_merge_tab(w, cx)))
            .on_action(cx.listener(|this, _: &RotatePanes, w, cx| this.rotate_panes(true, w, cx)))
            .on_action(cx.listener(|this, _: &RotatePanesBack, w, cx| this.rotate_panes(false, w, cx)))
            .on_action(cx.listener(Self::toggle_floating_panes))
            .on_action(cx.listener(Self::new_floating_pane))
            .on_action(cx.listener(Self::minimize_floating_pane))
            .on_action(cx.listener(Self::toggle_pane_floating))
            .on_action(cx.listener(|this, _: &NextHost, w, cx| this.step_group(1, w, cx)))
            .on_action(cx.listener(|this, _: &PreviousHost, w, cx| this.step_group(-1, w, cx)))
            .on_action(cx.listener(|this, _: &ShowOnlyThisHost, w, cx| match this.active_group_key(cx) {
                Some(key) => this.show_only_group(&key, w, cx),
                None => {
                    let toast = Toast::info("All tabs are on this computer").body("Tabs on other hosts get grouped by host.");
                    toast::show_in(w, cx, toast.key("tab.fold"));
                }
            }))
            .on_action(cx.listener(|this, _: &ShowAllHosts, _, cx| this.show_all_groups(cx)))
            .on_action(cx.listener(|this, act: &crate::actions::RunPluginCommand, w, cx| {
                // Bound to a command for another program (vim's, outside vim):
                // the key goes to the terminal as if nothing were bound.
                let fits_not = this.focused_view().is_some_and(|v| {
                    let v = v.read(cx);
                    crate::plugin_commands::passes_through(&act.id, v.process(), v.at_prompt(), cx)
                });
                if fits_not {
                    cx.propagate();
                    return;
                }
                let id = act.id.clone();
                let sel = this.focused_view().and_then(|v| v.read(cx).session().terminal.selection_text()).filter(|t| !t.trim().is_empty());
                w.defer(cx, move |window, cx| {
                    crate::plugin_commands::run_by_id(&id, sel.as_deref(), window, cx);
                });
            }))
            .on_action(cx.listener(|this, act: &crate::actions::RunCustomCommand, w, cx| {
                let prog = this.focused_view().and_then(|v| v.read(cx).process().map(str::to_string));
                if !crate::custom_commands::matches_focused_program(&act.id, prog.as_deref(), cx) {
                    cx.propagate();
                    return;
                }
                let id = act.id.clone();
                w.defer(cx, move |window, cx| {
                    crate::custom_commands::run_by_id(&id, true, window, cx);
                });
            }))
            .children(self.render_switcher(vertical, cx))
            .children(incoming_hover.as_ref().map(|h| self.render_incoming_drag_overlay(h, vertical, cx)))
            .children(self.render_menu())
            .child(self.toasts.clone())
            .when_some(self.palette.as_ref(), |d, (palette, _)| {
                d.child(div().absolute().top(px(48.)).left(px(panes_left)).right_0().px_4().flex().justify_center().child(palette.clone()))
            })
            .when_some(self.snippets.as_ref(), |d, (picker, _)| {
                d.child(div().absolute().top(px(48.)).left(px(panes_left)).right_0().px_4().flex().justify_center().child(picker.clone()))
            })
            .when_some(self.recent.as_ref(), |d, (view, _)| {
                d.child(div().absolute().top(px(48.)).left(px(panes_left)).right_0().px_4().flex().justify_center().child(view.clone()))
            })
            .when_some(self.rename.as_ref(), |d, (dialog, _, _)| {
                d.child(crate::ui::dialog::overlay(ui, "tab-rename-overlay", dialog.clone()))
            })
            .when_some(self.paste.as_ref(), |d, (dialog, _, _)| {
                d.child(crate::ui::dialog::overlay(ui, "paste-confirm-overlay", dialog.clone()))
            })
            .when_some(self.close.as_ref(), |d, (dialog, _, _)| {
                d.child(crate::ui::dialog::overlay(ui, "close-confirm-overlay", dialog.clone()))
            })
            .when_some(self.ssh_ask.as_ref(), |d, ask| d.child(crate::ui::dialog::overlay(ui, "ssh-ask-overlay", ask.dialog.clone())))
            .when_some(self.leaving_dialog.as_ref(), |d, (view, id, _)| d.child(crate::ui::dialog::leaving(ui, *id, view.clone())))
            .into_any_element();
        chrome::window_frame(self, root, window, cx)
    }
}

impl Workspace {
    /// Zero-size paint hook registering capture-phase listeners for Wayland
    /// `FileDropEvent::Exited`/`Ended`, cross-window/workspace-switcher
    /// `MouseUpEvent` drops (before `TerminalView::on_drop_paths`), and
    /// `Escape` drag cancellation.
    fn render_drag_event_hook(&self, cx: &mut Context<'_, Self>) -> gpui::AnyElement {
        let me = cx.entity().downgrade();
        gpui::canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let me_drop = me.clone();
                window.on_mouse_event(move |ev: &gpui::FileDropEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    match ev {
                        gpui::FileDropEvent::Exited => {
                            let _ = me_drop.update(cx, |this, cx| handoff::on_file_drop_exited(this, window, cx));
                        }
                        gpui::FileDropEvent::Ended => {
                            let _ = me_drop.update(cx, |this, cx| handoff::on_file_drop_ended(this, window, cx));
                        }
                        _ => {}
                    }
                });
                let me_up = me.clone();
                window.on_mouse_event(move |ev: &gpui::MouseUpEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    let _ = me_up.update(cx, |this, cx| handoff::on_capture_mouse_up(this, ev, window, cx));
                });
                let me_key = me.clone();
                window.on_key_event(move |ev: &gpui::KeyDownEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Capture || ev.keystroke.key != "escape" {
                        return;
                    }
                    let cancelled = me_key.update(cx, |this, cx| handoff::cancel_drag(this, window, cx)).unwrap_or(false);
                    if cancelled {
                        cx.stop_propagation();
                    }
                });
            },
        )
        .absolute()
        .size_0()
        .into_any_element()
    }

    /// Live cross-window drop target feedback in this window while a tab from
    /// another goatty window hovers over it:
    /// - Subtle drop frame + hint pill over the panes when outside the tab strip
    ///   and workspace switcher.
    /// - The dragged tab's exact floating card following the cursor above
    ///   everything else.
    fn render_incoming_drag_overlay(&self, hover: &handoff::IncomingHover, vertical: bool, cx: &gpui::App) -> gpui::AnyElement {
        let c = tab_bar::Colors::get(cx);
        let ui_font = cx.global::<AppSettings>().ui_font.clone();
        let pane_overlay = (hover.slot.is_none() && !hover.over_switcher).then(|| {
            let pb = self.panes_bounds.get();
            let has_panes = pb.size.width > px(1.) && pb.size.height > px(1.);
            let dest = self
                .current_name(cx)
                .filter(|_| self.shows_workspaces(cx))
                .map(|ws| format!("Move “{}” to {ws}", hover.dragged.label))
                .unwrap_or_else(|| format!("Move “{}” to this window", hover.dragged.label));
            let pill = div()
                .flex()
                .items_center()
                .gap(px(8.))
                .px(px(14.))
                .py(px(8.))
                .rounded(px(crate::ui::style::radius::pill()))
                .bg(c.ui.menu)
                .border_1()
                .border_color(c.ui.accent.opacity(0.5))
                .shadow(crate::ui::style::Elevation::Menu.shadow(c.ui))
                .font_family(ui_font)
                .text_size(px(crate::ui::style::text::LABEL))
                .font_weight(gpui::FontWeight::MEDIUM)
                .text_color(c.ui.text)
                .child(crate::ui::icons::Icon::AppWindow.svg().size(px(14.)).text_color(c.ui.accent_text))
                .child(dest);
            let frame = div()
                .absolute()
                .flex()
                .items_center()
                .justify_center()
                .bg(c.ui.accent.opacity(0.05))
                .border_2()
                .border_color(c.ui.accent.opacity(0.5))
                .when(vertical, |d| d.rounded(px(crate::ui::style::radius::of(10.))))
                .child(pill);
            if has_panes {
                frame.left(pb.origin.x).top(pb.origin.y).w(pb.size.width).h(pb.size.height)
            } else {
                frame.inset(px(8.)).rounded(px(crate::ui::style::radius::of(10.)))
            }
        });
        let card_pos = gpui::point(hover.pos.x - hover.cursor_offset.x, hover.pos.y - hover.cursor_offset.y);
        let floating_card =
            gpui::deferred(div().absolute().left(card_pos.x).top(card_pos.y).child(hover.dragged.render_card(cx))).with_priority(10);
        div().absolute().inset_0().children(pane_overlay).child(floating_card).into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directory_labels() {
        let home = Path::new("/home/me");
        assert_eq!(dir_label(Path::new("/home/me"), Some(home)), "~");
        assert_eq!(dir_label(Path::new("/home/me/coding/goatty"), Some(home)), "goatty");
        assert_eq!(dir_label(Path::new("/"), Some(home)), "/");
        assert_eq!(dir_label(Path::new("/etc"), None), "etc");
    }

    #[test]
    fn program_paths_are_not_titles() {
        assert!(is_program_path(r"C:\Program Files\PowerShell\7\pwsh.exe"));
        assert!(is_program_path(r"C:\WINDOWS\system32\cmd.EXE"));
        assert!(!is_program_path("pwsh.exe"), "a bare name is fine");
        assert!(!is_program_path("vim notes.txt"));
        assert!(!is_program_path("~/coding/goatty"));
        assert_eq!(shown_title(" vim "), Some("vim"));
        assert_eq!(shown_title(""), None, "a blank title never names a tab");
        assert_eq!(shown_title("  "), None);
        assert_eq!(shown_title(r"C:\Program Files\PowerShell\7\pwsh.exe"), None);
    }
}
