//! Motion of the tabs (#659).
//!
//! **Another tab becomes the active one** ([`Motion`]), however it got there
//! (a click, a shortcut, the palette, the wheel, a new or closed tab): the
//! highlight under the active tab glides from the tab shown before, with the
//! line around it, the titles trade their emphasis, and the new tab's panes
//! fade in. Another switch while that runs starts it over from where the
//! highlight is drawn, so nothing jumps.
//!
//! **The strip's tabs change** ([`Strip`]; opened, closed, moved, a host
//! group folded): whatever stays slides from where it was drawn to its new
//! place, the + button too, and what's new is uncovered as they make room.
//!
//! Both take [`DURATION`] with the same easing, so a highlight gliding to a
//! new tab and the + button it pushes along move as one. With
//! `reduce_motion` neither runs.
//!
//! Everything is laid out at its final place from the first frame; only
//! where it's drawn moves. What moves is an offset that decays to nothing
//! on top of the layout, so motions that overlap (a tab sliding while the
//! highlight glides to it) add up and end where the layout is.
//!
//! The active tab records where it is during prepaint ([`Motion::record`],
//! [`Strip::item`]) and the highlight, drawn before the strip or the
//! sidebar's list, paints there: GPUI prepaints the whole window before
//! anything paints. The strip's highlight is part of the bar
//! (`backdrop::tab_bar`), the sidebar's is [`Motion::highlight`] while it
//! glides. The fade is one quad over the panes area ([`Motion::cover`]): the
//! panes render as they would anyway, and no other pane is touched.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, ContentMask, Element, ElementId, GlobalElementId, Hsla, InspectorElementId, IntoElement, LayoutId, Pixels,
    Point, ScrollHandle, SharedString, Styled, Window, canvas, fill, point, px, size,
};

use super::backdrop::snap_edges;
use super::pane_motion::mix_color;

/// How long everything here takes: as long as the strip takes to scroll the
/// active tab into view, so that and the highlight move together too.
pub(super) const DURATION: Duration = super::tab_bar::STRIP_GLIDE;
/// How much of the panes the fade covers at first: a hint of motion, not
/// a blank frame (holding Ctrl+Tab restarts it with every tab).
const FADE_FROM: f32 = 0.75;

/// Another tab is active than on the last frame.
#[derive(Debug, Clone, Copy)]
pub(super) struct Switch {
    /// The tab before.
    pub from: u64,
    /// The highlight glides from there (not when all the tabs are others,
    /// as in another workspace).
    pub glide: bool,
}

#[derive(Debug, Default)]
struct State {
    /// When the switch under way started.
    started: Option<Instant>,
    /// Where the highlight glides from, in the strip's content (unscrolled),
    /// until the active tab is placed on the glide's first frame.
    from: Option<Bounds<Pixels>>,
    /// How far from the active tab (and how much wider, taller) the
    /// highlight was on the glide's first frame.
    apart: Option<Bounds<Pixels>>,
    /// The tab the highlight leaves.
    leaving: Option<u64>,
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
    /// The line around it (width, color): as last drawn, and at the glide's
    /// start.
    line: Option<(f32, Hsla)>,
    line_from: Option<(f32, Hsla)>,
}

impl State {
    /// The active tab is drawn at `bounds`, the strip scrolled by `offset`:
    /// where the highlight is drawn this frame.
    /// `clip`: the part of the window the strip shows.
    fn place(&mut self, bounds: Bounds<Pixels>, offset: Point<Pixels>, clip: Bounds<Pixels>) -> Bounds<Pixels> {
        let mut shown = bounds;
        if let Some(t) = self.glide {
            if let Some(from) = self.from.take() {
                self.apart = Some(minus(moved(from, offset), bounds));
            }
            if let Some(apart) = self.apart {
                shown = plus(bounds, apart, 1.0 - t);
            }
        }
        self.frame = Some((shown, clip));
        self.shown = Some(moved(shown, -offset));
        shown
    }
}

/// The window's tab-switch motion. Cheap to clone: clones share it.
#[derive(Debug, Clone, Default)]
pub(super) struct Motion(Rc<RefCell<State>>);

