//! Small stateless controls shared by goatty's windows. Each takes the
//! colors and a callback; state lives in the settings, not in the control.
//!
//! The look is one system (see `.claude/rules/settings-ui.md`): pill-shaped
//! buttons and segmented controls, Material 3-style switches, keycaps for
//! shortcuts, the type scale and radii from [`super::style`].

use std::cell::Cell;
use std::rc::Rc;

use gpui::{
    AnyView, App, Bounds, Context, DispatchPhase, Div, ElementId, FontWeight, Hsla, IntoElement, KeyDownEvent, MouseButton, MouseDownEvent,
    MouseMoveEvent, MouseUpEvent, Pixels, Render, Role, SharedString, Stateful, Toggled, Window, canvas, div, prelude::*, px, relative,
};

use super::focus::{self, Ring, Scroller};
use super::icons::Icon;
use super::style::{Ui, radius, text};

type Callback = Rc<dyn Fn(&mut Window, &mut App)>;

/// An on/off switch (Material 3: an outlined track with a small thumb when
/// off, a filled track with a bigger thumb when on).
pub fn toggle(id: impl Into<ElementId>, on: bool, ui: Ui, f: impl Fn(&mut Window, &mut App) + 'static) -> Stateful<Div> {
    let id: ElementId = id.into();
    let el = div()
        .id(id.clone())
        .role(Role::Switch)
        .aria_toggled(if on { Toggled::True } else { Toggled::False })
        .flex()
        .flex_shrink_0()
        .items_center()
        .w(px(42.))
        .h(px(24.))
        .rounded(px(radius::pill()))
        .border_2()
        .cursor_pointer()
        .when(on, |d| d.bg(ui.accent).border_color(ui.accent).justify_end().pr(px(2.)))
        .when(!on, |d| d.bg(ui.control).border_color(ui.border).pl(px(4.)).hover(|s| s.border_color(ui.muted)))
        .child(div().rounded(px(radius::pill())).when(on, |d| d.size(px(16.)).bg(ui.on_accent)).when(!on, |d| d.size(px(12.)).bg(ui.muted)))
        .on_click(move |_, window, cx| f(window, cx));
    focus::tab(el, &id, ui, Ring::Outer, Scroller::Page)
}

/// A row of mutually exclusive choices. One option is reached with Tab (the
/// selected one, or the first if none is); Left/Right (or Up/Down) pick the neighbour, like a radio group.
pub fn segmented<T: Clone + PartialEq + 'static>(
    id: &str,
    options: &[(T, &str)],
    selected: &T,
    ui: Ui,
    f: impl Fn(T, &mut Window, &mut App) + 'static,
) -> Div {
    let f = Rc::new(f);
    let any_selected = options.iter().any(|(v, _)| v == selected);
    let values: Rc<Vec<T>> = Rc::new(options.iter().map(|(v, _)| v.clone()).collect());
    let option_id = {
        let id = id.to_owned();
        move |i: usize| ElementId::from(SharedString::from(format!("{id}-{i}")))
    };
    div().flex().flex_shrink_0().p(px(3.)).gap(px(2.)).rounded(px(radius::pill())).bg(ui.field).children(options.iter().enumerate().map(
        |(i, (value, label))| {
            let on = value == selected;
            let value = value.clone();
            let (f, values, option_id) = (f.clone(), values.clone(), option_id.clone());
            let el = div()
                .id(option_id(i))
                .role(Role::RadioButton)
                .aria_selected(on)
                .aria_label(SharedString::from(label.to_string()))
                .h(px(28.))
                .px(px(14.))
                .flex()
                .items_center()
                .justify_center()
                .rounded(px(radius::pill()))
                .text_size(px(text::LABEL))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .when(on, |d| d.bg(ui.accent).text_color(ui.on_accent))
                .when(!on, |d| d.bg(ui.field.opacity(0.0)).text_color(ui.muted).hover(|s| s.bg(ui.field_hover).text_color(ui.text)))
                .child(SharedString::from(label.to_string()))
                .on_key_down({
                    let f = f.clone();
                    move |ev, window, cx| {
                        let Some(step) = arrow_step(ev) else { return };
                        let Some(next) = i.checked_add_signed(step).filter(|n| *n < values.len()) else { return };
                        cx.stop_propagation();
                        f(values[next].clone(), window, cx);
                        focus::focus(&option_id(next), window, cx);
                    }
                })
                .on_click(move |_, window, cx| f(value.clone(), window, cx));
            let el_id = option_id_of(id, i);
            // No option selected (a value from a newer file): the first one stays reachable.
            focus::tab_stop(el, &el_id, ui, Ring::Outer, Scroller::Page, on || (!any_selected && i == 0))
        },
    ))
}

