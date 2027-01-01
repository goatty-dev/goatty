//! [`ToastLayer`]: draws one window's toasts in its bottom-right corner,
//! runs their timers and moves them.
//!
//! A window's root view creates one and renders it as its last child (it
//! positions itself absolutely). Nothing in it is focusable, so the terminal
//! keeps the keyboard. Each card occludes the terminal below it (no
//! selections through a toast); the space between cards does not.
//!
//! Looks: a card floats at [`Elevation::Toast`] (no outline, no tint): the
//! tone's icon and the close button sit on the title's first line, the body
//! muted right under it, the buttons below (the first one is the main one).
//! Several toasts form a deck ([`deck`]): the newest in front, two older
//! ones peeking out above it. With the pointer over the deck every timer
//! waits at once, and after a short rest ([`EXPAND_AFTER`], so a pointer
//! passing through the corner doesn't throw cards over the output) it fans
//! out into a column, no taller than the window. It folds back as soon as
//! the pointer leaves.
//!
//! Motion: every card has springs for where it sits (height above the
//! corner, inset, height), whether it shows, how much of its content shows,
//! and its sideways offset. They are stepped here, once per frame while
//! something moves, so a card keeps its velocity when its target changes
//! (a new toast pushes the deck back mid-animation) and a swipe hands its
//! release velocity to the fling. New cards rise in from below; leaving
//! ones fade and drift right, or fly out the way they were swiped. With
//! `reduce_motion` cards jump to their places.
//!
//! The close button shows faintly on every card (fully under the pointer or
//! while the deck is fanned out), so it can be found without hovering.
//!
//! Swiping: press a card (not its buttons) and pull it sideways. Far enough
//! or fast enough and it's dismissed; otherwise it springs back. Pulling
//! left is resisted until it's clearly meant.
//!
//! For screen readers each card is a live region (an alert for warnings and
//! errors, a status otherwise) named by its text, so it's announced when it
//! appears or its text changes; its buttons are named buttons.
//!
//! Timers are one GPUI task for the earliest deadline, so a window with
//! toasts but nothing moving and no change in sight draws no frames.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::accesskit::Live;
use gpui::{
    AnyElement, Context, DispatchPhase, Div, EntityId, FontWeight, Hsla, IntoElement, MouseButton, MouseDownEvent, MouseMoveEvent,
    MouseUpEvent, Render, Role, SharedString, SpringConfig, SpringState, Stateful, Task, Window, canvas, div, prelude::*, px,
};

use super::deck::{self, Place};
use super::stack::Stack;
use super::{Handler, Level, Toast, ToastId};
use crate::settings::AppSettings;
use crate::ui::icons::Icon;
use crate::ui::style::{Elevation, Tone, Ui, radius, text};

const WIDTH: f32 = 372.;
/// The card's top and bottom padding.
const PAD_Y: f32 = 14.;
/// The title's line height: the icon and the close button center on it.
const TITLE_LINE: f32 = 20.;
/// The close button's size.
const CLOSE: f32 = 24.;
const MARGIN: f32 = 16.;
/// A taller body scrolls.
const MAX_BODY_HEIGHT: f32 = 120.;
/// How far a new card rises into place: less than the layer's margin, so
/// it isn't clipped by the window's edge on the way.
const ENTER_RISE: f32 = 12.;
/// Hover this long before the deck fans out.
const EXPAND_AFTER: Duration = Duration::from_millis(200);
/// Room kept above the fanned-out deck (the tab bar).
const TOP_ROOM: f32 = 56.;
/// The close button's opacity until the pointer is on the card.
const CLOSE_REST: f32 = 0.4;
/// How far a card that times out drifts right while it fades.
const EXIT_DRIFT: f32 = 36.;
/// Pulling a card left moves it this much of the way (it's dismissed to
/// the right, towards the edge, more naturally).
const LEFT_RESISTANCE: f32 = 0.55;

/// How often a toast that asks a host or a file whether it still holds does
/// so while the user is at the window (a host may start a shell to tell).
const CHECK_EVERY: Duration = Duration::from_secs(120);
/// Coming back to the window asks again, but not more often than this.
const CHECK_GAP: Duration = Duration::from_secs(10);

