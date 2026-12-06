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

use std::cell::RefCell;
use std::rc::Rc;
use std::time::Instant;

use gpui::{
    App, Bounds, DispatchPhase, Div, EntityId, Hitbox, HitboxBehavior, IntoElement, ParentElement, Pixels, Point, ScrollEvent,
    ScrollHandle, ScrollSource, Stateful, StatefulInteractiveElement, Styled, Window, canvas, point, px,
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
}

impl Default for SmoothScroll {
    fn default() -> Self {
        Self::new()
    }
}

#[derive(Debug, Default)]
struct SmoothState {
    animator: Animator,
    /// An `on_next_frame` tick is currently queued for this scroller.
    scheduled: bool,
    /// Painted on the latest drawn frame; cleared when a tick requests a redraw
    /// so closing a transient scroller (menu, modal, diff) stops animating.
    painted: bool,
}

impl SmoothScroll {
    /// Create a new smooth scroll handle starting at `(0, 0)`.
    pub fn new() -> Self {
        Self { handle: ScrollHandle::new(), state: Rc::new(RefCell::new(SmoothState::default())) }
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
        let clamped = f32::from(target_y).clamp(-max_y, 0.0);
        if cx.reduce_motion() {
            self.jump_to(px(clamped));
            window.refresh();
            return;
        }
        let current_y = f32::from(self.handle.offset().y);
        let now = Instant::now();
        let should_schedule = {
            let mut state = self.state.borrow_mut();
            if state.animator.set_target(current_y, clamped, max_y, now) {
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
            let view = window.current_view();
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
        let max_y = f32::from(self.handle.max_offset().y);
        let current = self.handle.offset();
        let current_y = f32::from(current.y);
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
            self.handle.set_offset(point(current.x, px(y)));
            cx.notify(view);
        }

        if keep_going {
            self.schedule_tick(view, window);
        }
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
    target_y: Option<f32>,
    last_written_y: Option<f32>,
    last_tick: Option<Instant>,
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
        true
    }

    fn set_target(&mut self, current_y: f32, target_y: f32, max_y: f32, now: Instant) -> bool {
        let max_y = max_y.max(0.0);
        let next_target = target_y.clamp(-max_y, 0.0);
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