fn option_id_of(id: &str, i: usize) -> ElementId {
    SharedString::from(format!("{id}-{i}")).into()
}

/// Left/Up is -1, Right/Down is +1, for a key press without modifiers.
fn arrow_step(ev: &KeyDownEvent) -> Option<isize> {
    let k = &ev.keystroke;
    if k.modifiers.modified() {
        return None;
    }
    match k.key.as_str() {
        "left" | "up" => Some(-1),
        "right" | "down" => Some(1),
        _ => None,
    }
}

/// `[−] value [+]`.
pub fn stepper(
    id: &str,
    value: impl Into<SharedString>,
    ui: Ui,
    dec: impl Fn(&mut Window, &mut App) + 'static,
    inc: impl Fn(&mut Window, &mut App) + 'static,
) -> Div {
    let btn = |suffix: &str, icon: StepIcon, f: Callback| {
        let el_id: ElementId = SharedString::from(format!("{id}-{suffix}")).into();
        let el = div()
            .id(el_id.clone())
            .role(Role::Button)
            .aria_label(match icon {
                StepIcon::Minus => "Decrease",
                StepIcon::Plus => "Increase",
            })
            .size(px(28.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(radius::pill()))
            .cursor_pointer()
            .text_color(ui.muted)
            .hover(|s| s.bg(ui.field_hover).text_color(ui.text))
            .child(match icon {
                // Drawn: matches the plus icon's 2px stroke.
                StepIcon::Minus => div().w(px(10.)).h(px(2.)).rounded(px(radius::pill())).bg(ui.muted),
                StepIcon::Plus => div().child(Icon::Plus.svg().size(px(14.)).text_color(ui.muted)),
            })
            .on_click(move |_, window, cx| f(window, cx));
        focus::tab(el, &el_id, ui, Ring::Outer, Scroller::Page)
    };
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .p(px(3.))
        .rounded(px(radius::pill()))
        .bg(ui.field)
        .child(btn("dec", StepIcon::Minus, Rc::new(dec)))
        .child(
            div()
                .min_w(px(64.))
                .flex()
                .justify_center()
                .text_size(px(text::LABEL))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ui.text)
                .child(value.into()),
        )
        .child(btn("inc", StepIcon::Plus, Rc::new(inc)))
}

