//! The window's title bar and frame, when goatty draws them (#120,
//! `window.title_bar`).
//!
//! goatty asks the desktop to decorate the window (`WindowDecorations::Server`)
//! unless `window.title_bar` is `goatty`. What counts is what the desktop
//! granted ([`csd`]): tiling compositors (niri, Hyprland, Sway) grant
//! server-side decorations and draw none, so goatty adds none either. GNOME
//! on Wayland has no xdg-decoration and leaves every window to draw its
//! own, so goatty does there whatever was asked. X11 without a compositor
//! can't do client-side decorations, so the window manager's stay.
//!
//! When goatty draws them:
//! - The horizontal tab bar is the title bar: the window buttons sit at its
//!   ends (the desktop's `button-layout`, only the ones the compositor
//!   supports; on Windows, native top-right caption buttons wired to
//!   `WindowControlArea` for Aero Snap and Windows 11 Snap Layouts).
//!   Dragging its empty space moves the window, double-clicking it maximizes,
//!   and right-clicking it opens the window menu.
//! - Vertical tabs (#445) get no header: the sidebar and the panes card
//!   run to the top of the window. The window buttons float over the
//!   card's corner only while the pointer is near the window's top edge
//!   there ([`Workspace::render_floating_caption`]), and the sidebar's empty
//!   space and the strips along the top edge move the window. On macOS,
//!   whose traffic lights can't hide, vertical tabs keep the header.
//! - A hidden tab bar gets a slim header that does that
//!   ([`Workspace::render_title_header`]).
//! - On Linux, a window that isn't tiled gets a shadow, a hairline border,
//!   rounded top corners and resize edges ([`Workspace::window_frame`]).
//!   On Windows, DWM provides the native frame, shadow, Windows 11 rounded
//!   corners, and resize borders automatically when `appears_transparent` is
//!   set on `TitlebarOptions`.
//!
//! - On macOS (#225) the title bar is transparent and the system draws the
//!   traffic lights over the left end of the tab bar (or the header), which
//!   keeps room for them. goatty moves the window when its empty space is
//!   dragged (`app_owns_titlebar_drag`) and double-clicking it does what
//!   the user picked in System Settings (zoom or minimize).
//!
//! The settings window gets the same frame and buttons but no header
//! ([`secondary_caption`]): its sidebar runs to the top of the window, and
//! the strip above the sidebar and the page ([`title_strip`]) moves the
//! window and holds the window buttons (the traffic lights on macOS, the
//! caption buttons on Windows).
//!
//! `window.title_bar` is `goatty` by default on Windows and macOS, `system`
//! elsewhere.

use goatty_config::TitleBar;
use gpui::{
    AnyElement, App, Bounds, BoxShadow, Context, CursorStyle, Decorations, Hitbox, HitboxBehavior, InteractiveElement, IntoElement,
    MouseButton, ParentElement, Pixels, Point, ResizeEdge, Size, StatefulInteractiveElement, Styled, Tiling, TitlebarOptions, Window,
    WindowButton, WindowButtonLayout, WindowControlArea, WindowDecorations, WindowOptions, canvas, div, point, prelude::*, px, rgb,
};

use super::Workspace;
use super::tab_bar::Colors;
use crate::settings::AppSettings;
use crate::ui::controls::tooltip;
use crate::ui::icons::Icon;
use crate::ui::style::{radius, text};

/// How far the shadow reaches outside the window; also the band that
/// resizes it.
const SHADOW: Pixels = px(10.);
/// The window's corners at the default roundness (see [`rounding`]).
const ROUNDING: f32 = 10.;
const BORDER: Pixels = px(1.);
pub(super) const HEADER_HEIGHT: f32 = 34.;
const BUTTON_GAP: f32 = 8.;
/// The floating window buttons' rounded inner corner.
const CARD_CORNER: f32 = 10.;
const BUTTON_PAD: f32 = 8.;
/// Windows caption button width (Minimize, Maximize, Close): narrower than
/// the system's 46 px, like Zed's, so the three read as one group.
const WIN_BUTTON_WIDTH: f32 = 36.;
/// The caption glyphs' size. They fill half their 24-unit box, so they draw
/// about 8 px wide, with a stroke close to the settings button's.
const WIN_ICON_SIZE: f32 = 16.;

/// The floating window buttons' height (#445), like Windows' own caption.
const FLOATING_HEIGHT: f32 = 32.;
/// How close to the window's top edge the pointer reveals the floating
/// window buttons.
const REVEAL_BAND: f32 = 14.;
/// How far left of the floating buttons the band reaches, and how far the
/// pointer may stray from them before they hide again.
const REVEAL_SLACK: f32 = 16.;

/// The traffic lights on macOS: where the close button sits, from the left,
/// and how much of the bar they take (three 14 px buttons with their gaps,
/// and room on both sides).
const TRAFFIC_LIGHT_X: f32 = 12.;
const TRAFFIC_LIGHT_SIZE: f32 = 14.;
const TRAFFIC_LIGHTS_WIDTH: f32 = 78.;

