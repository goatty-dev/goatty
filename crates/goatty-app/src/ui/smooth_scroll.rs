//! Smooth vertical scrolling for GPUI [`ScrollHandle`] containers (#449).
//!
//! GPUI's built-in `overflow_y_scroll` adds each mouse-wheel notch directly to
//! the scroll offset in a single frame, which feels abrupt on Windows and Linux
//! mice that send discrete [`ScrollDelta::Lines`] events. [`SmoothScroll`]
//! intercepts those discrete wheel events before GPUI's built-in scroll listener
//! runs and eases the offset toward the target with frame-rate-independent
//! exponential decay driven by [`Window::on_next_frame`].
//!
//! Precision devices (trackpads, Windows Precision Touchpads, touch pans) send
//! [`ScrollDelta::Pixels`] with OS inertia and pass straight through to GPUI's
//! built-in listener without added lag, cancelling any in-flight wheel glide.
//! Users with [`App::reduce_motion`] enabled likewise get immediate scrolling.
//!
//! [`SmoothScroll::timed`] glides for a fixed time instead, on either axis,
//! for strips whose code moves them itself (the tab strip, #659): see
//! [`SmoothScroll::glide_to`] and [`SmoothScroll::glide_by`]. Such a strip
//! has no interceptor, so it puts [`SmoothScroll::keep_alive`] in instead.
//!
//! [`SmoothScroll::scrollbar`] draws the container's scrollbar: a thin thumb
//! at its right edge, shown whenever there's more to scroll (so a list cut
//! off by the window says it goes on), wider under the pointer. Dragging
//! the thumb, or pressing anywhere on its track, scrolls there.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    Along, App, Axis, Bounds, CursorStyle, DispatchPhase, Div, EntityId, Hitbox, HitboxBehavior, Hsla, IntoElement, MouseButton,
    MouseDownEvent, MouseMoveEvent, MouseUpEvent, ParentElement, Pixels, Point, ScrollEvent, ScrollHandle, ScrollSource, Stateful,
    StatefulInteractiveElement, Styled, Window, canvas, fill, point, px, size,
};

/// Exponential decay rate (1/s): time constant `1 / 16 ≈ 62.5 ms`.
/// Moves ~23% on the first 60 Hz frame for immediate responsiveness, ~91% by
/// 150 ms, and settles within ~315 ms identically across all refresh rates.
const DECAY_RATE: f32 = 16.0;

/// Cap the per-tick integration step so a stalled frame cannot cause a big jump.
const MAX_DT: f32 = 0.05;

/// Distance (logical pixels) below which we snap to the target and stop
/// scheduling frames.
const EPSILON: f32 = 0.5;

/// A [`ScrollHandle`] paired with smooth-scrolling animation state.
///
/// Cheap to clone: clones share the same underlying `ScrollHandle` and
/// animation state. Attach it to a scrollable `Stateful<Div>` with
/// [`SmoothScrollExt::smooth_scroll`].
#[derive(Clone, Debug)]
pub struct SmoothScroll {
    handle: ScrollHandle,
    state: Rc<RefCell<SmoothState>>,
    /// While the scrollbar's thumb is dragged: where it's held, from its top.
    grab: Rc<Cell<Option<Pixels>>>,
}

impl Default for SmoothScroll {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug)]
struct SmoothState {
    animator: Animator,
    /// The axis the animation moves along.
    axis: Axis,
    /// An `on_next_frame` tick is currently queued for this scroller.
    scheduled: bool,
    /// Painted on the latest drawn frame; cleared when a tick requests a redraw
    /// so closing a transient scroller (menu, modal, diff) stops animating.
    painted: bool,
}

impl SmoothState {
    fn new(glide: Option<Duration>) -> Self {
        Self { animator: Animator { glide, ..Animator::default() }, axis: Axis::Vertical, scheduled: false, painted: false }
    }
}

impl SmoothScroll {
    /// Create a new smooth scroll handle starting at `(0, 0)`.
    pub fn new() -> Self {
        Self { handle: ScrollHandle::new(), state: Rc::new(RefCell::new(SmoothState::new(None))), grab: Rc::default() }
    }

    /// One that glides for `duration` (eased out) wherever it's sent, so it
    /// always arrives in that time however far it goes.
    pub fn timed(duration: Duration) -> Self {
        Self { handle: ScrollHandle::new(), state: Rc::new(RefCell::new(SmoothState::new(Some(duration)))), grab: Rc::default() }
    }

