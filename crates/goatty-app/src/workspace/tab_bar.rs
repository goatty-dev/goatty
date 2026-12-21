//! The tabs, drawn by goatty (not the window manager). This module draws
//! the horizontal strip in two styles (`tabs.style`) and holds what every
//! style shares; the vertical style is in `sidebar`.
//!
//! - **modern**: browser-like. Background tabs are quiet text that floats
//!   above the bar's bottom edge, a rounded pill on hover, with faint
//!   dividers between them. The active tab has the terminal's background,
//!   rounded top corners and flared bottom ones, so it merges into the
//!   panes. Icon, title, close button (always on the active tab, on hover
//!   for the others), a + button.
//! - **compact**: one line of small monospace text, kitty-style: number,
//!   icon and title. The active tab has the terminal's background (it
//!   merges into the panes) and an accent-colored number.
//!
//! Every style: click to switch, middle-click to close, double-click to
//! rename, right-click for the tab's menu (`menu`), double-click the
//! empty space for a new tab (or, when goatty draws the title bar, to
//! maximize: the bar is the title bar then, see `chrome`). A settings
//! button sits at the end. Dragging a tab moves it live: the others make
//! room as it passes their middle (`gestures::reorder_target`). With
//! `tabs.scroll_to_switch` the mouse wheel over the tabs switches tabs;
//! otherwise it scrolls tabs that don't fit. Shift+wheel and sideways
//! swipes always scroll them. Tabs that don't fit fade out at the strip's
//! edges, with arrows on both sides to page through them and a list of all
//! tabs after them. The active tab is always scrolled into view, with its
//! host group's chip when it's the group's first tab. The strip glides
//! wherever it scrolls (`STRIP_GLIDE`; a trackpad moves it directly), and
//! on a switch the active tab's highlight glides over from the tab before
//! while the new tab's panes fade in (`tab_motion`, #659); with reduced
//! motion all of it jumps. A background tab shows what happened in it since it
//! was last shown (#122, `tabs.mark_bell` / `tabs.mark_activity`): a bell,
//! or a dot for a finished command (red when it failed) or for new output.
//!
//! Coding agents (#205, `crate::agent`) show their logo as the tab's icon
//! and their state in place of the activity mark: a spinner while working
//! (and a progress line along the tab's bottom when they say how far
//! along; OSC 9;4 progress bars show there too), a pulsing badge in the
//! warning color while they wait for the user (the tab is tinted too, when
//! in the background), a check or a cross when done or failed, until the
//! tab is looked at. Hovering the mark tells what the agent said.
//!
//! With tabs on several hosts (`groups`), each host's tabs follow a chip
//! with the host's name, like a browser's tab groups (#253): solid in the
//! host's color while the group is open, with a line in that color along
//! the bar's bottom edge joining the chip to the group's background tabs;
//! folded, a tinted chip with the number of tabs and their activity.
//! Click the chip to fold, right-click for the host's menu.

use std::time::{Duration, Instant};

use goatty_config::TabStyle;
use gpui::{
    Animation, AnimationExt, AnyElement, App, Context, DragMoveEvent, Hsla, InteractiveElement, IntoElement, MouseButton, ParentElement,
    Render, ScrollDelta, ScrollEvent, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::*, px, rgb,
};

use goatty_term::{ProgressState, StatusState};

use super::gestures::{Wheel, reorder_target};
use super::groups::{Group, StripItem};
use super::icons::{IconColor, icon_for};
use super::switcher::ChipPlace;
use super::tab_detail::{self, Detail, Facts};
use super::{DraggedTab, Tab, Workspace, marks, tab_motion};
use super::{backdrop, chrome};
use crate::actions::{NewTab, OpenSettings};
use crate::agent::{self, AgentStatus, Identity};
use crate::settings::AppSettings;
use crate::terminal::Activity;
use crate::ui::controls::{reveal_on_group_hover, tooltip};
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, radius, text};

const MODERN_HEIGHT: f32 = 40.0;
/// The active modern tab, which reaches down into the panes.
const MODERN_TAB_HEIGHT: f32 = 34.0;
/// Background modern tabs, which float above the bar's bottom edge.
pub(super) const MODERN_BACK_HEIGHT: f32 = 28.0;
/// How far the active modern tab's bottom corners curve out.
const FLARE: f32 = 8.0;
/// The flares' curve at the current roundness: never wider than the room
/// they have, and flat when corners are square.
fn flare_radius() -> f32 {
    radius::of(FLARE).min(FLARE)
}
/// The active tab's shape, also for the see-through bar's fill.
fn active_modern() -> backdrop::TabShape {
    backdrop::TabShape { radius: px(radius::of(10.)), flare: px(flare_radius()) }
}
fn active_compact() -> backdrop::TabShape {
    backdrop::TabShape { radius: px(radius::of(4.)), flare: px(0.) }
}
/// How far background modern tabs float above the bar's bottom edge.
pub(super) const MODERN_LIFT: f32 = MODERN_TAB_HEIGHT - MODERN_BACK_HEIGHT - 2.0;
const COMPACT_HEIGHT: f32 = 26.0;
/// Modern tabs share the strip down to this width; then it scrolls.
const MIN_TAB: f32 = 96.0;
const MAX_TAB: f32 = 220.0;
/// Narrower modern tabs only show a close button when active.
const NARROW_TAB: f32 = 120.0;

/// Colors of the tabs, from the theme.
#[derive(Clone, Copy)]
pub(crate) struct Colors {
    pub ui: Ui,
    /// Behind the tabs: the strip, the sidebar, the frame around the card.
    pub bar: Hsla,
    /// The terminal's background (the active tab).
    pub terminal: Hsla,
    pub hover: Hsla,
    /// A faint line around raised things (the active tab in the sidebar,
    /// the panes card): lighter in dark themes, darker in light ones.
    pub edge: Hsla,
    /// The fills above (`bar`, `terminal`, `hover`) are see-through:
    /// `terminal.opacity` with `terminal.translucent_chrome` (#415). Each
    /// spot of the window then gets exactly one fill (see `backdrop`), as
    /// stacked translucent fills would show darker.
    pub translucent: bool,
}

impl Colors {
    pub fn get(cx: &App) -> Self {
        let ui = Ui::get(cx);
        let colors = &cx.global::<AppSettings>().colors;
        let terminal: Hsla = rgb(colors.background.0).into();
        // Darker than the terminal in dark themes (lighter when the terminal
        // is near black and can't get darker), a bit greyer in light ones.
        let bar = if colors.is_dark() {
            let l = if terminal.l < 0.06 { terminal.l + 0.045 } else { terminal.l * 0.6 };
            Hsla { l, ..terminal }
        } else {
            Hsla { l: (terminal.l - 0.06).max(0.0), ..terminal }
        };
        // Between the bar and the terminal: a hovered tab never outshines the active one.
        let hover = if colors.is_dark() { Hsla { l: (bar.l + 0.03).min(1.0), ..bar } } else { Hsla { l: (bar.l - 0.05).max(0.0), ..bar } };
        let edge = ui.text.opacity(if colors.is_dark() { 0.07 } else { 0.1 });
        let opacity = crate::window_effects::WindowEffects::current(cx).chrome_opacity(&cx.global::<AppSettings>().client.terminal);
        let see_through = |c: Hsla| c.opacity(opacity);
        Self { ui, bar: see_through(bar), terminal: see_through(terminal), hover: see_through(hover), edge, translucent: opacity < 1.0 }
    }

    /// `color` fully opaque: lines that meet or cross others (the seam,
    /// outlines, group lines), where translucent ones would show darker
    /// overlaps.
    pub fn solid(color: Hsla) -> Hsla {
        Hsla { a: 1.0, ..color }
    }

    pub fn icon(&self, color: IconColor, cx: &App) -> Hsla {
        match color {
            IconColor::Text => self.ui.text,
            IconColor::Ansi(i) => rgb(cx.global::<AppSettings>().colors.ansi[i as usize % 16].0).into(),
        }
    }
}

impl DraggedTab {
    /// Update the card's exact dimensions from the tab's painted hitbox so
    /// GPUI's `mouse_position - cursor_offset` anchors the card pixel-exact
    /// under the user's grab point.
    pub(super) fn with_size(mut self, size: gpui::Size<gpui::Pixels>) -> Self {
        let (w, h) = (f32::from(size.width), f32::from(size.height));
        if w > 1.0 && h > 1.0 {
            self.look = match self.look {
                super::TabDragLook::Modern { .. } => super::TabDragLook::Modern { width: w, height: h },
                super::TabDragLook::Compact { .. } => super::TabDragLook::Compact { width: w, height: h },
                super::TabDragLook::Sidebar { .. } => super::TabDragLook::Sidebar { width: w, height: h },
                super::TabDragLook::Rail { .. } => super::TabDragLook::Rail { size: w.max(h) },
            };
        }
        self
    }

    pub(super) fn size(&self) -> (f32, f32) {
        match self.look {
            super::TabDragLook::Modern { width, height }
            | super::TabDragLook::Compact { width, height }
            | super::TabDragLook::Sidebar { width, height } => (width, height),
            super::TabDragLook::Rail { size } => (size, size),
        }
    }

    fn icon_element(&self, size: f32, c: Colors, fallback: impl FnOnce() -> AnyElement) -> AnyElement {
        if self.connecting {
            return Icon::Loader.show(|s| s.size(px(size)).text_color(c.ui.muted));
        }
        if let Some(agent) = &self.agent {
            return agent.logo().element(size, c.ui.text);
        }
        if let Some((glyph, color)) = self.icon {
            return div()
                .flex_none()
                .w(px(size + 2.))
                .flex()
                .justify_center()
                .font(crate::fonts::icons())
                .text_size(px(size))
                .line_height(px(size + 2.))
                .text_color(color)
                .child(SharedString::from(glyph.to_string()))
                .into_any_element();
        }
        fallback()
    }

