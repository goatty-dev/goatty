//! The workspace switcher (#215): the chip at the start of the tab bar (at
//! the top of the sidebar with vertical tabs) that names the window's
//! workspace, and the popover it opens. Both only exist once there are two
//! or more workspaces.
//!
//! A workspace spans hosts (`across`): each row is a name, with its
//! workspace on every host this window has tabs on.
//!
//! The popover lists the workspaces with their tab counts, a mark
//! for what happened in the ones this window keeps in the background
//! (bell, a command finished or failed, new output: the tabs' marks rolled
//! up), and whether another window shows one. Arrows and Enter switch, F2
//! or a double-click renames in place, Delete closes, the context menu has
//! Rename / Open in new window / Close, and the last row makes a new one.

use goatty_proto::WorkspaceId;
use gpui::{
    AnyElement, App, Context, Entity, EventEmitter, FocusHandle, Focusable, InteractiveElement, IntoElement, KeyDownEvent, MouseButton,
    ParentElement, Pixels, Point, Render, SharedString, StatefulInteractiveElement, Styled, Subscription, Window, div, prelude::*, px,
};

use super::Workspace;
use super::tab_bar::{Colors, activity_look};
use crate::settings::AppSettings;
use crate::terminal::Activity;
use crate::ui::controls::tooltip;
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, radius, text};
use crate::ui::text_input::{TextInput, TextInputEvent};

/// One workspace in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    /// Its name's key (`across::group_key`).
    pub id: WorkspaceId,
    pub name: String,
    pub tabs: u32,
    /// The hosts it has tabs on, when the window spans several.
    pub hosts: Option<String>,
    /// The one this window shows.
    pub current: bool,
    /// Another window shows it.
    pub elsewhere: bool,
    /// What happened in it while this window kept it in the background.
    pub mark: Option<Activity>,
}

pub enum SwitcherEvent {
    Switch(WorkspaceId),
    New,
    Rename(WorkspaceId, String),
    Close(WorkspaceId),
    Menu(WorkspaceId, Point<Pixels>),
    Dismiss,
}

/// The open switcher.
pub(super) struct OpenSwitcher {
    pub view: Entity<Switcher>,
    /// A second click this soon after the chip opened it renames (a
    /// double-click on the chip lands on the backdrop).
    opened: std::time::Instant,
    _subscription: Subscription,
}

pub struct Switcher {
    focus: FocusHandle,
    rows: Vec<Row>,
    title: SharedString,
    /// The selected row; `rows.len()` is "New workspace".
    selected: usize,
    renaming: Option<(WorkspaceId, Entity<TextInput>, [Subscription; 2])>,
    /// The rows scroll when there are many; the selected one stays in view.
    scroll: gpui::ScrollHandle,
}

impl EventEmitter<SwitcherEvent> for Switcher {}

impl Focusable for Switcher {
    fn focus_handle(&self, cx: &App) -> FocusHandle {
        match &self.renaming {
            Some((_, input, _)) => input.focus_handle(cx),
            None => self.focus.clone(),
        }
    }
}

impl Switcher {
    /// `rename`: start with that workspace's name being edited (a new one).
    pub fn new(rows: Vec<Row>, title: SharedString, rename: Option<WorkspaceId>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let selected = rows.iter().position(|r| r.current).unwrap_or(0);
        let mut this = Self { focus: cx.focus_handle(), rows, title, selected, renaming: None, scroll: gpui::ScrollHandle::new() };
        match rename {
            Some(id) => this.start_rename(id, window, cx),
            None => {
                this.scroll_selected();
                this.focus.focus(window, cx);
            }
        }
        this
    }

    fn scroll_selected(&self) {
        if self.selected < self.rows.len() {
            self.scroll.scroll_to_item(self.selected);
        }
    }