/// Who draws the window buttons when goatty draws the title bar.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Caption {
    /// The desktop's title bar, or (Linux, where the desktop leaves the
    /// decorations to goatty) goatty's own window buttons ([`csd`]).
    #[default]
    Desktop,
    /// goatty's title bar on Windows: the native caption buttons on its right
    /// (`appears_transparent`, so DWM still draws the frame and snaps).
    Windows,
    /// goatty's title bar on macOS: transparent, the traffic lights on its left.
    Mac,
}

impl Caption {
    /// Whether this bar has the system's buttons drawn over goatty's title bar.
    pub(crate) fn native(self) -> bool {
        self != Caption::Desktop
    }
}

/// When the desktop doesn't say where the window buttons go.
const DEFAULT_LAYOUT: WindowButtonLayout =
    WindowButtonLayout { left: [None; 3], right: [Some(WindowButton::Minimize), Some(WindowButton::Maximize), Some(WindowButton::Close)] };

/// The decorations to ask the desktop for (Linux Wayland/X11).
pub fn requested(title_bar: TitleBar) -> WindowDecorations {
    match title_bar {
        TitleBar::System => WindowDecorations::Server,
        TitleBar::Goatty => WindowDecorations::Client,
    }
}

/// The title bar a window opened now gets ([`Caption`]): changing it on
/// Windows and macOS takes a new window.
pub(crate) fn caption(title_bar: TitleBar) -> Caption {
    caption_for(title_bar, cfg!(target_os = "windows"), cfg!(target_os = "macos"))
}

fn caption_for(title_bar: TitleBar, windows: bool, mac: bool) -> Caption {
    match title_bar {
        TitleBar::Goatty if windows => Caption::Windows,
        TitleBar::Goatty if mac => Caption::Mac,
        _ => Caption::Desktop,
    }
}

/// Titlebar options passed to `WindowOptions`: Windows and macOS use
/// `appears_transparent` to draw goatty's bar where the system's was.
pub fn titlebar_options(title_bar: TitleBar) -> TitlebarOptions {
    titlebar_options_for(caption(title_bar))
}

fn titlebar_options_for(caption: Caption) -> TitlebarOptions {
    TitlebarOptions {
        title: Some("goatty".into()),
        appears_transparent: caption.native(),
        traffic_light_position: (caption == Caption::Mac).then(|| traffic_lights_at(HEADER_HEIGHT)),
    }
}

/// Where the traffic lights go in a bar `height` px tall: centered.
fn traffic_lights_at(height: f32) -> Point<Pixels> {
    point(px(TRAFFIC_LIGHT_X), px(((height - TRAFFIC_LIGHT_SIZE) / 2.).max(0.)))
}

/// Keep the traffic lights centered in the bar the window shows now (the
/// tab bar's height depends on its style; vertical tabs get the header).
pub(crate) fn place_traffic_lights<V: Chromed>(view: &mut V, caption: Caption, height: f32, window: &Window) {
    if caption != Caption::Mac || view.chrome().traffic_lights == Some(height.to_bits()) {
        return;
    }
    view.chrome().traffic_lights = Some(height.to_bits());
    #[cfg(target_os = "macos")]
    window.set_traffic_light_position(traffic_lights_at(height));
    #[cfg(not(target_os = "macos"))]
    let _ = window;
}

/// Options for a secondary window (settings): the decorations
/// `window.title_bar` asks for. [`secondary_caption`] gives it a title bar when
/// `window.title_bar` is `goatty` on Windows and macOS, and on Linux where
/// the desktop leaves that to goatty.
pub(crate) fn secondary_window_options(title: &'static str, cx: &App) -> WindowOptions {
    let title_bar = cx.global::<AppSettings>().client.window.title_bar;
    let mut titlebar = titlebar_options(title_bar);
    titlebar.title = Some(title.into());
    WindowOptions {
        app_id: Some("dev.goatty.goatty".into()),
        titlebar: Some(titlebar),
        window_decorations: Some(requested(title_bar)),
        app_owns_titlebar_drag: caption(title_bar) == Caption::Mac,
        ..Default::default()
    }
}

/// How the window is tiled, when goatty draws its decorations; `None` when
/// the desktop does (or draws none on purpose).
pub(super) fn csd(window: &Window) -> Option<Tiling> {
    match window.window_decorations() {
        Decorations::Client { tiling } => Some(tiling),
        Decorations::Server => None,
    }
}

/// Which end of the title bar.
#[derive(Clone, Copy)]
pub(super) enum Side {
    // Indexes `ChromeState::revealed`.
    Left,
    Right,
}

