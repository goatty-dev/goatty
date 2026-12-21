//! Motion when another tab becomes the active one (#659), however it got
//! there (a click, a shortcut, the palette, the wheel, a closed tab): the
//! highlight under the active tab glides from the tab shown before, and
//! the new tab's panes fade in. Both take [`DURATION`]. Another switch
//! while they run starts them over from where the highlight is drawn, so
//! nothing jumps. With `reduce_motion` neither runs.
//!
//! The active tab records where it was laid out during prepaint
//! ([`Motion::record`]), and the glide's highlight, the first thing in the
//! strip (or the sidebar's list), paints there ([`Motion::highlight`]):
//! GPUI prepaints the whole window before anything paints. While the
//! highlight glides, the tab doesn't paint its own background. The fade is
//! one quad over the panes area ([`Motion::cover`]): the panes render as
//! they would anyway, and no other pane is touched.

use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{Bounds, ContentMask, Hsla, IntoElement, Pixels, Point, ScrollHandle, Styled, Window, canvas, fill, point, size};

use super::backdrop::{self, TabShape, TabSlot};

/// How long the highlight glides and the panes fade in.
pub(super) const DURATION: Duration = Duration::from_millis(160);
/// How much of the panes the fade covers at first: a hint of motion, not
/// a blank frame (holding Ctrl+Tab restarts it with every tab).
const FADE_FROM: f32 = 0.75;

/// How the gliding highlight looks.
#[derive(Debug, Clone, Copy)]
pub(super) enum Look {
    /// The active tab in the strip: its shape (with its flares when
    /// `flares`) and outline (width, color).
    Tab { shape: TabShape, flares: bool, line: (Pixels, Hsla) },
    /// The active row or tile in the sidebar.
    Row { radius: Pixels },
}

#[derive(Debug, Default)]
struct State {
    /// When the switch under way started.
    started: Option<Instant>,
    /// Where the highlight glides from, in the strip's content (unscrolled).
    from: Option<Bounds<Pixels>>,
    /// This frame's eased glide (`0..1`), while it glides.
    glide: Option<f32>,
    /// This frame's fade: how much of the panes it still covers
    /// (`FADE_FROM` down to 0).
    cover: Option<f32>,
    /// Where the highlight was drawn, unscrolled: on the last frame, until
    /// the active tab records itself on this one.
    shown: Option<Bounds<Pixels>>,
    /// Where it's drawn this frame, in the window, and the part of the
    /// window the strip shows (it clips the highlight).
    frame: Option<(Bounds<Pixels>, Bounds<Pixels>)>,
}

impl State {
    /// The active tab is at `bounds`, the strip scrolled by `offset`: where
    /// the highlight is drawn this frame.
    /// `clip`: the part of the window the strip shows.
    fn place(&mut self, bounds: Bounds<Pixels>, offset: Point<Pixels>, clip: Bounds<Pixels>) -> Bounds<Pixels> {
        let shown = match (self.glide, self.from) {
            (Some(t), Some(from)) => lerp(moved(from, offset), bounds, t),
            _ => bounds,
        };
        self.frame = Some((shown, clip));
        self.shown = Some(moved(shown, -offset));
        shown
    }
}

/// The window's tab-switch motion. Cheap to clone: clones share it.
#[derive(Debug, Clone, Default)]
pub(super) struct Motion(Rc<RefCell<State>>);

impl Motion {
    /// At the start of each render. `switched`: another tab is active than
    /// on the last frame; `glide`: the one before is still there to glide
    /// from.
    pub fn begin(&self, switched: bool, glide: bool, reduce_motion: bool, now: Instant) {
        let mut s = self.0.borrow_mut();
        let last = s.shown.take();
        s.frame = None;
        if reduce_motion {
            s.started = None;
        } else if switched {
            s.started = Some(now);
            s.from = last.filter(|_| glide);
        }
        let t = s.started.map(|t0| now.saturating_duration_since(t0).as_secs_f32() / DURATION.as_secs_f32());
        match t.filter(|&t| t < 1.0) {
            Some(t) => {
                s.glide = s.from.map(|_| ease_out_cubic(t));
                s.cover = Some(FADE_FROM * (1.0 - ease_out_cubic(t)));
            }
            None => {
                s.started = None;
                s.from = None;
                s.glide = None;
                s.cover = None;
            }
        }
    }

    /// Whether this frame moves (the window draws another).
    pub fn animating(&self) -> bool {
        self.0.borrow().started.is_some()
    }

    /// Whether the highlight glides this frame: the active tab doesn't
    /// paint its own.
    pub fn gliding(&self) -> bool {
        self.0.borrow().glide.is_some()
    }

    /// How much of the new tab's panes the fade still covers, while it runs.
    pub fn cover_amount(&self) -> Option<f32> {
        self.0.borrow().cover
    }

    /// Put in the active tab: records where it is, and where the highlight
    /// is drawn this frame, also in `slot` (the see-through bar's hole).
    /// `scroll` is the strip's, which the glide's start moves with.
    pub fn record(&self, scroll: ScrollHandle, slot: TabSlot) -> impl IntoElement + use<> {
        let state = self.0.clone();
        canvas(
            move |bounds, window, _| {
                let clip = window.content_mask().bounds;
                let shown = state.borrow_mut().place(bounds, scroll.offset(), clip);
                slot.set(Some((shown, clip)));
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// The highlight while it glides, in `color`. Put it just before the
    /// strip (or list), not in it: a scrolling container's children are
    /// its items (`ScrollHandle::bounds_for_item`).
    pub fn highlight(&self, look: Look, color: Hsla) -> impl IntoElement + use<> {
        let state = self.0.clone();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let s = state.borrow();
                if let (Some(_), Some((at, clip))) = (s.glide, s.frame) {
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| paint(window, at, look, color));
                }
            },
        )
        .absolute()
        .size_0()
    }