    /// The workspaces changed while it's open.
    pub fn set_rows(&mut self, rows: Vec<Row>, cx: &mut Context<'_, Self>) {
        let before = self.selected;
        let selected = self.rows.get(self.selected).map(|r| r.id);
        let on_new = self.selected >= self.rows.len();
        self.rows = rows;
        self.selected = match selected {
            _ if on_new => self.rows.len(),
            Some(id) => self.rows.iter().position(|r| r.id == id).unwrap_or(self.selected.min(self.rows.len())),
            None => self.selected.min(self.rows.len()),
        };
        if self.renaming.as_ref().is_some_and(|(id, _, _)| !self.rows.iter().any(|r| r.id == *id)) {
            self.renaming = None;
        }
        if self.selected != before {
            self.scroll_selected();
        }
        cx.notify();
    }

    pub fn start_rename(&mut self, id: WorkspaceId, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(at) = self.rows.iter().position(|r| r.id == id) else { return };
        self.selected = at;
        self.scroll_selected();
        let name = self.rows[at].name.clone();
        let input = cx.new(|cx| {
            let mut input = TextInput::new("Workspace name", name, cx);
            input.select_all_text(cx);
            input
        });
        let submitted = cx.subscribe_in(&input, window, |this, _, ev: &TextInputEvent, window, cx| {
            if let TextInputEvent::Submitted(_) = ev {
                this.finish_rename(true, window, cx);
            }
        });
        let focus = input.focus_handle(cx);
        let blurred = cx.on_blur(&focus, window, |this, window, cx| this.finish_rename(true, window, cx));
        focus.focus(window, cx);
        self.renaming = Some((id, input, [submitted, blurred]));
        cx.notify();
    }

    fn finish_rename(&mut self, keep: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((id, input, _)) = self.renaming.take() else { return };
        let name = input.read(cx).text().trim().to_string();
        if keep && !name.is_empty() && self.rows.iter().any(|r| r.id == id && r.name != name) {
            if let Some(r) = self.rows.iter_mut().find(|r| r.id == id) {
                r.name = name.clone();
            }
            cx.emit(SwitcherEvent::Rename(id, name));
        }
        self.focus.focus(window, cx);
        cx.notify();
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.renaming.is_some() {
            if ev.keystroke.key == "escape" {
                self.finish_rename(false, window, cx);
                cx.stop_propagation();
            }
            return;
        }
        let n = self.rows.len() + 1;
        match ev.keystroke.key.as_str() {
            "up" => self.selected = (self.selected + n - 1) % n,
            "down" | "tab" => self.selected = (self.selected + 1) % n,
            "home" => self.selected = 0,
            "end" => self.selected = n - 1,
            "enter" => self.pick(self.selected, cx),
            "escape" => cx.emit(SwitcherEvent::Dismiss),
            "f2" => {
                if let Some(id) = self.rows.get(self.selected).map(|r| r.id) {
                    self.start_rename(id, window, cx);
                }
            }
            "delete" => {
                if let Some(id) = self.rows.get(self.selected).map(|r| r.id) {
                    cx.emit(SwitcherEvent::Close(id));
                }
            }
            _ => return,
        }
        self.scroll_selected();
        cx.stop_propagation();
        cx.notify();
    }

    fn pick(&mut self, at: usize, cx: &mut Context<'_, Self>) {
        match self.rows.get(at) {
            Some(r) => cx.emit(SwitcherEvent::Switch(r.id)),
            None => cx.emit(SwitcherEvent::New),
        }
    }