    /// The underlying GPUI [`ScrollHandle`].
    pub fn handle(&self) -> &ScrollHandle {
        &self.handle
    }

    /// Viewport bounds of the tracked container in window coordinates.
    pub fn bounds(&self) -> Bounds<Pixels> {
        self.handle.bounds()
    }

    /// Current scroll offset.
    pub fn offset(&self) -> Point<Pixels> {
        self.handle.offset()
    }

    /// Maximum scrollable offset.
    pub fn max_offset(&self) -> Point<Pixels> {
        self.handle.max_offset()
    }

    /// Cancel any in-flight smooth scroll animation without changing the offset.
    pub fn stop(&self) {
        self.state.borrow_mut().animator.stop();
    }

    /// Jump back to `(0, 0)` and cancel any in-flight animation.
    pub fn reset(&self) {
        self.stop();
        self.handle.set_offset(point(px(0.), px(0.)));
    }

    /// Jump immediately to vertical offset `y` and cancel any in-flight animation.
    pub fn jump_to(&self, y: Pixels) {
        self.stop();
        let x = self.handle.offset().x;
        self.handle.set_offset(point(x, y));
    }

    /// Smoothly scroll to vertical offset `y` (clamped to the scroll range), or
    /// jump immediately when `reduce_motion` is enabled.
    pub fn scroll_to(&self, target_y: Pixels, window: &mut Window, cx: &mut App) {
        let max_y = f32::from(self.handle.max_offset().y).max(0.0);
        let clamped = px(f32::from(target_y).clamp(-max_y, 0.0));
        let view = window.current_view();
        self.glide_to(Axis::Vertical, clamped, view, window, cx);
    }

    /// Jump immediately to offset `to` along `axis` and cancel any
    /// in-flight animation. Layout clamps it to the scroll range.
    pub fn jump(&self, axis: Axis, to: Pixels) {
        self.stop();
        self.handle.set_offset(self.handle.offset().apply_along(axis, |_| to));
    }

    /// Smoothly scroll along `axis` to offset `target` (zero or less), or
    /// jump there with `reduce_motion`. `view` is notified each frame. The
    /// target may lie past the end of what was last laid out (a tab that
    /// was just added): each frame clamps it to the scroll range then.
    pub fn glide_to(&self, axis: Axis, target: Pixels, view: EntityId, window: &mut Window, cx: &mut App) {
        if cx.reduce_motion() {
            self.jump(axis, target);
            cx.notify(view);
            return;
        }
        let max = f32::from(self.handle.max_offset().along(axis)).max(0.0);
        let current = f32::from(self.handle.offset().along(axis));
        self.start(axis, view, window, |a| a.set_target(current, f32::from(target), max, Instant::now()));
    }

    /// A wheel notch along `axis`: `delta` px more on top of where an
    /// unfinished glide that way was headed, or from here when it turns
    /// back. With `reduce_motion` it moves at once.
    pub fn glide_by(&self, axis: Axis, delta: Pixels, view: EntityId, window: &mut Window, cx: &mut App) {
        let max = f32::from(self.handle.max_offset().along(axis)).max(0.0);
        let current = f32::from(self.handle.offset().along(axis));
        if cx.reduce_motion() {
            let to = (current + f32::from(delta)).clamp(-max, 0.0);
            if to != current {
                self.jump(axis, px(to));
                cx.notify(view);
            }
            return;
        }
        self.start(axis, view, window, |a| a.impulse(current, f32::from(delta), max, Instant::now()));
    }

    /// For a container without [`Self::interceptor`]: says it's still drawn,
    /// so a glide goes on (it stops once the container is gone).
    pub fn keep_alive(&self) -> impl IntoElement + use<> {
        let state = self.state.clone();
        canvas(|_, _, _| (), move |_, _, _, _| state.borrow_mut().painted = true).absolute().size_0()
    }

    /// Point the animator somewhere (`set`, true when there's somewhere to
    /// go) and tick until it's there.
    fn start(&self, axis: Axis, view: EntityId, window: &mut Window, set: impl FnOnce(&mut Animator) -> bool) {
        let should_schedule = {
            let mut state = self.state.borrow_mut();
            if state.axis != axis {
                state.animator.stop();
                state.axis = axis;
            }
            if set(&mut state.animator) {
                state.painted = true;
                let need = !state.scheduled;
                if need {
                    state.scheduled = true;
                }
                need
            } else {
                false
            }
        };
        if should_schedule {
            self.schedule_tick(view, window);
        }
    }

