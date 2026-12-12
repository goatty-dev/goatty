//! The scrolled-up pill (#553): a small floating bar in a pane's bottom
//! right corner while the view is scrolled back through the history. It
//! takes the view back to the bottom with one click, and shows the keys
//! that jump between commands (`previous_prompt`/`next_prompt`, #28) so
//! people find them.
//!
//! The pill sizes itself to the pane: the button and the keys when there's
//! room, the button alone in a narrower pane, a round icon button in a
//! narrow one, nothing in a pane too short for it. The keys show only when
//! the shell marks its prompts (shell integration), the only time they jump.

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, App, ClickEvent, FontWeight, IntoElement, MouseButton, Pixels, Role, SharedString, Size, Window,
    div, ease_out_quint, prelude::*, px,
};

use crate::ui::controls::{key_parts, keycap, keycap_icon, tooltip};
use crate::ui::icons::Icon;
use crate::ui::style::{Elevation, Ui, radius, text};

/// The gap between the pill and the pane's edges.
pub(crate) const MARGIN: f32 = 12.;
/// The pill's height; also the width of the icon-only pill.
const HEIGHT: f32 = 36.;
/// The pill's padding around its button.
const INSET: f32 = 4.;
const BUTTON: f32 = HEIGHT - 2. * INSET;
/// How far the pill rises as it fades in (and sinks as it fades out).
const RISE: f32 = 6.;
pub(crate) const ENTER: Duration = Duration::from_millis(180);
/// How long the pill takes to fade out once it's no longer wanted.
pub(crate) const EXIT: Duration = Duration::from_millis(120);
const LABEL: &str = "Back to bottom";
/// The widest the pill may get, as a share of the pane's width: it floats
/// over the output being read, so it stays small next to it.
const MAX_SHARE: f32 = 0.7;
/// A pane shorter than this shows no pill.
const MIN_PANE_HEIGHT: f32 = 96.;

// Widths, for picking a layout before the pill is laid out (GPUI has no
// container queries). They err on the wide side.
/// "Back to bottom" at `text::LABEL`, medium.
const LABEL_W: f32 = 104.;
/// The button with its label: padding, icon, gap, label.
const BUTTON_W: f32 = 10. + 14. + 6. + LABEL_W + 12.;
/// The divider between the button and the keys, with its margins.
const DIVIDER_W: f32 = 1. + 2. * 6.;
/// The keys' padding on each side.
const KEYS_PAD: f32 = 6.;
const CAP_GAP: f32 = 3.;
const GROUP_GAP: f32 = 8.;
/// A keycap's narrowest width, and its padding plus one character at
/// `text::CAPTION`.
const CAP_MIN: f32 = 22.;
const CAP_PAD: f32 = 12.;
const CAP_CHAR: f32 = 7.;

/// How much of the pill fits the pane.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Layout {
    /// The button, a divider and the jump keys.
    Full,
    /// The button with its label.
    Label,
    /// A round button with only the arrow (its label in a tooltip).
    Icon,
}

/// One keycap.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Cap {
    Text(String),
    Arrow(Icon),
}

/// What the pill shows.
#[derive(Debug, Clone, PartialEq)]
pub(crate) struct Pill {
    pub layout: Layout,
    /// The jump keys: groups of keycaps (empty when they don't apply).
    pub keys: Vec<Vec<Cap>>,
}

impl Pill {
    /// The pill for a pane of `pane` size, with `keys` when they fit, or
    /// `None` when the pane has no room for even the icon.
    pub(crate) fn fit(pane: Size<Pixels>, keys: Vec<Vec<Cap>>) -> Option<Pill> {
        let (w, h) = (f32::from(pane.width), f32::from(pane.height));
        if h < MIN_PANE_HEIGHT {
            return None;
        }
        let room = (w * MAX_SHARE).min(w - 2. * MARGIN);
        let fits = |layout| width(layout, &keys) <= room;
        let layout = if !keys.is_empty() && fits(Layout::Full) {
            Layout::Full
        } else if fits(Layout::Label) {
            Layout::Label
        } else if HEIGHT <= w - 2. * MARGIN {
            Layout::Icon
        } else {
            return None;
        };
        let keys = if layout == Layout::Full { keys } else { Vec::new() };
        Some(Pill { layout, keys })
    }

    /// About how wide the pill is (it errs on the wide side).
    pub(crate) fn width(&self) -> f32 {
        width(self.layout, &self.keys)
    }
}

/// Whether a view scrolled `offset` rows up in a pane of `rows` rows shows
/// the pill: from half a screen up, so a nudge of the wheel doesn't flash it.
pub(crate) fn wanted(offset: usize, rows: usize) -> bool {
    offset > 0 && offset * 2 >= rows
}

/// The keys that jump to the previous and next command (`prev`, `next`:
/// their first bindings, as `keys_for` gives them) as keycap groups: one
/// group when they share their modifiers ([Ctrl] [Shift] [Up] [Down]),
/// else one group each. Arrow keys show as arrow icons.
pub(crate) fn jump_keys(prev: Option<&str>, next: Option<&str>) -> Vec<Vec<Cap>> {
    jump_keys_with(prev, next, key_parts)
}