impl Motion {
    /// At the start of each render.
    pub fn begin(&self, switch: Option<Switch>, reduce_motion: bool, now: Instant) {
        let mut s = self.0.borrow_mut();
        let last = s.shown.take();
        s.frame = None;
        if reduce_motion {
            s.started = None;
        } else if let Some(switch) = switch {
            s.started = Some(now);
            s.from = last.filter(|_| switch.glide);
            s.apart = None;
            s.leaving = Some(switch.from);
            s.line_from = s.line;
        }
        match s.started.and_then(|t0| eased(t0, now)) {
            Some(t) => {
                s.glide = (s.from.is_some() || s.apart.is_some()).then_some(t);
                s.cover = Some(FADE_FROM * (1.0 - t));
            }
            None => {
                let line = s.line;
                *s = State { line, ..State::default() };
            }
        }
    }

    /// Whether this frame moves (the window draws another).
    pub fn animating(&self) -> bool {
        self.0.borrow().started.is_some()
    }

    /// Whether the highlight glides this frame: the active row in the
    /// sidebar doesn't paint its own.
    pub fn gliding(&self) -> bool {
        self.0.borrow().glide.is_some()
    }

    /// How much tab `id` looks like the active one (`0..=1`): its title
    /// brightens as the highlight arrives, and dims as it leaves.
    pub fn emphasis(&self, id: u64, active: bool) -> f32 {
        let s = self.0.borrow();
        match s.glide {
            Some(t) if active => t,
            Some(t) if s.leaving == Some(id) => 1.0 - t,
            _ if active => 1.0,
            _ => 0.0,
        }
    }

    /// The line around the highlight this frame, turning into `to` (width,
    /// color) as it glides.
    pub fn line(&self, to: (f32, Hsla)) -> (f32, Hsla) {
        let mut s = self.0.borrow_mut();
        let line = match (s.glide, s.line_from) {
            (Some(t), Some(from)) => (from.0 + (to.0 - from.0) * t, mix_color(from.1, to.1, t)),
            _ => to,
        };
        s.line = Some(line);
        line
    }

    /// Where the highlight is this frame and what clips it. `None` before
    /// the active tab was prepainted, and when it isn't shown.
    pub fn frame(&self) -> Option<(Bounds<Pixels>, Bounds<Pixels>)> {
        self.0.borrow().frame
    }

    /// How much of the new tab's panes the fade still covers, while it runs.
    pub fn cover_amount(&self) -> Option<f32> {
        self.0.borrow().cover
    }