    /// Zero-sized element that intercepts bubble-phase wheel events for this
    /// container. Must be added as the *first* child of the scrolling div so
    /// nested scrollable children receive events before it, and it runs before
    /// the container's built-in instant scroll listener.
    pub fn interceptor(&self) -> impl IntoElement {
        let handle = self.handle.clone();
        let smooth = self.clone();
        canvas(
            move |_bounds, window, _cx| {
                let bounds = handle.bounds();
                window.insert_hitbox(bounds, HitboxBehavior::Normal)
            },
            move |_bounds, hitbox, window, _cx| {
                smooth.paint(&hitbox, window);
            },
        )
        .absolute()
        .size_0()
    }

    fn paint(&self, hitbox: &Hitbox, window: &mut Window) {
        self.state.borrow_mut().painted = true;
        let smooth = self.clone();
        let hitbox = hitbox.clone();
        let line_height = window.line_height();
        let view = window.current_view();
        window.on_mouse_event(move |event: &ScrollEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && hitbox.should_handle_scroll(window) {
                smooth.handle_scroll(event, line_height, view, window, cx);
            }
        });
    }

    fn handle_scroll(&self, event: &ScrollEvent, line_height: Pixels, view: EntityId, window: &mut Window, cx: &mut App) {
        // Trackpads, touch pans, and reduced-motion users keep GPUI's direct
        // scrolling with zero added latency.
        if cx.reduce_motion() || event.delta.precise() || event.source == ScrollSource::Touch {
            self.stop();
            return;
        }

        let delta = event.delta.pixel_delta(line_height);
        let delta_y = f32::from(delta.y);
        if delta_y == 0.0 {
            return;
        }

        let max_y = f32::from(self.handle.max_offset().y);
        if max_y <= 0.0 {
            self.stop();
            return;
        }

        let current_y = f32::from(self.handle.offset().y);
        let now = Instant::now();
        let should_schedule = {
            let mut state = self.state.borrow_mut();
            state.painted = true;
            if state.axis != Axis::Vertical {
                state.animator.stop();
                state.axis = Axis::Vertical;
            }
            if state.animator.impulse(current_y, delta_y, max_y, now) {
                let need = !state.scheduled;
                if need {
                    state.scheduled = true;
                }
                need
            } else {
                false
            }
        };

        // Consume the vertical wheel event so GPUI's built-in instant scroll
        // listener neither jumps the offset nor triggers an extra redraw at an edge.
        cx.stop_propagation();

        if should_schedule {
            self.schedule_tick(view, window);
        }
    }

    fn schedule_tick(&self, view: EntityId, window: &Window) {
        let smooth = self.clone();
        window.on_next_frame(move |window, cx| {
            smooth.tick(view, window, cx);
        });
    }

    fn tick(&self, view: EntityId, window: &mut Window, cx: &mut App) {
        let axis = self.state.borrow().axis;
        let max_y = f32::from(self.handle.max_offset().along(axis));
        let current = self.handle.offset();
        let current_y = f32::from(current.along(axis));
        let now = Instant::now();

        let (next_y, keep_going) = {
            let mut state = self.state.borrow_mut();
            state.scheduled = false;

            if !state.painted {
                state.animator.stop();
                return;
            }

            if cx.reduce_motion() {
                let target = state.animator.finish_immediately(current_y, max_y);
                state.painted = false;
                (target, false)
            } else {
                match state.animator.step(current_y, max_y, now) {
                    Step::Inactive => return,
                    Step::Continue(y) => {
                        state.painted = false;
                        state.scheduled = true;
                        (Some(y), true)
                    }
                    Step::Finished(y) => {
                        state.painted = false;
                        (Some(y), false)
                    }
                }
            }
        };

        if let Some(y) = next_y {
            self.handle.set_offset(current.apply_along(axis, |_| px(y)));
            cx.notify(view);
        }

        if keep_going {
            self.schedule_tick(view, window);
        }
    }
}