    /// Last over the panes area while the fade runs: `color` (the
    /// terminal's background) at `alpha` times how much it still covers.
    pub fn cover(&self, color: Hsla, alpha: f32) -> Option<impl IntoElement + use<>> {
        let amount = self.cover_amount()?;
        let color = color.opacity(alpha * amount);
        Some(canvas(|_, _, _| (), move |bounds, _, window, _| window.paint_quad(fill(bounds, color))).absolute().inset_0())
    }
}

fn paint(window: &mut Window, at: Bounds<Pixels>, look: Look, color: Hsla) {
    match look {
        Look::Tab { shape, flares, line } => backdrop::paint_tab(window, at, shape, color, flares, line),
        Look::Row { radius } => window.paint_quad(fill(at, color).corner_radii(radius)),
    }
}

/// Fast at first, gently arriving.
pub(super) fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn moved(b: Bounds<Pixels>, by: Point<Pixels>) -> Bounds<Pixels> {
    Bounds { origin: point(b.origin.x + by.x, b.origin.y + by.y), size: b.size }
}

/// `t` of the way from `a` to `b`.
pub(super) fn lerp(a: Bounds<Pixels>, b: Bounds<Pixels>, t: f32) -> Bounds<Pixels> {
    let mix = |a: Pixels, b: Pixels| a + (b - a) * t;
    Bounds {
        origin: point(mix(a.origin.x, b.origin.x), mix(a.origin.y, b.origin.y)),
        size: size(mix(a.size.width, b.size.width), mix(a.size.height, b.size.height)),
    }
}

#[cfg(test)]
mod tests {
    use gpui::px;

    use super::*;

    fn rect(x: f32, w: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(0.)), size(px(w), px(30.)))
    }

    /// What the active tab's recorder does in prepaint, at `bounds` with
    /// the strip scrolled `offset`.
    fn record(m: &Motion, bounds: Bounds<Pixels>, offset: f32) -> Bounds<Pixels> {
        m.0.borrow_mut().place(bounds, point(px(offset), px(0.)), rect(0., 1000.))
    }

    #[test]
    fn the_highlight_glides_to_the_new_tab_and_stops_there() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(false, false, false, t0);
        record(&m, rect(0., 100.), 0.);
        assert!(!m.animating(), "nothing moves without a switch");

        m.begin(true, true, false, t0);
        assert!(m.gliding());
        assert_eq!(m.cover_amount(), Some(FADE_FROM), "the panes start mostly covered");
        assert_eq!(record(&m, rect(300., 80.), 0.), rect(0., 100.), "it starts where the old tab was");

        m.begin(false, false, false, t0 + DURATION / 2);
        let mid = record(&m, rect(300., 80.), 0.);
        assert!(mid.origin.x > px(150.) && mid.origin.x < px(300.), "eased out: past halfway at half time ({mid:?})");
        assert!(m.cover_amount().is_some_and(|c| c > 0.0 && c < FADE_FROM / 2.0));

        m.begin(false, false, false, t0 + DURATION);
        assert!(!m.gliding() && !m.animating(), "done within {DURATION:?}");
        assert_eq!(m.cover_amount(), None);
        assert_eq!(record(&m, rect(300., 80.), 0.), rect(300., 80.));
    }

    #[test]
    fn another_switch_glides_on_from_where_it_shows() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(false, false, false, t0);
        record(&m, rect(0., 100.), 0.);
        m.begin(true, true, false, t0);
        record(&m, rect(0., 100.), 0.);
        m.begin(false, false, false, t0 + DURATION / 4);
        let shown = record(&m, rect(400., 100.), 0.);

        // Switched again, to a tab back at 200.
        m.begin(true, true, false, t0 + DURATION / 4);
        assert_eq!(record(&m, rect(200., 100.), 0.), shown, "no jump");
        m.begin(false, false, false, t0 + DURATION / 4 + DURATION);
        assert!(!m.animating(), "the new glide takes its own {DURATION:?}");
    }

    #[test]
    fn the_glide_moves_with_the_strip_while_it_scrolls() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(false, false, false, t0);
        record(&m, rect(50., 100.), 0.);
        m.begin(true, true, false, t0);
        // The strip scrolled 40 px back since: so did where it glides from.
        assert_eq!(record(&m, rect(500., 100.), -40.), rect(10., 100.));
    }

    #[test]
    fn reduced_motion_and_a_tab_that_is_gone_do_not_glide() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(false, false, false, t0);
        record(&m, rect(0., 100.), 0.);
        m.begin(true, true, true, t0);
        assert!(!m.animating() && m.cover_amount().is_none());

        record(&m, rect(0., 100.), 0.);
        m.begin(true, false, false, t0);
        assert!(!m.gliding(), "nothing to glide from");
        assert_eq!(m.cover_amount(), Some(FADE_FROM), "the new tab still fades in");
    }
}