enum StepIcon {
    Minus,
    Plus,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ButtonKind {
    /// Filled with the accent: the one main action of a view.
    Primary,
    /// Tonal: a filled neutral pill for ordinary actions (`ui.control`,
    /// translucent, so it reads on a card, a toast or a dialog alike).
    Normal,
    /// Text only until hovered: secondary actions in toolbars and rows.
    Ghost,
    /// Destructive, tonal: a soft red pill (Delete in a row).
    Danger,
    /// Destructive, filled: the main action of a dialog that ends something.
    Destructive,
}

/// A pill button.
pub fn button(
    id: impl Into<ElementId>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    ui: Ui,
    f: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    button_with(id, None, label, kind, ui, f)
}

/// A pill button with a leading icon.
pub fn button_with(
    id: impl Into<ElementId>,
    icon: Option<Icon>,
    label: impl Into<SharedString>,
    kind: ButtonKind,
    ui: Ui,
    f: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let (bg, fg, hover) = match kind {
        ButtonKind::Primary => (ui.primary, ui.on_primary, ui.primary.opacity(0.88)),
        ButtonKind::Normal => (ui.control, ui.text, ui.control_hover),
        ButtonKind::Ghost => (ui.control.opacity(0.0), ui.text, ui.control),
        ButtonKind::Danger => {
            let t = ui.tone(Tone::Danger);
            (t.container, t.text, t.container_hover)
        }
        ButtonKind::Destructive => {
            let t = ui.tone(Tone::Danger);
            (t.solid, t.on_solid, t.solid.opacity(0.88))
        }
    };
    let id: ElementId = id.into();
    let label: SharedString = label.into();
    let el = div()
        .id(id.clone())
        .role(Role::Button)
        .aria_label(label.clone())
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(6.))
        .h(px(32.))
        .px(px(if icon.is_some() { 12. } else { 14. }))
        .rounded(px(radius::pill()))
        .bg(bg)
        .text_color(fg)
        .text_size(px(text::LABEL))
        .font_weight(FontWeight::MEDIUM)
        .cursor_pointer()
        .hover(move |s| s.bg(hover))
        .when_some(icon, |d, i| d.child(i.show(|s| s.size(px(15.)).text_color(fg))))
        .child(label)
        .on_click(move |_, window, cx| f(window, cx));
    focus::tab(el, &id, ui, Ring::Outer, Scroller::Page)
}

/// A round icon-only button with a tooltip.
pub fn icon_button(
    id: impl Into<ElementId>,
    icon: Icon,
    tip: impl Into<SharedString>,
    ui: Ui,
    f: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    icon_button_tinted(id, icon, tip, None, ui, f)
}

/// [`icon_button`] with the icon in `tint` (a toggled-on state).
pub fn icon_button_tinted(
    id: impl Into<ElementId>,
    icon: Icon,
    tip: impl Into<SharedString>,
    tint: Option<Hsla>,
    ui: Ui,
    f: impl Fn(&mut Window, &mut App) + 'static,
) -> Stateful<Div> {
    let tip: SharedString = tip.into();
    let id: ElementId = id.into();
    // An svg doesn't inherit the text color: hover recolors it through the group.
    let group = SharedString::from(format!("icon-button-{}", hash_id(&id)));
    let hover = group.clone();
    let svg = icon.show(|svg| {
        let svg = svg.size(px(16.));
        match tint {
            Some(c) => svg.text_color(c),
            None => svg.text_color(ui.muted).group_hover(hover, |s| s.text_color(ui.text)),
        }
    });
    let el = div()
        .id(id.clone())
        .role(Role::Button)
        .aria_label(tip.clone())
        .group(group)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .size(px(30.))
        .rounded(px(radius::pill()))
        .cursor_pointer()
        .hover(|s| s.bg(ui.field))
        .child(svg)
        .tooltip(tooltip(tip))
        .on_click(move |_, window, cx| f(window, cx));
    focus::tab(el, &id, ui, Ring::Outer, Scroller::Page)
}

pub use super::style::Tone;

/// A small tinted label: status, counts.
pub fn badge(label: impl Into<SharedString>, tone: Tone, ui: Ui) -> Div {
    let c = tone.color(ui);
    div()
        .flex_shrink_0()
        .h(px(20.))
        .px(px(8.))
        .flex()
        .items_center()
        .rounded(px(radius::pill()))
        .bg(if tone == Tone::Neutral { ui.field } else { c.opacity(0.14) })
        .text_color(c)
        .text_size(px(text::CAPTION))
        .font_weight(FontWeight::MEDIUM)
        .child(label.into())
}

/// An animated loading spinner.
pub fn spinner(id: impl Into<ElementId>, size: f32, color: Hsla) -> impl IntoElement {
    crate::ui::icons::spin(id, Icon::Loader.svg().size(px(size)).text_color(color))
}