    fn static_marker(&self, size: f32, c: Colors) -> Option<AnyElement> {
        if let Some(status) = &self.status {
            let color = status_color(status.state, c);
            let icon = status.icon().unwrap_or(Icon::Bot);
            return Some(match status.state {
                StatusState::Blocked => div()
                    .flex_none()
                    .size(px(size + 6.))
                    .rounded(px(radius::pill()))
                    .bg(color.opacity(0.2))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon.svg().size(px(size - 1.)).text_color(color))
                    .into_any_element(),
                _ => div()
                    .flex_none()
                    .size(px(size))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(icon.svg().size(px(size)).text_color(color))
                    .into_any_element(),
            });
        }
        let activity = self.activity?;
        let (_, color) = activity_look(activity, c);
        let mark = match activity {
            Activity::Bell => Icon::Bell.svg().size(px(size)).text_color(color).into_any_element(),
            _ => div().size(px(size * 0.55)).rounded(px(radius::pill())).bg(color).into_any_element(),
        };
        Some(div().flex_none().size(px(size)).flex().items_center().justify_center().child(mark).into_any_element())
    }

    /// Render the dragged tab matching its exact original tab style (Sidebar,
    /// Rail, Modern, or Compact) with soft floating elevation and zero cursor
    /// offset. Used both inside the source window (`Render`) and as a live
    /// cross-window cursor preview inside another goatty window.
    pub(super) fn render_card(&self, cx: &App) -> AnyElement {
        let c = Colors::get(cx);
        let ui_font = cx.global::<AppSettings>().ui_font.clone();
        let shadow = crate::ui::style::Elevation::Menu.shadow(c.ui);
        let card_bg = Colors::solid(c.terminal);
        let card_border = self.group.map(|g| g.opacity(0.65)).unwrap_or(c.edge);

        match self.look {
            super::TabDragLook::Sidebar { width, height } => {
                let icon = self.icon_element(15.0, c, || Icon::Terminal.svg().size(px(15.)).text_color(c.ui.muted).into_any_element());
                let doing = self.status.as_ref().filter(|s| matches!(s.state, StatusState::Working | StatusState::Blocked)).map(|s| {
                    let words = s.details(60).map(|d| format!("{} · {d}", s.summary())).unwrap_or_else(|| s.summary());
                    let color = if s.state == StatusState::Blocked { status_color(s.state, c) } else { c.ui.muted };
                    div().min_w_0().truncate().text_color(color).child(SharedString::from(words)).into_any_element()
                });
                let second = doing.unwrap_or_else(|| super::sidebar::detail_line(&self.detail, c));
                let marker = self.static_marker(13.0, c);
                let panes = (self.panes > 1).then(|| pane_count(self.panes, c));
                let close = div()
                    .flex_none()
                    .size(px(22.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::Close.svg().size(px(22. * 0.66)).text_color(c.ui.muted.opacity(0.75)));
                let text = div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .flex()
                            .min_w_0()
                            .text_size(px(text::LABEL))
                            .child(div().flex_1().min_w_0().truncate().child(self.label.clone())),
                    )
                    .child(div().flex().min_w_0().text_size(px(text::CAPTION)).child(second));
                div()
                    .flex()
                    .items_center()
                    .w(px(width))
                    .h(px(height))
                    .py(px(4.))
                    .pl(px(9.))
                    .pr(px(5.))
                    .gap(px(super::sidebar::TAB_GAP))
                    .rounded(px(radius::of(radius::CONTROL)))
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_border)
                    .shadow(shadow)
                    .font_family(ui_font)
                    .text_color(c.ui.text)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(icon)
                    .child(text)
                    .children(marker)
                    .children(panes)
                    .child(close)
                    .into_any_element()
            }
            super::TabDragLook::Rail { size } => {
                let letter = self.label.chars().find(|ch| ch.is_alphanumeric()).unwrap_or('~').to_uppercase().to_string();
                let icon = self.icon_element(17.0, c, || {
                    div()
                        .text_size(px(text::BODY))
                        .font_weight(gpui::FontWeight::SEMIBOLD)
                        .text_color(c.ui.muted)
                        .child(SharedString::from(letter))
                        .into_any_element()
                });
                let badge = self.status.as_ref().map(|s| super::sidebar::rail_badge(s.state, s.icon(), c));
                let dot = self.activity.filter(|_| badge.is_none()).map(|a| {
                    div()
                        .absolute()
                        .top(px(3.))
                        .right(px(3.))
                        .size(px(9.))
                        .rounded(px(radius::pill()))
                        .border_2()
                        .border_color(Colors::solid(c.bar))
                        .bg(activity_look(a, c).1)
                });
                div()
                    .relative()
                    .flex()
                    .items_center()
                    .justify_center()
                    .size(px(size))
                    .rounded(px(radius::of(radius::CONTROL)))
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_border)
                    .shadow(shadow)
                    .font_family(ui_font)
                    .child(icon)
                    .children(dot)
                    .children(badge)
                    .into_any_element()
            }
            super::TabDragLook::Modern { width, height } => {
                let icon = self.icon_element(14.0, c, || Icon::Terminal.svg().size(px(14.)).text_color(c.ui.muted).into_any_element());
                let marker = self.static_marker(13.0, c);
                let panes = (self.panes > 1).then(|| pane_count(self.panes, c));
                let close = div()
                    .flex_none()
                    .size(px(18.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::Close.svg().size(px(18. * 0.66)).text_color(c.ui.muted.opacity(0.75)));
                div()
                    .flex()
                    .items_center()
                    .w(px(width))
                    .h(px(height))
                    .pl(px(10.))
                    .pr(px(6.))
                    .gap(px(if width < NARROW_TAB { 6. } else { 8. }))
                    .rounded(px(radius::of(radius::CONTROL)))
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_border)
                    .shadow(shadow)
                    .font_family(ui_font)
                    .text_size(px(text::LABEL))
                    .text_color(c.ui.text)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(icon)
                    .child(div().flex_1().min_w_0().truncate().child(self.label.clone()))
                    .children(marker)
                    .children(panes)
                    .child(close)
                    .into_any_element()
            }
            super::TabDragLook::Compact { width, height } => {
                let mono = cx.global::<AppSettings>().client.font.family.clone().unwrap_or_else(|| "monospace".into());
                let icon = if self.connecting {
                    Some(Icon::Loader.show(|s| s.size(px(12.)).text_color(c.ui.muted)))
                } else if let Some(agent) = &self.agent {
                    Some(agent.logo().element(12.0, c.ui.text))
                } else {
                    self.icon.map(|(glyph, color)| {
                        div()
                            .flex_none()
                            .w(px(14.))
                            .flex()
                            .justify_center()
                            .font(crate::fonts::icons())
                            .text_size(px(12.))
                            .line_height(px(14.))
                            .text_color(color)
                            .child(SharedString::from(glyph.to_string()))
                            .into_any_element()
                    })
                };
                let marker = self.static_marker(11.0, c);
                let number = SharedString::from(format!("{}", self.index + 1));
                let number_color = self.group.unwrap_or(c.ui.accent_text);
                div()
                    .flex()
                    .items_center()
                    .w(px(width))
                    .h(px(height))
                    .px(px(10.))
                    .gap(px(6.))
                    .rounded(px(radius::of(4.)))
                    .bg(card_bg)
                    .border_1()
                    .border_color(card_border)
                    .shadow(shadow)
                    .font_family(mono)
                    .text_size(px(12.))
                    .text_color(c.ui.text)
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(div().flex_none().text_color(number_color).child(number))
                    .children(icon)
                    .child(div().flex_1().min_w_0().truncate().child(self.label.clone()))
                    .children(marker)
                    .when(self.panes > 1, |d| {
                        d.child(div().flex_none().opacity(0.7).child(SharedString::from(format!("[{}]", self.panes))))
                    })
                    .into_any_element()
            }
        }
    }
}

/// The tab under the pointer while dragging: an exact floating copy of the
/// tab in its current style, anchored pixel-exact at the cursor grab point.
impl Render for DraggedTab {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        self.render_card(cx)
    }
}

/// What one tab shows.
pub(super) struct TabView {
    pub index: usize,
    pub id: u64,
    pub label: SharedString,
    pub active: bool,
    pub process: Option<String>,
    pub panes: usize,
    /// What happened in it while in the background.
    pub activity: Option<Activity>,
    /// The coding agent in its focused pane (its logo is the tab's icon).
    pub agent: Option<Identity>,
    /// The most important agent status among its panes (not idle).
    pub status: Option<AgentStatus>,
    /// How far along the focused pane's work is (an agent's progress, else
    /// an OSC 9;4 progress bar).
    pub progress: Option<Bar>,
    /// The sidebar's second line (`tab_detail`): never empty.
    pub detail: Detail,
    /// Still connecting (no session yet).
    pub connecting: bool,
    /// Being dragged: drawn faded where it is.
    pub dragged: bool,
    /// Its host group's color, when tabs are grouped by host.
    pub group: Option<Hsla>,
    /// The first tab of its host group (the group's line starts here).
    pub group_start: bool,
    /// The last tab of its host group (the group's line ends here).
    pub group_end: bool,
    /// Drawn after another background tab: a faint divider between them.
    pub divider: bool,
    /// Right after / right before the active tab in the strip (a group's
    /// line makes room for its flared corners).
    pub prev_active: bool,
    pub next_active: bool,
    /// Active, and its highlight is still gliding here from the tab shown
    /// before (`tab_motion`): it doesn't paint its own.
    pub gliding: bool,
}

/// A progress line: how full, or moving when it can't tell.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Bar {
    /// `0.0..=1.0`, `None` while indeterminate.
    pub fill: Option<f32>,
    pub look: BarLook,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum BarLook {
    Normal,
    Error,
    Paused,
}

/// Which way tabs are laid out (for dragging).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Axis {
    Row,
    Column,
}

/// Where the window's tabs were drawn this frame (by tab id, in the order
/// drawn), for a tab dropped in from another window (`handoff`).
pub(super) type TabRects = std::rc::Rc<std::cell::RefCell<Vec<(u64, gpui::Bounds<gpui::Pixels>, Axis)>>>;

/// Put in a tab: records its un-slid layout bounds in `rects`.
fn record_tab(rects: TabRects, id: u64, axis: Axis, slide: f32) -> impl IntoElement {
    gpui::canvas(
        move |mut bounds, _, _| {
            if slide != 0.0 {
                match axis {
                    Axis::Row => bounds.origin.x -= px(slide),
                    Axis::Column => bounds.origin.y -= px(slide),
                }
            }
            rects.borrow_mut().push((id, bounds, axis));
        },
        |_, _, _, _| {},
    )
    .absolute()
    .inset_0()
}

/// How long the strip takes to glide wherever it scrolls to: the arrows,
/// a wheel notch, the active tab coming into view (#659).
pub(super) const STRIP_GLIDE: Duration = Duration::from_millis(180);

/// A wheel line in px when the wheel scrolls the strip (a notch is three
/// lines: about a narrow tab).
const PIXELS_PER_LINE: f32 = 30.0;
/// How far tabs fade out at an edge with more tabs beyond it.
const FADE: f32 = 20.0;

/// The scroll offset that shows `start..end` (unscrolled) within
/// `lo..hi`, moving as little as it can from `offset`; the start wins when
/// it doesn't fit.
fn reveal(start: f32, end: f32, lo: f32, hi: f32, offset: f32) -> f32 {
    if start + offset < lo {
        lo - start
    } else if end + offset > hi {
        (hi - end).max(lo - start)
    } else {
        offset
    }
}

/// Which way along the strip.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Scroll {
    Back,
    Forward,
}

/// Whether the strip has tabs out of view before and after what it shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Overflow {
    back: bool,
    forward: bool,
}