/// The window buttons at one end of the title bar, when goatty draws the
/// decorations: where the desktop puts them, those the compositor supports.
fn side_buttons(side: Side, window: &Window, cx: &App) -> Vec<WindowButton> {
    if csd(window).is_none() {
        return Vec::new();
    }
    let layout = cx.button_layout().unwrap_or(DEFAULT_LAYOUT);
    let supported = window.window_controls();
    match side {
        Side::Left => layout.left,
        Side::Right => layout.right,
    }
    .into_iter()
    .flatten()
    .filter(|b| match b {
        WindowButton::Minimize => supported.minimize,
        WindowButton::Maximize => supported.maximize,
        WindowButton::Close => true,
    })
    .collect()
}

/// How wide [`window_buttons`] are at both ends, `size` px buttons.
pub(super) fn buttons_width(size: f32, bar: Caption, window: &Window, cx: &App) -> f32 {
    match bar {
        Caption::Windows => return 3.0 * WIN_BUTTON_WIDTH,
        Caption::Mac => return traffic_lights_width(window),
        Caption::Desktop => {}
    }
    [Side::Left, Side::Right]
        .into_iter()
        .map(|side| match side_buttons(side, window, cx).len() {
            0 => 0.0,
            n => n as f32 * size + (n - 1) as f32 * BUTTON_GAP + 2.0 * BUTTON_PAD,
        })
        .sum()
}

/// The room the traffic lights take: none in full screen, where macOS
/// shows them in its own bar.
fn traffic_lights_width(window: &Window) -> f32 {
    if window.is_fullscreen() { 0.0 } else { TRAFFIC_LIGHTS_WIDTH }
}

/// On macOS, the room the traffic lights take at the left of the title
/// bar. It's part of the title bar: dragging it moves the window.
pub(super) fn traffic_light_room<V: Chromed>(bar: Caption, window: &Window, cx: &Context<'_, V>) -> Option<AnyElement> {
    let width = traffic_lights_width(window);
    (bar == Caption::Mac && width > 0.0).then(|| {
        let room = div().id("traffic-lights").flex_none().h_full().w(px(width));
        title_bar_area(room, bar, window, cx).into_any_element()
    })
}

/// The window buttons for one end of the title bar, `size` px each, when
/// goatty draws the decorations and the desktop puts some there. None on
/// macOS: the traffic lights are the system's ([`traffic_light_room`]).
pub(super) fn window_buttons(side: Side, size: f32, bar: Caption, c: Colors, window: &Window, cx: &App) -> Option<AnyElement> {
    match bar {
        Caption::Windows => return matches!(side, Side::Right).then(|| windows_caption_buttons(c, window)),
        Caption::Mac => return None,
        Caption::Desktop => {}
    }
    let maximized = window.is_maximized();
    let buttons: Vec<AnyElement> = side_buttons(side, window, cx).into_iter().map(|b| window_button(b, maximized, size, c)).collect();
    if buttons.is_empty() {
        return None;
    }
    Some(
        div()
            .flex_none()
            .h_full()
            .flex()
            .items_center()
            .gap(px(BUTTON_GAP))
            .px(px(BUTTON_PAD))
            // Not the start of a window move.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .children(buttons)
            .into_any_element(),
    )
}

/// Native-style Windows 10/11 top-right caption buttons wired to GPUI's
/// `WindowControlArea` (`WM_NCHITTEST` -> `HTMINBUTTON` / `HTMAXBUTTON` /
/// `HTCLOSE`), enabling native minimize, maximize/restore toggle, Windows 11
/// Snap Layouts on maximize hover, and close without stopping propagation.
fn windows_caption_buttons(c: Colors, window: &Window) -> AnyElement {
    let maximized = window.is_maximized();
    let min_ok = window.is_minimizable();
    let max_ok = window.is_resizable();
    div()
        .id("windows-window-controls")
        .flex_none()
        .h_full()
        .flex()
        .items_stretch()
        .child(windows_caption_button("win-minimize", Icon::WindowMinimize, WindowControlArea::Min, min_ok, false, c))
        .child(windows_caption_button(
            "win-maximize",
            if maximized { Icon::WindowRestore } else { Icon::WindowMaximize },
            WindowControlArea::Max,
            max_ok,
            false,
            c,
        ))
        .child(windows_caption_button("win-close", Icon::Close, WindowControlArea::Close, true, true, c))
        .into_any_element()
}

fn windows_caption_button(id: &'static str, icon: Icon, area: WindowControlArea, enabled: bool, is_close: bool, c: Colors) -> AnyElement {
    let icon_color = if enabled { c.ui.text } else { c.ui.muted };
    let mut el = div()
        .id(id)
        .group(id)
        .flex_none()
        .w(px(WIN_BUTTON_WIDTH))
        .h_full()
        .flex()
        .items_center()
        .justify_center()
        .occlude()
        .window_control_area(area);
    if enabled {
        if is_close {
            el = el.hover(|s| s.bg(rgb(0xc42b1c))).active(|s| s.bg(rgb(0xb22719)));
        } else {
            el = el.hover(|s| s.bg(c.ui.text.opacity(0.08))).active(|s| s.bg(c.ui.text.opacity(0.14)));
        }
    }
    let mut glyph = icon.svg().size(px(WIN_ICON_SIZE)).text_color(icon_color);
    if is_close && enabled {
        glyph = glyph.group_hover(id, |s| s.text_color(gpui::white()));
    }
    el.child(glyph).into_any_element()
}