/// A thin progress bar: `Some(fraction)` of 0..=1, or `None` while the
/// total isn't known (a short bar then marks that something is going on).
pub fn progress_bar(id: impl Into<ElementId>, value: Option<f32>, label: impl Into<SharedString>, ui: Ui) -> Stateful<Div> {
    let el = div()
        .id(id)
        .role(Role::ProgressIndicator)
        .aria_label(label.into())
        .w_full()
        .h(px(6.))
        .rounded(px(radius::pill()))
        .bg(ui.field_hover);
    match value {
        Some(t) => {
            let t = t.clamp(0.0, 1.0);
            el.aria_numeric_value(f64::from(t))
                .aria_min_numeric_value(0.0)
                .aria_max_numeric_value(1.0)
                .child(div().h_full().w(relative(t)).rounded(px(radius::pill())).bg(ui.accent))
        }
        None => el.child(div().h_full().w(relative(0.25)).rounded(px(radius::pill())).bg(ui.accent.opacity(0.6))),
    }
}

/// One line under a [`banner`]'s title: plain, or a warning drawn with a
/// warning icon in front.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BannerLine {
    pub text: String,
    pub warn: bool,
}

impl BannerLine {
    pub fn warn(text: impl Into<String>) -> Self {
        Self { text: text.into(), warn: true }
    }
}

/// Plain text. A leading "⚠ " (how goattyd marks a warning in the lines
/// it reports) becomes the warning icon.
impl From<String> for BannerLine {
    fn from(text: String) -> Self {
        match text.strip_prefix('⚠') {
            Some(rest) => Self::warn(rest.trim_start()),
            None => Self { text, warn: false },
        }
    }
}

impl From<&str> for BannerLine {
    fn from(text: &str) -> Self {
        text.to_owned().into()
    }
}

/// A colored banner: an icon, a title and lines (warnings, errors, results).
pub fn banner(ui: Ui, tone: Tone, title: impl Into<SharedString>, lines: Vec<String>) -> Div {
    banner_lines(ui, tone, title, lines.into_iter().map(BannerLine::from).collect())
}

/// [`banner`] with lines that may be warnings.
pub fn banner_lines(ui: Ui, tone: Tone, title: impl Into<SharedString>, lines: Vec<BannerLine>) -> Div {
    let c = tone.color(ui);
    let icon = match tone {
        Tone::Success => Icon::CircleCheck,
        Tone::Warning => Icon::TriangleAlert,
        Tone::Danger => Icon::CircleX,
        Tone::Neutral | Tone::Accent => Icon::Info,
    };
    let t = ui.tone(tone);
    div()
        .flex()
        .gap(px(12.))
        .p(px(14.))
        .rounded(px(radius::of(radius::CARD)))
        .bg(if tone == Tone::Neutral { t.container } else { t.wash })
        .child(icon.svg().size(px(18.)).mt(px(1.)).flex_none().text_color(c))
        .child(
            div()
                .flex()
                .flex_col()
                .gap(px(4.))
                .flex_1()
                .min_w_0()
                .child(div().text_size(px(text::BODY)).font_weight(FontWeight::SEMIBOLD).text_color(ui.text).child(title.into()))
                .children(lines.into_iter().map(|l| banner_line(ui, l))),
        )
}

fn banner_line(ui: Ui, l: BannerLine) -> Div {
    const LINE: f32 = 18.;
    let text = div().text_size(px(text::SMALL)).line_height(px(LINE)).text_color(ui.muted).child(SharedString::from(l.text));
    if !l.warn {
        return text;
    }
    div()
        .flex()
        .items_start()
        .gap(px(6.))
        // As tall as the first line, so the icon sits on it.
        .child(
            div()
                .flex_none()
                .h(px(LINE))
                .flex()
                .items_center()
                .child(Icon::TriangleAlert.svg().size(px(13.)).text_color(ui.tone(Tone::Warning).icon)),
        )
        .child(text.flex_1().min_w_0())
}