impl Overflow {
    /// From the strip's last layout.
    fn of(scroll: &gpui::ScrollHandle) -> Self {
        Self::at(f32::from(scroll.offset().x), f32::from(scroll.max_offset().x))
    }

    /// At scroll `offset` (`0` down to `-max`) of at most `max`.
    fn at(offset: f32, max: f32) -> Self {
        // Half a pixel of slack: layout rounds.
        if max <= 0.5 {
            return Self::default();
        }
        Self { back: offset < -0.5, forward: offset > -max + 0.5 }
    }

    fn any(self) -> bool {
        self.back || self.forward
    }
}

/// The bar's color fading out over the tabs at the strip's `side` edge.
fn edge_fade(side: Scroll, c: Colors) -> impl IntoElement {
    let (from, to) = (gpui::linear_color_stop(c.bar, 0.0), gpui::linear_color_stop(c.bar.opacity(0.0), 1.0));
    let fade = div().absolute().top_0().bottom_0().w(px(FADE));
    match side {
        Scroll::Back => fade.left_0().bg(gpui::linear_gradient(90., from, to)),
        Scroll::Forward => fade.right_0().bg(gpui::linear_gradient(270., from, to)),
    }
}

/// Renders again when the strip's overflow differs from `shown`: render
/// reads the last layout, and a resize, new tab or scroll-into-view only
/// lands in the layout after it.
fn watch_overflow(scroll: gpui::ScrollHandle, shown: Overflow) -> impl IntoElement {
    gpui::canvas(
        move |_, window, _| {
            if Overflow::of(&scroll) != shown {
                window.request_animation_frame();
            }
        },
        |_, _, _, _| {},
    )
    .absolute()
    .size_0()
}

/// The horizontal tab bar's height in `style`.
pub(super) fn bar_height(style: TabStyle) -> f32 {
    if style == TabStyle::Compact { COMPACT_HEIGHT } else { MODERN_HEIGHT }
}

impl Workspace {
    pub(super) fn current_tab_axis(&self, cx: &App) -> Axis {
        if cx.global::<AppSettings>().client.tabs.style == TabStyle::Vertical { Axis::Column } else { Axis::Row }
    }

    pub(super) fn tab_gap(&self, cx: &App) -> f32 {
        let tabs = &cx.global::<AppSettings>().client.tabs;
        match tabs.style {
            TabStyle::Vertical if tabs.sidebar_collapsed => super::sidebar::RAIL_GAP,
            TabStyle::Vertical => super::sidebar::ROW_GAP,
            TabStyle::Modern => 2.0,
            TabStyle::Compact => 0.0,
        }
    }

    fn tab_slide_offset(&self, id: u64) -> f32 {
        self.tab_slides.get(&id).map_or(0.0, |s| s.offset(Instant::now()))
    }

    /// Animated drop-target slot shown in a target window when a tab from
    /// another window hovers over its tab bar or sidebar.
    pub(super) fn render_drop_placeholder(&self, look: super::TabDragLook, progress: f32, c: Colors) -> AnyElement {
        let p = progress.clamp(0.0, 1.0);
        let fill = c.ui.accent.opacity(0.11 * p);
        let border = c.ui.accent.opacity(0.45 * p);
        match look {
            super::TabDragLook::Sidebar { height, .. } => div()
                .flex_none()
                .w_full()
                .h(px((height * p).max(2.0)))
                .rounded(px(radius::of(radius::CONTROL)))
                .bg(fill)
                .border_1()
                .border_color(border)
                .into_any_element(),
            super::TabDragLook::Rail { size } => div()
                .flex_none()
                .w(px(size))
                .h(px((size * p).max(2.0)))
                .rounded(px(radius::of(radius::CONTROL)))
                .bg(fill)
                .border_1()
                .border_color(border)
                .into_any_element(),
            super::TabDragLook::Modern { width, .. } => div()
                .flex_none()
                .w(px((width * p).max(4.0)))
                .h(px(MODERN_BACK_HEIGHT))
                .mb(px(MODERN_LIFT))
                .rounded(px(radius::of(radius::CONTROL - 2.)))
                .bg(fill)
                .border_1()
                .border_color(border)
                .into_any_element(),
            super::TabDragLook::Compact { width, .. } => div()
                .flex_none()
                .w(px((width * p).max(4.0)))
                .h(px(COMPACT_HEIGHT - 4.0))
                .my(px(2.0))
                .rounded(px(radius::of(4.)))
                .bg(fill)
                .border_1()
                .border_color(border)
                .into_any_element(),
        }
    }