fn window_button(button: WindowButton, maximized: bool, size: f32, c: Colors) -> AnyElement {
    let (icon, tip) = match button {
        WindowButton::Minimize => (Icon::WindowMinimize, "Minimize"),
        WindowButton::Maximize if maximized => (Icon::WindowRestore, "Restore"),
        WindowButton::Maximize => (Icon::WindowMaximize, "Maximize"),
        WindowButton::Close => (Icon::Close, "Close the window"),
    };
    div()
        .id(button.id())
        .flex_none()
        .size(px(size))
        .rounded(px(radius::pill()))
        .flex()
        .items_center()
        .justify_center()
        .cursor_pointer()
        .bg(c.ui.text.opacity(0.08))
        .hover(|s| s.bg(c.ui.text.opacity(0.16)))
        .tooltip(tooltip(tip))
        .role(gpui::Role::Button)
        .aria_label(tip)
        .child(icon.svg().size(px(size * 0.62)).text_color(c.ui.text))
        .on_click(move |_, window, cx| {
            cx.stop_propagation();
            match button {
                WindowButton::Minimize => window.minimize_window(),
                WindowButton::Maximize => window.zoom_window(),
                // Like the desktop's close button: the sessions keep running.
                WindowButton::Close => window.remove_window(),
            }
        })
        .into_any_element()
}

/// How far the window's content starts from the viewport's left, top and
/// right edges: goatty's frame (shadow and border) along untiled sides.
fn content_insets(window: &Window) -> (f32, f32, f32) {
    let Some(t) = csd(window) else { return (0.0, 0.0, 0.0) };
    let side = f32::from(SHADOW + BORDER);
    let at = |tiled: bool| if tiled { 0.0 } else { side };
    (at(t.left), at(t.top), at(t.right))
}

/// Where the floating window buttons at `side` would be, in window
/// coordinates, when they float (#445); `None` when there are none there.
fn floating_bounds(side: Side, bar: Caption, window: &Window, cx: &App) -> Option<Bounds<Pixels>> {
    let width = match (bar, side) {
        (Caption::Windows, Side::Right) => 3.0 * WIN_BUTTON_WIDTH,
        (Caption::Windows | Caption::Mac, _) => return None,
        (Caption::Desktop, side) => match side_buttons(side, window, cx).len() {
            0 => return None,
            n => n as f32 * 22. + (n - 1) as f32 * BUTTON_GAP + 2.0 * BUTTON_PAD,
        },
    };
    let (left, top, right) = content_insets(window);
    let x = match side {
        Side::Left => left,
        Side::Right => f32::from(window.viewport_size().width) - right - width,
    };
    Some(Bounds::new(point(px(x), px(top)), gpui::size(px(width), px(FLOATING_HEIGHT))))
}

/// Whether the pointer at `pos` shows floating buttons at `bounds`: it
/// came near the window's top edge above them (`top` is where the content
/// starts), or they show already and it stays close to them.
fn reveals(pos: Point<Pixels>, bounds: Bounds<Pixels>, top: f32, shown: bool) -> bool {
    let slack = px(REVEAL_SLACK);
    let (x, y) = (pos.x, pos.y);
    let near_x = x >= bounds.left() - slack && x <= bounds.right() + slack;
    if shown {
        return near_x && y <= bounds.bottom() + slack;
    }
    near_x && y <= px(top + REVEAL_BAND)
}

/// How much of the window's width goatty's frame takes (the shadow and
/// border along untiled sides); 0 without it.
pub(super) fn frame_width(window: &Window) -> f32 {
    let Some(t) = csd(window) else { return 0.0 };
    let side = f32::from(SHADOW + BORDER);
    [t.left, t.right].iter().filter(|tiled| !**tiled).count() as f32 * side
}

/// Round `el`'s top corners like the window's, when goatty draws its frame
/// (the topmost bar paints over the frame's corners).
pub(crate) fn round_top<E: Styled>(el: E, window: &Window) -> E {
    let (left, right) = top_radii(window);
    el.rounded_tl(left).rounded_tr(right)
}

/// Round `el`'s top-left corner like the window's: [`round_top`] for
/// something along the left edge only (the settings sidebar).
pub(crate) fn round_top_left<E: Styled>(el: E, window: &Window) -> E {
    el.rounded_tl(top_radii(window).0)
}

/// The window's corner radius at the current roundness.
fn rounding() -> Pixels {
    px(radius::of(ROUNDING))
}