/// Places in the deck: settles in ~0.35 s with a hint of overshoot.
const LAYOUT: SpringConfig = SpringConfig::new(380., 33., 1.);
/// Showing, hiding and revealing content.
const PRESENCE: SpringConfig = SpringConfig::new(300., 32., 1.);
/// Sideways: back after a short pull, or out after a swipe.
const SIDEWAYS: SpringConfig = SpringConfig::new(340., 34., 1.);

/// One value moved by a spring.
#[derive(Debug, Clone, Copy)]
struct Spring {
    pos: f32,
    vel: f32,
}

impl Spring {
    fn at(pos: f32) -> Self {
        Self { pos, vel: 0. }
    }

    /// Advance towards `target` by `dt` seconds; whether it's still moving.
    fn step(&mut self, config: SpringConfig, target: f32, dt: f32, epsilon: f32, snap: bool) -> bool {
        if snap {
            *self = Self::at(target);
            return false;
        }
        if dt > 0. {
            let s = config.step(SpringState { position: self.pos, velocity: self.vel }, target, dt);
            (self.pos, self.vel) = (s.position, s.velocity);
        }
        let settled = (self.pos - target).abs() < epsilon && self.vel.abs() < epsilon * 20.;
        if settled {
            *self = Self::at(target);
        }
        !settled
    }
}

/// A card's motion, kept per [`slot`](super::stack::Entry::slot).
#[derive(Debug, Clone, Copy)]
struct Motion {
    y: Spring,
    inset: Spring,
    /// `None` while the card takes its natural height.
    height: Option<Spring>,
    shown: Spring,
    reveal: Spring,
    x: Spring,
    /// Swiped away: the direction it flies out in.
    fling: Option<f32>,
}

impl Motion {
    /// A card that's just arrived: in its place, not shown yet.
    fn entering(place: Place) -> Self {
        Self {
            y: Spring::at(place.y),
            inset: Spring::at(place.inset),
            height: None,
            shown: Spring::at(0.),
            reveal: Spring::at(place.reveal),
            x: Spring::at(0.),
            fling: None,
        }
    }
}

/// A card being pulled sideways.
#[derive(Debug, Clone, Copy)]
struct Drag {
    slot: u64,
    /// Where the pointer went down (window x).
    origin: f32,
    /// Moved past the slop: it's a drag, not a click.
    active: bool,
    /// The last pointer x and when, for the release velocity.
    last: (f32, Instant),
    velocity: f32,
}

pub struct ToastLayer {
    stack: Stack,
    /// The pointer is over the layer, between cards. (A card occludes the
    /// layer under it, so the layer alone doesn't know.)
    hover_layer: bool,
    /// The card under the pointer.
    hover_card: Option<u64>,
    /// The pointer rested on the toasts long enough: they fan out.
    expanded: bool,
    /// Waits [`EXPAND_AFTER`] before setting `expanded`.
    expand_timer: Option<Task<()>>,
    drag: Option<Drag>,
    window_active: bool,
    timer: Option<Task<()>>,
    motion: HashMap<u64, Motion>,
    /// The cards' natural heights by slot, measured while painting.
    heights: Rc<RefCell<HashMap<u64, f32>>>,
    /// The last animated frame, `None` while nothing moves.
    last_frame: Option<Instant>,
    /// When a toast last asked whether it still holds ([`Toast::checked_by`]).
    checked: HashMap<ToastId, Instant>,
    /// Asks every [`CHECK_EVERY`] while such a toast shows in the active window.
    check_timer: Option<Task<()>>,
    _subscription: gpui::Subscription,
}