/// A keyboard shortcut as keycaps: `ctrl-shift-t` → [Ctrl] [Shift] [T].
pub fn keycaps(keystroke: &str, ui: Ui) -> Div {
    div().flex().items_center().gap(px(3.)).children(key_parts(keystroke).into_iter().map(|k| keycap(k, ui)))
}

pub fn keycap(label: impl Into<SharedString>, ui: Ui) -> Div {
    keycap_frame(ui).text_size(px(text::CAPTION)).font_weight(FontWeight::MEDIUM).text_color(ui.text).child(label.into())
}

/// A keycap showing an icon (the arrow keys), sized like [`keycap`].
pub fn keycap_icon(icon: Icon, ui: Ui) -> Div {
    keycap_frame(ui).child(icon.svg().size(px(12.)).text_color(ui.text))
}

/// A keycap without its label: an empty key, a thicker bottom edge.
fn keycap_frame(ui: Ui) -> Div {
    div()
        .flex_shrink_0()
        .min_w(px(22.))
        .h(px(22.))
        .px(px(6.))
        .flex()
        .items_center()
        .justify_center()
        .rounded(px(radius::of(radius::SMALL)))
        .bg(ui.field)
        .border_1()
        .border_b_2()
        .border_color(ui.border)
}

/// A horizontal slider over `0.0..=1.0`. `f(value, done)` runs while
/// dragging (`done == false`, for a live preview) and once more when the
/// mouse is released (`done == true`, to save).
///
/// Material 3 Expressive: an accent track up to the value, a gap, a thin
/// upright handle, another gap, then the quiet rest of the track. No two shapes
/// overlap and every color is opaque. That matters because a disabled row fades
/// its control with `opacity`, which GPUI applies to each shape on its own.
/// A thumb drawn on top of the track would let the track show through it.
pub fn slider(id: impl Into<ElementId>, value: f32, ui: Ui, f: impl Fn(f32, bool, &mut Window, &mut App) + 'static) -> impl IntoElement {
    let id: ElementId = id.into();
    let key = hash_id(&id);
    let f = Rc::new(f);
    let t = value.clamp(0.0, 1.0);
    const WIDTH: f32 = 180.0;
    const HEIGHT: f32 = 28.0;
    const HANDLE: f32 = 4.0;
    const HANDLE_H: f32 = 24.0;
    const GAP: f32 = 4.0;
    const TRACK_H: f32 = 12.0;
    let dragging = DRAGGING.get() == Some(key);
    // Where the handle's center sits; the handle stays inside the slider at both ends.
    let center = HANDLE / 2.0 + t * (WIDTH - HANDLE);
    let active_w = (center - HANDLE / 2.0 - GAP).max(0.0);
    let inactive_left = center + HANDLE / 2.0 + GAP;
    let inactive_w = (WIDTH - inactive_left).max(0.0);
    // Outer track ends are round; the ends at the handle are nearly square.
    let (outer, inner) = (px(radius::of(TRACK_H / 2.0).min(TRACK_H / 2.0)), px(radius::of(2.0)));
    let track_top = (HEIGHT - TRACK_H) / 2.0;
    // The handle narrows while it's held, like Material's pressed state.
    let handle_w = if dragging { HANDLE / 2.0 } else { HANDLE };
    let keys = f.clone();
    let el = div()
        .id(id.clone())
        .role(Role::Slider)
        .aria_numeric_value(f64::from(t))
        .aria_min_numeric_value(0.0)
        .aria_max_numeric_value(1.0)
        .aria_numeric_value_step(0.05)
        .on_key_down(move |ev, window, cx| {
            let k = &ev.keystroke;
            if k.modifiers.modified() {
                return;
            }
            let to = match k.key.as_str() {
                "left" | "down" => t - 0.05,
                "right" | "up" => t + 0.05,
                "pagedown" => t - 0.2,
                "pageup" => t + 0.2,
                "home" => 0.0,
                "end" => 1.0,
                _ => return,
            };
            cx.stop_propagation();
            // Every key press is a finished change: it saves.
            keys(to.clamp(0.0, 1.0), true, window, cx);
        })
        .relative()
        .w(px(WIDTH))
        .h(px(HEIGHT))
        .flex_shrink_0()
        .cursor_pointer()
        .when(active_w > 0.0, |d| {
            d.child(
                div().absolute().left_0().top(px(track_top)).w(px(active_w)).h(px(TRACK_H)).rounded_l(outer).rounded_r(inner).bg(ui.accent),
            )
        })
        .when(inactive_w > 0.0, |d| {
            d.child(
                div()
                    .absolute()
                    .left(px(inactive_left))
                    .top(px(track_top))
                    .w(px(inactive_w))
                    .h(px(TRACK_H))
                    .rounded_l(inner)
                    .rounded_r(outer)
                    .bg(ui.field_hover),
            )
        })
        .child(
            div()
                .absolute()
                .left(px(center - handle_w / 2.0))
                .top(px((HEIGHT - HANDLE_H) / 2.0))
                .w(px(handle_w))
                .h(px(HANDLE_H))
                .rounded(px(radius::pill()))
                .bg(ui.accent),
        )
        .child(
            canvas(
                |_, _, _| (),
                move |bounds, _, window, _| {
                    let f = f.clone();
                    slider_listeners(window, bounds, key, HANDLE, f);
                },
            )
            .absolute()
            .size_full(),
        );
    focus::tab(el, &id, ui, Ring::Outer, Scroller::Page)
}