/// How round the window's top-left and top-right corners are drawn.
pub(super) fn top_radii(window: &Window) -> (Pixels, Pixels) {
    let Some(tiling) = csd(window) else { return (px(0.), px(0.)) };
    let r = |round: bool| if round { (rounding() - BORDER).max(px(0.)) } else { px(0.) };
    (r(!tiling.top && !tiling.left), r(!tiling.top && !tiling.right))
}

/// What goatty's title bar and frame keep between frames, in any window
/// that draws them (the terminal window and the settings window).
#[derive(Default)]
pub(crate) struct ChromeState {
    /// The left button went down on the title bar's empty space: the next
    /// move starts moving the window.
    title_drag: bool,
    /// The window edge under the pointer, when goatty draws the frame.
    resize_edge: Option<ResizeEdge>,
    /// The frame last told to the platform: goatty's (with the tiling) or none.
    frame_applied: Option<(Option<Tiling>, Pixels)>,
    /// The window's title bar ([`caption`] when it opened: changing it on
    /// Windows and macOS needs a new window). `None` before the first frame.
    bar: Option<Caption>,
    /// The bar height the traffic lights were last centered in (macOS), as bits.
    traffic_lights: Option<u32>,
    /// Which floating window buttons show now (left, right; #445).
    revealed: [bool; 2],
}

/// A view whose window may get goatty's title bar and frame.
pub(crate) trait Chromed: 'static + Sized {
    fn chrome(&mut self) -> &mut ChromeState;
}

/// Keep a window that may draw its own decorations current: re-ask the
/// desktop when `window.title_bar` changes (not on Windows, where that needs
/// a new window), and repaint when the desktop changes what it granted or
/// where the window buttons go.
pub(crate) fn observe<V: Chromed>(window: &mut Window, cx: &mut Context<'_, V>) -> Vec<gpui::Subscription> {
    let mut title_bar = cx.global::<AppSettings>().client.window.title_bar;
    vec![
        cx.observe_window_appearance(window, |_, _, cx| cx.notify()),
        cx.observe_button_layout_changed(window, |_, _, cx| cx.notify()),
        cx.observe_global_in::<AppSettings>(window, move |_, window, cx| {
            let wanted = cx.global::<AppSettings>().client.window.title_bar;
            if wanted != title_bar {
                title_bar = wanted;
                if !cfg!(any(target_os = "windows", target_os = "macos")) {
                    window.request_decorations(requested(wanted));
                }
            }
        }),
    ]
}

/// Make `el` the title bar's empty space: drag to move the window,
/// double-click to maximize, right-click for the window menu.
/// `bar`: on Windows, DWM handles it all; on macOS, double-clicking does
/// what System Settings says (zoom, minimize or nothing).
pub(crate) fn title_bar_area<V: Chromed>(
    el: gpui::Stateful<gpui::Div>,
    bar: Caption,
    window: &Window,
    cx: &Context<'_, V>,
) -> gpui::Stateful<gpui::Div> {
    if bar == Caption::Windows {
        // On Windows, `WindowControlArea::Drag` returns `HTCAPTION` from
        // `WM_NCHITTEST`, so Windows natively handles dragging, Aero Snap,
        // double-click maximize/restore, and right-click system menu.
        return el.window_control_area(WindowControlArea::Drag);
    }
    let controls = window.window_controls();
    let zoom = controls.maximize && window.is_resizable();
    el.on_mouse_down(MouseButton::Left, cx.listener(|this: &mut V, _, _, _| this.chrome().title_drag = true))
        .on_mouse_up(MouseButton::Left, cx.listener(|this: &mut V, _, _, _| this.chrome().title_drag = false))
        .on_mouse_up_out(MouseButton::Left, cx.listener(|this: &mut V, _, _, _| this.chrome().title_drag = false))
        .on_mouse_move(cx.listener(|this: &mut V, ev: &gpui::MouseMoveEvent, window, _| {
            // The compositor takes over: no mouse-up may follow.
            if std::mem::take(&mut this.chrome().title_drag) && ev.dragging() {
                window.start_window_move();
            }
        }))
        .on_click(move |ev, window, _| {
            if ev.click_count() != 2 {
                return;
            }
            if bar == Caption::Mac {
                window.titlebar_double_click();
            } else if zoom {
                window.zoom_window();
            }
        })
        .when(controls.window_menu, |d| {
            d.on_mouse_down(MouseButton::Right, |ev, window, cx| {
                window.show_window_menu(ev.position);
                cx.stop_propagation();
            })
        })
}