    pub(super) fn render_tab_bar(&self, window: &mut Window, cx: &mut Context<'_, Self>) -> AnyElement {
        let strip = self.strip_items(cx);
        let c = Colors::get(cx);
        let style = cx.global::<AppSettings>().client.tabs.style;
        let modern = style != TabStyle::Compact;
        // The active tab records itself during prepaint, if it's shown.
        self.active_tab_slot.set(None);
        let (labels, tabs) = strip.iter().fold((0.0, 0), |(l, t), i| match i {
            StripItem::Group(g) => (l + group_label_width(g), t),
            StripItem::Tab(_) => (l, t + 1),
        });
        let active_at = strip.iter().position(|i| matches!(i, StripItem::Tab(t) if t.active));
        let bar = self.caption;
        let win_bar = bar == chrome::Caption::Windows;
        let csd = self.has_custom_title_bar(window);
        let control = if modern { 24.0 } else { 18.0 };
        let left = chrome::window_buttons(chrome::Side::Left, control, bar, c, window, cx);
        let right = chrome::window_buttons(chrome::Side::Right, control, bar, c, window, cx);
        // The settings button, the new-tab menu's chevron, and the window
        // buttons when goatty draws them.
        let chrome_room = 32.0 + 12.0 + chrome::buttons_width(control, bar, window, cx) + self.chip_width(cx);
        let room = f32::from(window.viewport_size().width) - chrome::frame_width(window) - labels - chrome_room;
        let width = modern_tab_width(room, tabs);
        let height = if modern { MODERN_HEIGHT } else { COMPACT_HEIGHT };
        let overflow = Overflow::of(self.tab_scroll.handle());
        // The highlight as it glides between tabs: like the active tab.
        let glide = tab_motion::Look::Tab {
            shape: if modern { active_modern() } else { active_compact() },
            // See-through, the bar's fill draws the flares around it.
            flares: !c.translucent,
            line: strip
                .iter()
                .find_map(|i| match i {
                    StripItem::Tab(t) if t.active => Some(outline(t, c)),
                    _ => None,
                })
                .map_or((px(0.), c.terminal), |(w, line)| (px(w), line)),
        };
        let incoming_drop = super::handoff::incoming_hover_for(self.window_id, cx).and_then(|h| {
            let slot = h.slot?;
            let progress = h.slot_entered.map_or(1.0, |t| super::gestures::drop_slot_progress(t, Instant::now()));
            let look = if modern {
                super::TabDragLook::Modern { width, height: MODERN_BACK_HEIGHT }
            } else {
                super::TabDragLook::Compact { width: h.dragged.size().0.clamp(80.0, 220.0), height: COMPACT_HEIGHT }
            };
            Some((slot, self.render_drop_placeholder(look, progress, c)))
        });
        // A divider goes between two background tabs, never next to the
        // active one or a group's label.
        let mut after_tab = false;
        let mut items: Vec<AnyElement> = Vec::with_capacity(strip.len() + usize::from(incoming_drop.is_some()));
        let mut pending_drop = incoming_drop;
        for (at, item) in strip.into_iter().enumerate() {
            let next_active = active_at == Some(at + 1);
            match item {
                StripItem::Group(g) => {
                    after_tab = false;
                    items.push(self.group_label(g, modern, at == 0, next_active, c, cx));
                }
                StripItem::Tab(mut t) => {
                    if pending_drop.as_ref().is_some_and(|(slot, _)| *slot == t.index)
                        && let Some((_, placeholder)) = pending_drop.take()
                    {
                        items.push(placeholder);
                    }
                    t.divider = after_tab && !t.active;
                    t.prev_active = at > 0 && active_at == Some(at - 1);
                    t.next_active = next_active;
                    after_tab = !t.active;
                    items.push(if modern { self.modern_tab(t, width, c, cx) } else { self.compact_tab(t, c, cx) });
                }
            }
        }
        if let Some((_, placeholder)) = pending_drop {
            items.push(placeholder);
        }
        let new_tab = div()
            .id("tab-new")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(c.ui.muted)
            .hover(|s| s.bg(c.hover).text_color(c.ui.text))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(NewTab), cx))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_new_tab_menu(ev.position, window, cx);
                }),
            );
        let new_tab = if modern {
            new_tab.w(px(26.)).h(px(28.)).rounded_l(px(radius::of(6.))).child(Icon::Plus.svg().size(px(15.)).text_color(c.ui.muted))
        } else {
            new_tab.h_full().pl(px(10.)).pr(px(6.)).child("+")
        };
        // Where else a new tab can go: the same menu as a right click on +.
        let more = div()
            .id("tab-new-more")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .child(Icon::ChevronDown.svg().size(px(if modern { 12. } else { 11. })).text_color(c.ui.muted))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_new_tab_menu(ev.position, window, cx);
                }),
            );
        let more = if modern { more.w(px(16.)).h(px(28.)).rounded_r(px(radius::of(6.))) } else { more.h_full().pl(px(2.)).pr(px(6.)) };
        // + and its menu's chevron as one split button.
        let new_tab = div()
            .flex_none()
            .flex()
            .when(modern, |d| d.items_center().mb(px(MODERN_LIFT)))
            .when(!modern, |d| d.h_full())
            .child(new_tab)
            .child(more);
        let settings = div()
            .id("tab-settings")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .text_color(c.ui.muted)
            .hover(|s| s.bg(c.hover))
            .tooltip(tooltip("Settings"))
            .on_click(|_, window, cx| window.dispatch_action(Box::new(OpenSettings), cx));
        let settings = if modern {
            settings
                .size(px(28.))
                .mb(px(MODERN_LIFT))
                .when(win_bar, |d| d.mr(px(4.)))
                .rounded(px(radius::of(6.)))
                .child(Icon::Sliders.svg().size(px(15.)).text_color(c.ui.muted))
        } else {
            settings.h_full().px(px(8.)).child(Icon::Sliders.svg().size(px(13.)).text_color(c.ui.muted))
        };
        // With goatty's title bar, the empty space is the title bar's.
        let rest = self.tabs_rest("tab-bar-rest", !csd, cx).flex_1().h_full();
        // Some room to grab even when the tabs overflow and scroll.
        let rest = if csd { self.title_bar_area(rest.min_w(px(48.)), window, cx) } else { rest };
        let strip_bounds = self.tab_strip_bounds.clone();
        let bar = div()
            .id("tab-bar")
            .flex_none()
            .h(px(height))
            .w_full()
            .relative()
            .flex()
            .font_family(cx.global::<AppSettings>().ui_font.clone())
            .on_scroll(cx.listener(Self::on_tabs_scroll))
            .child(gpui::canvas(move |bounds, _, _| strip_bounds.set(Some(bounds)), |_, _, _, _| {}).absolute().inset_0())
            .when(modern, |d| d.items_end().pl(px(6.)).when(!win_bar, |d| d.pr(px(6.))).gap(px(2.)))
            .when(!modern, |d| d.items_stretch().text_size(px(12.)))
            .map(|d| {
                if c.translucent {
                    let shape = if modern { active_modern() } else { active_compact() };
                    d.child(backdrop::tab_bar(self.active_tab_slot.clone(), shape, chrome::top_radii(window), c.bar, c.terminal, seam(c)))
                } else {
                    // The seam to the panes, which the active tab opens.
                    d.bg(c.bar).child(div().absolute().bottom_0().left_0().right_0().h(px(1.)).bg(seam(c)))
                }
            })
            .children(chrome::traffic_light_room(bar, window, cx))
            .children(left)
            .children(self.workspace_chip(if modern { ChipPlace::Modern } else { ChipPlace::Compact }, cx))
            .when(overflow.any(), |d| d.child(self.strip_arrow(Scroll::Back, overflow.back, modern, c, cx)))
            .child(
                div()
                    .relative()
                    .flex()
                    .min_w_0()
                    .flex_shrink(1.)
                    .h_full()
                    // Under the tabs, and not one of the strip's items.
                    .child(self.tab_motion.highlight(glide, c.terminal))
                    .child(self.tab_scroll.keep_alive())
                    .child(
                        // The tabs scroll sideways when they don't fit.
                        div()
                            .id("tab-strip")
                            .flex()
                            .min_w_0()
                            .flex_shrink(1.)
                            .h_full()
                            .overflow_x_scroll()
                            .track_scroll(self.tab_scroll.handle())
                            // Room for the active tab's flared corners.
                            .when(modern, |d| d.items_end().gap(px(2.)).px(px(FLARE)))
                            .children(items)
                            .children(self.ghost_peer_chips(modern, c, cx)),
                    )
                    // More tabs this way.
                    .when(overflow.back, |d| d.child(edge_fade(Scroll::Back, c)))
                    .when(overflow.forward, |d| d.child(edge_fade(Scroll::Forward, c)))
                    .child(watch_overflow(self.tab_scroll.handle().clone(), overflow)),
            )
            .when(overflow.any(), |d| {
                d.child(self.strip_arrow(Scroll::Forward, overflow.forward, modern, c, cx)).child(self.tab_list_button(modern, c, cx))
            })
            .child(new_tab)
            .child(rest)
            .child(settings)
            .children(right);
        chrome::round_top(bar, window).into_any_element()
    }

    /// Build the pill chip for an unconnected/offline peer host, matching
    /// `group_chip`'s exact pill geometry and typography with ghost styling
    /// (tinted outline + link icon + optional tab count badge).
    pub(crate) fn ghost_peer_pill_element(
        idx: usize,
        label: &str,
        tabs: u32,
        offline: bool,
        small: bool,
        c: Colors,
        settings: &AppSettings,
    ) -> gpui::Stateful<gpui::Div> {
        let color = super::groups::host_color(label, settings);
        let tip = if offline {
            format!("{label} is offline — click to retry")
        } else if tabs == 1 {
            format!("{label} (1 tab in this workspace) — click to connect")
        } else if tabs > 1 {
            format!("{label} ({tabs} tabs in this workspace) — click to connect")
        } else {
            format!("{label} — click to connect")
        };
        let badge_size = if small { 13. } else { 16. };
        let count = (tabs > 0).then(|| {
            div()
                .flex_none()
                .min_w(px(badge_size))
                .h(px(badge_size))
                .px(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(radius::pill()))
                .bg(color.opacity(if offline { 0.12 } else { 0.18 }))
                .text_size(px(if small { 9.5 } else { 10.5 }))
                .text_color(if offline { c.ui.muted } else { c.ui.text.opacity(0.85) })
                .child(SharedString::from(tabs.to_string()))
        });
        let icon = if offline { Icon::Server } else { Icon::Link2 };
        let chip = div()
            .id(("ghost-peer", idx))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.))
            .max_w(px(160.))
            .rounded(px(radius::pill()))
            .cursor_pointer()
            .font_family(settings.ui_font.clone())
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(if offline { c.ui.muted } else { c.ui.text.opacity(0.85) })
            .bg(color.opacity(if offline { 0.04 } else { 0.08 }))
            .border_1()
            .border_color(color.opacity(if offline { 0.24 } else { 0.38 }))
            .hover(move |s| s.bg(color.opacity(0.18)).border_color(color.opacity(0.65)))
            .tooltip(tooltip(tip))
            .child(icon.svg().flex_none().size(px(if small { 10. } else { 11. })).text_color(color.opacity(if offline {
                0.55
            } else {
                0.9
            })))
            .child(div().min_w_0().truncate().child(SharedString::from(label.to_string())))
            .children(count);
        if small {
            chip.h(px(19.)).pl(px(6.)).pr(px(if tabs > 0 { 4. } else { 7. })).text_size(px(10.5))
        } else {
            chip.h(px(22.)).pl(px(7.)).pr(px(if tabs > 0 { 4. } else { 9. })).text_size(px(text::CAPTION))
        }
    }

    /// Click-to-connect pills for peer hosts advertised on this workspace that
    /// aren't connected yet (unconnected SSH hosts or offline Tailnet hosts).
    fn ghost_peer_chips(&self, modern: bool, c: Colors, cx: &mut Context<'_, Self>) -> Vec<AnyElement> {
        if self.ghost_peers.is_empty() {
            return Vec::new();
        }
        let settings = cx.global::<AppSettings>();
        self.ghost_peers
            .iter()
            .enumerate()
            .map(|(idx, g)| {
                let hover_group = SharedString::from(format!("ghost-peer-grp-{idx}"));
                let key = g.key.clone();
                let dismiss_key = g.key.clone();
                let dismiss = div()
                    .id(("ghost-peer-dismiss", idx))
                    .flex_none()
                    .size(px(15.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(radius::pill()))
                    .opacity(0.5)
                    .group_hover(hover_group.clone(), |s| s.opacity(1.0))
                    .hover(|s| s.bg(c.ui.text.opacity(0.12)))
                    .tooltip(tooltip("Hide from this workspace"))
                    .child(Icon::Close.svg().size(px(10.)).text_color(c.ui.muted))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.dismiss_ghost_peer(&dismiss_key, cx);
                    }));
                let pill = Self::ghost_peer_pill_element(idx, &g.peer.label, g.peer.tabs, g.offline, !modern, c, settings)
                    .group(hover_group)
                    .pr(px(4.))
                    .child(dismiss)
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.connect_ghost_peer(&key, window, cx);
                    }));
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .when(modern, |d| d.h(px(MODERN_BACK_HEIGHT)).mb(px(MODERN_LIFT)).ml(px(6.)))
                    .when(!modern, |d| d.h_full().ml(px(6.)))
                    .child(pill)
                    .into_any_element()
            })
            .collect()
    }

    /// The empty space after the tabs: double-click for a new tab (with
    /// `new_tab`), drag a tab here to move it to the end.
    pub(super) fn tabs_rest(&self, id: &'static str, new_tab: bool, cx: &mut Context<'_, Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .when(new_tab, |d| {
                d.on_click(|ev, window, cx| {
                    if ev.click_count() == 2 {
                        window.dispatch_action(Box::new(NewTab), cx);
                    }
                })
            })
            .on_drag_move(cx.listener(|this, ev: &DragMoveEvent<DraggedTab>, window, cx| {
                if this.chip_drag_hovered
                    || (this.switcher.is_some() && this.switcher_bounds.get().is_some_and(|b| b.contains(&ev.event.position)))
                {
                    return;
                }
                if !this.moved_unpainted && ev.bounds.contains(&ev.event.position) {
                    let id = ev.drag(cx).id;
                    this.dragging = Some(id);
                    this.move_tab_to(id, usize::MAX, window, cx);
                    this.moved_unpainted = true;
                }
            }))
            .on_drop(cx.listener(|this, d: &DraggedTab, window, cx| this.move_tab_to(d.id, usize::MAX, window, cx)))
    }

    pub(super) fn tab_views(&self, cx: &App) -> Vec<TabView> {
        self.tabs.iter().enumerate().map(|(i, t)| self.tab_view(i, t, cx)).collect()
    }

    fn tab_view(&self, index: usize, tab: &Tab, cx: &App) -> TabView {
        let view = tab.focused_view().map(|v| v.read(cx));
        let process = view.and_then(|v| v.process().map(str::to_string));
        let statuses: Vec<AgentStatus> = tab.panes.iter().filter_map(|p| p.view.read(cx).agent_status(p.seen)).collect();
        let status = agent::most_important(statuses.iter()).cloned();
        let agent = view.and_then(|v| v.agent());
        let progress = view.and_then(|v| {
            let own = v.agent_status(u64::MAX).filter(|s| s.state == StatusState::Working);
            match own.and_then(|s| s.progress) {
                Some(p) => Some(Bar { fill: Some(f32::from(p) / 100.0), look: BarLook::Normal }),
                None => v.program_status().progress.map(|p| Bar {
                    fill: p.percent.filter(|_| p.state != ProgressState::Indeterminate).map(|n| f32::from(n) / 100.0),
                    look: match p.state {
                        ProgressState::Error => BarLook::Error,
                        ProgressState::Paused => BarLook::Paused,
                        _ => BarLook::Normal,
                    },
                }),
            }
        });
        let active = index == self.active;
        // Turning a mark off in the settings hides the ones already there.
        let activity = tab.activity.filter(|&a| !active && marks(&cx.global::<AppSettings>().client.tabs, a));
        let connecting = tab.connecting.is_some();
        let label = self.tab_label(tab, cx);
        let grouped = self.groups_shown(cx);
        let detail = if connecting {
            Detail::note("Connecting…")
        } else {
            let host = view.and_then(|v| v.session().host_label.clone()).or_else(|| match &tab.host {
                Some(crate::session::Spawner::Plain { host, .. }) => Some(host.clone()),
                _ => None,
            });
            let home = std::env::var_os("HOME").map(std::path::PathBuf::from).filter(|_| host.is_none());
            let cwd = view.and_then(|v| v.cwd());
            let (title, title_is_dir) = match (&tab.name, view) {
                (None, Some(v)) => super::pane_title(v),
                _ => (label.clone(), false),
            };
            tab_detail::detail(Facts {
                title: &title,
                title_is_dir,
                cwd: cwd.as_deref(),
                home: home.as_deref(),
                branch: view.and_then(|v| v.git_branch()),
                // A host group's header names it.
                host: host.as_deref().filter(|_| !grouped),
                program: process.as_deref(),
            })
        };
        TabView {
            index,
            id: tab.id,
            label: label.into(),
            active,
            process,
            panes: tab.panes.len(),
            activity,
            agent,
            status,
            progress,
            detail,
            connecting,
            dragged: self.dragging == Some(tab.id) || super::handoff::dragged_tab_id_for(self.window_id, cx) == Some(tab.id),
            group: None,
            group_start: false,
            group_end: false,
            divider: false,
            prev_active: false,
            next_active: false,
            gliding: active && self.tab_motion.gliding(),
        }
    }

    /// The mouse wheel over the tabs: switch tabs (`tabs.scroll_to_switch`),
    /// else scroll the tabs. Shift+wheel and sideways swipes scroll a
    /// horizontal strip that overflows either way, as in browsers.
    pub(super) fn on_tabs_scroll(&mut self, ev: &ScrollEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let tabs = &cx.global::<AppSettings>().client.tabs;
        let switch = tabs.scroll_to_switch;
        let strip = tabs.style != TabStyle::Vertical && Overflow::of(self.tab_scroll.handle()).any();
        let (x, y) = match ev.delta {
            ScrollDelta::Lines(p) => (p.x * PIXELS_PER_LINE, p.y * PIXELS_PER_LINE),
            ScrollDelta::Pixels(p) => (f32::from(p.x), f32::from(p.y)),
        };
        // X11 turns Shift+wheel sideways itself; Wayland and Windows don't.
        let sideways = x.abs() > y.abs();
        if strip && (ev.modifiers.shift || sideways || !switch) {
            cx.stop_propagation();
            let by = if sideways { x } else { y };
            if ev.delta.precise() {
                // Trackpads bring their own inertia: no lag on top.
                let at = f32::from(self.tab_scroll.offset().x);
                let max = f32::from(self.tab_scroll.max_offset().x);
                self.tab_scroll.jump(gpui::Axis::Horizontal, px((at + by).clamp(-max, 0.0)));
                cx.notify();
            } else {
                self.scroll_strip_by(by, window, cx);
            }
            return;
        }
        if !switch {
            return;
        }
        // Not the strip's own scrolling (the active tab stays in view).
        cx.stop_propagation();
        let dominant = |x: f32, y: f32| if y.abs() >= x.abs() { y } else { x };
        let wheel = match ev.delta {
            ScrollDelta::Lines(p) => Wheel::Lines(dominant(p.x, p.y)),
            ScrollDelta::Pixels(p) => Wheel::Pixels(dominant(f32::from(p.x), f32::from(p.y))),
        };
        let steps = self.wheel.feed(wheel, Instant::now());
        if steps != 0 {
            self.step_tab(steps, window, cx);
        }
    }

    /// Glide the horizontal strip by `delta` px (negative: towards the
    /// end), on top of where it was gliding to.
    fn scroll_strip_by(&mut self, delta: f32, window: &mut Window, cx: &mut Context<'_, Self>) {
        let view = cx.entity_id();
        self.tab_scroll.glide_by(gpui::Axis::Horizontal, px(delta), view, window, cx);
    }

    /// Scroll tab `index` into view, clear of the fades at the strip's
    /// edges. The first tab of a host group brings the group's chip along,
    /// and the first and last tabs scroll the strip all the way to its end.
    /// It glides there (`STRIP_GLIDE`).
    pub(super) fn scroll_tab_into_view(&self, index: usize, window: &mut Window, cx: &mut Context<'_, Self>) {
        let at = self.strip_index(index, cx);
        // From the group's chip, when the tab leads its group.
        let from = at.checked_sub(1).filter(|_| self.first_in_group(index, cx)).unwrap_or(at);
        let vertical = cx.global::<AppSettings>().client.tabs.style == TabStyle::Vertical;
        let (scroll, view) = (&self.tab_scroll, cx.entity_id());
        let axis = if vertical { gpui::Axis::Vertical } else { gpui::Axis::Horizontal };
        if !vertical && (from == 0 || at + 1 == self.strip_len(cx)) {
            // Past the strip's padding too, so no fade shows at that end.
            // The glide clamps it to the strip's end, once a tab that was
            // just added is laid out.
            scroll.glide_to(axis, px(if from == 0 { 0.0 } else { -1.0e6 }), view, window, cx);
            return;
        }
        // Where the tabs were last drawn: activating one doesn't move them.
        let (Some(a), Some(b)) = (scroll.handle().bounds_for_item(from), scroll.handle().bounds_for_item(at)) else {
            scroll.stop();
            scroll.handle().scroll_to_item(from);
            return;
        };
        let (bounds, offset) = (scroll.bounds(), scroll.offset());
        let to = if vertical {
            reveal(f32::from(a.top()), f32::from(b.bottom()), f32::from(bounds.top()), f32::from(bounds.bottom()), f32::from(offset.y))
        } else {
            let (lo, hi) = (f32::from(bounds.left()) + FADE, f32::from(bounds.right()) - FADE);
            reveal(f32::from(a.left()), f32::from(b.right()), lo, hi, f32::from(offset.x))
        };
        scroll.glide_to(axis, px(to), view, window, cx);
    }

    /// One of the arrows beside an overflowing strip: pages through the
    /// tabs, faded when there are no more that way.
    fn strip_arrow(&self, dir: Scroll, enabled: bool, modern: bool, c: Colors, cx: &mut Context<'_, Self>) -> AnyElement {
        let (id, icon) = match dir {
            Scroll::Back => ("tab-scroll-back", Icon::ChevronLeft),
            Scroll::Forward => ("tab-scroll-forward", Icon::ChevronRight),
        };
        let arrow = div()
            .id(id)
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .child(icon.svg().size(px(if modern { 14. } else { 12. })).text_color(c.ui.muted.opacity(if enabled { 1.0 } else { 0.3 })))
            .when(enabled, |d| {
                d.cursor_pointer().hover(|s| s.bg(c.hover)).on_click(cx.listener(move |this, _, window, cx| {
                    // Most of a strip's width, so a tab cut at the edge shows whole.
                    let page = f32::from(this.tab_scroll.bounds().size.width) * 0.8;
                    this.scroll_strip_by(if dir == Scroll::Back { page } else { -page }, window, cx);
                }))
            });
        if modern { arrow.w(px(20.)).h(px(28.)).mb(px(MODERN_LIFT)).rounded(px(radius::of(6.))) } else { arrow.h_full().px(px(4.)) }
            .into_any_element()
    }

    /// The list of all tabs, after an overflowing strip.
    fn tab_list_button(&self, modern: bool, c: Colors, cx: &mut Context<'_, Self>) -> AnyElement {
        let button = div()
            .id("tab-list-all")
            .flex_none()
            .flex()
            .items_center()
            .justify_center()
            .cursor_pointer()
            .hover(|s| s.bg(c.hover))
            .tooltip(tooltip("All tabs"))
            .child(Icon::List.svg().size(px(if modern { 14. } else { 12. })).text_color(c.ui.muted))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, ev: &gpui::MouseDownEvent, window, cx| {
                    cx.stop_propagation();
                    this.open_tab_list_menu(ev.position, window, cx);
                }),
            );
        if modern { button.w(px(24.)).h(px(28.)).mb(px(MODERN_LIFT)).rounded(px(radius::of(6.))) } else { button.h_full().px(px(6.)) }
            .into_any_element()
    }

    /// The tab's mark, `size` px across: its agent's state when it has one
    /// to show, else what happened in the background. Hovering it says
    /// what it means.
    pub(super) fn tab_marker(&self, t: &TabView, size: f32, c: Colors) -> Option<AnyElement> {
        tab_mark(t.status.as_ref(), t.activity, t.id, size, c)
    }

    /// The program icon in `size` px, or `None` (unknown program, icons
    /// off). `color` overrides the icon's own color.
    pub(super) fn process_icon(&self, process: Option<&str>, size: f32, color: Option<Hsla>, c: Colors, cx: &App) -> Option<AnyElement> {
        let (glyph, own) = self.process_glyph(process, c, cx)?;
        Some(
            div()
                .flex_none()
                .w(px(size + 2.))
                .flex()
                .justify_center()
                .font(crate::fonts::icons())
                .text_size(px(size))
                .line_height(px(size + 2.))
                .text_color(color.unwrap_or(own))
                .child(SharedString::from(glyph.to_string()))
                .into_any_element(),
        )
    }

    /// The program's glyph and color, unless icons are off or it has none.
    pub(super) fn process_glyph(&self, process: Option<&str>, c: Colors, cx: &App) -> Option<(char, Hsla)> {
        if !cx.global::<AppSettings>().client.tabs.icons {
            return None;
        }
        let icon = icon_for(process?)?;
        Some((icon.glyph, c.icon(icon.color, cx)))
    }

    /// The tab's icon: a spinner while it connects, the agent's logo, the
    /// program's icon, or `fallback`.
    pub(super) fn tab_icon(&self, t: &TabView, size: f32, c: Colors, cx: &App, fallback: impl FnOnce() -> AnyElement) -> AnyElement {
        if t.connecting {
            return Icon::Loader.show(|s| s.size(px(size)).text_color(c.ui.muted));
        }
        if let Some(logo) = self.agent_logo(t, size, c.ui.text, cx) {
            return logo;
        }
        self.process_icon(t.process.as_deref(), size, None, c, cx).unwrap_or_else(fallback)
    }

    /// The tab's agent's logo (unless icons are off), its marks tinted `tint`.
    pub(super) fn agent_logo(&self, t: &TabView, size: f32, tint: Hsla, cx: &App) -> Option<AnyElement> {
        if !cx.global::<AppSettings>().client.tabs.icons {
            return None;
        }
        Some(t.agent.as_ref()?.logo().element(size, tint))
    }

    /// What every style's tab does: switch, close, rename, open its menu,
    /// move while dragged (along `axis`), switch with the wheel.
    pub(super) fn tab_shell(
        &self,
        t: &TabView,
        axis: Axis,
        look: super::TabDragLook,
        cx: &mut Context<'_, Self>,
    ) -> gpui::Stateful<gpui::Div> {
        let (index, id) = (t.index, t.id);
        let c = Colors::get(cx);
        let icons = cx.global::<AppSettings>().client.tabs.icons;
        let drag = DraggedTab {
            id,
            index,
            label: t.label.clone(),
            icon: self.process_glyph(t.process.as_deref(), c, cx),
            agent: t.agent.clone().filter(|_| icons),
            connecting: t.connecting,
            panes: t.panes,
            activity: t.activity,
            status: t.status.clone(),
            detail: t.detail.clone(),
            group: t.group,
            look,
            can_move_cross_window: !t.connecting,
        };
        let slide = if t.dragged { 0.0 } else { self.tab_slide_offset(id) };
        let rects_for_drag = self.tab_rects.clone();
        div()
            .id(gpui::ElementId::NamedInteger("tab".into(), id))
            .group(SharedString::from(format!("tab-{id}")))
            .relative()
            .flex()
            .items_center()
            .min_w_0()
            .cursor_pointer()
            .when(slide != 0.0, |d| match axis {
                Axis::Row => d.left(px(slide)),
                Axis::Column => d.top(px(slide)),
            })
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, _, window, cx| {
                    if this.active != index {
                        this.activate(index, window, cx);
                    }
                }),
            )
            .on_mouse_up(MouseButton::Middle, cx.listener(move |this, _, window, cx| this.close_tab_at(index, window, cx)))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                    this.open_tab_menu(id, ev.position, window, cx);
                    cx.stop_propagation();
                }),
            )
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                if ev.click_count() == 2 {
                    this.start_rename(index, window, cx);
                }
            }))
            .on_scroll(cx.listener(Self::on_tabs_scroll))
            // Where it's drawn (un-slid), for cross-window drops and FLIP deltas.
            .child(record_tab(self.tab_rects.clone(), id, axis, slide))
            .on_drag(drag, move |d, cursor_offset, window, cx| {
                let exact = rects_for_drag.borrow().iter().find(|(tid, _, _)| *tid == d.id).map(|(_, b, _)| b.size);
                let d = match exact {
                    Some(sz) => d.clone().with_size(sz),
                    None => d.clone(),
                };
                super::handoff::begin_drag(d.clone(), cursor_offset, window, cx);
                cx.new(|_| d)
            })
            .external_drag_payload(|d: &DraggedTab, window, cx| super::handoff::wayland_external_payload(d, window, cx))
            .on_drag_move(cx.listener(move |this, ev: &DragMoveEvent<DraggedTab>, window, cx| {
                if this.chip_drag_hovered
                    || (this.switcher.is_some() && this.switcher_bounds.get().is_some_and(|b| b.contains(&ev.event.position)))
                {
                    return;
                }
                // Every tab hears every move: only the one under the pointer
                // acts, and only on bounds from after the last move.
                if this.moved_unpainted || !ev.bounds.contains(&ev.event.position) {
                    return;
                }
                let dragged = ev.drag(cx).id;
                if this.dragging != Some(dragged) {
                    this.dragging = Some(dragged);
                    cx.notify();
                }
                let (Some(from), Some(over)) = (this.tab_index(dragged), this.tab_index(id)) else { return };
                let (pos, start, end) = match axis {
                    Axis::Row => (ev.event.position.x, ev.bounds.left(), ev.bounds.right()),
                    Axis::Column => (ev.event.position.y, ev.bounds.top(), ev.bounds.bottom()),
                };
                if let Some(to) = reorder_target(from, over, f32::from(pos), f32::from(start), f32::from(end)) {
                    this.move_tab_to(dragged, to, window, cx);
                    this.moved_unpainted = true;
                }
            }))
    }

    /// The tab's title.
    pub(super) fn tab_title(&self, t: &TabView) -> AnyElement {
        div().flex_1().min_w_0().truncate().child(t.label.clone()).into_any_element()
    }

    /// The close button, `size` px: always on the active tab, on hover on
    /// the others. Shift+click detaches the tab instead of closing it.
    /// `no_room`: `None`, a hidden button still takes its room (a strip tab
    /// keeps its layout); `Some(gap)` (the row's gap), the title has the room
    /// until the hover.
    pub(super) fn close_button(&self, t: &TabView, size: f32, no_room: Option<f32>, c: Colors, cx: &mut Context<'_, Self>) -> AnyElement {
        let index = t.index;
        let group = SharedString::from(format!("tab-{}", t.id));
        let tip = if self.cannot_detach_tab(index, cx).is_none() { "Close tab (Shift+click: detach)" } else { "Close tab" };
        div()
            .id(gpui::ElementId::NamedInteger("tab-close".into(), t.id))
            .flex_none()
            .size(px(size))
            .rounded(px(radius::of(radius::SMALL)))
            .flex()
            .items_center()
            .justify_center()
            .hover(|s| s.bg(c.ui.text.opacity(0.1)))
            .tooltip(tooltip(tip))
            .child(Icon::Close.svg().size(px(size * 0.66)).text_color(c.ui.muted))
            .map(|d| match no_room {
                _ if t.active => d,
                None => d.invisible().group_hover(group, |s| s.visible()),
                Some(gap) => reveal_on_group_hover(d, group, Some(px(size)), px(gap)),
            })
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                if ev.modifiers().shift {
                    this.detach_tab_at(index, window, cx);
                } else {
                    this.close_tab_at(index, window, cx);
                }
            }))
            .into_any_element()
    }

    fn modern_tab(&self, t: TabView, width: f32, c: Colors, cx: &mut Context<'_, Self>) -> AnyElement {
        let hover_group = SharedString::from(format!("tab-{}", t.id));
        let icon = self.tab_icon(&t, 14.0, c, cx, || Icon::Terminal.svg().size(px(14.)).text_color(c.ui.muted).into_any_element());
        let icon = quiet_icon(icon, t.active, hover_group.clone());
        // Narrow background tabs leave the room to the title (middle-click
        // or the menu still close them).
        let close = (t.active || width >= NARROW_TAB).then(|| self.close_button(&t, 18.0, None, c, cx));
        let title = self.tab_title(&t);
        let marker = self.tab_marker(&t, 13.0, c);
        let waiting = !t.active && is_waiting(&t);
        let panes = (t.panes > 1).then(|| pane_count(t.panes, c));
        let look = super::TabDragLook::Modern { width, height: if t.active { MODERN_TAB_HEIGHT } else { MODERN_BACK_HEIGHT } };
        if t.dragged {
            return self
                .tab_shell(&t, Axis::Row, look, cx)
                .flex_none()
                .w(px(width))
                .h(px(MODERN_BACK_HEIGHT))
                .mb(px(MODERN_LIFT))
                .rounded(px(radius::of(radius::CONTROL - 2.)))
                .bg(c.ui.text.opacity(0.04))
                .border_1()
                .border_color(c.edge)
                .into_any_element();
        }
        let shell = self
            .tab_shell(&t, Axis::Row, look, cx)
            .flex_none()
            .w(px(width))
            .gap(px(if width < NARROW_TAB { 6. } else { 8. }))
            .text_size(px(text::LABEL))
            .child(icon)
            .child(title)
            .children(marker)
            .children(panes)
            .children(close);
        let shell = if t.active {
            // Outlined in its group's color (continuing the group's line up
            // its flared corners and around it), else by the bar's seam; it
            // reaches down and merges into the panes.
            // Its outline takes room: the padding gives it back, so the
            // content sits where a background tab's does (#312).
            // While its highlight glides here, that draws all of it
            // (`tab_motion`).
            let (w, line) = outline(&t, c);
            shell
                .h(px(MODERN_TAB_HEIGHT))
                .pl(px(10. - w))
                .pr(px(6. - w))
                .pb(px(2. + w))
                .rounded_t(active_modern().radius)
                .when(!t.gliding, |d| d.bg(c.terminal))
                .border_t(px(w))
                .border_l(px(w))
                .border_r(px(w))
                .border_color(if t.gliding { gpui::transparent_black() } else { line })
                .text_color(c.ui.text)
                .font_weight(gpui::FontWeight::MEDIUM)
                .child(self.tab_motion.record(self.tab_scroll.handle().clone(), self.active_tab_slot.clone()))
                .when(!t.gliding, |d| d.child(flare(true, w, line, c)).child(flare(false, w, line, c)))
        } else {
            // Background tabs float above the bar's bottom edge, where their
            // group's line runs; the line makes room for the active tab's
            // flared corners next to it.
            let room = FLARE - 2.0 - ACTIVE_GROUP_LINE;
            let left = if t.prev_active { room } else { 0. };
            let right = if t.group_end {
                2.
            } else if t.next_active {
                room
            } else {
                -2.
            };
            shell
                .pl(px(10.))
                .pr(px(6.))
                .h(px(MODERN_BACK_HEIGHT))
                .mb(px(MODERN_LIFT))
                .rounded(px(radius::of(radius::CONTROL - 2.)))
                .text_color(c.ui.muted)
                .hover(|s| s.bg(c.hover).text_color(c.ui.text))
                .when(waiting, |d| d.bg(c.ui.warning.opacity(0.14)).text_color(c.ui.text))
                .when(t.divider, |d| d.child(divider(hover_group, -1.5, c)))
                .when_some(t.group, |d, color| d.child(group_line(color, -MODERN_LIFT, left, right, false, t.group_end)))
        };
        shell.children(t.progress.map(|bar| progress_line(bar, ("tab-progress", t.id), 10.0, c))).into_any_element()
    }

    fn compact_tab(&self, t: TabView, c: Colors, cx: &mut Context<'_, Self>) -> AnyElement {
        let mono = cx.global::<AppSettings>().client.font.family.clone().unwrap_or_else(|| "monospace".into());
        let hover_group = SharedString::from(format!("tab-{}", t.id));
        let fg = if t.active { c.ui.text } else { c.ui.muted };
        let icon = self.agent_logo(&t, 12.0, fg, cx).or_else(|| self.process_icon(t.process.as_deref(), 12.0, None, c, cx));
        let icon = icon.map(|i| quiet_icon(i, t.active, hover_group.clone()));
        let title = self.tab_title(&t);
        let marker = self.tab_marker(&t, 11.0, c);
        let waiting = !t.active && is_waiting(&t);
        let number = SharedString::from(format!("{}", t.index + 1));
        let number_color = if t.active { t.group.unwrap_or(c.ui.accent_text) } else { c.ui.muted.opacity(0.75) };
        let (w, line) = outline(&t, c);
        let look = super::TabDragLook::Compact { width: 160.0, height: COMPACT_HEIGHT };
        let shell = self.tab_shell(&t, Axis::Row, look, cx).flex_none().max_w(px(220.)).gap(px(6.)).font_family(mono).text_color(fg);
        if t.dragged {
            return shell
                .px(px(10.))
                .rounded(px(radius::of(4.)))
                .bg(c.ui.text.opacity(0.04))
                .child(div().absolute().inset_0().rounded(px(radius::of(4.))).border_1().border_color(c.edge))
                .child(div().invisible().flex().items_center().gap(px(6.)).child(number).children(icon).child(title))
                .into_any_element();
        }
        shell
            .when(t.active, |d| {
                // Like the modern tab: outlined in its group's color (or by the
                // seam) and merging into the panes.
                // Inset from the window's top edge, so the outline's top shows.
                // The padding gives back the room the inset and the outline
                // take, so the content doesn't move when the tab activates (#312).
                d.when(!t.gliding, |d| d.bg(c.terminal))
                    .mt(px(2.))
                    .px(px(10. - w))
                    .pb(px(2. + w))
                    .rounded_t(active_compact().radius)
                    .border_t(px(w))
                    .border_l(px(w))
                    .border_r(px(w))
                    .border_color(if t.gliding { gpui::transparent_black() } else { line })
                    .font_weight(gpui::FontWeight::MEDIUM)
                    .child(self.tab_motion.record(self.tab_scroll.handle().clone(), self.active_tab_slot.clone()))
            })
            .when(!t.active, |d| d.px(px(10.)).hover(|s| s.bg(c.hover).text_color(c.ui.text)))
            .when(waiting, |d| d.bg(c.ui.warning.opacity(0.16)).text_color(c.ui.text))
            .when(t.divider, |d| d.child(divider(hover_group, -0.5, c)))
            .child(div().flex_none().text_color(number_color).child(number))
            .children(icon)
            .child(title)
            .children(marker)
            .when(t.panes > 1, |d| d.child(div().flex_none().opacity(0.7).child(SharedString::from(format!("[{}]", t.panes)))))
            .when_some(t.group.filter(|_| !t.active), |d, color| {
                d.child(group_line(color, 0.0, 0.0, if t.group_end { 2. } else { 0. }, false, t.group_end))
            })
            .children(t.progress.map(|bar| progress_line(bar, ("tab-progress", t.id), 4.0, c)))
            .into_any_element()
    }

    /// A host group's chip, as the strip and the sidebar show it: the
    /// host's name, solid in its color while the group is open (this
    /// computer's chip is a quiet neutral one); folded, a tinted chip with
    /// a chevron, how many tabs it holds and their activity. `small` for
    /// the compact strip. Click: fold or unfold (Shift: detach);
    /// right-click: the group's menu.
    pub(super) fn group_chip(&self, g: &Group, small: bool, c: Colors, cx: &mut Context<'_, Self>) -> gpui::Stateful<gpui::Div> {
        let key = g.key.clone();
        let menu_key = g.key.clone();
        let folded = g.folded;
        let tip = group_tooltip(g);
        let mark = group_mark(g, c).filter(|_| folded).map(|color| div().flex_none().size(px(6.)).rounded(px(radius::pill())).bg(color));
        let has_mark = mark.is_some();
        let count = folded.then(|| {
            let size = if small { 13. } else { 16. };
            div()
                .flex_none()
                .min_w(px(size))
                .h(px(size))
                .px(px(4.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(radius::pill()))
                .bg(g.color.opacity(0.24))
                .text_size(px(if small { 9.5 } else { 10.5 }))
                .child(SharedString::from(g.tabs.len().to_string()))
        });
        let (fg, glyph) = if folded {
            (c.ui.text.opacity(0.9), Some((Icon::ChevronRight, g.color)))
        } else if g.local {
            (c.ui.text.opacity(0.85), Some((Icon::Monitor, c.ui.muted)))
        } else {
            (on_color(g.color), None)
        };
        let pl = if glyph.is_some() { 7. } else { 9. };
        let pr = match (folded, has_mark) {
            (false, _) => 9.,
            (true, true) => 7.,
            (true, false) => 4.,
        };
        let color = g.color;
        let chip = div()
            .id(gpui::ElementId::NamedInteger("tab-group".into(), g.ids[0]))
            .flex_none()
            .flex()
            .items_center()
            .gap(px(5.))
            .max_w(px(160.))
            .rounded(px(radius::pill()))
            .cursor_pointer()
            .font_family(cx.global::<AppSettings>().ui_font.clone())
            .font_weight(gpui::FontWeight::SEMIBOLD)
            .text_color(fg)
            .map(|d| match (folded, g.local) {
                (true, _) => d.bg(color.opacity(0.14)).border_1().border_color(color.opacity(0.45)).hover(|s| s.bg(color.opacity(0.22))),
                // Opaque (blended onto the bar), like its group's line.
                (false, true) => d
                    .bg(c.bar.blend(c.ui.text.opacity(0.08)))
                    .border_1()
                    .border_color(c.bar.blend(c.ui.text.opacity(0.14)))
                    .hover(|s| s.bg(c.bar.blend(c.ui.text.opacity(0.14)))),
                (false, false) => d.bg(color).hover(|s| s.opacity(0.85)),
            })
            .tooltip(tooltip(tip))
            .children(glyph.map(|(icon, color)| icon.svg().flex_none().size(px(if small { 10. } else { 11. })).text_color(color)))
            .child(div().min_w_0().truncate().child(g.label.clone()))
            .children(count)
            .children(mark)
            .on_click(cx.listener(move |this, ev: &gpui::ClickEvent, window, cx| {
                cx.stop_propagation();
                if ev.modifiers().shift {
                    this.detach_group(&key, window, cx);
                } else {
                    this.fold_group(&key, !folded, window, cx);
                }
            }))
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                    this.open_group_menu(menu_key.clone(), ev.position, window, cx);
                    cx.stop_propagation();
                }),
            );
        if small {
            chip.h(px(19.)).pl(px(pl - 2.)).pr(px(pr - 1.)).text_size(px(10.5))
        } else {
            chip.h(px(22.)).pl(px(pl)).pr(px(pr)).text_size(px(text::CAPTION))
        }
    }

    /// A host group's label in the strip: its chip (`group_chip`), with the
    /// group's line along the bar's bottom edge starting under it.
    fn group_label(&self, g: Group, modern: bool, first: bool, next_active: bool, c: Colors, cx: &mut Context<'_, Self>) -> AnyElement {
        let folded = g.folded;
        let chip = self.group_chip(&g, !modern, c, cx);
        // The chip sits in a slot as tall as a background tab, so the
        // group's line starts under it.
        let (slot_h, lift, gap) = if modern { (MODERN_BACK_HEIGHT, MODERN_LIFT, 2.) } else { (COMPACT_HEIGHT, 0., 0.) };
        let right = if next_active && modern { FLARE - 2. - ACTIVE_GROUP_LINE } else { -gap };
        div()
            .flex_none()
            .relative()
            .flex()
            .items_center()
            .h(px(slot_h))
            .mb(px(lift))
            // Groups keep a little apart from each other.
            .when(!first, |d| d.ml(px(if modern { 8. } else { 6. })))
            .pl(px(6.))
            .pr(px(4.))
            .child(chip)
            .when(!folded, |d| d.child(group_line(g.color, -lift, 6., right, true, false)))
            .into_any_element()
    }
}