impl SmoothScroll {
    /// The container's scrollbar, `idle` and `active` (under the pointer or
    /// dragged) the thumb's colors. Put it after the scrolling container in
    /// a `relative` parent of the same size: it's drawn over the
    /// container's right edge, so give the content some right padding.
    pub fn scrollbar(&self, idle: Hsla, active: Hsla) -> impl IntoElement + use<> {
        let handle = self.handle.clone();
        let scroll = self.clone();
        canvas(
            move |_, window, _| {
                let layout = Bar::layout(handle.bounds(), handle.offset().y, handle.max_offset().y)?;
                Some((layout, window.insert_hitbox(layout.hit, HitboxBehavior::Normal)))
            },
            move |_, bar, window, _| {
                if let Some((bar, hitbox)) = bar {
                    scroll.paint_bar(bar, hitbox, idle, active, window);
                }
            },
        )
        .absolute()
        .size_full()
    }

    fn paint_bar(&self, bar: Bar, hitbox: Hitbox, idle: Hsla, active: Hsla, window: &mut Window) {
        let hovered = hitbox.is_hovered(window);
        let on = hovered || self.grab.get().is_some();
        let thumb = bar.thumb(on);
        window.paint_quad(fill(thumb, if on { active } else { idle }).corner_radii(thumb.size.width / 2.));
        window.set_cursor_style(CursorStyle::Arrow, &hitbox);
        let view = window.current_view();

        let (scroll, hit) = (self.clone(), hitbox.clone());
        window.on_mouse_event(move |e: &MouseDownEvent, phase, window, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && hit.is_hovered(window) {
                let grab = bar.grab(e.position.y);
                scroll.grab.set(Some(grab));
                scroll.jump_to(bar.offset_at(e.position.y, grab));
                window.prevent_default();
                cx.stop_propagation();
                cx.notify(view);
            }
        });
        let (scroll, hit) = (self.clone(), hitbox);
        window.on_mouse_event(move |e: &MouseMoveEvent, phase, window, cx| {
            if phase != DispatchPhase::Bubble {
                return;
            }
            match scroll.grab.get() {
                Some(grab) if e.pressed_button == Some(MouseButton::Left) => {
                    scroll.jump_to(bar.offset_at(e.position.y, grab));
                    cx.notify(view);
                }
                // Released outside the window.
                Some(_) => {
                    scroll.grab.set(None);
                    cx.notify(view);
                }
                None if hit.is_hovered(window) != hovered => cx.notify(view),
                None => {}
            }
        });
        let scroll = self.clone();
        window.on_mouse_event(move |e: &MouseUpEvent, phase, _, cx| {
            if phase == DispatchPhase::Bubble && e.button == MouseButton::Left && scroll.grab.take().is_some() {
                cx.notify(view);
            }
        });
    }
}

/// The strip at the container's right edge that takes the pointer.
const BAR_HIT: f32 = 12.;
/// The thumb's width while idle, and under the pointer or while dragged.
const BAR_THIN: f32 = 4.;
const BAR_WIDE: f32 = 8.;
/// Space between the thumb and the container's right edge, and above and
/// below the track.
const BAR_MARGIN: f32 = 3.;
const BAR_INSET: f32 = 4.;
/// The thumb never gets shorter than this, however long the content.
const BAR_MIN_THUMB: f32 = 24.;

/// Where a scrollbar is, as laid out for this frame.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Bar {
    hit: Bounds<Pixels>,
    track_top: Pixels,
    track_len: Pixels,
    thumb_top: Pixels,
    thumb_len: Pixels,
    /// How far the content scrolls.
    max: Pixels,
}

impl Bar {
    /// The bar for a container at `view`, scrolled `offset` (zero or less)
    /// of `max`. `None` when everything fits, or the container is too short
    /// for a track.
    fn layout(view: Bounds<Pixels>, offset: Pixels, max: Pixels) -> Option<Self> {
        if max < px(1.) {
            return None;
        }
        let track_top = view.top() + px(BAR_INSET);
        let track_len = view.size.height - px(2. * BAR_INSET);
        if track_len < px(BAR_MIN_THUMB) {
            return None;
        }
        let thumb_len = (track_len * (view.size.height / (view.size.height + max))).max(px(BAR_MIN_THUMB)).min(track_len);
        let t = (-offset / max).clamp(0., 1.);
        let thumb_top = track_top + (track_len - thumb_len) * t;
        let hit = Bounds::new(point(view.right() - px(BAR_HIT), view.top()), size(px(BAR_HIT), view.size.height));
        Some(Self { hit, track_top, track_len, thumb_top, thumb_len, max })
    }