/// A secondary window's (settings) title bar, when goatty draws it: the
/// window gets no header of its own (#416). Its content runs to the top of
/// the window and puts [`title_strip`]s where it has nothing to click.
/// `None` when the desktop decorates the window. Wrap the content in
/// [`window_frame`] either way.
pub(crate) fn secondary_caption<V: Chromed>(view: &mut V, window: &Window, cx: &App) -> Option<Caption> {
    let title_bar = cx.global::<AppSettings>().client.window.title_bar;
    let bar = *view.chrome().bar.get_or_insert_with(|| caption(title_bar));
    if !bar.native() && csd(window).is_none() {
        return None;
    }
    place_traffic_lights(view, bar, HEADER_HEIGHT, window);
    Some(bar)
}

/// A strip of title bar along the top of a secondary window, as tall as the
/// header and as wide as it's given, with no background of its own: its
/// space moves the window (on macOS, the traffic lights sit in it), and with
/// `buttons` the window buttons sit at its ends.
pub(crate) fn title_strip<V: Chromed>(id: &'static str, bar: Caption, buttons: bool, window: &Window, cx: &Context<'_, V>) -> AnyElement {
    let c = Colors::get(cx);
    let area = title_bar_area(div().id(id).flex_1().min_w_0().h_full(), bar, window, cx);
    let (left, right) = if buttons {
        (window_buttons(Side::Left, 22., bar, c, window, cx), window_buttons(Side::Right, 22., bar, c, window, cx))
    } else {
        (None, None)
    };
    div().flex_none().w_full().h(px(HEADER_HEIGHT)).flex().children(left).child(area).children(right).into_any_element()
}

impl Workspace {
    pub(super) fn title_bar_area(
        &self,
        el: gpui::Stateful<gpui::Div>,
        window: &Window,
        cx: &mut Context<'_, Self>,
    ) -> gpui::Stateful<gpui::Div> {
        title_bar_area(el, self.caption, window, cx)
    }

    /// The header goatty draws when it draws the title bar but the tab bar
    /// can't be it (the tab bar is hidden, or vertical tabs on macOS): the window
    /// buttons around the active tab's title.
    pub(super) fn render_title_header(&self, window: &mut Window, cx: &mut Context<'_, Self>) -> AnyElement {
        let c = Colors::get(cx);
        let onboarding = self.welcome.is_some();
        let title = if onboarding {
            crate::welcome::TITLE.to_string()
        } else {
            self.active_tab().map(|t| self.tab_label(t, cx)).unwrap_or_default()
        };
        let bg = if onboarding { c.ui.bg } else { c.bar };
        let bar = self.caption;
        let win_bar = bar == Caption::Windows;
        let area = div()
            .id("title-header-drag")
            .flex_1()
            .min_w_0()
            .h_full()
            .flex()
            .items_center()
            .when(win_bar, |d| d.pl(px(12.)).pr(px(8.)))
            .when(!win_bar, |d| d.justify_center().px(px(8.)))
            .text_size(px(text::SMALL))
            .text_color(c.ui.muted)
            .child(div().min_w_0().truncate().child(title));
        let area = self.title_bar_area(area, window, cx);
        let header = div()
            .id("title-header")
            .flex_none()
            .w_full()
            .h(px(HEADER_HEIGHT))
            .flex()
            .bg(bg)
            .font_family(cx.global::<AppSettings>().ui_font.clone())
            .children(traffic_light_room(bar, window, cx))
            .children(window_buttons(Side::Left, 22., bar, c, window, cx))
            .child(area)
            .children(window_buttons(Side::Right, 22., bar, c, window, cx));
        round_top(header, window).into_any_element()
    }

    /// The window buttons when vertical tabs leave no title bar for them
    /// (#445): out of sight until the pointer nears the window's top edge
    /// above where they go, then floating over the card's corner (or the
    /// sidebar's, for buttons the desktop puts on the left) until it moves
    /// away. Also what watches the pointer for that.
    pub(super) fn render_floating_caption(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> Vec<AnyElement> {
        let bar = self.caption;
        let c = Colors::get(cx);
        let bg = Colors::solid(c.bar);
        let (round_left, round_right) = top_radii(window);
        let me = cx.entity().downgrade();
        // Every move, wherever it lands (over the buttons on Windows it's a
        // non-client move, which still comes as one).
        let watch = canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                window.on_mouse_event(move |ev: &gpui::MouseMoveEvent, phase, window, cx| {
                    if phase != gpui::DispatchPhase::Capture {
                        return;
                    }
                    let top = content_insets(window).1;
                    let now = [Side::Left, Side::Right].map(|side| {
                        let shown = me.upgrade().is_some_and(|w| w.read(cx).chrome.revealed[side as usize]);
                        floating_bounds(side, bar, window, cx).is_some_and(|b| reveals(ev.position, b, top, shown))
                    });
                    me.update(cx, |this, cx| {
                        if this.chrome.revealed != now {
                            this.chrome.revealed = now;
                            cx.notify();
                        }
                    })
                    .ok();
                });
            },
        )
        .absolute()
        .size_0()
        .into_any_element();
        let mut out = vec![watch];
        for side in [Side::Left, Side::Right] {
            if !self.chrome.revealed[side as usize] || floating_bounds(side, bar, window, cx).is_none() {
                continue;
            }
            let Some(buttons) = window_buttons(side, 22., bar, c, window, cx) else { continue };
            let pill = div()
                .id(match side {
                    Side::Left => "floating-caption-left",
                    Side::Right => "floating-caption-right",
                })
                .absolute()
                .top_0()
                .h(px(FLOATING_HEIGHT))
                .flex()
                .bg(bg)
                .border_color(c.edge)
                .border_b(BORDER)
                .shadow_md()
                .occlude()
                .child(buttons);
            let pill = match side {
                Side::Left => pill.left_0().border_r(BORDER).rounded_br(px(radius::of(CARD_CORNER))).rounded_tl(round_left),
                Side::Right => pill.right_0().border_l(BORDER).rounded_bl(px(radius::of(CARD_CORNER))).rounded_tr(round_right),
            };
            out.push(pill.into_any_element());
        }
        out
    }
}