    /// Put in the sidebar's active row: records where it is, and where the
    /// highlight is drawn this frame. `scroll` is the list's, which the
    /// glide's start moves with.
    pub fn record(&self, scroll: ScrollHandle) -> impl IntoElement + use<> {
        let state = self.0.clone();
        canvas(
            move |bounds, window, _| {
                let clip = window.content_mask().bounds;
                state.borrow_mut().place(bounds, scroll.offset(), clip);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }

    /// The sidebar's highlight while it glides: a row or tile in `color`,
    /// rounded by `radius`. Put it just before the list, not in it: a
    /// scrolling container's children are its items
    /// (`ScrollHandle::bounds_for_item`).
    pub fn highlight(&self, radius: Pixels, color: Hsla) -> impl IntoElement + use<> {
        let state = self.0.clone();
        canvas(
            |_, _, _| (),
            move |_, _, window, _| {
                let s = state.borrow();
                if let (Some(_), Some((at, clip))) = (s.glide, s.frame) {
                    window.with_content_mask(Some(ContentMask { bounds: clip }), |window| {
                        window.paint_quad(fill(at, color).corner_radii(radius));
                    });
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

/// Something in the tab strip, across frames.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub(super) enum Key {
    Tab(u64),
    /// A host group's label, by its text (a connecting tab's group becomes
    /// its host's).
    Group(SharedString),
    /// The chip of another computer's part of the workspace.
    Ghost(SharedString),
    /// The + button after the strip.
    NewTab,
}

/// How far apart a strip's items are, about.
const GAP: f32 = 2.0;
/// A tab that isn't all there yet is cut off this far before its edge: the
/// line around the highlight runs there.
const LINE_ROOM: f32 = 5.0;

#[derive(Debug, Default)]
struct StripState {
    /// What the strip holds, in order.
    keys: Vec<Key>,
    /// When its last change started moving things.
    started: Option<Instant>,
    /// This frame's eased progress (1: nothing moves).
    t: f32,
    /// This frame is the change's first: the items' offsets are taken from
    /// `last` as they are placed.
    first: bool,
    /// How far from its place (and how much wider) each item was.
    apart: HashMap<Key, Bounds<Pixels>>,
    /// How far each new item had faded in.
    revealed: HashMap<Key, f32>,
    /// The width closed tabs took: what follows them still reaches this
    /// far past the strip's end.
    closed: f32,
    /// Where the items are drawn, unscrolled: on the last frame and this one.
    last: HashMap<Key, Bounds<Pixels>>,
    shown: HashMap<Key, Bounds<Pixels>>,
}

impl StripState {
    fn revealed(&self, key: &Key) -> f32 {
        self.revealed.get(key).map_or(1.0, |from| from + (1.0 - from) * self.t)
    }

    /// What's uncovered of new item `key` (unscrolled): where the items
    /// around it that were there before have made room for it. `None` when
    /// it's not new.
    fn uncovered(&self, key: &Key) -> Option<(Pixels, Pixels)> {
        let new = |k: &&Key| self.revealed.contains_key(*k);
        let at = self.keys.iter().position(|k| k == key).filter(|_| new(&key))?;
        let before = self.keys[..at].iter().rev().find(|k| !new(k));
        // The end of the new items, less what the next one still has to go.
        let after = at + self.keys[at..].iter().take_while(new).count();
        let end = self.shown.get(&self.keys[after - 1])?.right();
        let next = self.keys.get(after).unwrap_or(&Key::NewTab);
        let to_go = self.apart.get(next).map_or(px(0.), |a| a.origin.x) * (1.0 - self.t);
        // A tab that gets narrower has its content there already.
        let narrower = |k: &Key| self.apart.get(k).map_or(px(0.), |a| a.size.width.max(px(0.)) * (1.0 - self.t));
        let from = before.and_then(|k| Some(self.shown.get(k)?.right() - narrower(k)));
        Some((from.unwrap_or(px(f32::MIN)), end + to_go))
    }

    /// What of item `key` shows (unscrolled), when that's not all of it:
    /// what's uncovered of a new one, and one that gets wider up to where
    /// it is so far (its content is laid out for the full width).
    fn visible(&self, key: &Key) -> Option<(Pixels, Pixels)> {
        let wider = || self.apart.get(key).is_some_and(|a| a.size.width < px(0.));
        self.uncovered(key).or_else(|| Some((px(f32::MIN), self.shown.get(key).filter(|_| wider())?.right())))
    }

    /// `key` is laid out at `bounds`, scrolled by `offset`: where it's drawn.
    /// `snap` rounds the slide to whole device pixels, as GPUI does.
    fn place(&mut self, key: &Key, bounds: Bounds<Pixels>, offset: Point<Pixels>, snap: impl Fn(Pixels) -> Pixels) -> Bounds<Pixels> {
        if self.first
            && let Some(&last) = self.last.get(key)
        {
            let mut apart = minus(moved(last, offset), bounds);
            // Things only slide sideways.
            (apart.origin.y, apart.size.height) = (px(0.), px(0.));
            self.apart.insert(key.clone(), apart);
        }
        let mut at = bounds;
        if let Some(&apart) = self.apart.get(key) {
            at = plus(bounds, apart, 1.0 - self.t);
            at.origin.x = bounds.origin.x + snap(at.origin.x - bounds.origin.x);
        }
        self.shown.insert(key.clone(), moved(at, -offset));
        at
    }
}

/// The tab strip's items sliding to their places. Cheap to clone: clones
/// share it.
#[derive(Debug, Clone, Default)]
pub(super) struct Strip(Rc<RefCell<StripState>>);

impl Strip {
    /// At the start of each render of the strip, which now holds `keys`.
    /// Whether this frame moves (the window draws another).
    pub fn begin(&self, keys: Vec<Key>, reduce_motion: bool, now: Instant) -> bool {
        let mut s = self.0.borrow_mut();
        let s = &mut *s;
        s.last = std::mem::take(&mut s.shown);
        s.first = false;
        if keys != s.keys {
            // Other tabs altogether (another workspace) are just there.
            let stays = keys.iter().any(|k| matches!(k, Key::Tab(_)) && s.last.contains_key(k));
            if stays && !reduce_motion {
                // What was still coming in goes on doing so.
                let revealed = |k: &Key| if s.last.contains_key(k) { s.revealed(k) } else { 0.0 };
                s.revealed = keys.iter().map(|k| (k.clone(), revealed(k))).filter(|(_, r)| *r < 1.0).collect();
                let gone = s.last.iter().filter(|(k, _)| **k != Key::NewTab && !keys.contains(k));
                s.closed = gone.map(|(_, l)| f32::from(l.size.width) + GAP).sum();
                s.apart.clear();
                s.started = Some(now);
                s.first = true;
            } else {
                s.started = None;
            }
            s.keys = keys;
        }
        if reduce_motion {
            s.started = None;
        }
        match s.started.and_then(|t0| eased(t0, now)) {
            Some(t) => s.t = t,
            None => {
                s.started = None;
                s.t = 1.0;
                s.apart.clear();
                s.revealed.clear();
                s.closed = 0.0;
            }
        }
        s.started.is_some()
    }

    /// The strip isn't shown (the sidebar is).
    pub fn reset(&self) {
        *self.0.borrow_mut() = StripState::default();
    }

    /// How far `key` has faded in this frame (`0..=1`; 1 unless it's new).
    pub fn revealed(&self, key: &Key) -> f32 {
        self.0.borrow().revealed(key)
    }

    /// How far past its end the strip still draws what slides in from there.
    pub fn overhang(&self) -> f32 {
        self.0.borrow().closed
    }

    /// Where `key` is drawn this frame, in the window scrolled by `offset`:
    /// its left edge and the right edge of what's uncovered of it (before
    /// the left one while nothing is). Once the strip was prepainted.
    pub fn span(&self, key: &Key, offset: Point<Pixels>) -> Option<(Pixels, Pixels)> {
        let s = self.0.borrow();
        let shown = s.shown.get(key)?;
        let right = s.uncovered(key).map_or(shown.right(), |(_, to)| to.min(shown.right()));
        Some((shown.left() + offset.x, right + offset.x))
    }

    /// The strip's item `child`, drawn where it is this frame. `scroll`: the
    /// strip's, for what scrolls with it. `active`: it's the active tab,
    /// whose highlight goes where it's drawn.
    pub fn item(&self, key: Key, child: AnyElement, scroll: Option<ScrollHandle>, active: Option<Motion>) -> Item {
        Item { strip: self.clone(), key, child, scroll, active }
    }

    /// `key` is just at its new place this frame (a dragged tab's empty one,
    /// which the others make room for).
    pub fn settle(&self, key: &Key) {
        let mut s = self.0.borrow_mut();
        s.last.remove(key);
        s.apart.remove(key);
        s.revealed.remove(key);
    }
}

/// See [`Strip::item`]. Laid out as its child.
pub(super) struct Item {
    strip: Strip,
    key: Key,
    child: AnyElement,
    scroll: Option<ScrollHandle>,
    active: Option<Motion>,
}

impl Item {
    fn offset(&self) -> Point<Pixels> {
        self.scroll.as_ref().map(ScrollHandle::offset).unwrap_or_default()
    }
}

impl Element for Item {
    type RequestLayoutState = ();
    type PrepaintState = ();

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        (self.child.request_layout(window, cx), ())
    }

    fn prepaint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        let offset = self.offset();
        let at = self.strip.0.borrow_mut().place(&self.key, bounds, offset, |x| window.pixel_snap(x));
        if let Some(motion) = &self.active {
            let clip = window.content_mask().bounds;
            motion.0.borrow_mut().place(snap_edges(at, window), offset, clip);
        }
        let slide = point(at.left() - bounds.left(), px(0.));
        window.with_element_offset(slide, |window| self.child.prepaint(window, cx));
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) {
        // Short of the line around the highlight, which arrives there.
        let visible = self.strip.0.borrow().visible(&self.key);
        let mask = visible.map(|(from, to)| {
            let clip = window.content_mask().bounds;
            let x = self.offset().x;
            let from = (from + x).clamp(clip.left(), clip.right());
            let to = (to + x - px(LINE_ROOM)).clamp(from, clip.right());
            ContentMask { bounds: Bounds::from_corners(point(from, clip.top()), point(to, clip.bottom())) }
        });
        window.with_content_mask(mask, |window| self.child.paint(window, cx));
    }
}

/// How far a motion that started at `started` is at `now`, eased; `None`
/// once it's done.
fn eased(started: Instant, now: Instant) -> Option<f32> {
    let t = now.saturating_duration_since(started).as_secs_f32() / DURATION.as_secs_f32();
    (t < 1.0).then(|| ease_out_cubic(t))
}

/// Fast at first, gently arriving.
pub(super) fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

fn moved(b: Bounds<Pixels>, by: Point<Pixels>) -> Bounds<Pixels> {
    Bounds { origin: point(b.origin.x + by.x, b.origin.y + by.y), size: b.size }
}

/// How far apart `a` is from `b`, and how much larger.
fn minus(a: Bounds<Pixels>, b: Bounds<Pixels>) -> Bounds<Pixels> {
    Bounds {
        origin: point(a.origin.x - b.origin.x, a.origin.y - b.origin.y),
        size: size(a.size.width - b.size.width, a.size.height - b.size.height),
    }
}

/// `b` moved and grown by `share` of `by`.
fn plus(b: Bounds<Pixels>, by: Bounds<Pixels>, share: f32) -> Bounds<Pixels> {
    Bounds {
        origin: point(b.origin.x + by.origin.x * share, b.origin.y + by.origin.y * share),
        size: size(b.size.width + by.size.width * share, b.size.height + by.size.height * share),
    }
}

/// `t` of the way from `a` to `b`.
pub(super) fn lerp(a: Bounds<Pixels>, b: Bounds<Pixels>, t: f32) -> Bounds<Pixels> {
    plus(b, minus(a, b), 1.0 - t)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rect(x: f32, w: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(0.)), size(px(w), px(30.)))
    }

    /// What the active tab's recorder does in prepaint, at `bounds` with
    /// the strip scrolled `offset`.
    fn record(m: &Motion, bounds: Bounds<Pixels>, offset: f32) -> Bounds<Pixels> {
        m.0.borrow_mut().place(bounds, point(px(offset), px(0.)), rect(0., 1000.))
    }

    const SWITCH: Option<Switch> = Some(Switch { from: 1, glide: true });

    #[test]
    fn the_highlight_glides_to_the_new_tab_and_stops_there() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(None, false, t0);
        record(&m, rect(0., 100.), 0.);
        assert!(!m.animating(), "nothing moves without a switch");
        assert_eq!((m.emphasis(1, true), m.emphasis(2, false)), (1.0, 0.0));

        m.begin(SWITCH, false, t0);
        assert!(m.gliding());
        assert_eq!(m.cover_amount(), Some(FADE_FROM), "the panes start mostly covered");
        assert_eq!(record(&m, rect(300., 80.), 0.), rect(0., 100.), "it starts where the old tab was");
        assert_eq!((m.emphasis(1, false), m.emphasis(2, true)), (1.0, 0.0), "the titles trade places with it");

        m.begin(None, false, t0 + DURATION / 2);
        let mid = record(&m, rect(300., 80.), 0.);
        assert!(mid.origin.x > px(150.) && mid.origin.x < px(300.), "eased out: past halfway at half time ({mid:?})");
        assert!(m.cover_amount().is_some_and(|c| c > 0.0 && c < FADE_FROM / 2.0));

        m.begin(None, false, t0 + DURATION);
        assert!(!m.gliding() && !m.animating(), "done within {DURATION:?}");
        assert_eq!(m.cover_amount(), None);
        assert_eq!(record(&m, rect(300., 80.), 0.), rect(300., 80.));
    }

    #[test]
    fn another_switch_glides_on_from_where_it_shows() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(None, false, t0);
        record(&m, rect(0., 100.), 0.);
        m.begin(SWITCH, false, t0);
        record(&m, rect(400., 100.), 0.);
        m.begin(None, false, t0 + DURATION / 4);
        let shown = record(&m, rect(400., 100.), 0.);

        // Switched again, to a tab back at 200.
        m.begin(SWITCH, false, t0 + DURATION / 4);
        assert_eq!(record(&m, rect(200., 100.), 0.), shown, "no jump");
        m.begin(None, false, t0 + DURATION / 4 + DURATION);
        assert!(!m.animating(), "the new glide takes its own {DURATION:?}");
    }