thread_local! {
    /// The slider being dragged (only one at a time; the UI is one thread).
    static DRAGGING: Cell<Option<u64>> = const { Cell::new(None) };
}

type SliderFn = Rc<dyn Fn(f32, bool, &mut Window, &mut App)>;

fn slider_listeners(window: &mut Window, bounds: Bounds<Pixels>, key: u64, thumb: f32, f: SliderFn) {
    let at = move |x: Pixels| {
        let w = f32::from(bounds.size.width) - thumb;
        ((f32::from(x - bounds.left()) - thumb / 2.0) / w.max(1.0)).clamp(0.0, 1.0)
    };
    let g = f.clone();
    window.on_mouse_event(move |ev: &MouseDownEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left && bounds.contains(&ev.position) {
            DRAGGING.set(Some(key));
            g(at(ev.position.x), false, window, cx);
        }
    });
    let g = f.clone();
    window.on_mouse_event(move |ev: &MouseMoveEvent, phase, window, cx| {
        if phase != DispatchPhase::Bubble || DRAGGING.get() != Some(key) {
            return;
        }
        if ev.pressed_button == Some(MouseButton::Left) {
            g(at(ev.position.x), false, window, cx);
        } else {
            // Released somewhere we couldn't hear.
            DRAGGING.set(None);
            g(at(ev.position.x), true, window, cx);
        }
    });
    window.on_mouse_event(move |ev: &MouseUpEvent, phase, window, cx| {
        if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left && DRAGGING.get() == Some(key) {
            DRAGGING.set(None);
            f(at(ev.position.x), true, window, cx);
        }
    });
}

fn hash_id(id: &ElementId) -> u64 {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    id.hash(&mut h);
    h.finish()
}

/// Show `el` only while the element marked `.group(group)` is hovered, and
/// take no room otherwise: no width (`width` on hover, else its own) and a
/// negative margin that gives back the parent's `gap`, so the room goes to
/// its neighbours (a title) until the hover.
///
/// Never toggle `display` from a hover style (`.hidden().group_hover(…, |s|
/// s.flex())`) on an element with children. gpui decides the style once in
/// prepaint, from the hover state mouse moves last stored, and again in
/// paint, from a fresh hit test. When what's under a still pointer changes
/// (a workspace switch replacing the tabs) the two disagree: prepaint skips
/// the children of a `display: none` element, paint then paints them, and
/// gpui panics ("must call prepaint before paint"). Width, margin and
/// visibility are safe: `invisible()` only skips painting.
pub fn reveal_on_group_hover<E: Styled + InteractiveElement>(
    el: E,
    group: impl Into<SharedString>,
    width: Option<Pixels>,
    gap: Pixels,
) -> E {
    el.flex_none().overflow_hidden().invisible().w(px(0.)).ml(-gap).group_hover(group, move |s| {
        let s = s.visible().ml(px(0.));
        match width {
            Some(w) => s.w(w),
            None => s.w_auto(),
        }
    })
}