/// A host group's label, hovered: the host, its tabs, what a click does.
pub(super) fn group_tooltip(g: &Group) -> String {
    let mut tip = g.label.to_string();
    if let Some(d) = &g.detail {
        tip.push_str(&format!(" ({d})"));
    }
    let n = g.tabs.len();
    let tabs = if n == 1 { "1 tab".to_string() } else { format!("{n} tabs") };
    let click = if g.folded { "click to show them" } else { "click to fold them" };
    format!("{tip}\n{tabs} · {click} · Shift+click to detach · right-click for more")
}

/// How wide the active tab's outline is when it's in a host group (as
/// wide as the group's line, which it continues).
const ACTIVE_GROUP_LINE: f32 = 2.0;

/// A stretch of a host group's line along the bottom of the bar, under
/// its label and background tabs. `bottom` places it at the bar's edge
/// from an item lifted above it; `left`/`right` are insets (negative
/// bridges the gap to the next item); it rounds off where the group
/// starts and ends.
fn group_line(color: Hsla, bottom: f32, left: f32, right: f32, start: bool, end: bool) -> impl IntoElement {
    div()
        .absolute()
        .bottom(px(bottom))
        .h(px(2.))
        .left(px(left))
        .right(px(right))
        .bg(color)
        .when(start, |d| d.rounded_l(px(radius::of(1.))))
        .when(end, |d| d.rounded_r(px(radius::of(1.))))
}