impl ToastLayer {
    /// A terminal window's layer, registered so [`super::show`] finds it.
    /// It also gets toasts while no goatty window is active.
    pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        Self::register(window, true, cx)
    }

    /// The layer of a secondary window (settings): toasts go there only
    /// while it's active, or when shown in it.
    pub fn secondary(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        Self::register(window, false, cx)
    }

    fn register(window: &mut Window, fallback: bool, cx: &mut Context<'_, Self>) -> Self {
        let me = cx.entity().downgrade();
        let pending = super::register(cx, window.window_handle(), me, fallback);
        let sub = cx.observe_window_activation(window, |this, window, cx| {
            this.window_active = window.is_window_active();
            this.recheck(cx);
            if this.window_active {
                this.ask_checks(CHECK_GAP, cx);
            }
            this.sync_pause(cx);
        });
        let mut this = Self {
            stack: Stack::default(),
            hover_layer: false,
            hover_card: None,
            expanded: false,
            expand_timer: None,
            drag: None,
            window_active: window.is_window_active(),
            timer: None,
            motion: HashMap::new(),
            heights: Rc::default(),
            last_frame: None,
            checked: HashMap::new(),
            check_timer: None,
            _subscription: sub,
        };
        let now = Instant::now();
        this.stack.set_paused(!this.window_active, now);
        for (id, toast) in pending {
            this.stack.push(id, toast, now);
        }
        this.changed(cx);
        this
    }

    pub(super) fn window_active(&self) -> bool {
        self.window_active
    }

    pub(super) fn contains(&self, id: ToastId) -> bool {
        self.stack.contains(id)
    }

    pub(super) fn primary_action(&self) -> Option<(ToastId, Handler)> {
        self.stack.primary_action()
    }

    pub(super) fn show(&mut self, id: ToastId, toast: Toast, cx: &mut Context<'_, Self>) {
        // Whoever shows it just found out.
        self.checked.insert(id, Instant::now());
        self.stack.push(id, toast, Instant::now());
        self.changed(cx);
    }

    pub(super) fn update(&mut self, id: ToastId, toast: Toast, cx: &mut Context<'_, Self>) {
        if !self.stack.update(id, toast.clone(), Instant::now()) {
            self.stack.push(id, toast, Instant::now());
        }
        self.changed(cx);
    }

    pub(super) fn dismiss(&mut self, id: ToastId, cx: &mut Context<'_, Self>) {
        if self.stack.contains(id) {
            self.stack.dismiss(id, Instant::now());
            self.changed(cx);
        }
    }

    /// Dismiss the toast with `key`, if one shows here.
    pub(super) fn dismiss_key(&mut self, key: &str, cx: &mut Context<'_, Self>) {
        let shown = self.stack.entries().iter().find(|e| !e.leaving() && e.toast.key.as_deref() == Some(key)).map(|e| e.id);
        if let Some(id) = shown {
            self.dismiss(id, cx);
        }
    }

    /// Dismiss the toasts that don't hold any more ([`Toast::while_true`]).
    pub(super) fn recheck(&mut self, cx: &mut Context<'_, Self>) {
        let stale: Vec<ToastId> = self.stack.entries().iter().filter(|e| !e.leaving() && !e.toast.still_true(cx)).map(|e| e.id).collect();
        for id in stale {
            self.dismiss(id, cx);
        }
    }

    /// Ask the toasts that can ([`Toast::checked_by`]) and weren't asked for
    /// `gap` whether they still hold; the ones that don't go away.
    pub(super) fn ask_checks(&mut self, gap: Duration, cx: &mut Context<'_, Self>) {
        let now = Instant::now();
        let shown = self.stack.entries().iter().filter(|e| !e.leaving());
        self.checked.retain(|id, _| shown.clone().any(|e| e.id == *id));
        for e in shown {
            let Some(check) = e.toast.check.clone() else { continue };
            if self.checked.get(&e.id).is_some_and(|t| now.duration_since(*t) < gap) {
                continue;
            }
            let id = e.id;
            self.checked.insert(id, now);
            cx.spawn(async move |this, cx| {
                if !cx.background_executor().spawn(async move { (check.0)() }).await {
                    let _ = this.update(cx, |this, cx| this.dismiss(id, cx));
                }
            })
            .detach();
        }
    }

    /// Keep asking while the user looks at a toast that can be overtaken.
    fn sync_check_timer(&mut self, cx: &mut Context<'_, Self>) {
        if !self.window_active || !self.stack.entries().iter().any(|e| !e.leaving() && e.toast.check.is_some()) {
            self.check_timer = None;
        } else if self.check_timer.is_none() {
            self.check_timer = Some(cx.spawn(async move |this, cx| {
                loop {
                    cx.background_executor().timer(CHECK_EVERY).await;
                    if this.update(cx, |this, cx| this.ask_checks(CHECK_GAP, cx)).is_err() {
                        return;
                    }
                }
            }));
        }
    }

    pub(super) fn dismiss_all(&mut self, cx: &mut Context<'_, Self>) {
        if !self.stack.is_empty() {
            self.stack.dismiss_all(Instant::now());
            self.changed(cx);
        }
    }

    /// The pointer is over the toasts: they fan out and their timers wait.
    fn hovered(&self) -> bool {
        self.hover_layer || self.hover_card.is_some()
    }

    fn set_hover(&mut self, layer: Option<bool>, card: Option<(u64, bool)>, cx: &mut Context<'_, Self>) {
        let before = self.hovered();
        if let Some(on) = layer {
            self.hover_layer = on;
        }
        match card {
            Some((slot, true)) => self.hover_card = Some(slot),
            Some((slot, false)) if self.hover_card == Some(slot) => self.hover_card = None,
            _ => {}
        }
        if self.hovered() != before {
            self.sync_expand(cx);
            self.sync_pause(cx);
        }
    }

    /// Fan out after the pointer rested on the toasts, fold back at once
    /// when it leaves.
    fn sync_expand(&mut self, cx: &mut Context<'_, Self>) {
        if !self.hovered() {
            self.expanded = false;
            self.expand_timer = None;
        } else if !self.expanded && self.expand_timer.is_none() {
            if cx.reduce_motion() {
                self.expanded = true;
                return;
            }
            self.expand_timer = Some(cx.spawn(async move |this, cx| {
                cx.background_executor().timer(EXPAND_AFTER).await;
                let _ = this.update(cx, |this, cx| {
                    this.expand_timer = None;
                    if this.hovered() {
                        this.expanded = true;
                        cx.notify();
                    }
                });
            }));
        }
    }

    fn sync_pause(&mut self, cx: &mut Context<'_, Self>) {
        self.stack.set_paused(self.hovered() || self.drag.is_some() || !self.window_active, Instant::now());
        self.changed(cx);
    }

    /// Expire what's due, redraw, and wait for the next deadline.
    fn changed(&mut self, cx: &mut Context<'_, Self>) {
        let now = Instant::now();
        self.stack.advance(now);
        let gone = |slot: Option<u64>| slot.is_some_and(|s| !self.stack.entries().iter().any(|e| e.slot == s && !e.leaving()));
        if gone(self.hover_card) {
            // It went away under the pointer (dismissed, swiped).
            self.hover_card = None;
        }
        if self.stack.is_empty() {
            self.hover_layer = false;
            self.drag = None;
        }
        if !self.hovered() && (self.expanded || self.expand_timer.is_some()) {
            self.sync_expand(cx);
        }
        self.stack.set_paused(self.hovered() || self.drag.is_some() || !self.window_active, now);
        self.timer = self.stack.next_wake().map(|at| {
            let wait = at.saturating_duration_since(now) + Duration::from_millis(1);
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(wait).await;
                let _ = this.update(cx, |this, cx| this.changed(cx));
            })
        });
        self.sync_check_timer(cx);
        cx.notify();
    }

    // ---- swiping ------------------------------------------------------------

    fn drag_start(&mut self, slot: u64, x: f32, cx: &mut Context<'_, Self>) {
        if self.stack.entries().iter().any(|e| e.slot == slot && !e.leaving()) {
            self.drag = Some(Drag { slot, origin: x, active: false, last: (x, Instant::now()), velocity: 0. });
            self.sync_pause(cx);
        }
    }

    fn drag_move(&mut self, x: f32, cx: &mut Context<'_, Self>) {
        let Some(d) = self.drag.as_mut() else { return };
        let now = Instant::now();
        let dt = now.duration_since(d.last.1).as_secs_f32();
        if dt > 0.001 {
            // Smoothed, so one jittery event doesn't decide a flick.
            let v = (x - d.last.0) / dt;
            d.velocity = d.velocity * 0.3 + v * 0.7;
            d.last = (x, now);
        }
        let dx = x - d.origin;
        if !d.active && dx.abs() < deck::DRAG_SLOP {
            return;
        }
        d.active = true;
        let offset = if dx < 0. { dx * LEFT_RESISTANCE } else { dx };
        if let Some(m) = self.motion.get_mut(&d.slot) {
            m.x = Spring { pos: offset, vel: 0. };
        }
        cx.notify();
    }

    fn drag_end(&mut self, x: f32, width: f32, cx: &mut Context<'_, Self>) {
        let Some(d) = self.drag.take() else { return };
        if d.active {
            let quiet = d.last.1.elapsed() > Duration::from_millis(80);
            // Held still before letting go: no flick.
            let velocity = if quiet { 0. } else { d.velocity };
            let dx = x - d.origin;
            let id = self.stack.entries().iter().find(|e| e.slot == d.slot && !e.leaving()).map(|e| e.id);
            let m = self.motion.get_mut(&d.slot);
            match (deck::swipe_away(dx, velocity, width), id, m) {
                (Some(dir), Some(id), Some(m)) => {
                    m.fling = Some(dir);
                    m.x.vel = velocity;
                    self.stack.dismiss(id, Instant::now());
                }
                (None, _, Some(m)) => m.x.vel = if dx < 0. { velocity * LEFT_RESISTANCE } else { velocity },
                _ => {}
            }
        }
        self.sync_pause(cx);
    }

    // ---- motion -------------------------------------------------------------

    /// Step every card's springs to `now`; whether anything still moves.
    fn animate(&mut self, width: f32, room: f32, reduce_motion: bool) -> bool {
        let now = Instant::now();
        // At most a few frames' worth: after a pause (nothing moved), start
        // from where things are rather than jumping.
        let dt = self.last_frame.map_or(0., |t| now.duration_since(t).as_secs_f32().min(0.05));
        let expanded = self.expanded || self.drag.is_some_and(|d| d.active);
        let heights = self.heights.borrow();
        let visible: Vec<usize> = (0..self.stack.entries().len()).filter(|&i| !self.stack.entries()[i].leaving()).collect();
        let natural: Vec<Option<f32>> = visible.iter().map(|&i| heights.get(&self.stack.entries()[i].slot).copied()).collect();
        let places = deck::places(&natural, expanded, room);
        let dragged = self.drag.filter(|d| d.active).map(|d| d.slot);
        let mut moving = false;
        for (ix, e) in self.stack.entries().iter().enumerate() {
            let place = visible.iter().position(|&v| v == ix).map(|p| places[p]);
            let m = self
                .motion
                .entry(e.slot)
                .or_insert_with(|| Motion::entering(place.unwrap_or(Place { y: 0., inset: 0., height: None, shown: 0., reveal: 1. })));
            let snap = reduce_motion;
            match place {
                Some(p) => {
                    moving |= m.y.step(LAYOUT, p.y, dt, 0.2, snap);
                    moving |= m.inset.step(LAYOUT, p.inset, dt, 0.2, snap);
                    moving |= m.shown.step(PRESENCE, p.shown, dt, 0.002, snap);
                    moving |= m.reveal.step(PRESENCE, p.reveal, dt, 0.002, snap);
                    match p.height {
                        Some(h) => {
                            // Starts from the card's natural height, where it is now.
                            let s = m.height.get_or_insert_with(|| Spring::at(heights.get(&e.slot).copied().unwrap_or(h)));
                            moving |= s.step(LAYOUT, h, dt, 0.2, snap);
                        }
                        None => {
                            // Back to the natural height: animate there, then let go.
                            let back = match (m.height.as_mut(), heights.get(&e.slot)) {
                                (Some(s), Some(&h)) => s.step(LAYOUT, h, dt, 0.2, snap),
                                _ => false,
                            };
                            if back {
                                moving = true;
                            } else {
                                m.height = None;
                            }
                        }
                    }
                    if dragged != Some(e.slot) {
                        moving |= m.x.step(SIDEWAYS, 0., dt, 0.2, snap);
                    }
                }
                None => {
                    // Leaving: fade out where it is, drifting right or flying
                    // out the way it was swiped.
                    let out = m.fling.map_or(EXIT_DRIFT, |dir| dir * (width + 2. * MARGIN));
                    moving |= m.x.step(SIDEWAYS, out, dt, 0.5, snap);
                    moving |= m.shown.step(PRESENCE, 0., dt, 0.002, snap);
                }
            }
        }
        drop(heights);
        let slots: Vec<u64> = self.stack.entries().iter().map(|e| e.slot).collect();
        self.motion.retain(|slot, _| slots.contains(slot));
        self.heights.borrow_mut().retain(|slot, _| slots.contains(slot));
        self.last_frame = moving.then_some(now);
        moving
    }

    // ---- drawing ------------------------------------------------------------

    fn render_card(&self, ix: usize, ui: Ui, layer: EntityId, cx: &mut Context<'_, Self>) -> AnyElement {
        let e = &self.stack.entries()[ix];
        let (id, slot, toast, count, leaving) = (e.id, e.slot, &e.toast, e.count, e.leaving());
        let Some(m) = self.motion.get(&slot).copied() else { return div().into_any_element() };
        let group = SharedString::from(format!("toast-{slot}"));
        let sticky = toast.visible_for().is_none();

        let weak = cx.entity().downgrade();
        let on_action = |i: usize, button: Stateful<Div>| {
            let run = toast.actions[i].run.clone();
            let weak = weak.clone();
            button.on_click(move |_, window, cx| {
                cx.stop_propagation();
                // Not inside `layer.update`: the handler may show toasts.
                run(window, cx);
                if let Some(layer) = weak.upgrade() {
                    layer.update(cx, |l, cx| l.dismiss(id, cx));
                }
            })
        };
        let on_close = |close: Stateful<Div>| {
            close.when(!sticky && !self.expanded, |d| d.opacity(CLOSE_REST).group_hover(group.clone(), |s| s.opacity(1.))).on_click(
                cx.listener(move |this, _, _, cx| {
                    cx.stop_propagation();
                    this.dismiss(id, cx);
                }),
            )
        };
        let heights = self.heights.clone();
        let content = face(toast, count, slot, ui, on_action, on_close)
            .opacity(m.reveal.pos.clamp(0., 1.))
            // The natural height, for the deck's layout next frame.
            .child(
                canvas(
                    |_, _, _| (),
                    move |bounds, _, window, _| {
                        let h = f32::from(bounds.size.height);
                        let old = heights.borrow_mut().insert(slot, h);
                        if old.is_none_or(|o| (o - h).abs() > 0.5) {
                            window.on_next_frame(move |_, cx| cx.notify(layer));
                        }
                    },
                )
                .absolute()
                .size_full(),
            );

        // Cards further back recede into the page's tone.
        let depth = (m.inset.pos / deck::INSET).max(0.);
        let surface = Elevation::Toast.surface(ui).blend(ui.bg.opacity((depth * 0.22).min(0.45)));
        let shown = m.shown.pos.clamp(0., 1.);
        // Pulled aside, it fades: it's on its way out.
        let pulled = 1. - (m.x.pos.abs() / WIDTH).min(1.) * 0.75;
        let rise = if leaving { 0. } else { (1. - m.shown.pos) * ENTER_RISE };
        let (role, live) = match toast.level {
            Level::Warning | Level::Error => (Role::Alert, Live::Assertive),
            _ => (Role::Status, Live::Polite),
        };
        Elevation::Toast
            .card(ui)
            .id(("toast-card", slot))
            .role(role)
            .aria_label(spoken(toast))
            .a11y_synthetic_children(move |b| b.parent_node().set_live(live))
            .group(group)
            .absolute()
            .bottom(px(m.y.pos - rise))
            .left(px(m.inset.pos + m.x.pos))
            .right(px(m.inset.pos - m.x.pos))
            .when_some(m.height, |d, h| d.h(px(h.pos.max(0.))))
            .flex()
            .flex_col()
            .overflow_hidden()
            .occlude()
            .bg(surface)
            .opacity(shown * pulled)
            .on_hover(cx.listener(move |this, hovered: &bool, _, cx| this.set_hover(None, Some((slot, *hovered)), cx)))
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(move |this, ev: &MouseDownEvent, _, cx| this.drag_start(slot, f32::from(ev.position.x), cx)),
            )
            .child(content)
            .into_any_element()
    }
}