/// Wrap the window's content in the frame goatty draws with its own
/// decorations: room for the shadow, a hairline border, and edges that
/// resize the window. As is without them.
pub(crate) fn window_frame<V: Chromed>(view: &mut V, content: AnyElement, window: &mut Window, cx: &mut Context<'_, V>) -> AnyElement {
    let tiling = csd(window);
    // Tell the platform only when it changes (X11 sets a property).
    let rounding = rounding();
    if view.chrome().frame_applied != Some((tiling, rounding)) {
        view.chrome().frame_applied = Some((tiling, rounding));
        let r = |round: bool| if round { rounding } else { px(0.) };
        let (inset, corners) = match tiling {
            Some(t) => (
                SHADOW,
                gpui::Corners {
                    top_left: r(!t.top && !t.left),
                    top_right: r(!t.top && !t.right),
                    bottom_left: px(0.),
                    bottom_right: px(0.),
                },
            ),
            None => (px(0.), gpui::Corners::default()),
        };
        window.set_client_inset(inset);
        window.set_client_corner_radii(corners);
    }
    let Some(tiling) = tiling else { return content };
    let c = Colors::get(cx);
    let resizable = window.is_resizable();
    let inner = div()
        .size_full()
        .cursor(CursorStyle::Arrow)
        .border_color(c.edge)
        .when(!tiling.top, |d| d.border_t(BORDER))
        .when(!tiling.bottom, |d| d.border_b(BORDER))
        .when(!tiling.left, |d| d.border_l(BORDER))
        .when(!tiling.right, |d| d.border_r(BORDER))
        .when(!tiling.top && !tiling.left, |d| d.rounded_tl(rounding))
        .when(!tiling.top && !tiling.right, |d| d.rounded_tr(rounding))
        .when(!tiling.is_tiled(), |d| {
            d.shadow(vec![BoxShadow {
                color: gpui::black().opacity(0.4),
                offset: point(px(0.), px(0.)),
                blur_radius: SHADOW / 2.,
                spread_radius: px(0.),
                inset: false,
            }])
        })
        .child(content);
    div()
        .id("window-frame")
        .size_full()
        .when(!tiling.top, |d| d.pt(SHADOW))
        .when(!tiling.bottom, |d| d.pb(SHADOW))
        .when(!tiling.left, |d| d.pl(SHADOW))
        .when(!tiling.right, |d| d.pr(SHADOW))
        .child(inner)
        .when(resizable, |d| {
            d.on_mouse_move(cx.listener(move |this: &mut V, ev: &gpui::MouseMoveEvent, window, cx| {
                // Repaint when the pointer enters or leaves an edge (its cursor).
                let edge = resize_edge(ev.position, window.viewport_size(), tiling);
                if edge != this.chrome().resize_edge {
                    this.chrome().resize_edge = edge;
                    cx.notify();
                }
            }))
            .on_mouse_down(MouseButton::Left, move |ev, window, cx| {
                if let Some(edge) = resize_edge(ev.position, window.viewport_size(), tiling) {
                    window.start_window_resize(edge);
                    cx.stop_propagation();
                }
            })
            .child(
                canvas(
                    |_, window, _| window.insert_hitbox(Bounds::new(Point::default(), window.viewport_size()), HitboxBehavior::Normal),
                    move |_, hitbox: Hitbox, window, _| {
                        let size = window.viewport_size();
                        if let Some(edge) = resize_edge(window.mouse_position(), size, tiling) {
                            window.set_cursor_style(edge_cursor(edge), &hitbox);
                        }
                    },
                )
                .absolute()
                .size_full(),
            )
        })
        .into_any_element()
}

fn edge_cursor(edge: ResizeEdge) -> CursorStyle {
    match edge {
        ResizeEdge::Top | ResizeEdge::Bottom => CursorStyle::ResizeUpDown,
        ResizeEdge::Left | ResizeEdge::Right => CursorStyle::ResizeLeftRight,
        ResizeEdge::TopLeft | ResizeEdge::BottomRight => CursorStyle::ResizeUpLeftDownRight,
        ResizeEdge::TopRight | ResizeEdge::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
    }
}