    fn row(&self, at: usize, r: &Row, ui: Ui, cx: &mut Context<'_, Self>) -> AnyElement {
        let id = r.id;
        let selected = at == self.selected;
        let name: AnyElement = match &self.renaming {
            Some((rid, input, _)) if *rid == id => div().flex_1().min_w_0().child(input.clone()).into_any_element(),
            _ => div()
                .flex_1()
                .min_w_0()
                .overflow_hidden()
                .text_ellipsis()
                .whitespace_nowrap()
                .when(r.current, |d| d.font_weight(gpui::FontWeight::SEMIBOLD))
                .child(r.name.clone())
                .into_any_element(),
        };
        let tabs = if r.tabs == 1 { "1 tab".to_string() } else { format!("{} tabs", r.tabs) };
        let c = Colors::get(cx);
        let mark = r.mark.map(|m| {
            let (what, color) = activity_look(m, c);
            div().id(("ws-mark", id)).size(px(7.)).rounded(px(radius::pill())).bg(color).tooltip(tooltip(what))
        });
        div()
            .id(("ws-row", id))
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .px(px(8.))
            .rounded(px(radius::of(radius::CONTROL - 2.)))
            .cursor_pointer()
            .when(selected, |d| d.bg(ui.accent_soft))
            .hover(|s| s.bg(ui.surface_hover))
            .child(div().w(px(14.)).flex_none().when(r.current, |d| d.child(Icon::Check.svg().size(px(13.)).text_color(ui.accent_text))))
            .child(name)
            .children(mark)
            .children(r.hosts.clone().map(|h| {
                div()
                    .flex_none()
                    .max_w(px(110.))
                    .overflow_hidden()
                    .text_ellipsis()
                    .whitespace_nowrap()
                    .text_size(px(text::CAPTION))
                    .text_color(ui.faint)
                    .child(h)
            }))
            .when(r.elsewhere, |d| {
                d.child(
                    div()
                        .id(("ws-elsewhere", id))
                        .flex_none()
                        .tooltip(tooltip("Another window shows it"))
                        .child(Icon::AppWindow.svg().size(px(13.)).text_color(ui.muted)),
                )
            })
            .child(div().flex_none().text_size(px(text::CAPTION)).text_color(ui.muted).child(tabs))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                let current = this.rows.get(at).is_some_and(|r| r.current);
                if ev.click_count() == 2 {
                    this.start_rename(id, window, cx);
                } else if !current && this.renaming.as_ref().is_none_or(|(rid, _, _)| *rid != id) {
                    // The current one stays: a second click renames it.
                    this.selected = at;
                    this.pick(at, cx);
                } else {
                    this.selected = at;
                    cx.notify();
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, _, cx| {
                    this.selected = at;
                    cx.emit(SwitcherEvent::Menu(id, ev.position));
                    cx.stop_propagation();
                }),
            )
            .into_any_element()
    }
}

impl Render for Switcher {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        let rows: Vec<AnyElement> = self.rows.clone().iter().enumerate().map(|(at, r)| self.row(at, r, ui, cx)).collect();
        let new_at = self.rows.len();
        let new = div()
            .id("ws-new")
            .flex()
            .items_center()
            .gap(px(8.))
            .h(px(30.))
            .px(px(8.))
            .rounded(px(radius::of(radius::CONTROL - 2.)))
            .cursor_pointer()
            .text_color(ui.muted)
            .when(self.selected == new_at, |d| d.bg(ui.accent_soft).text_color(ui.text))
            .hover(|s| s.bg(ui.surface_hover).text_color(ui.text))
            .child(div().w(px(14.)).flex_none().child(Icon::Plus.svg().size(px(13.)).text_color(ui.muted)))
            .child("New workspace")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(SwitcherEvent::New)));
        div()
            .id("workspace-switcher")
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .occlude()
            .w(px(300.))
            .p(px(4.))
            .flex()
            .flex_col()
            .bg(ui.menu)
            .rounded(px(crate::ui::style::Elevation::Menu.radius()))
            .shadow(crate::ui::style::Elevation::Menu.shadow(ui))
            .font_family(cx.global::<AppSettings>().ui_font.clone())
            .text_size(px(text::LABEL))
            .text_color(ui.text)
            .child(
                div()
                    .px(px(8.))
                    .pt(px(6.))
                    .pb(px(4.))
                    .font_weight(gpui::FontWeight::SEMIBOLD)
                    .text_color(ui.muted)
                    .child(self.title.clone()),
            )
            .child(div().id("ws-rows").flex().flex_col().max_h(px(360.)).overflow_y_scroll().track_scroll(&self.scroll).children(rows))
            .child(div().h(px(1.)).mx(px(6.)).my(px(4.)).bg(ui.divider))
            .child(new)
            .child(
                div()
                    .px(px(8.))
                    .pt(px(4.))
                    .pb(px(4.))
                    .text_size(px(text::CAPTION))
                    .text_color(ui.faint)
                    .child("Enter switches · F2 renames · right-click for more"),
            )
    }
}

