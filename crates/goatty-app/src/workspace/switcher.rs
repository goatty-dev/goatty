//! The workspace switcher (#215): the chip at the start of the tab bar (at
//! the top of the sidebar with vertical tabs) that names the window's
//! multi-host workspace, and the popover it opens. Both appear once there are
//! two or more workspaces.
//!
//! Each row is one multi-host workspace (keyed by [`WorkspaceUid`]), showing
//! its total tab count across hosts, the hosts it spans (when more than one),
//! a mark for what happened in background tabs, and whether another window
//! shows it. Arrows and Enter switch, F2 or a double-click renames in place,
//! Delete closes, the context menu has Rename / Open in new window / Close,
//! and the last row makes a new one.

use goatty_proto::WorkspaceUid;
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

/// One multi-host workspace in the list.
#[derive(Debug, Clone, PartialEq)]
pub struct Row {
    pub uid: WorkspaceUid,
    pub name: String,
    pub tabs: u32,
    /// The hosts it spans, when the workspace or app spans more than one host.
    pub hosts: Option<String>,
    /// The one this window shows.
    pub current: bool,
    /// Another window shows it.
    pub elsewhere: bool,
    /// What happened in it while this window kept it in the background.
    pub mark: Option<Activity>,
}

pub enum SwitcherEvent {
    Switch(WorkspaceUid),
    New,
    Rename(WorkspaceUid, String),
    Close(WorkspaceUid),
    Menu(WorkspaceUid, Point<Pixels>),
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
    renaming: Option<(WorkspaceUid, Entity<TextInput>, [Subscription; 2])>,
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
    pub fn new(rows: Vec<Row>, title: SharedString, rename: Option<WorkspaceUid>, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let selected = rows.iter().position(|r| r.current).unwrap_or(0);
        let mut this = Self { focus: cx.focus_handle(), rows, title, selected, renaming: None, scroll: gpui::ScrollHandle::new() };
        match rename {
            Some(uid) => this.start_rename(uid, window, cx),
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
        let selected = self.rows.get(self.selected).map(|r| r.uid);
        let on_new = self.selected >= self.rows.len();
        self.rows = rows;
        self.selected = match selected {
            _ if on_new => self.rows.len(),
            Some(uid) => self.rows.iter().position(|r| r.uid == uid).unwrap_or(self.selected.min(self.rows.len())),
            None => self.selected.min(self.rows.len()),
        };
        if self.renaming.as_ref().is_some_and(|(uid, _, _)| !self.rows.iter().any(|r| r.uid == *uid)) {
            self.renaming = None;
        }
        if self.selected != before {
            self.scroll_selected();
        }
        cx.notify();
    }

    pub fn start_rename(&mut self, uid: WorkspaceUid, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(at) = self.rows.iter().position(|r| r.uid == uid) else { return };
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
        self.renaming = Some((uid, input, [submitted, blurred]));
        cx.notify();
    }

    fn finish_rename(&mut self, keep: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some((uid, input, _)) = self.renaming.take() else { return };
        let name = input.read(cx).text().trim().to_string();
        if keep && !name.is_empty() && self.rows.iter().any(|r| r.uid == uid && r.name != name) {
            if let Some(r) = self.rows.iter_mut().find(|r| r.uid == uid) {
                r.name = name.clone();
            }
            cx.emit(SwitcherEvent::Rename(uid, name));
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
                if let Some(uid) = self.rows.get(self.selected).map(|r| r.uid) {
                    self.start_rename(uid, window, cx);
                }
            }
            "delete" => {
                if let Some(uid) = self.rows.get(self.selected).map(|r| r.uid) {
                    cx.emit(SwitcherEvent::Close(uid));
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
            Some(r) => cx.emit(SwitcherEvent::Switch(r.uid)),
            None => cx.emit(SwitcherEvent::New),
        }
    }

    fn row(&self, at: usize, r: &Row, ui: Ui, cx: &mut Context<'_, Self>) -> AnyElement {
        let uid = r.uid;
        let elem_id = (uid.0 as u64) ^ ((uid.0 >> 64) as u64);
        let selected = at == self.selected;
        let name: AnyElement = match &self.renaming {
            Some((rid, input, _)) if *rid == uid => div().flex_1().min_w_0().child(input.clone()).into_any_element(),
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
        let tabs = if r.tabs == 0 {
            String::new()
        } else if r.tabs == 1 {
            "1 tab".to_string()
        } else {
            format!("{} tabs", r.tabs)
        };
        let c = Colors::get(cx);
        let mark = r.mark.map(|m| {
            let (what, color) = activity_look(m, c);
            div().id(("ws-mark", elem_id)).size(px(7.)).rounded(px(radius::pill())).bg(color).tooltip(tooltip(what))
        });
        div()
            .id(("ws-row", elem_id))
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
                        .id(("ws-elsewhere", elem_id))
                        .flex_none()
                        .tooltip(tooltip("Another window shows it"))
                        .child(Icon::AppWindow.svg().size(px(13.)).text_color(ui.muted)),
                )
            })
            .when(!tabs.is_empty(), |d| d.child(div().flex_none().text_size(px(text::CAPTION)).text_color(ui.muted).child(tabs)))
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                let current = this.rows.get(at).is_some_and(|r| r.current);
                if ev.click_count() == 2 {
                    this.start_rename(uid, window, cx);
                } else if !current && this.renaming.as_ref().is_none_or(|(rid, _, _)| *rid != uid) {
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
                    cx.emit(SwitcherEvent::Menu(uid, ev.position));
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
    /// The rows for all multi-host workspaces, and the switcher's title.
    fn switcher_rows(&self, cx: &App) -> (Vec<Row>, SharedString) {
        let current = self.current_uid();
        let summaries = self.workspace_summaries(cx);
        let label_conn = |c: &std::sync::Arc<goatty_client::Connection>| {
            if c.endpoint().is_local() { super::groups::LOCAL_LABEL.to_string() } else { c.endpoint().label().to_string() }
        };
        let label_saved = |h: &super::reopen::SavedHost| match h {
            super::reopen::SavedHost::Local => super::groups::LOCAL_LABEL.to_string(),
            super::reopen::SavedHost::Ssh { host } => host.clone(),
            super::reopen::SavedHost::Tailnet { name, .. } => name.clone(),
            super::reopen::SavedHost::Wsl { distro } => distro.clone(),
        };

        // Determine whether multiple hosts exist across workspaces.
        let mut distinct_hosts: Vec<String> = Vec::new();
        for s in &summaries {
            for (c, _) in &s.live_members {
                let l = label_conn(c);
                if !distinct_hosts.contains(&l) {
                    distinct_hosts.push(l);
                }
            }
            for h in &s.saved_hosts {
                let l = label_saved(h);
                if !distinct_hosts.contains(&l) {
                    distinct_hosts.push(l);
                }
            }
            for p in &s.peers {
                if !distinct_hosts.contains(&p.label) {
                    distinct_hosts.push(p.label.clone());
                }
            }
        }
        let multi_host = distinct_hosts.len() > 1;

        let rows = summaries
            .into_iter()
            .map(|s| {
                let is_current = current == Some(s.uid);
                let shown_here = |c: &std::sync::Arc<goatty_client::Connection>, id: goatty_proto::WorkspaceId| {
                    self.shown_index(c).is_some_and(|i| self.shown[i].id == id)
                };
                let tabs: u32 =
                    s.live_members
                        .iter()
                        .map(|(c, w)| {
                            if shown_here(c, w.id) {
                                self.tabs.iter().filter(|t| super::sync::on_conn(t, c)).count() as u32
                            } else {
                                w.tabs
                            }
                        })
                        .sum();
                let hosts = multi_host.then(|| {
                    let mut names: Vec<String> = Vec::new();
                    for (c, w) in &s.live_members {
                        if w.tabs > 0 || shown_here(c, w.id) {
                            let l = label_conn(c);
                            if !names.contains(&l) {
                                names.push(l);
                            }
                        }
                    }
                    for h in &s.saved_hosts {
                        let l = label_saved(h);
                        if !names.contains(&l) {
                            names.push(l);
                        }
                    }
                    for p in &s.peers {
                        if !names.contains(&p.label) {
                            names.push(p.label.clone());
                        }
                    }
                    names.join(", ")
                });
                Row {
                    uid: s.uid,
                    name: s.name,
                    tabs,
                    hosts: hosts.filter(|h| !h.is_empty()),
                    current: is_current,
                    elsewhere: s.live_members.iter().any(|(c, w)| w.views > u32::from(shown_here(c, w.id))),
                    mark: if is_current { None } else { s.live_members.iter().filter_map(|(c, w)| self.parked_activity(c, w.id)).max() },
                }
            })
            .collect();

        let title = match distinct_hosts.as_slice() {
            [one] if one == super::groups::LOCAL_LABEL => "Workspaces on this computer".to_string(),
            [one] => format!("Workspaces on {one}"),
            _ => "Workspaces".to_string(),
        };
        (rows, title.into())
    }

    /// Whether the chip shows: there are two or more workspaces.
    pub(super) fn shows_workspaces(&self, cx: &App) -> bool {
        self.current_uid().is_some() && self.workspace_summaries(cx).len() > 1
    }

    /// Open the switcher (`rename`: with that workspace's name being edited).
    pub(super) fn open_switcher(&mut self, rename: Option<WorkspaceUid>, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.current_uid().is_none() && self.workspace_summaries(cx).is_empty() {
            let toast = crate::toast::Toast::info("No workspaces here").body("This tab isn't kept by a goattyd (or is still connecting).");
            crate::toast::show_in(window, cx, toast.key("workspace.switch"));
            return;
        }
        let (rows, title) = self.switcher_rows(cx);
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
        let (rows, _) = self.switcher_rows(cx);
        if rows.is_empty() {
            self.switcher = None;
            return;
        }
        if let Some(open) = &self.switcher {
            open.view.clone().update(cx, |s, cx| s.set_rows(rows, cx));
        }
    }

    fn on_switcher_event(&mut self, ev: &SwitcherEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        match ev {
            SwitcherEvent::Switch(uid) => {
                let uid = *uid;
                self.close_switcher(window, cx);
                self.switch_workspace_uid(uid, window, cx);
            }
            SwitcherEvent::New => {
                self.close_switcher(window, cx);
                self.new_workspace(window, cx);
            }
            SwitcherEvent::Rename(uid, name) => self.rename_workspace_uid(*uid, name.clone(), window, cx),
            SwitcherEvent::Close(uid) => {
                let uid = *uid;
                self.close_workspace_uid(uid, window, cx);
            }
            SwitcherEvent::Menu(uid, at) => self.open_workspace_menu(*uid, *at, window, cx),
            SwitcherEvent::Dismiss => self.close_switcher(window, cx),
        }
    }

    /// The chip that names the window's workspace and opens the switcher,
    /// shaped for where it sits: in the modern tab bar a borderless button
    /// as tall as the background tabs, in the compact bar a full-height
    /// cell closed off by a line, and at the top of the sidebar a row lined
    /// up with the tab rows under it (`ChipPlace`).
    pub(super) fn workspace_chip(&self, place: ChipPlace, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        if !self.shows_workspaces(cx) {
            return None;
        }
        let cur = self.current_uid()?;
        let c = Colors::get(cx);
        let name = self.current_name(cx)?;
        // Something happened in a workspace this window keeps in the background.
        let mark = self
            .workspace_summaries(cx)
            .iter()
            .filter(|s| s.uid != cur)
            .flat_map(|s| s.live_members.iter().filter_map(|(conn, w)| self.parked_activity(conn, w.id)))
            .max();
        let open = self.switcher.is_some();
        let slot = self.chip_bounds.clone();
        let (icon, chevron) = match place {
            ChipPlace::Modern => (14., 12.),
            ChipPlace::Compact => (12., 11.),
            ChipPlace::Sidebar => (16., 12.),
        };
        let label = div()
            .min_w_0()
            .overflow_hidden()
            .text_ellipsis()
            .whitespace_nowrap()
            .font_weight(gpui::FontWeight::MEDIUM)
            .when(place != ChipPlace::Sidebar, |d| d.max_w(px(160.)))
            .when(place == ChipPlace::Sidebar, |d| d.flex_1())
            .child(name);
        let chevron = Icon::ChevronsUpDown.svg().flex_none().size(px(chevron)).text_color(c.ui.muted);
        let chip = div()
            .id("workspace-chip")
            .flex_none()
            .flex()
            .items_center()
            .cursor_pointer()
            .text_color(c.ui.text)
            .when(open, |d| d.bg(c.hover))
            .hover(|s| s.bg(c.hover))
            .tooltip(tooltip("Workspace: click to switch, double-click to rename"))
            // Where it is, for the switcher that opens under it.
            .child(gpui::canvas(move |bounds, _, _| slot.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0())
            .child(Icon::Rows2.svg().flex_none().size(px(icon)).text_color(c.ui.muted))
            .child(label)
            .children(mark.map(|m| div().flex_none().size(px(6.)).rounded(px(radius::pill())).bg(activity_look(m, c).1)));
        let chip = match place {
            // Like the + button beside the tabs: as tall as a background
            // tab, on the same line, with a rounded hover.
            ChipPlace::Modern => chip
                .h(px(super::tab_bar::MODERN_BACK_HEIGHT))
                .pl(px(8.))
                .pr(px(6.))
                .gap(px(6.))
                .rounded(px(radius::of(6.)))
                .text_size(px(text::LABEL))
                .child(chevron),
            // A cell of the bar, like a compact tab, closed off by a line.
            ChipPlace::Compact => chip.h_full().pl(px(10.)).pr(px(8.)).gap(px(6.)).text_size(px(12.)).child(chevron),
            // A row like the tabs and "New tab" under it: the icon in the
            // tabs' icon column, the chevron where the new-tab menu's is.
            ChipPlace::Sidebar => chip
                .w_full()
                .h(px(34.))
                .pl(px(10.))
                .pr(px(6.))
                .gap(px(10.))
                .rounded(px(radius::of(radius::CONTROL)))
                .text_size(px(text::LABEL))
                .child(div().flex_none().size(px(22.)).flex().items_center().justify_center().child(chevron)),
        };
        let chip = chip
            .on_click(cx.listener(|this, ev: &gpui::ClickEvent, window, cx| {
                if ev.click_count() == 2 {
                    let uid = this.current_uid();
                    this.open_switcher(uid, window, cx);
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
                    if let Some(uid) = this.current_uid() {
                        this.open_workspace_menu(uid, ev.position, window, cx);
                    }
                }),
            );
        let line = super::tab_bar::seam(c);
        Some(match place {
            // A short line apart from the tabs, like the ones between them.
            ChipPlace::Modern => div()
                .flex_none()
                .flex()
                .items_center()
                .h(px(super::tab_bar::MODERN_BACK_HEIGHT))
                .mb(px(super::tab_bar::MODERN_LIFT))
                .child(chip)
                .child(div().flex_none().ml(px(6.)).mr(px(2.)).w(px(1.)).h(px(16.)).bg(c.ui.text.opacity(0.12)))
                .into_any_element(),
            ChipPlace::Compact => div().flex_none().flex().h_full().border_r_1().border_color(line).child(chip).into_any_element(),
            ChipPlace::Sidebar => div()
                .flex_none()
                .flex()
                .flex_col()
                .child(chip)
                .child(div().flex_none().h(px(1.)).mx(px(10.)).my(px(6.)).bg(line))
                .into_any_element(),
        })
    }

    /// About how wide the chip is in the tab bar (0 without one), for
    /// sharing the strip between the tabs.
    pub(super) fn chip_width(&self, cx: &App) -> f32 {
        if !self.shows_workspaces(cx) {
            return 0.0;
        }
        let name = self.current_name(cx).unwrap_or_default();
        // Icon, gaps, padding and the chevron around the (cut) name.
        (name.chars().count().min(24) as f32 * 7.5).min(160.0) + 64.0
    }

    /// The open switcher, under the chip, over a backdrop that closes it.
    pub(super) fn render_switcher(&self, vertical: bool, cx: &mut Context<'_, Self>) -> Option<AnyElement> {
        let view = &self.switcher.as_ref()?.view;
        // Under the chip, lined up with its left edge (the switcher only
        // opens from a chip or a shortcut; without a chip, at the top left).
        let at = self.chip_bounds.get().map_or_else(
            || gpui::point(px(8.), px(if vertical { 48. } else { 42. })),
            // Never flush against the window's edge (the compact bar's chip starts at 0).
            |b| gpui::point(b.left().max(px(6.)), b.bottom() + px(4.)),
        );
        let close = |this: &mut Self, ev: &gpui::MouseDownEvent, window: &mut Window, cx: &mut Context<'_, Self>| {
            // The chip's double-click: its second click lands here.
            let double =
                ev.click_count >= 2 && this.switcher.as_ref().is_some_and(|s| s.opened.elapsed() < std::time::Duration::from_millis(600));
            match this.switcher.as_ref() {
                Some(s) if double => {
                    if let Some(uid) = this.current_uid() {
                        s.view.clone().update(cx, |v, cx| v.start_rename(uid, window, cx));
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
                .child(
                    gpui::deferred(gpui::anchored().position(at).snap_to_window_with_margin(px(8.)).child(view.clone())).with_priority(2),
                )
                .into_any_element(),
        )
    }
}

/// Where the workspace chip sits, which decides its shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ChipPlace {
    /// In the modern tab bar.
    Modern,
    /// In the compact tab bar.
    Compact,
    /// At the top of the unfolded tab sidebar.
    Sidebar,
}