/// A toast's content (no surface, no motion): the icon and the close
/// button on the title's first line, the body under it, then the buttons.
/// `on_action` and `on_close` give the buttons their handlers.
fn face(
    toast: &Toast,
    count: u32,
    slot: u64,
    ui: Ui,
    on_action: impl Fn(usize, Stateful<Div>) -> Stateful<Div>,
    on_close: impl FnOnce(Stateful<Div>) -> Stateful<Div>,
) -> Div {
    let tone = ui.tone(level_tone(toast.level));
    // As tall as the title's first line, so the icon sits on it.
    let icon = div()
        .flex_none()
        .h(px(TITLE_LINE))
        .flex()
        .items_center()
        .child(level_icon(toast.level).show(|s| s.size(px(18.)).text_color(tone.icon)));

    let title = div()
        .flex()
        .items_center()
        .gap(px(8.))
        // `min_w_0` lets a long title wrap inside the card instead of overflowing it.
        .child(
            div()
                .min_w_0()
                .text_size(px(text::BODY))
                .line_height(px(TITLE_LINE))
                .font_weight(FontWeight::MEDIUM)
                .text_color(ui.text)
                .child(toast.title.clone()),
        )
        .when(count > 1, |d| {
            d.child(
                div()
                    .flex_none()
                    .h(px(18.))
                    .px(px(6.))
                    .flex()
                    .items_center()
                    .rounded(px(radius::pill()))
                    .bg(ui.control)
                    .text_size(px(text::CAPTION))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ui.muted)
                    .child(format!("×{count}")),
            )
        });

    let actions = (!toast.actions.is_empty()).then(|| {
        div().flex().flex_wrap().gap(px(8.)).mt(px(12.)).children(toast.actions.iter().enumerate().map(|(i, a)| {
            // The first is the main action (the theme's accent, as in a
            // dialog); the rest are secondary.
            let (bg, fg, hover) =
                if i == 0 { (ui.primary, ui.on_primary, ui.primary.opacity(0.88)) } else { (ui.control, ui.text, ui.control_hover) };
            let button = div()
                .id(("toast-action", slot * 8 + i as u64))
                .role(Role::Button)
                .aria_label(a.label.clone())
                .h(px(28.))
                .px(px(12.))
                .flex()
                .items_center()
                .rounded(px(radius::pill()))
                .bg(bg)
                .text_color(fg)
                .text_size(px(text::LABEL))
                .font_weight(FontWeight::MEDIUM)
                .cursor_pointer()
                .hover(move |s| s.bg(hover))
                .child(a.label.clone());
            // The wrapper keeps a press on the button from grabbing the card.
            div().on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation()).child(on_action(i, button))
        }))
    });

    // Centered on the title's line, like the icon on the other side.
    let close = div()
        .absolute()
        .top(px(PAD_Y + (TITLE_LINE - CLOSE) / 2.))
        .right(px(12.))
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(on_close(
            div()
                .id(("toast-close", slot))
                .role(Role::Button)
                .aria_label("Dismiss")
                .size(px(CLOSE))
                .rounded(px(radius::pill()))
                .flex()
                .items_center()
                .justify_center()
                .cursor_pointer()
                .hover(|s| s.bg(ui.control))
                .child(Icon::Close.svg().size(px(14.)).text_color(ui.muted)),
        ));

    div()
        .relative()
        .flex_none()
        .w_full()
        .flex()
        .items_start()
        .gap(px(12.))
        .pl(px(16.))
        .pr(px(44.))
        .py(px(PAD_Y))
        .child(icon)
        .child(
            div()
                .flex_1()
                .min_w_0()
                .flex()
                .flex_col()
                .gap(px(2.))
                .child(title)
                // A long body (an import's file list) scrolls, keeping the title and buttons in reach.
                .when_some(toast.body.clone(), |d, body| {
                    d.child(
                        div()
                            .id(("toast-body", slot))
                            .max_h(px(MAX_BODY_HEIGHT))
                            .overflow_y_scroll()
                            .text_size(px(text::SMALL))
                            .line_height(px(18.))
                            .text_color(ui.muted)
                            .child(body),
                    )
                })
                .children(actions),
        )
        .child(close)
}

