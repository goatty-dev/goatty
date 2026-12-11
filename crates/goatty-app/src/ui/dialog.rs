//! Dialogs: one look for every question goatty asks over a window (closing
//! a busy pane, a risky paste, a remote host's problem, the settings
//! window's editors).
//!
//! A dialog has three zones, top to bottom, told apart by type and tone
//! rather than lines:
//! - the header: an optional tone badge (what kind of question), the title
//!   at [`text::DIALOG`] and one muted sentence;
//! - the body (optional), which scrolls when the window is short;
//! - the action bar, a step darker than the dialog, with an optional note
//!   or switch on the left and the buttons on the right (the main one last).
//!
//! The card floats at [`Elevation::Dialog`] (no outline: a contact edge,
//! a key and an ambient shadow). A toned dialog also gets a faint wash of
//! its tone across the header, unless its body already carries a callout
//! in that tone ([`Dialog::wash`]). Widths come from [`Size`].
//! [`overlay`] puts a card over the window: a scrim that fades in and the
//! card rising into place on a spring. [`leaving`] plays it backwards for
//! the moment after the dialog closed (the caller keeps the card for
//! [`EXIT`]). Clicks on the scrim reach the overlay's own handlers; the
//! caller decides whether they close the dialog.
//!
//! Tone and buttons say different things: the tone says what kind of
//! question it is (a warning: something may be lost), the main button
//! says what it does. A dialog whose main action ends something (closing a
//! busy pane, a restart that ends sessions) makes it
//! `ButtonKind::Destructive`; a safe main action is `Primary` even under a
//! warning (paste-confirm's cleaned paste), and a destructive action that
//! isn't the main one is `Danger` (paste-confirm's "Paste as is").

use std::time::Duration;

use gpui::{
    Animation, AnimationExt, AnyElement, Div, FontWeight, IntoElement, MouseButton, SharedString, SpringAnimation, SpringConfig, Stateful,
    div, ease_out_quint, linear_color_stop, linear_gradient, prelude::*, px,
};

use super::icons::Icon;
use super::smooth_scroll::{SmoothScroll, SmoothScrollExt};
use super::style::{Elevation, Tone, Ui, radius, text};

/// A dialog's width: pick by what it holds, never a literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Size {
    /// A question and two or three short buttons.
    Small,
    /// The default: a few paragraphs, a form, three buttons.
    #[default]
    Medium,
    /// A preview (code, a paste) that needs the room.
    Large,
}

impl Size {
    pub fn width(self) -> f32 {
        match self {
            Size::Small => 420.,
            Size::Medium => 520.,
            Size::Large => 640.,
        }
    }
}

/// Room kept between a dialog and the window's edges.
const MARGIN: f32 = 16.;
/// The left and right padding of every zone, the action bar included, so
/// the note lines up with the text above and the last button with its edge.
const PAD_X: f32 = 24.;
/// How far the card rises when it opens.
const RISE: f32 = 18.;
/// How far it drops while it leaves.
const DROP: f32 = 8.;
/// How long [`leaving`] plays: keep the card this long after it closed.
pub const EXIT: Duration = Duration::from_millis(150);
/// Quick, with a whisper of overshoot.
const SPRING: SpringConfig = SpringConfig::new(520., 40., 1.);

/// The parts of a dialog card. Build with [`Dialog::new`], render with
/// [`Dialog::card`] (the card alone, for a view that is the dialog) and put
/// it over a window with [`overlay`].
pub struct Dialog {
    id: SharedString,
    title: SharedString,
    tone: Tone,
    icon: Option<Icon>,
    description: Option<SharedString>,
    body: Option<AnyElement>,
    note: Option<AnyElement>,
    actions: Vec<AnyElement>,
    size: Size,
    wash: bool,
    scroll: Option<SmoothScroll>,
}

impl Dialog {
    pub fn new(id: impl Into<SharedString>, title: impl Into<SharedString>) -> Self {
        Self {
            id: id.into(),
            title: title.into(),
            tone: Tone::Neutral,
            icon: None,
            description: None,
            body: None,
            note: None,
            actions: Vec::new(),
            size: Size::default(),
            wash: true,
            scroll: None,
        }
    }

    /// What kind of question this is: a warning before something ends, an
    /// error that needs a decision, information.
    pub fn tone(mut self, tone: Tone) -> Self {
        self.tone = tone;
        self
    }

    /// The badge beside the title, tinted by the tone.
    pub fn icon(mut self, icon: Icon) -> Self {
        self.icon = Some(icon);
        self
    }

    /// One or two sentences under the title.
    pub fn description(mut self, text: impl Into<SharedString>) -> Self {
        let text = text.into();
        self.description = (!text.is_empty()).then_some(text);
        self
    }

    pub fn body(mut self, body: impl IntoElement) -> Self {
        self.body = Some(body.into_any_element());
        self
    }

    /// Left of the buttons: a short note or a "Don't ask again" switch.
    pub fn note(mut self, note: impl IntoElement) -> Self {
        self.note = Some(note.into_any_element());
        self
    }

    /// The buttons, left to right (the main action last).
    pub fn actions(mut self, actions: impl IntoIterator<Item = impl IntoElement>) -> Self {
        self.actions.extend(actions.into_iter().map(IntoElement::into_any_element));
        self
    }

    pub fn size(mut self, size: Size) -> Self {
        self.size = size;
        self
    }

    /// Whether a toned header gets the tone's wash (on by default). Turn it
    /// off when the body has a callout in the same tone, so the dialog
    /// doesn't say "warning" three times.
    pub fn wash(mut self, wash: bool) -> Self {
        self.wash = wash;
        self
    }