    /// The thumb to paint: wider under the pointer or while dragged.
    fn thumb(&self, active: bool) -> Bounds<Pixels> {
        let w = px(if active { BAR_WIDE } else { BAR_THIN });
        Bounds::new(point(self.hit.right() - px(BAR_MARGIN) - w, self.thumb_top), size(w, self.thumb_len))
    }

    /// Where a press at height `y` holds the thumb, from its top: where it
    /// landed on the thumb, or its middle for a press on the track (the
    /// thumb then jumps there).
    fn grab(&self, y: Pixels) -> Pixels {
        let on_thumb = y >= self.thumb_top && y < self.thumb_top + self.thumb_len;
        if on_thumb { y - self.thumb_top } else { self.thumb_len / 2. }
    }

    /// The scroll offset when the thumb, held `grab` from its top, is
    /// dragged to height `y`.
    fn offset_at(&self, y: Pixels, grab: Pixels) -> Pixels {
        let travel = self.track_len - self.thumb_len;
        if travel <= px(0.) {
            return px(0.);
        }
        -(self.max * ((y - grab - self.track_top) / travel).clamp(0., 1.))
    }
}

/// Attach a [`SmoothScroll`] to a vertically scrollable `Stateful<Div>`.
///
/// Call this **before** adding children to the container so the scroll
/// interceptor runs after any nested scrollable children and immediately
/// before GPUI's built-in scroll listener during the bubble phase.
pub trait SmoothScrollExt: Sized {
    fn smooth_scroll(self, scroll: &SmoothScroll) -> Self;
}

impl SmoothScrollExt for Stateful<Div> {
    fn smooth_scroll(self, scroll: &SmoothScroll) -> Self {
        self.track_scroll(scroll.handle()).child(scroll.interceptor())
    }
}

#[derive(Debug, Default)]
struct Animator {
    /// Where it's headed, as asked: each step clamps it to the scroll range.
    target_y: Option<f32>,
    last_written_y: Option<f32>,
    last_tick: Option<Instant>,
    /// Timed (`SmoothScroll::timed`): every glide takes this long, eased
    /// out from `from` (where it was when last sent somewhere) at `started`.
    glide: Option<Duration>,
    from: f32,
    started: Option<Instant>,
}

/// Fast at first, gently arriving.
fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Step {
    Inactive,
    Continue(f32),
    Finished(f32),
}

impl Animator {
    fn stop(&mut self) {
        self.target_y = None;
        self.last_written_y = None;
        self.last_tick = None;
        self.started = None;
    }

    /// A timed glide starts over from `current_y` (no jump when it's
    /// interrupted: it carries on from where it shows).
    fn restart(&mut self, current_y: f32, now: Instant) {
        if self.glide.is_some() {
            self.from = current_y;
            self.started = Some(now);
        }
    }

    fn active_target(&self, current_y: f32, max_y: f32) -> Option<f32> {
        let target = self.target_y?;
        if let Some(expected) = self.last_written_y {
            let expected_clamped = expected.clamp(-max_y, 0.0);
            if (current_y - expected_clamped).abs() > EPSILON {
                return None;
            }
        }
        Some(target.clamp(-max_y, 0.0))
    }

    fn impulse(&mut self, current_y: f32, delta_y: f32, max_y: f32, now: Instant) -> bool {
        let max_y = max_y.max(0.0);
        if max_y <= 0.0 || !delta_y.is_finite() || delta_y == 0.0 {
            self.stop();
            return false;
        }
        let active_target = self.active_target(current_y, max_y);
        // Same direction accumulates onto the pending target; reversing
        // direction pivots immediately from the current visible position.
        let base = match active_target {
            Some(t) if (t - current_y) * delta_y >= 0.0 => t,
            _ => current_y,
        };
        let next_target = (base + delta_y).clamp(-max_y, 0.0);
        if (next_target - current_y).abs() <= EPSILON {
            self.stop();
            return false;
        }
        self.target_y = Some(next_target);
        self.last_written_y = Some(current_y);
        if active_target.is_none() {
            self.last_tick = Some(now);
        }
        self.restart(current_y, now);
        true
    }