fn jump_keys_with(prev: Option<&str>, next: Option<&str>, parts: impl Fn(&str) -> Vec<String>) -> Vec<Vec<Cap>> {
    let cap = |label: String| match label.as_str() {
        "Up" => Cap::Arrow(Icon::ArrowUp),
        "Down" => Cap::Arrow(Icon::ArrowDown),
        "Left" => Cap::Arrow(Icon::ArrowLeft),
        "Right" => Cap::Arrow(Icon::ArrowRight),
        _ => Cap::Text(label),
    };
    let caps = |k: &str| parts(k).into_iter().map(cap).collect::<Vec<_>>();
    match (prev, next) {
        (Some(p), Some(n)) => {
            let (mut p, mut n) = (caps(p), caps(n));
            let shared = p.len() == n.len() && p.len() > 1 && p[..p.len() - 1] == n[..n.len() - 1];
            if shared {
                p.push(n.pop().expect("more than one part"));
                vec![p]
            } else {
                vec![p, n]
            }
        }
        (Some(k), None) | (None, Some(k)) => vec![caps(k)],
        (None, None) => Vec::new(),
    }
}

fn cap_width(cap: &Cap) -> f32 {
    match cap {
        Cap::Text(t) => (CAP_PAD + CAP_CHAR * t.chars().count() as f32).max(CAP_MIN),
        Cap::Arrow(_) => CAP_MIN,
    }
}

fn keys_width(keys: &[Vec<Cap>]) -> f32 {
    let group = |g: &Vec<Cap>| g.iter().map(cap_width).sum::<f32>() + CAP_GAP * g.len().saturating_sub(1) as f32;
    keys.iter().map(group).sum::<f32>() + GROUP_GAP * keys.len().saturating_sub(1) as f32 + 2. * KEYS_PAD
}

fn width(layout: Layout, keys: &[Vec<Cap>]) -> f32 {
    match layout {
        Layout::Full => 2. * INSET + BUTTON_W + DIVIDER_W + keys_width(keys),
        Layout::Label => 2. * INSET + BUTTON_W,
        Layout::Icon => HEIGHT,
    }
}

/// How the pill moves.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Motion {
    /// It rises and fades in (the first frame it shows).
    Enter,
    /// It sinks and fades out, and takes no clicks.
    Leave,
    /// It just shows (reduced motion, the gallery).
    Still,
}