/// A toast as the layer draws it, standing still, for `ui::gallery`.
pub fn preview(toast: &Toast, count: u32, slot: u64, ui: Ui) -> Div {
    Elevation::Toast.card(ui).w(px(WIDTH)).flex().flex_col().child(face(toast, count, slot, ui, |_, b| b, |c| c))
}

/// What a screen reader says for `t`: "Error: Couldn't save. Permission denied".
fn spoken(t: &Toast) -> SharedString {
    let level = match t.level {
        Level::Warning => "Warning: ",
        Level::Error => "Error: ",
        _ => "",
    };
    match &t.body {
        Some(b) => format!("{level}{}. {b}", t.title).into(),
        None => format!("{level}{}", t.title).into(),
    }
}

pub(super) fn level_icon(level: Level) -> Icon {
    match level {
        Level::Info => Icon::Info,
        Level::Success => Icon::CircleCheck,
        Level::Warning => Icon::TriangleAlert,
        Level::Error => Icon::CircleX,
        Level::Loading => Icon::Loader,
    }
}

pub(super) fn level_tone(level: Level) -> Tone {
    match level {
        Level::Info | Level::Loading => Tone::Accent,
        Level::Success => Tone::Success,
        Level::Warning => Tone::Warning,
        Level::Error => Tone::Danger,
    }
}