    fn set_target(&mut self, current_y: f32, target_y: f32, max_y: f32, now: Instant) -> bool {
        let max_y = max_y.max(0.0);
        // A timed glide keeps a target past the end: the range it was given
        // may be from before the content grew (see `step`).
        let next_target = if self.glide.is_some() { target_y.min(0.0) } else { target_y.clamp(-max_y, 0.0) };
        if (next_target - current_y).abs() <= EPSILON {
            self.stop();
            return false;
        }
        let was_active = self.active_target(current_y, max_y).is_some();
        self.target_y = Some(next_target);
        self.last_written_y = Some(current_y);
        if !was_active {
            self.last_tick = Some(now);
        }
        self.restart(current_y, now);
        true
    }

    fn finish_immediately(&mut self, current_y: f32, max_y: f32) -> Option<f32> {
        let target = self.active_target(current_y, max_y.max(0.0));
        self.stop();
        target
    }

    fn step(&mut self, current_y: f32, max_y: f32, now: Instant) -> Step {
        let max_y = max_y.max(0.0);
        let Some(target) = self.active_target(current_y, max_y) else {
            self.stop();
            return Step::Inactive;
        };
        if let (Some(glide), Some(started)) = (self.glide, self.started) {
            // Clamped each step, never stored: the first step can come
            // before the layout that makes room for the target.
            let t = now.saturating_duration_since(started).as_secs_f32() / glide.as_secs_f32().max(f32::EPSILON);
            if t >= 1.0 {
                self.stop();
                return Step::Finished(target);
            }
            let next_y = (self.from + (target - self.from) * ease_out_cubic(t)).clamp(-max_y, 0.0);
            self.last_written_y = Some(next_y);
            return Step::Continue(next_y);
        }
        self.target_y = Some(target);

        let dt = self.last_tick.map(|prev| now.saturating_duration_since(prev).as_secs_f32()).unwrap_or(0.0).clamp(0.0, MAX_DT);
        self.last_tick = Some(now);

        let diff = target - current_y;
        if diff.abs() <= EPSILON {
            self.stop();
            return Step::Finished(target);
        }

        let alpha = 1.0 - (-DECAY_RATE * dt).exp();
        let next_y = (current_y + diff * alpha).clamp(-max_y, 0.0);
        if (target - next_y).abs() <= EPSILON {
            self.stop();
            return Step::Finished(target);
        }
        self.last_written_y = Some(next_y);
        Step::Continue(next_y)
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;

    #[test]
    fn scrollbar_shows_only_when_there_is_more() {
        let view = Bounds::new(point(px(0.), px(100.)), size(px(400.), px(208.)));
        assert_eq!(Bar::layout(view, px(0.), px(0.)), None, "everything fits");
        let bar = Bar::layout(view, px(0.), px(208.)).unwrap();
        assert_eq!(bar.thumb_top, px(104.), "at the top of the track");
        assert_eq!(bar.thumb_len, px(100.), "half the content is in view");
        let end = Bar::layout(view, px(-208.), px(208.)).unwrap();
        assert_eq!(end.thumb_top + end.thumb_len, px(304.), "at the bottom of the track");
        assert_eq!(bar.thumb(false).right(), px(397.));
    }

    #[test]
    fn dragging_the_thumb_scrolls_through_the_content() {
        let view = Bounds::new(point(px(0.), px(0.)), size(px(400.), px(208.)));
        let bar = Bar::layout(view, px(0.), px(208.)).unwrap();
        let grab = bar.grab(px(10.));
        assert_eq!(grab, px(6.), "held where it was pressed");
        assert_eq!(bar.offset_at(px(10.), grab), px(0.));
        assert_eq!(bar.offset_at(px(10.) + px(50.), grab), px(-104.), "half the travel");
        assert_eq!(bar.offset_at(px(1000.), grab), px(-208.), "clamped at the end");
        assert_eq!(bar.grab(px(180.)), px(50.), "a press on the track centers the thumb there");
    }

    fn advance_until_done(anim: &mut Animator, start_y: f32, max_y: f32, start: Instant, frame: Duration) -> (f32, usize) {
        let mut y = start_y;
        let mut t = start;
        for i in 1..=200 {
            t += frame;
            match anim.step(y, max_y, t) {
                Step::Continue(next) => y = next,
                Step::Finished(final_y) => return (final_y, i),
                Step::Inactive => return (y, i),
            }
        }
        panic!("animation did not settle within 200 frames (y={y})");
    }

    #[test]
    fn wheel_notch_eases_monotonically_to_target_and_settles() {
        let mut anim = Animator::default();
        let t0 = Instant::now();
        assert!(anim.impulse(0.0, -78.0, 1000.0, t0));

        let mut y = 0.0;
        let mut t = t0;
        let frame = Duration::from_millis(16);
        let mut frames = 0;
        loop {
            t += frame;
            frames += 1;
            match anim.step(y, 1000.0, t) {
                Step::Continue(next) => {
                    assert!(next < y && next > -78.0, "expected monotonic step: prev={y}, next={next}");
                    y = next;
                }
                Step::Finished(final_y) => {
                    assert_eq!(final_y, -78.0);
                    break;
                }
                Step::Inactive => panic!("stopped prematurely"),
            }
            assert!(frames < 100, "took too many frames to settle");
        }
        assert!(frames >= 5, "should span multiple frames, got {frames}");
        assert_eq!(anim.step(-78.0, 1000.0, t + frame), Step::Inactive);
    }

    #[test]
    fn rapid_same_direction_notches_accumulate() {
        let mut anim = Animator::default();
        let t0 = Instant::now();
        assert!(anim.impulse(0.0, -80.0, 1000.0, t0));

        let t1 = t0 + Duration::from_millis(16);
        let Step::Continue(y1) = anim.step(0.0, 1000.0, t1) else {
            panic!("expected Continue");
        };
        assert!(anim.impulse(y1, -80.0, 1000.0, t1 + Duration::from_millis(4)));

        let (final_y, _) = advance_until_done(&mut anim, y1, 1000.0, t1, Duration::from_millis(16));
        assert_eq!(final_y, -160.0);
    }

    #[test]
    fn reversing_direction_pivots_from_current_position() {
        let mut anim = Animator::default();
        let t0 = Instant::now();
        assert!(anim.impulse(0.0, -300.0, 1000.0, t0));

        // Advance partway down (around -120 px).
        let mut y = 0.0;
        let mut t = t0;
        for _ in 0..3 {
            t += Duration::from_millis(16);
            if let Step::Continue(next) = anim.step(y, 1000.0, t) {
                y = next;
            }
        }
        assert!(y < -100.0 && y > -250.0, "unexpected mid-flight y={y}");

        // Flicking up by +80 must reverse immediately rather than keep moving down.
        assert!(anim.impulse(y, 80.0, 1000.0, t));
        let Step::Continue(next) = anim.step(y, 1000.0, t + Duration::from_millis(16)) else {
            panic!("expected Continue");
        };
        assert!(next > y, "expected upward reversal: y={y}, next={next}");
    }

    #[test]
    fn refresh_rate_independence_matches_at_60hz_and_120hz() {
        let t0 = Instant::now();

        let mut a60 = Animator::default();
        assert!(a60.impulse(0.0, -200.0, 1000.0, t0));
        let mut y60 = 0.0;
        for i in 1..=6 {
            if let Step::Continue(next) = a60.step(y60, 1000.0, t0 + Duration::from_millis(16 * i)) {
                y60 = next;
            }
        }

        let mut a120 = Animator::default();
        assert!(a120.impulse(0.0, -200.0, 1000.0, t0));
        let mut y120 = 0.0;
        for i in 1..=12 {
            if let Step::Continue(next) = a120.step(y120, 1000.0, t0 + Duration::from_millis(8 * i)) {
                y120 = next;
            }
        }

        assert!((y60 - y120).abs() < 0.01, "60Hz ({y60}) and 120Hz ({y120}) should match at t=96ms");
    }

    #[test]
    fn boundary_and_non_scrollable_container_do_not_animate() {
        let mut anim = Animator::default();
        let t0 = Instant::now();
        // Already at top, scrolling up.
        assert!(!anim.impulse(0.0, 80.0, 500.0, t0));
        // Already at bottom, scrolling down.
        assert!(!anim.impulse(-500.0, -80.0, 500.0, t0));
        // Container does not overflow.
        assert!(!anim.impulse(0.0, -80.0, 0.0, t0));
    }

    #[test]
    fn external_offset_jump_cancels_active_animation() {
        let mut anim = Animator::default();
        let t0 = Instant::now();
        assert!(anim.impulse(0.0, -300.0, 1000.0, t0));
        let t1 = t0 + Duration::from_millis(16);
        let Step::Continue(y1) = anim.step(0.0, 1000.0, t1) else {
            panic!("expected Continue");
        };
        assert!(y1 < -10.0);

        // Simulate an external reset to 0 (e.g. switching settings pages).
        assert_eq!(anim.step(0.0, 1000.0, t1 + Duration::from_millis(16)), Step::Inactive);
    }

    fn timed() -> Animator {
        Animator { glide: Some(Duration::from_millis(180)), ..Animator::default() }
    }

    #[test]
    fn a_timed_glide_arrives_in_its_time_however_far() {
        let t0 = Instant::now();
        for far in [-40.0, -4000.0] {
            let mut anim = timed();
            assert!(anim.set_target(0.0, far, 10_000.0, t0));
            let mut y = 0.0;
            for ms in (16..180).step_by(16) {
                let Step::Continue(next) = anim.step(y, 10_000.0, t0 + Duration::from_millis(ms)) else {
                    panic!("finished early at {ms} ms");
                };
                assert!(next <= y && next > far, "eases monotonically towards {far}: {y} -> {next}");
                y = next;
            }
            assert_eq!(anim.step(y, 10_000.0, t0 + Duration::from_millis(180)), Step::Finished(far));
        }
    }

    #[test]
    fn an_interrupted_timed_glide_carries_on_from_where_it_shows() {
        let t0 = Instant::now();
        let mut anim = timed();
        assert!(anim.set_target(0.0, -600.0, 1000.0, t0));
        let t1 = t0 + Duration::from_millis(48);
        let Step::Continue(y) = anim.step(0.0, 1000.0, t1) else { panic!("expected Continue") };
        // Sent back the other way: it starts from `y`, not from either end.
        assert!(anim.set_target(y, -100.0, 1000.0, t1));
        let Step::Continue(next) = anim.step(y, 1000.0, t1 + Duration::from_millis(8)) else { panic!("expected Continue") };
        assert!(next > y && next - y < 60.0, "turns back smoothly: {y} -> {next}");
        let (end, _) = advance_until_done(&mut anim, next, 1000.0, t1 + Duration::from_millis(8), Duration::from_millis(16));
        assert_eq!(end, -100.0);
    }

    #[test]
    fn a_timed_glide_past_the_end_reaches_room_made_after_it_started() {
        // A tab just added: the first step comes before the layout that has it.
        let t0 = Instant::now();
        let mut anim = timed();
        assert!(anim.set_target(-100.0, -1.0e6, 100.0, t0));
        let Step::Continue(y) = anim.step(-100.0, 100.0, t0 + Duration::from_millis(16)) else { panic!("expected Continue") };
        assert_eq!(y, -100.0, "nowhere to go yet");
        let (end, _) = advance_until_done(&mut anim, y, 250.0, t0 + Duration::from_millis(16), Duration::from_millis(16));
        assert_eq!(end, -250.0, "the end once there's room");
    }

    #[test]
    fn timed_wheel_notches_add_up() {
        let t0 = Instant::now();
        let mut anim = timed();
        assert!(anim.impulse(0.0, -90.0, 1000.0, t0));
        let t1 = t0 + Duration::from_millis(16);
        let Step::Continue(y) = anim.step(0.0, 1000.0, t1) else { panic!("expected Continue") };
        assert!(anim.impulse(y, -90.0, 1000.0, t1));
        let (end, frames) = advance_until_done(&mut anim, y, 1000.0, t1, Duration::from_millis(16));
        assert_eq!(end, -180.0);
        assert!(frames <= 12, "each notch takes the glide's time from when it came ({frames} frames)");
    }

    #[test]
    fn shrinking_max_offset_clamps_target_without_cancelling() {
        let mut anim = Animator::default();
        let t0 = Instant::now();
        assert!(anim.impulse(0.0, -500.0, 1000.0, t0));
        let t1 = t0 + Duration::from_millis(16);
        let Step::Continue(y1) = anim.step(0.0, 1000.0, t1) else {
            panic!("expected Continue");
        };

        // Content shrinks so max_y is now 200 (still below current y1).
        let (final_y, _) = advance_until_done(&mut anim, y1, 200.0, t1, Duration::from_millis(16));
        assert_eq!(final_y, -200.0);
    }
}