/// The pill, absolutely placed in the bottom right corner of its parent.
/// `on_click` runs for the button. Clicks anywhere on the pill stay with
/// it (no selection or mouse report starts under it); the wheel still
/// scrolls the pane.
pub(crate) fn render(
    pill: &Pill,
    ui: Ui,
    font: SharedString,
    motion: Motion,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> AnyElement {
    let icon_only = pill.layout == Layout::Icon;
    let live = motion != Motion::Leave;
    let button = div()
        .id("scroll-pill-bottom")
        .role(Role::Button)
        .aria_label(LABEL)
        .flex()
        .flex_shrink_0()
        .items_center()
        .justify_center()
        .gap(px(6.))
        .h(px(BUTTON))
        .map(|d| if icon_only { d.w(px(BUTTON)) } else { d.pl(px(10.)).pr(px(12.)) })
        .rounded(px(radius::pill()))
        .text_color(ui.text)
        .child(Icon::ArrowDown.svg().size(px(14.)).text_color(ui.text))
        .when(!icon_only, |d| d.child(div().text_size(px(text::LABEL)).font_weight(FontWeight::MEDIUM).child(LABEL)))
        .when(live, |d| {
            d.cursor_pointer()
                .hover(|s| s.bg(ui.control))
                .active(|s| s.bg(ui.control_hover))
                .when(icon_only, |d| d.tooltip(tooltip(LABEL)))
                .on_click(on_click)
        });
    let keys = (!pill.keys.is_empty()).then(|| {
        div()
            .id("scroll-pill-keys")
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(GROUP_GAP))
            .px(px(KEYS_PAD))
            .h_full()
            .children(pill.keys.iter().map(|group| {
                div().flex().items_center().gap(px(CAP_GAP)).children(group.iter().map(|cap| match cap {
                    Cap::Text(t) => keycap(t.clone(), ui),
                    Cap::Arrow(icon) => keycap_icon(*icon, ui),
                }))
            }))
            .when(live, |d| d.tooltip(tooltip("Jump to the previous or next command")))
    });
    let stop = |_: &gpui::MouseDownEvent, _: &mut Window, cx: &mut App| cx.stop_propagation();
    let stop_up = |_: &gpui::MouseUpEvent, _: &mut Window, cx: &mut App| cx.stop_propagation();
    let el = div()
        .id("scroll-pill")
        .absolute()
        .right(px(MARGIN))
        .bottom(px(MARGIN))
        .flex()
        .items_center()
        .h(px(HEIGHT))
        .p(px(INSET))
        .rounded(px(radius::pill()))
        .bg(Elevation::Popover.surface(ui))
        .shadow(Elevation::Popover.shadow(ui))
        .font_family(font)
        .text_color(ui.text)
        .cursor_default()
        .when(live, |d| {
            d.on_mouse_down(MouseButton::Left, stop)
                .on_mouse_down(MouseButton::Middle, stop)
                .on_mouse_down(MouseButton::Right, stop)
                .on_mouse_up(MouseButton::Left, stop_up)
                .on_mouse_up(MouseButton::Middle, stop_up)
                .on_mouse_up(MouseButton::Right, stop_up)
        })
        .child(button)
        .when_some(keys, |d, keys| d.child(div().w(px(1.)).h(px(16.)).mx(px(6.)).flex_shrink_0().bg(ui.divider)).child(keys));
    let ease = || ease_out_quint();
    match motion {
        Motion::Still => el.into_any_element(),
        Motion::Enter => el
            .with_animation("scroll-pill-in", Animation::new(ENTER).with_easing(ease()), |d, t| {
                d.opacity(t).bottom(px(MARGIN - RISE * (1. - t)))
            })
            .into_any_element(),
        Motion::Leave => el
            .with_animation("scroll-pill-out", Animation::new(EXIT).with_easing(ease()), |d, t| {
                d.opacity(1. - t).bottom(px(MARGIN - RISE * t))
            })
            .into_any_element(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use gpui::size;

    fn parts(k: &str) -> Vec<String> {
        crate::ui::controls::key_parts(k)
    }

    fn t(s: &str) -> Cap {
        Cap::Text(s.into())
    }

    #[test]
    fn shared_modifiers_make_one_group() {
        let keys = jump_keys_with(Some("ctrl-shift-up"), Some("ctrl-shift-down"), parts);
        assert_eq!(keys, vec![vec![t("Ctrl"), t("Shift"), Cap::Arrow(Icon::ArrowUp), Cap::Arrow(Icon::ArrowDown)]]);
        let mac = |k: &str| match k {
            "cmd-up" => vec!["Cmd".into(), "Up".into()],
            _ => vec!["Cmd".into(), "Down".into()],
        };
        let keys = jump_keys_with(Some("cmd-up"), Some("cmd-down"), mac);
        assert_eq!(keys, vec![vec![t("Cmd"), Cap::Arrow(Icon::ArrowUp), Cap::Arrow(Icon::ArrowDown)]]);
    }

    #[test]
    fn other_bindings_show_each() {
        let keys = jump_keys_with(Some("ctrl-shift-up"), Some("alt-j"), |k| match k {
            "alt-j" => vec!["Alt".into(), "J".into()],
            k => parts(k),
        });
        assert_eq!(keys, vec![vec![t("Ctrl"), t("Shift"), Cap::Arrow(Icon::ArrowUp)], vec![t("Alt"), t("J")]]);
        // A key without modifiers never merges.
        assert_eq!(jump_keys_with(Some("f7"), Some("f8"), parts).len(), 2);
        assert_eq!(jump_keys_with(None, Some("ctrl-shift-down"), parts), vec![vec![t("Ctrl"), t("Shift"), Cap::Arrow(Icon::ArrowDown)]]);
        assert!(jump_keys_with(None, None, parts).is_empty());
    }

    #[test]
    fn the_pill_shrinks_with_the_pane() {
        let keys = || jump_keys_with(Some("ctrl-shift-up"), Some("ctrl-shift-down"), parts);
        let at = |w: f32, h: f32| Pill::fit(size(px(w), px(h)), keys()).map(|p| p.layout);
        assert_eq!(at(1200., 600.), Some(Layout::Full));
        assert_eq!(at(320., 600.), Some(Layout::Label));
        assert_eq!(at(140., 600.), Some(Layout::Icon));
        assert_eq!(at(40., 600.), None, "no room for the icon");
        assert_eq!(at(1200., 60.), None, "too short");
        // Without keys it never shows the divider.
        let p = Pill::fit(size(px(1200.), px(600.)), Vec::new()).unwrap();
        assert_eq!(p.layout, Layout::Label);
        // Narrower layouts drop the keys.
        assert!(Pill::fit(size(px(320.), px(600.)), keys()).unwrap().keys.is_empty());
        // Each layout fits the pane it was picked for.
        for w in (40..1400).step_by(10) {
            if let Some(p) = Pill::fit(size(px(w as f32), px(600.)), keys()) {
                assert!(p.width() <= w as f32 - 2. * MARGIN, "{w}: {p:?}");
            }
        }
    }

    #[test]
    fn shows_from_half_a_screen_up() {
        assert!(!wanted(0, 24));
        assert!(!wanted(11, 24));
        assert!(wanted(12, 24));
        assert!(wanted(1, 1));
        assert!(wanted(1, 0));
    }
}