/// The level's color for an icon.
pub(super) fn level_color(level: Level, ui: Ui) -> Hsla {
    ui.tone(level_tone(level)).icon
}

impl Render for ToastLayer {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        if self.stack.is_empty() {
            self.motion.clear();
            self.last_frame = None;
            return div().into_any_element();
        }
        let ui = Ui::get(cx);
        let ui_font = cx.global::<AppSettings>().ui_font.clone();
        let viewport = window.viewport_size();
        let width = (f32::from(viewport.width) - 2. * MARGIN).clamp(0., WIDTH);
        // The fanned-out deck stays inside the window.
        let room = (f32::from(viewport.height) - 2. * MARGIN - TOP_ROOM).max(0.);
        if self.animate(width, room, cx.reduce_motion()) {
            window.request_animation_frame();
        }
        // Tall enough for every card where it is now (the cards are placed
        // from the bottom), so the pointer stays over the layer between them.
        let heights = self.heights.borrow();
        let extent = self
            .stack
            .entries()
            .iter()
            .filter_map(|e| {
                let m = self.motion.get(&e.slot)?;
                let h = m.height.map(|s| s.pos).or_else(|| heights.get(&e.slot).copied()).unwrap_or(deck::UNMEASURED);
                Some(m.y.pos + h)
            })
            .fold(0f32, f32::max)
            .min(room.max(deck::UNMEASURED));
        drop(heights);
        let layer = cx.entity_id();
        let cards: Vec<AnyElement> = (0..self.stack.entries().len()).map(|ix| self.render_card(ix, ui, layer, cx)).collect();
        let dragging = self.drag.is_some();
        let weak = cx.entity().downgrade();
        div()
            .id("toast-layer")
            .absolute()
            .bottom(px(MARGIN))
            .right(px(MARGIN))
            .w(px(width))
            .h(px(extent))
            .font_family(ui_font)
            .text_color(ui.text)
            .on_hover(cx.listener(|this, hovered: &bool, _, cx| this.set_hover(Some(*hovered), None, cx)))
            .children(cards)
            // While a card is held: follow the pointer anywhere in the window.
            .when(dragging, |d| {
                d.child(
                    canvas(
                        |_, _, _| (),
                        move |_, _, window, _| {
                            let w = weak.clone();
                            window.on_mouse_event(move |ev: &MouseMoveEvent, phase, _, cx| {
                                if phase != DispatchPhase::Bubble {
                                    return;
                                }
                                let x = f32::from(ev.position.x);
                                let _ = w.update(cx, |this, cx| {
                                    if ev.pressed_button == Some(MouseButton::Left) {
                                        this.drag_move(x, cx);
                                    } else {
                                        // Released somewhere we didn't hear.
                                        this.drag_end(x, width, cx);
                                    }
                                });
                            });
                            let w = weak.clone();
                            window.on_mouse_event(move |ev: &MouseUpEvent, phase, _, cx| {
                                if phase == DispatchPhase::Bubble && ev.button == MouseButton::Left {
                                    let x = f32::from(ev.position.x);
                                    let _ = w.update(cx, |this, cx| this.drag_end(x, width, cx));
                                }
                            });
                        },
                    )
                    .absolute()
                    .size_0(),
                )
            })
            .into_any_element()
    }
}