/// A tooltip builder for `.tooltip(…)`.
pub fn tooltip(text: impl Into<SharedString>) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
    let text: SharedString = text.into();
    move |_, cx| cx.new(|_| Tooltip(text.clone())).into()
}

pub struct Tooltip(SharedString);

impl Render for Tooltip {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        div()
            .font_family(cx.global::<crate::settings::AppSettings>().ui_font.clone())
            .max_w(px(320.))
            .px(px(10.))
            .py(px(6.))
            .rounded(px(super::style::Elevation::Menu.radius()))
            .bg(ui.menu)
            .shadow(super::style::Elevation::Menu.shadow(ui))
            .text_size(px(text::SMALL))
            .text_color(ui.text)
            .child(self.0.clone())
    }
}

/// The parts of a keystroke as shown on keycaps: `ctrl-shift--` → Ctrl, Shift, -.
pub fn key_parts(k: &str) -> Vec<String> {
    key_parts_for(k, cfg!(target_os = "macos"), cfg!(target_os = "windows"))
}

fn key_parts_for(k: &str, macos: bool, windows: bool) -> Vec<String> {
    let parts: Vec<&str> = match k.strip_suffix("--") {
        Some(rest) => {
            let mut p: Vec<&str> = rest.split('-').collect();
            p.push("-");
            p
        }
        None => k.split('-').collect(),
    };
    parts
        .iter()
        .map(|p| match *p {
            "ctrl" => "Ctrl".to_string(),
            "shift" => "Shift".to_string(),
            "alt" => if macos { "Option" } else { "Alt" }.to_string(),
            "super" | "cmd" | "platform" => if macos {
                "Cmd"
            } else if windows {
                "Win"
            } else {
                "Super"
            }
            .to_string(),
            "pageup" => "PageUp".to_string(),
            "pagedown" => "PageDown".to_string(),
            "escape" => "Esc".to_string(),
            other if other.len() == 1 => other.to_uppercase(),
            other => {
                let mut c = other.chars();
                c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default()
            }
        })
        .collect()
}

/// `ctrl-shift-c` → `Ctrl+Shift+C`.
pub fn pretty_keys(k: &str) -> String {
    key_parts(k).join("+")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_names() {
        assert_eq!(pretty_keys("ctrl-shift-c"), "Ctrl+Shift+C");
        assert_eq!(pretty_keys("ctrl-shift--"), "Ctrl+Shift+-");
        assert_eq!(pretty_keys("shift-pageup"), "Shift+PageUp");
        assert_eq!(pretty_keys("ctrl-,"), "Ctrl+,");
        assert_eq!(key_parts_for("alt-shift-left", false, false), ["Alt", "Shift", "Left"]);
        assert_eq!(key_parts_for("alt-shift-left", false, true), ["Alt", "Shift", "Left"]);
        assert_eq!(key_parts_for("alt-shift-left", true, false), ["Option", "Shift", "Left"]);
        assert_eq!(key_parts_for("super-c", false, false), ["Super", "C"]);
        assert_eq!(key_parts_for("super-c", false, true), ["Win", "C"]);
        assert_eq!(key_parts_for("cmd-=", true, false), ["Cmd", "="]);
    }

    #[test]
    fn banner_lines_turn_goattyd_warning_marks_into_icons() {
        let l = BannerLine::from("⚠ aliases.x: skipped for PowerShell".to_owned());
        assert_eq!(l, BannerLine::warn("aliases.x: skipped for PowerShell"));
        assert_eq!(BannerLine::from("Applied."), BannerLine { text: "Applied.".into(), warn: false });
    }
}