impl Workspace {
    /// The rows for the window's workspaces, and the switcher's title.
    fn switcher_rows(&self) -> (Vec<Row>, SharedString) {
        let current = self.current_name();
        let conns = self.known_conns();
        let label = |c: &std::sync::Arc<goatty_client::Connection>| super::groups::host_label(&crate::session::Spawner::Daemon(c.clone()));
        let rows = self
            .named_workspaces()
            .into_iter()
            .map(|g| {
                let is_current = current.as_deref() == Some(g.name.as_str());
                let shown_here = |c: &std::sync::Arc<goatty_client::Connection>, id: WorkspaceId| {
                    self.shown_index(c).is_some_and(|i| self.shown[i].id == id)
                };
                let tabs =
                    g.members
                        .iter()
                        .map(|(c, w)| {
                            if shown_here(c, w.id) {
                                self.tabs.iter().filter(|t| super::sync::on_conn(t, c)).count() as u32
                            } else {
                                w.tabs
                            }
                        })
                        .sum();
                let hosts = (conns.len() > 1).then(|| {
                    let names: Vec<String> =
                        g.members.iter().filter(|(c, w)| w.tabs > 0 || shown_here(c, w.id)).map(|(c, _)| label(c)).collect();
                    names.join(", ")
                });
                Row {
                    id: g.key(),
                    name: g.name.clone(),
                    tabs,
                    hosts: hosts.filter(|h| !h.is_empty()),
                    current: is_current,
                    elsewhere: g.members.iter().any(|(c, w)| w.views > u32::from(shown_here(c, w.id))),
                    mark: if is_current { None } else { g.members.iter().filter_map(|(c, w)| self.parked_activity(c, w.id)).max() },
                }
            })
            .collect();
        let title = match conns.as_slice() {
            [one] => format!("Workspaces on {}", label(one)),
            _ => "Workspaces".to_string(),
        };
        (rows, title.into())
    }

    /// The workspace named by switcher row `key`.
    fn group_name(&self, key: WorkspaceId) -> Option<String> {
        self.named_workspaces().into_iter().find(|g| g.key() == key).map(|g| g.name)
    }

    /// Whether the chip shows: there's more than one workspace.
    pub(super) fn shows_workspaces(&self) -> bool {
        self.active_shown().is_some() && self.named_workspaces().len() > 1
    }

    /// Open the switcher (`rename`: with that workspace's name being edited).
    pub(super) fn open_switcher(&mut self, rename: Option<WorkspaceId>, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.known_conns().is_empty() {
            let toast = crate::toast::Toast::info("No workspaces here").body("This tab isn't kept by a goattyd (or is still connecting).");
            crate::toast::show_in(window, cx, toast.key("workspace.switch"));
            return;
        }
        let (rows, title) = self.switcher_rows();
        self.close_palette(window, cx);
        let view = cx.new(|cx| Switcher::new(rows, title, rename, window, cx));
        let sub = cx.subscribe_in(&view, window, |this, _, ev: &SwitcherEvent, window, cx| this.on_switcher_event(ev, window, cx));
        self.switcher = Some(OpenSwitcher { view, opened: std::time::Instant::now(), _subscription: sub });
        cx.notify();
    }

    pub(super) fn close_switcher(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.switcher.take().is_some() {
            self.focus_active(window, cx);
            cx.notify();
        }
    }