/// The active tab's outline: its host group's color, as wide as the
/// group's line, else the bar's seam.
pub(super) fn outline(t: &TabView, c: Colors) -> (f32, Hsla) {
    match t.group {
        Some(color) => (ACTIVE_GROUP_LINE, color),
        None => (1.0, seam(c)),
    }
}

/// The line between the bar and the panes, which the active tab opens.
/// Opaque (blended onto the bar): it meets the active tab's outline and
/// flared corners, where a translucent line would show darker overlaps.
pub(super) fn seam(c: Colors) -> Hsla {
    Colors::solid(c.bar).blend(c.ui.text.opacity(if c.ui.dark { 0.1 } else { 0.12 }))
}

/// The faint line between two background tabs, `left` px off the tab's
/// left edge; it hides while the tab is hovered.
fn divider(hover_group: SharedString, left: f32, c: Colors) -> impl IntoElement {
    div()
        .absolute()
        .left(px(left))
        .top(gpui::relative(0.5))
        .mt(px(-7.))
        .h(px(14.))
        .w(px(1.))
        .bg(c.ui.text.opacity(0.12))
        .group_hover(hover_group, |s| s.invisible())
}

/// A background tab's icon recedes a little, until the tab is hovered.
pub(super) fn quiet_icon(icon: AnyElement, active: bool, hover_group: SharedString) -> AnyElement {
    if active {
        return icon;
    }
    div().flex_none().flex().opacity(0.65).group_hover(hover_group, |s| s.opacity(1.)).child(icon).into_any_element()
}