/// The edge `pos` resizes the window from: in the shadow band around it
/// (none along tiled sides), corners within twice the band of a corner.
fn resize_edge(pos: Point<Pixels>, window: Size<Pixels>, tiling: Tiling) -> Option<ResizeEdge> {
    let (x, y, w, h) = (pos.x, pos.y, window.width, window.height);
    let top = !tiling.top && y < SHADOW;
    let bottom = !tiling.bottom && y > h - SHADOW;
    let left = !tiling.left && x < SHADOW;
    let right = !tiling.right && x > w - SHADOW;
    let corner = SHADOW * 2.;
    let near_left = !tiling.left && x < corner;
    let near_right = !tiling.right && x > w - corner;
    let near_top = !tiling.top && y < corner;
    let near_bottom = !tiling.bottom && y > h - corner;
    Some(match () {
        _ if (top && near_left) || (left && near_top) => ResizeEdge::TopLeft,
        _ if (top && near_right) || (right && near_top) => ResizeEdge::TopRight,
        _ if (bottom && near_left) || (left && near_bottom) => ResizeEdge::BottomLeft,
        _ if (bottom && near_right) || (right && near_bottom) => ResizeEdge::BottomRight,
        _ if top => ResizeEdge::Top,
        _ if bottom => ResizeEdge::Bottom,
        _ if left => ResizeEdge::Left,
        _ if right => ResizeEdge::Right,
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resize_edges() {
        let size = gpui::size(px(800.), px(600.));
        let free = Tiling::default();
        let at = |x: f32, y: f32, t| resize_edge(point(px(x), px(y)), size, t);
        assert_eq!(at(400., 300., free), None, "inside the window");
        assert_eq!(at(400., 12., free), None, "inside, near the top");
        assert_eq!(at(400., 3., free), Some(ResizeEdge::Top));
        assert_eq!(at(797., 300., free), Some(ResizeEdge::Right));
        assert_eq!(at(3., 3., free), Some(ResizeEdge::TopLeft));
        assert_eq!(at(15., 3., free), Some(ResizeEdge::TopLeft), "corners reach a bit along the edges");
        assert_eq!(at(795., 595., free), Some(ResizeEdge::BottomRight));
        let left = Tiling { left: true, top: true, bottom: true, right: false };
        assert_eq!(at(3., 300., left), None, "tiled sides don't resize");
        assert_eq!(at(3., 3., left), None);
        assert_eq!(at(797., 3., left), Some(ResizeEdge::Right));
        assert_eq!(requested(TitleBar::System), WindowDecorations::Server);
        assert_eq!(requested(TitleBar::Goatty), WindowDecorations::Client);
    }

    #[test]
    fn floating_buttons_reveal_near_the_top_edge() {
        let b = Bounds::new(point(px(692.), px(0.)), gpui::size(px(108.), px(FLOATING_HEIGHT)));
        let at = |x: f32, y: f32, shown| reveals(point(px(x), px(y)), b, 0.0, shown);
        assert!(at(780., 4., false), "at the top edge above them");
        assert!(at(680., 10., false), "a little to their left");
        assert!(!at(780., 24., false), "over the terminal below the band");
        assert!(!at(400., 4., false), "elsewhere along the top");
        assert!(at(780., 30., true), "shown, over them");
        assert!(at(780., 44., true), "shown, just below them");
        assert!(!at(780., 60., true), "shown, moved away down");
        assert!(!at(600., 10., true), "shown, moved away left");
        let framed = Bounds::new(point(px(681.), px(11.)), b.size);
        assert!(reveals(point(px(760.), px(20.)), framed, 11.0, false), "the band starts where the content does");
    }

    #[test]
    fn title_bars_per_platform() {
        assert_eq!(caption_for(TitleBar::System, true, false), Caption::Desktop);
        assert_eq!(caption_for(TitleBar::Goatty, true, false), Caption::Windows);
        assert_eq!(caption_for(TitleBar::Goatty, false, true), Caption::Mac);
        assert_eq!(caption_for(TitleBar::System, false, true), Caption::Desktop);
        assert_eq!(caption_for(TitleBar::Goatty, false, false), Caption::Desktop, "Linux asks the desktop instead");
        assert!(!titlebar_options_for(Caption::Desktop).appears_transparent);
        let win = titlebar_options_for(Caption::Windows);
        assert!(win.appears_transparent && win.traffic_light_position.is_none());
        let mac = titlebar_options_for(Caption::Mac);
        assert!(mac.appears_transparent);
        assert_eq!(mac.traffic_light_position, Some(point(px(12.), px(10.))), "centered in the 34 px header");
        assert_eq!(traffic_lights_at(40.), point(px(12.), px(13.)));
    }
}