    /// Scroll the body with `scroll` (so keyboard focus can reveal controls in it).
    pub fn scroll(mut self, scroll: Option<SmoothScroll>) -> Self {
        self.scroll = scroll;
        self
    }

    /// The card. It occludes what's under it and keeps clicks inside from
    /// reaching the scrim.
    pub fn card(self, ui: Ui) -> Stateful<Div> {
        let tone = ui.tone(self.tone);
        let r = Elevation::Dialog.radius();
        let surface = Elevation::Dialog.surface(ui);
        let bg = if self.tone == Tone::Neutral || !self.wash {
            surface.into()
        } else {
            linear_gradient(180., linear_color_stop(surface.blend(tone.wash), 0.), linear_color_stop(surface, 0.42))
        };
        let header = div()
            .flex_none()
            .flex()
            .items_start()
            .gap(px(16.))
            .px(px(PAD_X))
            .pt(px(PAD_X))
            .pb(px(if self.body.is_some() { 8. } else { 20. }))
            .when_some(self.icon, |d, icon| {
                let (bg, fg) = if self.tone == Tone::Neutral { (ui.field, ui.text) } else { (tone.container, tone.icon) };
                d.child(
                    div()
                        .flex_none()
                        .size(px(40.))
                        .rounded(px(radius::of(radius::BADGE)))
                        .bg(bg)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon.show(|s| s.size(px(20.)).text_color(fg))),
                )
            })
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .flex()
                    .flex_col()
                    .gap(px(6.))
                    // Level with the middle of the badge for a one-line title.
                    .when(self.icon.is_some(), |d| d.pt(px(7.)))
                    .child(
                        div()
                            .text_size(px(text::DIALOG))
                            .line_height(px(26.))
                            .font_weight(FontWeight::SEMIBOLD)
                            .text_color(ui.text)
                            .child(self.title.clone()),
                    )
                    .when_some(self.description, |d, t| d.child(div().text_size(px(text::BODY)).text_color(ui.muted).child(t))),
            );
        let body = self.body.map(|body| {
            div()
                .id(SharedString::from(format!("{}-body", self.id)))
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .when_some(self.scroll, |d, scroll| d.smooth_scroll(&scroll))
                .px(px(PAD_X))
                .pt(px(8.))
                .pb(px(20.))
                .child(body)
        });
        let has_actions = !self.actions.is_empty() || self.note.is_some();
        let footer = has_actions.then(|| {
            div()
                .flex_none()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_end()
                .gap(px(8.))
                .px(px(PAD_X))
                .py(px(14.))
                .rounded_b(px(r))
                .bg(ui.action_bar)
                .when_some(self.note, |d, note| {
                    // Takes the room the buttons leave and wraps above them when there's none.
                    d.child(div().flex_1().min_w(px(160.)).mr(px(8.)).text_size(px(text::SMALL)).text_color(ui.muted).child(note))
                })
                .children(self.actions)
        });
        div()
            .id(SharedString::from(format!("{}-card", self.id)))
            .occlude()
            .w(px(self.size.width()))
            .max_w_full()
            .min_h_0()
            .flex()
            .flex_col()
            .rounded(px(r))
            .bg(bg)
            .shadow(Elevation::Dialog.shadow(ui))
            .text_size(px(text::BODY))
            .text_color(ui.text)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .children(body)
            .children(footer)
    }
}

/// `card` over the window: a scrim that fades in, the card rising into the
/// middle. The overlay occludes the window; give it the handlers for clicks
/// on the scrim and keys.
pub fn overlay(ui: Ui, id: impl Into<SharedString>, card: impl IntoElement) -> Stateful<Div> {
    let id: SharedString = id.into();
    div()
        .id(id.clone())
        .absolute()
        .inset_0()
        .occlude()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .p(px(MARGIN))
        .child(div().absolute().inset_0().bg(ui.scrim).with_animation(
            SharedString::from(format!("{id}-scrim")),
            Animation::new(Duration::from_millis(200)).with_easing(ease_out_quint()),
            |d, t| d.opacity(t),
        ))
        // Full width, so the card's `max_w_full` has a width to hold to.
        .child(div().relative().w_full().flex().flex_col().items_center().max_h_full().min_h_0().child(card).with_spring(
            SharedString::from(format!("{id}-rise")),
            SpringAnimation::new(SPRING).to(1f32).from(0.).with_epsilon(0.002),
            |d, v| d.opacity(v.clamp(0., 1.)).top(px((1. - v) * RISE)),
        ))
}

/// `card` on its way out, for [`EXIT`] after the dialog closed: the scrim
/// fades and the card drops a little while it fades. It doesn't take
/// clicks: the window is already the user's again.
pub fn leaving(ui: Ui, id: impl Into<SharedString>, card: impl IntoElement) -> Div {
    let id: SharedString = id.into();
    let fade = Animation::new(EXIT).with_easing(ease_out_quint());
    div()
        .absolute()
        .inset_0()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .p(px(MARGIN))
        .child(div().absolute().inset_0().bg(ui.scrim).with_animation(
            SharedString::from(format!("{id}-scrim-out")),
            fade.clone(),
            |d, t| d.opacity(1. - t),
        ))
        .child(div().relative().w_full().flex().flex_col().items_center().max_h_full().min_h_0().child(card).with_animation(
            SharedString::from(format!("{id}-drop")),
            fade,
            |d, t| d.opacity(1. - t).top(px(t * DROP)),
        ))
}