    /// The workspaces changed: an open switcher follows.
    pub(super) fn refresh_switcher(&mut self, cx: &mut Context<'_, Self>) {
        if self.switcher.is_none() {
            return;
        }
        if self.known_conns().is_empty() {
            self.switcher = None;
            return;
        }
        let (rows, _) = self.switcher_rows();
        if let Some(open) = &self.switcher {
            open.view.clone().update(cx, |s, cx| s.set_rows(rows, cx));
        }
    }

    fn on_switcher_event(&mut self, ev: &SwitcherEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let named = |this: &Self, key: WorkspaceId| this.group_name(key);
        match ev {
            SwitcherEvent::Switch(key) => {
                self.close_switcher(window, cx);
                if let Some(name) = named(self, *key) {
                    self.switch_group(&name, window, cx);
                }
            }
            SwitcherEvent::New => {
                self.close_switcher(window, cx);
                self.new_workspace(window, cx);
            }
            SwitcherEvent::Rename(key, new) => {
                if let Some(name) = named(self, *key) {
                    self.rename_group(&name, new.clone(), window, cx);
                }
            }
            SwitcherEvent::Close(key) => {
                if let Some(name) = named(self, *key) {
                    self.close_workspace(&name, window, cx);
                }
            }
            SwitcherEvent::Menu(key, at) => {
                if let Some(name) = named(self, *key) {
                    self.open_workspace_menu(name, *at, window, cx);
                }
            }
            SwitcherEvent::Dismiss => self.close_switcher(window, cx),
        }
    }

    /// Open workspace `name` in a new window (another window showing it),
    /// with its tabs on every host.
    pub(super) fn open_workspace_in_new_window(&mut self, name: &str, cx: &mut Context<'_, Self>) {
        use super::reopen::{HostRecord, SavedHost, WindowRecord};
        let Some(g) = self.named_workspaces().into_iter().find(|g| g.name == name) else { return };
        let active = self.active_tab().and_then(|t| t.host.as_ref()).and_then(crate::session::Spawner::connection).cloned();
        let mut members: Vec<_> = g.members.iter().filter(|(_, w)| w.tabs > 0).collect();
        if members.is_empty() {
            members = g.members.iter().take(1).collect();
        }
        let hosts: Vec<HostRecord> = members
            .iter()
            .filter_map(|(c, w)| Some(HostRecord { host: SavedHost::of(c.endpoint())?, workspace: w.id, active_tab: None }))
            .collect();
        let initial = if hosts.len() == members.len() && !hosts.is_empty() {
            let at = members.iter().position(|(c, _)| active.as_ref().is_some_and(|a| std::sync::Arc::ptr_eq(a, c))).unwrap_or(0);
            let record = WindowRecord { pid: std::process::id(), key: super::reopen::new_key(), hosts, active: at, window: None };
            crate::app::Initial::Reopen(record, Vec::new())
        } else {
            // A host a window record can't name: the workspace there alone.
            let Some((conn, w)) = members.first() else { return };
            crate::app::Initial::Connect(crate::connect::ConnectPlan {
                endpoint: conn.endpoint().clone(),
                mode: crate::session::AttachMode::Join(Some(w.id)),
                initial_links: Vec::new(),
                plain: false,
                conn: Some(conn.clone()),
                join: None,
                active_tab: None,
                run: None,
            })
        };
        cx.defer(move |cx| crate::app::open_terminal_window(cx, initial, Vec::new()));
    }