/// One of the active modern tab's flared bottom corners, curving its
/// sides out into the bar like a browser tab. Its edge, `w` px of `line`,
/// carries the tab's outline on into the bar's seam or group line.
///
/// See-through, only the edge: `backdrop` paints the fills around it.
fn flare(left: bool, w: f32, line: Hsla, c: Colors) -> impl IntoElement {
    let cut = div().size_full().when(!c.translucent, |d| d.bg(c.bar)).border_b(px(w)).border_color(line);
    let cut = if left { cut.border_r(px(w)).rounded_br(px(flare_radius())) } else { cut.border_l(px(w)).rounded_bl(px(flare_radius())) };
    let corner = div().absolute().bottom_0().size(px(FLARE)).when(!c.translucent, |d| d.bg(c.terminal)).child(cut);
    if left { corner.left(px(-FLARE)) } else { corner.right(px(-FLARE)) }
}

/// How many panes a tab holds, as a small badge.
pub(super) fn pane_count(n: usize, c: Colors) -> impl IntoElement {
    div()
        .flex_none()
        .flex()
        .items_center()
        .gap(px(3.))
        .h(px(16.))
        .px(px(5.))
        .rounded(px(radius::of(5.)))
        .bg(c.ui.text.opacity(0.07))
        .text_size(px(10.5))
        .text_color(c.ui.muted)
        .child(Icon::Columns2.svg().size(px(10.)).text_color(c.ui.muted))
        .child(SharedString::from(n.to_string()))
}

