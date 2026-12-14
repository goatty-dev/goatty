//! Dialogs: one look for every question goatty asks over a window (closing
//! a busy pane, a risky paste, a remote host's problem, the settings
//! window's editors).
//!
//! A dialog is one calm surface, read top to bottom, with no bands, rules
//! or tints splitting it up:
//! - the header: an optional tone badge (a round icon in the tone's soft
//!   fill) on its own line, then the title at [`text::DIALOG`] with one
//!   muted sentence tight under it, so the two read as one block;
//! - the body (optional), which scrolls only when the window is too short
//!   for it, with a scrollbar in its right padding when the dialog has a
//!   [`Dialog::scroll`] handle (the settings window's modals do);
//! - an optional note or switch ("Don't ask again") on its own line, then
//!   the actions, right-aligned (the main one last).
//!
//! Every zone shares the same padding ([`PAD`]), so the badge, the title,
//! the body and the note start on one line and the last button ends on the
//! other. Status lives in the badge and the buttons, never in the surface:
//! the card is [`Elevation::Dialog`]'s plain surface (a hairline ring, a key
//! and an ambient shadow). Widths come from [`Size`]. A body that needs a
//! status line uses [`callout`], whose icon sits on its first line.
//!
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
    div, ease_out_quint, prelude::*, px,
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
/// The padding around and between the zones: the badge, the title, the
/// body and the note start on one line, the last button ends on the other.
const PAD: f32 = 24.;
/// The tone badge's diameter, and its icon's size.
const BADGE: f32 = 36.;
const BADGE_ICON: f32 = 18.;
/// Line heights: set, not left to GPUI's default (1.618), so the title and
/// its sentence sit close together and wrapped lines don't drift apart.
const TITLE_LINE: f32 = 24.;
const BODY_LINE: f32 = 20.;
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

    /// Above the buttons: a short note or a "Don't ask again" switch.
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

    /// Scroll the body with `scroll` (so keyboard focus can reveal controls in it).
    pub fn scroll(mut self, scroll: Option<SmoothScroll>) -> Self {
        self.scroll = scroll;
        self
    }

    /// The card. It occludes what's under it and keeps clicks inside from
    /// reaching the scrim.
    pub fn card(self, ui: Ui) -> Stateful<Div> {
        let tone = ui.tone(self.tone);
        let badge = self.icon.map(|icon| {
            let (bg, fg) = if self.tone == Tone::Neutral { (ui.control, ui.text) } else { (tone.container, tone.icon) };
            div()
                .flex_none()
                .size(px(BADGE))
                .mb(px(14.))
                .rounded(px(radius::pill()))
                .bg(bg)
                .flex()
                .items_center()
                .justify_center()
                .child(icon.show(|s| s.size(px(BADGE_ICON)).text_color(fg)))
        });
        let header = div()
            .flex_none()
            .flex()
            .flex_col()
            .items_start()
            .px(px(PAD))
            .pt(px(PAD))
            .children(badge)
            .child(
                div()
                    .text_size(px(text::DIALOG))
                    .line_height(px(TITLE_LINE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_color(ui.text)
                    .child(self.title.clone()),
            )
            .when_some(self.description, |d, t| d.child(div().mt(px(6.)).text_color(ui.muted).child(t)));
        let body = self.body.map(|body| {
            let content = div()
                .id(SharedString::from(format!("{}-body", self.id)))
                // Takes its natural height; shrinks (and scrolls) only when
                // the window is too short for the whole card.
                .flex_shrink(1.)
                .min_h_0()
                .overflow_y_scroll()
                .when_some(self.scroll.as_ref(), |d, scroll| d.smooth_scroll(scroll))
                .px(px(PAD))
                .pt(px(20.))
                .child(body);
            // The scrollbar sits in the body's right padding, so a list cut
            // off by the window shows that it goes on.
            let bar = self.scroll.map(|scroll| scroll.scrollbar(ui.faint.opacity(0.6), ui.muted));
            div().relative().flex().flex_col().flex_shrink(1.).min_h_0().child(content).children(bar)
        });
        // The note on its own line (a switch with two lines of text never
        // fits beside three buttons), then the buttons, right-aligned.
        let note = self.note.map(|note| div().w_full().pt(px(20.)).text_size(px(text::SMALL)).text_color(ui.muted).child(note));
        let actions = (!self.actions.is_empty())
            .then(|| div().w_full().flex().flex_wrap().items_center().justify_end().gap(px(8.)).pt(px(PAD)).children(self.actions));
        let footer =
            (note.is_some() || actions.is_some()).then(|| div().flex_none().flex().flex_col().px(px(PAD)).children(note).children(actions));
        div()
            .id(SharedString::from(format!("{}-card", self.id)))
            .occlude()
            .w(px(self.size.width()))
            .max_w_full()
            .min_h_0()
            .flex()
            .flex_col()
            .pb(px(PAD))
            .rounded(px(Elevation::Dialog.radius()))
            .bg(Elevation::Dialog.surface(ui))
            .shadow(Elevation::Dialog.shadow(ui))
            .text_size(px(text::BODY))
            .line_height(px(BODY_LINE))
            .text_color(ui.text)
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(header)
            .children(body)
            .children(footer)
    }
}

/// A status line in a dialog's body: the tone's icon on the first line of
/// `title`, `detail` muted under it, on the tone's faint fill (`filled`) or
/// on the dialog itself (a list of them, like paste-confirm's risks).
pub fn callout(ui: Ui, tone: Tone, icon: Icon, title: impl Into<SharedString>, detail: Option<SharedString>, filled: bool) -> Div {
    let t = ui.tone(tone);
    let fg = if tone == Tone::Neutral { ui.muted } else { t.icon };
    div()
        .flex()
        .items_start()
        .gap(px(12.))
        .when(filled, |d| d.px(px(14.)).py(px(12.)).rounded(px(radius::of(radius::CONTROL))).bg(t.wash))
        // As tall as the first line, so the icon sits on it.
        .child(div().flex_none().h(px(BODY_LINE)).flex().items_center().child(icon.svg().size(px(16.)).text_color(fg)))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(div().text_color(ui.text).font_weight(FontWeight::MEDIUM).child(title.into()))
                .when_some(detail, |d, detail| {
                    d.child(div().text_size(px(text::SMALL)).line_height(px(18.)).text_color(ui.muted).child(detail))
                }),
        )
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