    /// The chip that names the active host's workspace and opens the
    /// switcher (`vertical`: at the top of the sidebar).
    pub(super) fn workspace_chip(&self, vertical: bool, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        if !self.shows_workspaces() {
            return None;
        }
        let c = Colors::get(cx);
        let name = self.current_name()?;
        // Something happened in a workspace this window keeps in the background.
        let mark = self
            .named_workspaces()
            .iter()
            .filter(|g| g.name != name)
            .flat_map(|g| g.members.iter().filter_map(|(conn, w)| self.parked_activity(conn, w.id)))
            .max();
        let open = self.switcher.is_some();
        let chip = div()
            .id("workspace-chip")
            .flex_none()
            .flex()
            .items_center()
            .gap(px(6.))
            .px(px(8.))
            .h(px(if vertical { 28. } else { 26. }))
            .rounded(px(radius::of(radius::CONTROL)))
            .cursor_pointer()
            .border_1()
            .border_color(c.edge)
            .text_size(px(text::LABEL))
            .text_color(c.ui.text)
            .when(open, |d| d.bg(c.hover))
            .hover(|s| s.bg(c.hover))
            .tooltip(tooltip("Workspace: click to switch, double-click to rename"))
            .child(Icon::Rows2.svg().size(px(13.)).text_color(c.ui.muted))
            .child(div().max_w(px(160.)).overflow_hidden().text_ellipsis().whitespace_nowrap().child(name))
            .children(mark.map(|m| div().size(px(6.)).rounded(px(radius::pill())).bg(activity_look(m, c).1)))
            .child(Icon::ChevronsUpDown.svg().size(px(12.)).text_color(c.ui.muted))
            .on_click(cx.listener(|this, ev: &gpui::ClickEvent, window, cx| {
                if ev.click_count() == 2 {
                    let key = this.current_name().map(|n| super::across::group_key(&n));
                    this.open_switcher(key, window, cx);
                } else if this.switcher.is_some() {
                    this.close_switcher(window, cx);
                } else {
                    this.open_switcher(None, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    if let Some(name) = this.current_name() {
                        this.open_workspace_menu(name, ev.position, window, cx);
                    }
                }),
            );
        let wrap = div().flex_none().flex().items_center();
        Some(
            if vertical {
                wrap.px(px(8.)).pt(px(8.)).pb(px(2.)).child(chip.w_full())
            } else {
                wrap.h_full().pl(px(6.)).pr(px(2.)).child(chip)
            }
            .into_any_element(),
        )
    }

    /// About how wide the chip is in the tab bar (0 without one), for
    /// sharing the strip between the tabs.
    pub(super) fn chip_width(&self) -> f32 {
        if !self.shows_workspaces() {
            return 0.0;
        }
        let name = self.current_name().unwrap_or_default();
        // Icon, gaps, padding and the chevron around the (cut) name.
        (name.chars().count().min(24) as f32 * 7.5).min(160.0) + 64.0
    }

    /// The open switcher, under the chip, over a backdrop that closes it.
    pub(super) fn render_switcher(&self, vertical: bool, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let view = &self.switcher.as_ref()?.view;
        let top = if vertical { 48. } else { 42. };
        let close = |this: &mut Self, ev: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<'_, Self>| {
            // The chip's double-click: its second click lands here.
            let double =
                ev.click_count >= 2 && this.switcher.as_ref().is_some_and(|s| s.opened.elapsed() < std::time::Duration::from_millis(600));
            match this.switcher.as_ref() {
                Some(s) if double => {
                    if let Some(key) = this.current_name().map(|n| super::across::group_key(&n)) {
                        s.view.clone().update(cx, |v, cx| v.start_rename(key, window, cx));
                    }
                }
                _ => this.close_switcher(window, cx),
            }
        };
        let backdrop = div()
            .id("workspace-switcher-backdrop")
            .absolute()
            .inset_0()
            .occlude()
            .on_mouse_down(MouseButton::Left, cx.listener(close))
            .on_mouse_down(MouseButton::Right, cx.listener(close));
        Some(
            div()
                .absolute()
                .inset_0()
                .child(gpui::deferred(backdrop).with_priority(1))
                .child(gpui::deferred(div().absolute().top(px(top)).left(px(8.)).child(view.clone())).with_priority(2))
                .into_any_element(),
        )
    }
}