/// Text that reads on `bg`: near-black on light colors, else near-white.
/// The cut is above WCAG's even-contrast point (about 0.18): its luminance
/// weighs green so heavily that mid-tone greens would get muddy dark text.
fn on_color(bg: Hsla) -> Hsla {
    if luminance(bg) > 0.3 { gpui::hsla(bg.h, 0.25, 0.1, 1.0) } else { gpui::hsla(bg.h, 0.2, 0.98, 1.0) }
}

/// WCAG relative luminance.
fn luminance(c: Hsla) -> f32 {
    let rgb = c.to_rgb();
    let lin = |v: f32| if v <= 0.03928 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    0.2126 * lin(rgb.r) + 0.7152 * lin(rgb.g) + 0.0722 * lin(rgb.b)
}

/// About how wide a host group's chip is in the modern strip (kept free
/// when sizing the tabs).
fn group_label_width(g: &Group) -> f32 {
    let text = g.label.chars().count() as f32 * 6.0;
    let extras = if g.folded {
        44.0
    } else if g.local {
        14.0
    } else {
        0.0
    };
    // The chip's padding, its slot's, the room between groups.
    (text + extras + 18.0 + 10.0 + 8.0).min(180.0)
}

/// The dot a folded host group shows: its tabs' waiting agents first,
/// then their activity.
pub(super) fn group_mark(g: &Group, c: Colors) -> Option<Hsla> {
    if g.waiting {
        return Some(c.ui.warning);
    }
    g.activity.map(|a| activity_look(a, c).1)
}

/// Does the tab have an agent waiting for the user?
pub(super) fn is_waiting(t: &TabView) -> bool {
    t.status.as_ref().is_some_and(|s| s.state == StatusState::Blocked)
}

/// The color of an agent's state.
pub(super) fn status_color(state: StatusState, c: Colors) -> Hsla {
    match state {
        StatusState::Blocked => c.ui.warning,
        StatusState::Error => c.ui.danger,
        StatusState::Done => c.ui.success,
        StatusState::Working => c.ui.accent,
        StatusState::Idle => c.ui.muted,
    }
}

/// Tab `id`'s mark, `size` px across: its agent's state when it has one
/// to show, else what happened in the background (a bell, or a dot colored
/// by what happened). Hovering it says what it means.
pub(super) fn tab_mark(status: Option<&AgentStatus>, activity: Option<Activity>, id: u64, size: f32, c: Colors) -> Option<AnyElement> {
    if let Some(status) = status {
        return Some(status_marker(status, ("tab-status", id), size, c));
    }
    let activity = activity?;
    let (tip, color) = activity_look(activity, c);
    let mark = match activity {
        Activity::Bell => Icon::Bell.svg().size(px(size)).text_color(color).into_any_element(),
        _ => div().size(px(size * 0.55)).rounded(px(radius::pill())).bg(color).into_any_element(),
    };
    Some(
        div()
            .id(gpui::ElementId::NamedInteger("tab-activity".into(), id))
            .flex_none()
            .size(px(size))
            .flex()
            .items_center()
            .justify_center()
            .tooltip(tooltip(tip))
            .child(mark)
            .into_any_element(),
    )
}

/// An agent's state, `size` px across: a spinner while it works, a
/// pulsing badge while it waits for the user, a check or a cross when it's
/// done or failed. Its tooltip says who and what (and the agent's words).
pub(super) fn status_marker(status: &AgentStatus, id: (&'static str, u64), size: f32, c: Colors) -> AnyElement {
    let color = status_color(status.state, c);
    let icon = status.icon().unwrap_or(Icon::Bot);
    let base = div()
        .id(gpui::ElementId::NamedInteger(id.0.into(), id.1))
        .flex_none()
        .flex()
        .items_center()
        .justify_center()
        .tooltip(tooltip(status.tooltip()));
    match status.state {
        StatusState::Working => base.size(px(size)).child(Icon::Loader.show(|s| s.size(px(size)).text_color(color))).into_any_element(),
        StatusState::Blocked => base
            .size(px(size + 6.))
            .rounded(px(radius::pill()))
            .bg(color.opacity(0.2))
            .child(icon.svg().size(px(size - 1.)).text_color(color))
            .with_animation(
                gpui::ElementId::NamedInteger("status-pulse".into(), id.1),
                Animation::new(Duration::from_millis(1600)).repeat().with_easing(gpui::pulsating_between(0.45, 1.0)),
                |s, t| s.opacity(t),
            )
            .into_any_element(),
        _ => base.size(px(size)).child(icon.svg().size(px(size)).text_color(color)).into_any_element(),
    }
}

/// A thin progress line along the bottom of a tab, `inset` px from its
/// sides: filled as far as the work is, or a sweeping segment while it
/// can't tell.
pub(super) fn progress_line(bar: Bar, id: (&'static str, u64), inset: f32, c: Colors) -> AnyElement {
    let color = match bar.look {
        BarLook::Normal => c.ui.accent,
        BarLook::Error => c.ui.danger,
        BarLook::Paused => c.ui.warning,
    };
    let track = div()
        .absolute()
        .bottom_0()
        .left(px(inset))
        .right(px(inset))
        .h(px(2.))
        .rounded(px(radius::pill()))
        .overflow_hidden()
        .bg(c.ui.text.opacity(0.08));
    let fill = div().absolute().top_0().bottom_0().rounded(px(radius::pill())).bg(color);
    let fill = match bar.fill {
        Some(f) => fill.left_0().w(gpui::relative(f.clamp(0.0, 1.0))).into_any_element(),
        None => fill
            .with_animation(
                gpui::ElementId::NamedInteger(id.0.into(), id.1),
                Animation::new(Duration::from_millis(1500)).repeat(),
                |s, t| {
                    let (tail, head) = sweep(t);
                    s.left(gpui::relative(tail)).w(gpui::relative(head - tail))
                },
            )
            .into_any_element(),
    };
    track.child(fill).into_any_element()
}

/// Where the indeterminate segment's tail and head are (`0.0..=1.0` of
/// the track) at `t` through one loop. The head runs ahead and the tail
/// catches up, so the segment grows in from the left edge, stretches
/// mid-track and shrinks out at the right edge. Both ends meet at 0 when
/// the loop starts and at 1 when it ends, so it loops without a jump.
fn sweep(t: f32) -> (f32, f32) {
    let smooth = |x: f32| {
        let x = x.clamp(0.0, 1.0);
        x * x * (3.0 - 2.0 * x)
    };
    (smooth((t - 0.25) / 0.75), smooth(t / 0.75))
}

/// What an activity marker says and its color.
pub(super) fn activity_look(activity: Activity, c: Colors) -> (&'static str, Hsla) {
    match activity {
        Activity::Bell => ("Rang the bell", c.ui.accent),
        Activity::Failed => ("A command failed", c.ui.danger),
        Activity::Finished => ("A command finished", c.ui.success),
        Activity::Output => ("New output", c.ui.muted),
    }
}

/// A modern tab's width in a window `window` px wide with `tabs` tabs:
/// they share the strip (less the + button and some empty space to
/// double-click), between [`MIN_TAB`] and [`MAX_TAB`]; past that the strip
/// scrolls.
fn modern_tab_width(window: f32, tabs: usize) -> f32 {
    const RESERVED: f32 = 12.0 + 2.0 * FLARE + 30.0 + 48.0;
    let gaps = 2.0 * tabs.saturating_sub(1) as f32;
    ((window - RESERVED - gaps) / tabs.max(1) as f32).clamp(MIN_TAB, MAX_TAB)
}

#[cfg(test)]
mod tests {
    #[test]
    fn indeterminate_sweep_loops_without_a_jump() {
        use super::sweep;
        assert_eq!(sweep(0.0), (0.0, 0.0), "starts as nothing at the left edge");
        assert_eq!(sweep(1.0), (1.0, 1.0), "ends as nothing at the right edge");
        let (tail, head) = sweep(0.5);
        assert!(head - tail > 0.4, "stretches mid-track");
        let mut last = sweep(0.0);
        for i in 1..=100 {
            let now = sweep(i as f32 / 100.0);
            assert!(now.0 >= last.0 && now.1 >= last.1 && now.1 >= now.0, "only moves right");
            last = now;
        }
    }

    #[test]
    fn reveal_moves_as_little_as_it_can() {
        use super::reveal;
        // The view shows 0..100 (after the fades) and is scrolled by -50.
        assert_eq!(reveal(60.0, 90.0, 0.0, 100.0, -50.0), -50.0, "already shown");
        assert_eq!(reveal(20.0, 40.0, 0.0, 100.0, -50.0), -20.0, "before: its start at the view's start");
        assert_eq!(reveal(160.0, 190.0, 0.0, 100.0, -50.0), -90.0, "after: its end at the view's end");
        assert_eq!(reveal(100.0, 300.0, 0.0, 100.0, -50.0), -100.0, "too wide: its start shows");
    }

    #[test]
    fn overflow_says_which_way_more_tabs_are() {
        use super::Overflow;
        let at = |offset, max| {
            let o = Overflow::at(offset, max);
            (o.back, o.forward)
        };
        assert_eq!(at(0.0, 0.0), (false, false), "everything fits");
        assert_eq!(at(0.0, 0.3), (false, false), "rounding isn't overflow");
        assert_eq!(at(0.0, 200.0), (false, true), "at the start");
        assert_eq!(at(-100.0, 200.0), (true, true), "in the middle");
        assert_eq!(at(-200.0, 200.0), (true, false), "at the end");
        assert_eq!(at(-199.8, 200.0), (true, false), "at the end, rounded");
    }

    #[test]
    fn modern_tabs_share_the_strip() {
        use super::modern_tab_width as w;
        assert_eq!(w(1200.0, 1), 220.0);
        assert_eq!(w(1200.0, 0), 220.0);
        // 1200 - 106 reserved - 18 gaps = 1076 for 10 tabs.
        assert!((w(1200.0, 10) - 107.6).abs() < 0.01);
        assert_eq!(w(1200.0, 40), super::MIN_TAB, "then the strip scrolls");
    }

    #[test]
    fn chip_text_reads_on_its_color() {
        use super::{luminance, on_color};
        let yellow: gpui::Hsla = gpui::rgb(0xe5c07b).into();
        let navy: gpui::Hsla = gpui::rgb(0x1e3a8a).into();
        assert!(luminance(on_color(yellow)) < 0.1, "dark text on a light chip");
        assert!(luminance(on_color(navy)) > 0.8, "light text on a dark chip");
        let green: gpui::Hsla = gpui::rgb(0x40a02b).into();
        assert!(luminance(on_color(green)) > 0.8, "light text on a mid-tone green");
    }
}