    #[test]
    fn the_glide_moves_with_the_strip_while_it_scrolls() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(None, false, t0);
        record(&m, rect(50., 100.), 0.);
        m.begin(SWITCH, false, t0);
        // The strip scrolled 40 px back since: so did where it glides from.
        assert_eq!(record(&m, rect(500., 100.), -40.), rect(10., 100.));
    }

    #[test]
    fn the_line_turns_into_the_new_tabs() {
        let m = Motion::default();
        let (red, blue) = (gpui::red(), gpui::blue());
        let t0 = Instant::now();
        m.begin(None, false, t0);
        record(&m, rect(0., 100.), 0.);
        assert_eq!(m.line((2.0, red)), (2.0, red));
        m.begin(SWITCH, false, t0);
        assert_eq!(m.line((1.0, blue)).0, 2.0, "it starts as the old tab's");
        record(&m, rect(200., 100.), 0.);
        m.begin(None, false, t0 + DURATION / 2);
        let (w, _) = m.line((1.0, blue));
        assert!(w > 1.0 && w < 1.5, "{w}");
        m.begin(None, false, t0 + DURATION);
        assert_eq!(m.line((1.0, blue)), (1.0, blue));
    }

    #[test]
    fn reduced_motion_and_other_tabs_altogether_do_not_glide() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(None, false, t0);
        record(&m, rect(0., 100.), 0.);
        m.begin(SWITCH, true, t0);
        assert!(!m.animating() && m.cover_amount().is_none());

        record(&m, rect(0., 100.), 0.);
        m.begin(Some(Switch { from: 1, glide: false }), false, t0);
        assert!(!m.gliding(), "nothing to glide from");
        assert_eq!(m.cover_amount(), Some(FADE_FROM), "the new tab still fades in");
    }

    /// Lays out `tabs` (id, width) one after another, 2 px apart, then the
    /// + button: where each is drawn, and how far it faded in.
    fn frame(s: &Strip, m: Option<(&Motion, u64)>, tabs: &[(u64, f32)], now: Instant) -> Vec<(f32, f32)> {
        s.begin(tabs.iter().map(|t| Key::Tab(t.0)).collect(), false, now);
        let mut x = 0.0;
        let mut out = Vec::new();
        for (key, w) in tabs.iter().map(|t| (Key::Tab(t.0), t.1)).chain([(Key::NewTab, 26.)]) {
            let at = s.0.borrow_mut().place(&key, rect(x, w), Point::default(), |x| x);
            if let Some((m, _)) = m.filter(|(_, id)| key == Key::Tab(*id)) {
                record(m, at, 0.);
            }
            out.push((f32::from(at.left()), s.revealed(&key)));
            x += w + 2.0;
        }
        out
    }

    #[test]
    fn a_new_tab_is_uncovered_as_the_highlight_and_the_plus_button_move() {
        let (s, m) = (Strip::default(), Motion::default());
        let t0 = Instant::now();
        m.begin(None, false, t0);
        assert_eq!(frame(&s, Some((&m, 1)), &[(1, 100.)], t0), [(0., 1.), (102., 1.)], "nothing moves at first");

        let tabs = [(1, 100.), (2, 100.)];
        m.begin(SWITCH, false, t0);
        assert_eq!(frame(&s, Some((&m, 2)), &tabs, t0), [(0., 1.), (102., 0.), (102., 1.)], "+ is still where it was");
        assert_eq!(m.frame().unwrap().0, rect(0., 100.));

        let mid = t0 + DURATION / 3;
        m.begin(None, false, mid);
        let at = frame(&s, Some((&m, 2)), &tabs, mid);
        let highlight = m.frame().unwrap().0;
        assert_eq!(highlight.size.width, px(100.), "it keeps its width on the way");
        assert!((f32::from(highlight.right()) + 2.0 - at[2].0).abs() < 0.01, "+ moves with its right edge: {highlight:?} {at:?}");
        let (left, right) = s.span(&Key::Tab(2), Point::default()).unwrap();
        assert_eq!((left, right), (px(102.), highlight.right()), "it's uncovered as far as the highlight reaches");

        assert_eq!(frame(&s, None, &tabs, t0 + DURATION), [(0., 1.), (102., 1.), (204., 1.)]);
    }

    #[test]
    fn what_follows_a_closed_tab_slides_up() {
        let (s, m) = (Strip::default(), Motion::default());
        let t0 = Instant::now();
        m.begin(None, false, t0);
        frame(&s, Some((&m, 2)), &[(1, 100.), (2, 100.), (3, 100.)], t0);
        // The active tab closes, and the one after it becomes active.
        let tabs = [(1, 100.), (3, 100.)];
        for (after, highlight) in [(0, 102.), (3, 102.), (1, 102.)] {
            let now = if after == 0 { t0 } else { t0 + DURATION / after };
            m.begin(SWITCH.filter(|_| after == 0), false, now);
            let at = frame(&s, Some((&m, 3)), &tabs, now);
            if after == 0 {
                assert_eq!(at, [(0., 1.), (204., 1.), (306., 1.)]);
                assert_eq!(s.overhang(), 102., "it still reaches past the strip's end");
            }
            let shown = m.frame().unwrap().0;
            assert!((f32::from(shown.left()) - highlight).abs() < 0.01, "the highlight stays put: {shown:?}");
        }
        assert_eq!(s.overhang(), 0.);
    }

    #[test]
    fn only_a_change_of_tabs_moves_them() {
        let s = Strip::default();
        let t0 = Instant::now();
        frame(&s, None, &[(1, 100.), (2, 100.)], t0);
        // The window got narrower.
        assert_eq!(frame(&s, None, &[(1, 80.), (2, 80.)], t0), [(0., 1.), (82., 1.), (164., 1.)]);
        // One closed: the other gets wider, and shows as far as it is.
        s.begin(vec![Key::Tab(1)], false, t0);
        s.0.borrow_mut().place(&Key::Tab(1), rect(0., 160.), Point::default(), |x| x);
        assert_eq!(s.0.borrow().visible(&Key::Tab(1)).unwrap().1, px(80.));
        // Another workspace.
        assert_eq!(frame(&s, None, &[(7, 80.), (8, 80.)], t0), [(0., 1.), (82., 1.), (164., 1.)]);
        // A tab moved before the other.
        assert_eq!(frame(&s, None, &[(8, 80.), (7, 80.)], t0), [(82., 1.), (0., 1.), (164., 1.)]);
        // Dragged there: its empty place doesn't slide.
        s.begin(vec![Key::Tab(7), Key::Tab(8)], false, t0);
        s.settle(&Key::Tab(7));
        assert_eq!(frame(&s, None, &[(7, 80.), (8, 80.)], t0)[0], (0., 1.));
        s.begin(vec![Key::Tab(7)], true, t0);
        assert_eq!(s.overhang(), 0., "not with reduced motion");
    }
}
