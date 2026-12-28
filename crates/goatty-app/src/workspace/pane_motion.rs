//! Motion for the active tab's panes: a floating pane zooms in when it
//! opens, morphs into its pill when it's minimized and back out of the
//! pill when it's shown again, and a new split pane slides in from the far
//! edge to the divider. However it happened (a shortcut, the palette, a
//! pill, another window's layout), [`Motion::begin`] finds it by comparing
//! what the tab shows with the last frame. Another change while one runs
//! picks up from where the pane is drawn. With `reduce_motion` nothing
//! moves.
//!
//! No terminal is resized for it: a pane is laid out where it ends up from
//! the first frame, so it takes keys at once and its program starts at its
//! final size. A floating pane's card is clipped to the morphing shape and
//! fades, over a frame (fill, border, shadow) drawn at that shape
//! ([`Morph`]); the shape is placed when the workspace renders
//! ([`Motion::place`]), so the panes under a see-through card cut their hole
//! where it's drawn, as they do for the card itself. A minimized one keeps
//! being drawn until it reaches its pill, which then fades in. A new split
//! pane's content is shifted inside its own slot, its leading edge drawn as
//! the divider arriving.
//!
//! Inactive panes also fade (`panes.dim_inactive`) gradually when focus
//! moves ([`Motion::dim`]).

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, BoxShadow, ContentMask, Corners, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, IntoElement, LayoutId, Pixels, Rgba, Styled, Window, canvas, fill, point, px, size,
};

use super::floating;
use super::layout::{PaneId, Rect};
use super::tab_motion::{ease_out_cubic, lerp};

/// A new floating pane zooming in.
pub(super) const OPEN: Duration = Duration::from_millis(140);
/// A floating pane morphing into its pill or back out of it.
pub(super) const MORPH: Duration = Duration::from_millis(200);
/// A new split pane sliding in.
pub(super) const SLIDE: Duration = Duration::from_millis(150);
/// How big a new floating pane starts, of its size.
const OPEN_FROM: f32 = 0.92;
/// Of a morph, by when it has the colors and corners of where it's going:
/// the rest of the way only its size and place change, so nothing changes
/// look when the card or pill takes over.
const RESTYLE: f32 = 0.6;
/// Of a minimize, when the pill starts to fade in (and the frame out).
const HAND_OVER: f32 = 0.7;
/// An inactive pane fading, or coming back when it gets focus.
pub(super) const DIM: Duration = Duration::from_millis(160);

/// What the active tab shows, for comparing frames.
#[derive(Debug, Clone, Default)]
pub(super) struct Snapshot {
    pub tab: u64,
    pub zoomed: bool,
    pub focused: PaneId,
    /// Floating panes and whether each is hidden (a pill).
    pub floating: Vec<(PaneId, bool)>,
    /// The split panes shown, where they are.
    pub tiled: Vec<(PaneId, Rect)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Open,
    Restore,
    Minimize,
}

/// Where a morph starts.
#[derive(Debug, Clone, Copy)]
enum Source {
    /// The card, scaled about its center.
    Scaled(f32),
    /// Where it was drawn when this morph started.
    At(Bounds<Pixels>),
}

#[derive(Debug)]
struct Float {
    kind: Kind,
    started: Instant,
    from: Source,
    /// How pill-like it looks at the start (0 the card, 1 the pill).
    look_from: f32,
    /// The pill it comes from, for its corners.
    pill: Option<Bounds<Pixels>>,
    /// This frame's progress (`0..1`, not eased).
    p: f32,
    /// Where it's drawn this frame and how pill-like.
    shown: Option<(Bounds<Pixels>, f32)>,
}

impl Float {
    fn look_to(&self) -> f32 {
        if self.kind == Kind::Minimize { 1.0 } else { 0.0 }
    }

    fn duration(kind: Kind) -> Duration {
        if kind == Kind::Open { OPEN } else { MORPH }
    }

    /// How opaque the card's content is.
    fn content(&self) -> f32 {
        match self.kind {
            Kind::Open => ease_out_cubic(self.p / 0.7),
            Kind::Restore => ease_out_cubic((self.p - 0.1) / (RESTYLE - 0.1)),
            Kind::Minimize => 1.0 - ease_out_cubic(self.p / 0.45),
        }
    }

    /// How opaque the frame is: a minimized pane hands over to its pill.
    fn frame(&self) -> f32 {
        if self.kind == Kind::Minimize { 1.0 - ((self.p - HAND_OVER) / (1.0 - HAND_OVER)).clamp(0.0, 1.0) } else { 1.0 }
    }
}

#[derive(Debug)]
struct Slide {
    started: Instant,
    /// Toward the pane it split off (a unit step).
    dir: (f32, f32),
    p: f32,
}

/// A new split pane on its way in.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct SlideIn {
    /// Toward the pane it split off (a unit step): its content arrives
    /// from the other side.
    pub dir: (f32, f32),
    /// How much of the way is left (1 at the start, eased).
    pub left: f32,
}

#[derive(Debug, Default)]
struct State {
    last: Option<Snapshot>,
    floats: HashMap<PaneId, Float>,
    slides: HashMap<PaneId, Slide>,
    /// Where each pill is laid out this frame.
    pills: HashMap<PaneId, Bounds<Pixels>>,
    /// And on the last one (the workspace renders before they're laid out).
    last_pills: HashMap<PaneId, Bounds<Pixels>>,
    /// How faded each pane shown is, and where that's going.
    dims: HashMap<PaneId, Dim>,
    /// This frame's time, and whether motion is reduced.
    now: Option<Instant>,
    reduce: bool,
}

#[derive(Debug)]
struct Dim {
    from: f32,
    to: f32,
    started: Instant,
    shown: f32,
    /// Asked for on this frame (a pane that isn't drawn is let go).
    seen: bool,
}

impl Dim {
    fn moving(&self, now: Instant) -> bool {
        self.from != self.to && progress(self.started, DIM, now) < 1.0
    }
}

/// How a floating pane and its pill look, for the morph's frame.
#[derive(Debug, Clone)]
pub(super) struct Look {
    pub card_fill: Hsla,
    pub card_border: Hsla,
    pub card_radius: f32,
    pub pill_fill: Hsla,
    pub pill_border: Hsla,
    pub pill_radius: f32,
    pub shadows: Vec<BoxShadow>,
}

/// Where a morphing floating pane is drawn this frame, from
/// [`Motion::place`].
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) struct Placed {
    /// The shape, in the window.
    pub at: Bounds<Pixels>,
    /// How pill-like it looks (0 the card, 1 the pill).
    look: f32,
    /// How opaque its frame and its content are.
    frame: f32,
    pub content: f32,
    /// Half the pill's height: its corners.
    pill_round: Option<f32>,
    /// On its way to its pill: it takes no clicks.
    leaving: bool,
}

impl Placed {
    /// Whether the panes under a see-through card cut a hole for it: not
    /// once it fades into its pill, which they don't cut one for.
    pub fn cuts(&self) -> bool {
        self.frame >= 1.0
    }
}

/// The window's pane motion. Cheap to clone: clones share it.
#[derive(Debug, Clone, Default)]
pub(super) struct Motion(Rc<RefCell<State>>);

impl Motion {
    /// At the start of each render, with what the active tab shows (`None`
    /// while there's nothing to show, such as a connecting tab).
    pub fn begin(&self, now_shows: Option<Snapshot>, reduce_motion: bool, now: Instant) {
        let mut guard = self.0.borrow_mut();
        let s = &mut *guard;
        s.last_pills = std::mem::take(&mut s.pills);
        let last = s.last.take();
        match (&last, &now_shows) {
            (Some(last), Some(snap)) if !reduce_motion && last.tab == snap.tab => s.changes(last, snap, now),
            (Some(last), Some(snap)) if last.tab == snap.tab => {
                s.floats.clear();
                s.slides.clear();
            }
            // Another tab's panes are as faded as they are, at once.
            _ => {
                s.floats.clear();
                s.slides.clear();
                s.dims.clear();
            }
        }
        s.dims.retain(|_, d| std::mem::take(&mut d.seen));
        s.now = Some(now);
        s.reduce = reduce_motion;
        if let Some(snap) = &now_shows {
            s.floats.retain(|id, f| {
                f.p = progress(f.started, Float::duration(f.kind), now);
                let hidden = snap.floating.iter().find(|(p, _)| p == id).map(|&(_, h)| h);
                f.p < 1.0 && hidden == Some(f.kind == Kind::Minimize)
            });
            s.slides.retain(|id, sl| {
                sl.p = progress(sl.started, SLIDE, now);
                sl.p < 1.0 && snap.tiled.iter().any(|(p, _)| p == id)
            });
        }
        s.last = now_shows;
    }

    /// Whether anything moves this frame (the window draws another).
    pub fn animating(&self) -> bool {
        let s = self.0.borrow();
        let now = s.now.unwrap_or_else(Instant::now);
        !s.floats.is_empty() || !s.slides.is_empty() || s.dims.values().any(|d| d.moving(now))
    }

    /// How faded pane `id` is drawn this frame, on its way to `target`
    /// (`panes.dim_inactive` or 0). A pane seen for the first time starts
    /// there. Once a frame, as it renders.
    pub fn dim(&self, id: PaneId, target: f32) -> f32 {
        let mut guard = self.0.borrow_mut();
        let s = &mut *guard;
        let Some(now) = s.now else { return target };
        let d = s.dims.entry(id).or_insert(Dim { from: target, to: target, started: now, shown: target, seen: true });
        d.seen = true;
        if (d.to - target).abs() > 1e-4 {
            d.from = if s.reduce { target } else { d.shown };
            d.to = target;
            d.started = now;
        }
        let p = progress(d.started, DIM, now);
        d.shown = if p >= 1.0 { d.to } else { mix(d.from, d.to, ease_out_cubic(p)) };
        d.shown
    }

    /// Whether minimized pane `id` is still on its way to its pill.
    pub fn leaving(&self, id: PaneId) -> bool {
        self.0.borrow().floats.get(&id).is_some_and(|f| f.kind == Kind::Minimize)
    }

    /// Where floating pane `id`, laid out at `card` (in the window), is
    /// drawn this frame, while it morphs. Once a frame, as it renders.
    pub fn place(&self, id: PaneId, card: Bounds<Pixels>) -> Option<Placed> {
        let mut guard = self.0.borrow_mut();
        let s = &mut *guard;
        let pill = s.last_pills.get(&id).copied();
        let f = s.floats.get_mut(&id)?;
        let e = ease_out_cubic(f.p);
        let from = match f.from {
            Source::Scaled(by) => scaled(card, by),
            Source::At(at) => at,
        };
        let (to, pill) = match f.kind {
            // Heads for its pill, laid out from its second frame on.
            Kind::Minimize => (pill.unwrap_or(from), pill),
            Kind::Open | Kind::Restore => (card, f.pill),
        };
        let at = lerp(from, to, e);
        let look = mix(f.look_from, f.look_to(), ease_out_cubic(f.p / RESTYLE));
        f.shown = Some((at, look));
        let pill_round = pill.map(|b| f32::from(b.size.width.min(b.size.height)) * 0.5);
        Some(Placed { at, look, frame: f.frame(), content: f.content(), pill_round, leaving: f.kind == Kind::Minimize })
    }

    /// How opaque pane `id`'s pill is, while the pane is on its way there.
    pub fn pill_opacity(&self, id: PaneId) -> Option<f32> {
        let s = self.0.borrow();
        let f = s.floats.get(&id).filter(|f| f.kind == Kind::Minimize)?;
        Some(((f.p - HAND_OVER) / (1.0 - HAND_OVER)).clamp(0.0, 1.0))
    }

    /// New split pane `id`, while it slides in.
    pub fn slide(&self, id: PaneId) -> Option<SlideIn> {
        let s = self.0.borrow();
        let sl = s.slides.get(&id)?;
        Some(SlideIn { dir: sl.dir, left: 1.0 - ease_out_cubic(sl.p) })
    }

    /// Put in pane `id`'s pill: records where it's laid out.
    pub fn record_pill(&self, id: PaneId) -> impl IntoElement + use<> {
        let state = self.0.clone();
        canvas(
            move |bounds, _, _| {
                state.borrow_mut().pills.insert(id, bounds);
            },
            |_, _, _, _| {},
        )
        .absolute()
        .inset_0()
    }
}

impl State {
    /// What changed from `last` to `snap` (the same tab), started at `now`.
    fn changes(&mut self, last: &Snapshot, snap: &Snapshot, now: Instant) {
        let showed_panes = !last.tiled.is_empty() || !last.floating.is_empty();
        for &(id, hidden) in &snap.floating {
            let before = last.floating.iter().find(|(p, _)| *p == id).map(|&(_, h)| h);
            let kind = match (before, hidden) {
                (Some(true), false) => Kind::Restore,
                (None, false) if showed_panes => Kind::Open,
                (Some(false), true) => Kind::Minimize,
                _ => continue,
            };
            let pill = self.last_pills.get(&id).copied();
            // Picks up from where it's drawn, if it's moving.
            let shown = self.floats.remove(&id).and_then(|f| f.shown);
            let (from, look_from) = match (shown, kind, pill) {
                (Some((at, look)), _, _) => (Source::At(at), look),
                (None, Kind::Restore, Some(pill)) => (Source::At(pill), 1.0),
                (None, Kind::Restore | Kind::Open, _) => (Source::Scaled(OPEN_FROM), 0.0),
                (None, Kind::Minimize, _) => (Source::Scaled(1.0), 0.0),
            };
            self.floats.insert(id, Float { kind, started: now, from, look_from, pill, p: 0.0, shown: None });
        }
        // Zooming in or out shows or hides panes that weren't split off.
        if snap.zoomed || last.zoomed || last.tiled.is_empty() {
            return;
        }
        for &(id, r) in &snap.tiled {
            if last.tiled.iter().any(|(p, _)| *p == id) {
                continue;
            }
            let center = |r: &Rect| (r.x + r.w * 0.5, r.y + r.h * 0.5);
            let (cx, cy) = center(&r);
            let distance = |o: &Rect| {
                let (ox, oy) = center(o);
                (ox - cx).powi(2) + (oy - cy).powi(2)
            };
            // It split off the pane focused before, or else the nearest one there was.
            let from = snap.tiled.iter().filter(|(p, _)| *p != id).find(|(p, _)| *p == last.focused).or_else(|| {
                snap.tiled
                    .iter()
                    .filter(|(p, _)| *p != id && last.tiled.iter().any(|(q, _)| q == p))
                    .min_by(|a, b| distance(&a.1).total_cmp(&distance(&b.1)))
            });
            let Some((_, o)) = from else { continue };
            let (ox, oy) = center(o);
            let (dx, dy) = (ox - cx, oy - cy);
            let dir = if dx.abs() >= dy.abs() { (dx.signum(), 0.0) } else { (0.0, dy.signum()) };
            self.slides.insert(id, Slide { started: now, dir, p: 0.0 });
        }
    }
}

fn progress(started: Instant, duration: Duration, now: Instant) -> f32 {
    now.saturating_duration_since(started).as_secs_f32() / duration.as_secs_f32()
}

fn scaled(b: Bounds<Pixels>, by: f32) -> Bounds<Pixels> {
    let sz = size(b.size.width * by, b.size.height * by);
    let origin = point(b.origin.x + (b.size.width - sz.width) * 0.5, b.origin.y + (b.size.height - sz.height) * 0.5);
    Bounds { origin, size: sz }
}

fn mix(a: f32, b: f32, t: f32) -> f32 {
    a + (b - a) * t
}

pub(super) fn mix_color(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    Hsla::from(Rgba { r: mix(a.r, b.r, t), g: mix(a.g, b.g, t), b: mix(a.b, b.b, t), a: mix(a.a, b.a, t) })
}

/// The alpha of a background under content faded to `content`, so that
/// together they're as opaque as the background alone (`alpha`), also on a
/// see-through window: the text fades, the background doesn't.
pub(super) fn under_fade(alpha: f32, content: f32) -> f32 {
    let o = content.clamp(0.0, 1.0);
    if alpha >= 0.999 || alpha * o >= 0.999 { alpha } else { alpha * (1.0 - o) / (1.0 - alpha * o) }
}

/// A floating pane's card (`child`, laid out where the pane is) drawn
/// clipped to its morphing shape, over that shape's frame.
pub(super) fn morph(placed: Placed, child: AnyElement, look: Look) -> Morph {
    Morph { placed, child, look }
}

pub(super) struct Morph {
    placed: Placed,
    child: AnyElement,
    look: Look,
}

impl Element for Morph {
    type RequestLayoutState = ();
    type PrepaintState = Option<Hitbox>;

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
        _: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Option<Hitbox> {
        let at = self.placed.at;
        window.with_content_mask(Some(ContentMask { bounds: at }), |window| self.child.prepaint(window, cx));
        // Whatever is on its way out takes no clicks.
        self.placed.leaving.then(|| window.insert_hitbox(at, HitboxBehavior::BlockMouse))
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        card: Bounds<Pixels>,
        _: &mut (),
        _: &mut Option<Hitbox>,
        window: &mut Window,
        cx: &mut App,
    ) {
        paint_frame(window, &self.placed, &self.look, card);
        window.with_content_mask(Some(ContentMask { bounds: self.placed.at }), |window| self.child.paint(window, cx));
    }
}

/// The corners of a morph `look` of the way to a pill (half `pill_round`
/// tall), drawn at `at`.
fn corner(look: &Look, at: Bounds<Pixels>, pill_round: Option<f32>, t: f32) -> f32 {
    let pill = look.pill_radius.min(pill_round.unwrap_or(look.card_radius));
    let round = f32::from(at.size.width.min(at.size.height)) * 0.5;
    mix(look.card_radius, pill, t).min(round).max(0.0)
}

/// The morph's frame: its shadow (outside it only, as a see-through card's
/// is), its fill and its border, at `m.at`. The card (laid out at `card`)
/// is drawn over it.
fn paint_frame(window: &mut Window, m: &Placed, look: &Look, card: Bounds<Pixels>) {
    let at = m.at;
    if at.size.width <= px(0.) || at.size.height <= px(0.) || m.frame <= 0.0 {
        return;
    }
    let radius = corner(look, at, m.pill_round, m.look);
    let radii = Corners::all(px(radius));

    let strength = m.frame * (1.0 - 0.7 * m.look);
    let shadows: Vec<BoxShadow> =
        look.shadows.iter().map(|s| BoxShadow { color: s.color.opacity(s.color.a * strength), ..s.clone() }).collect();
    let holes = floating::rounded_interior_rects(at, floating::BORDER_WIDTH, radius);
    for strip in floating::subtract_bounds_snapped(at.dilate(px(28.)), &holes, window.scale_factor()) {
        window.with_content_mask(Some(ContentMask { bounds: strip }), |window| window.paint_drop_shadows(at, radii, &shadows));
    }

    // Under the card the fill fades as the card's content comes in, so the
    // two are as opaque as the fill alone; where the shape reaches past
    // the card (on its way to or from the pill) the fill is all there is.
    let fill_color = mix_color(look.card_fill, look.pill_fill, m.look);
    let alone = fill_color.opacity(fill_color.a * m.frame);
    let under = fill_color.opacity(under_fade(fill_color.a, m.content) * m.frame);
    let scale = window.scale_factor();
    let inside = at.intersect(&card);
    for strip in floating::subtract_bounds_snapped(inside, &[], scale) {
        window.with_content_mask(Some(ContentMask { bounds: strip }), |window| window.paint_quad(fill(at, under).corner_radii(radii)));
    }
    for strip in floating::subtract_bounds_snapped(at, &[inside], scale) {
        window.with_content_mask(Some(ContentMask { bounds: strip }), |window| window.paint_quad(fill(at, alone).corner_radii(radii)));
    }
    let border = mix_color(look.card_border, look.pill_border, m.look);
    let border = border.opacity(border.a * m.frame);
    window
        .paint_quad(fill(at, gpui::transparent_black()).corner_radii(radii).border_widths(px(floating::BORDER_WIDTH)).border_color(border));
}

#[cfg(test)]
mod tests {
    use super::*;

    const R: Rect = Rect { x: 0.0, y: 0.0, w: 1.0, h: 1.0 };

    fn snap(floating: &[(PaneId, bool)], tiled: &[(PaneId, Rect)], focused: PaneId) -> Snapshot {
        Snapshot { tab: 1, zoomed: false, focused, floating: floating.to_vec(), tiled: tiled.to_vec() }
    }

    fn kind(m: &Motion, id: PaneId) -> Option<Kind> {
        m.0.borrow().floats.get(&id).map(|f| f.kind)
    }

    fn bounds(x: f32, y: f32, w: f32, h: f32) -> Bounds<Pixels> {
        Bounds::new(point(px(x), px(y)), size(px(w), px(h)))
    }

    fn look() -> Look {
        Look {
            card_fill: gpui::black(),
            card_border: gpui::white(),
            card_radius: 10.0,
            pill_fill: gpui::white(),
            pill_border: gpui::black(),
            pill_radius: 9999.0,
            shadows: Vec::new(),
        }
    }

    #[test]
    fn a_new_floating_pane_zooms_in_and_settles() {
        let m = Motion::default();
        let t0 = Instant::now();
        let card = bounds(100., 100., 600., 400.);
        m.begin(Some(snap(&[], &[(1, R)], 1)), false, t0);
        assert!(!m.animating());
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0);
        assert_eq!(kind(&m, 2), Some(Kind::Open));
        let p = m.place(2, card).unwrap();
        assert_eq!((p.at, p.content), (scaled(card, OPEN_FROM), 0.0));
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0 + OPEN / 2);
        assert!(m.place(2, card).is_some_and(|p| p.content > 0.5 && p.content < 1.0), "eased out");
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0 + OPEN);
        assert!(!m.animating() && m.place(2, card).is_none(), "done within {OPEN:?}");
    }

    #[test]
    fn minimizing_morphs_into_the_pill_and_showing_morphs_back() {
        let m = Motion::default();
        let t0 = Instant::now();
        let card = bounds(100., 100., 600., 400.);
        let pill = bounds(900., 700., 120., 24.);
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0);
        m.begin(Some(snap(&[(2, true)], &[(1, R)], 1)), false, t0);
        assert!(m.leaving(2));
        assert_eq!(m.place(2, card).map(|p| p.at), Some(card), "it starts as the card");
        assert_eq!(m.pill_opacity(2), Some(0.0), "the pill waits for the pane");
        m.0.borrow_mut().pills.insert(2, pill);
        m.begin(Some(snap(&[(2, true)], &[(1, R)], 1)), false, t0 + MORPH.mul_f32(0.85));
        let p = m.place(2, card).unwrap();
        assert!(m.pill_opacity(2).is_some_and(|o| o > 0.0 && o < 1.0), "the pill fades in as the pane arrives");
        assert_eq!(p.content, 0.0);
        assert_eq!(p.look, 1.0, "it looks like the pill before it gets there");
        assert_eq!(corner(&look(), p.at, p.pill_round, p.look), 12.0, "the pill's corners, not a circle's");
        m.begin(Some(snap(&[(2, true)], &[(1, R)], 1)), false, t0 + MORPH);
        assert!(!m.animating() && !m.leaving(2));

        // Shown again: from the pill it was laid out as on the last frame.
        m.0.borrow_mut().pills.insert(2, pill);
        let t1 = t0 + MORPH * 2;
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t1);
        assert_eq!(kind(&m, 2), Some(Kind::Restore));
        let p = m.place(2, card).unwrap();
        assert_eq!((p.at, p.look), (pill, 1.0));
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t1 + MORPH.mul_f32(0.65));
        let p = m.place(2, card).unwrap();
        assert_eq!((p.look, p.content), (0.0, 1.0), "the card's look well before the card takes over");
        assert_eq!(corner(&look(), p.at, p.pill_round, p.look), 10.0);
    }

    #[test]
    fn showing_a_pane_on_its_way_out_turns_it_around_where_it_is() {
        let m = Motion::default();
        let t0 = Instant::now();
        let card = bounds(100., 100., 600., 400.);
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0);
        m.begin(Some(snap(&[(2, true)], &[(1, R)], 1)), false, t0);
        m.0.borrow_mut().pills.insert(2, bounds(900., 700., 120., 24.));
        m.begin(Some(snap(&[(2, true)], &[(1, R)], 1)), false, t0 + MORPH / 4);
        let mid = m.place(2, card).unwrap();
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0 + MORPH / 4);
        let p = m.place(2, card).unwrap();
        assert_eq!(kind(&m, 2), Some(Kind::Restore));
        assert_eq!((p.at, p.look), (mid.at, mid.look), "no jump");
    }

    #[test]
    fn a_new_split_pane_slides_in_toward_the_pane_it_split_off() {
        let m = Motion::default();
        let t0 = Instant::now();
        let left = Rect { x: 0.0, y: 0.0, w: 0.5, h: 1.0 };
        let right = Rect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 };
        m.begin(Some(snap(&[], &[(1, R)], 1)), false, t0);
        m.begin(Some(snap(&[], &[(1, left), (2, right)], 2)), false, t0);
        assert_eq!(m.slide(2), Some(SlideIn { dir: (-1.0, 0.0), left: 1.0 }), "pane 1 is to its left");
        assert!(m.slide(1).is_none(), "the pane it split off doesn't move");
        m.begin(Some(snap(&[], &[(1, left), (2, right)], 2)), false, t0 + SLIDE / 2);
        assert!(m.slide(2).is_some_and(|s| s.left > 0.0 && s.left < 0.5), "eased out");
        m.begin(Some(snap(&[], &[(1, left), (2, right)], 2)), false, t0 + SLIDE);
        assert!(!m.animating());
    }

    #[test]
    fn switching_tabs_zooming_and_reduced_motion_do_not_move_panes() {
        let m = Motion::default();
        let t0 = Instant::now();
        let half = Rect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 };
        m.begin(Some(snap(&[], &[(1, R)], 1)), false, t0);
        let mut other = snap(&[(5, false)], &[(4, R), (6, half)], 4);
        other.tab = 2;
        m.begin(Some(other), false, t0);
        assert!(!m.animating(), "another tab's panes are just there");

        let mut zoomed = snap(&[], &[(1, R)], 1);
        zoomed.zoomed = true;
        m.begin(Some(zoomed), false, t0);
        m.begin(Some(snap(&[], &[(1, R), (2, half)], 1)), false, t0);
        assert!(!m.animating(), "unzooming shows panes, it doesn't split");

        m.begin(Some(snap(&[(3, false)], &[(1, R), (2, half), (7, half)], 1)), true, t0);
        assert!(!m.animating());
    }

    #[test]
    fn inactive_panes_fade_gradually_and_new_ones_start_faded() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(Some(snap(&[], &[(1, R), (2, R)], 1)), false, t0);
        assert_eq!((m.dim(1, 0.0), m.dim(2, 0.3)), (0.0, 0.3), "as they are, at once");
        assert!(!m.animating());

        // Focus moves to pane 2.
        m.begin(Some(snap(&[], &[(1, R), (2, R)], 2)), false, t0);
        assert_eq!((m.dim(1, 0.3), m.dim(2, 0.0)), (0.0, 0.3), "from where they were");
        assert!(m.animating());
        m.begin(Some(snap(&[], &[(1, R), (2, R)], 2)), false, t0 + DIM / 2);
        let (one, two) = (m.dim(1, 0.3), m.dim(2, 0.0));
        assert!(one > 0.15 && one < 0.3 && two > 0.0 && two < 0.15, "eased out: {one} {two}");
        m.begin(Some(snap(&[], &[(1, R), (2, R)], 2)), false, t0 + DIM);
        assert_eq!((m.dim(1, 0.3), m.dim(2, 0.0)), (0.3, 0.0));
        assert!(!m.animating());

        // With reduced motion it changes at once.
        m.begin(Some(snap(&[], &[(1, R), (2, R)], 1)), true, t0 + DIM);
        assert_eq!((m.dim(1, 0.0), m.dim(2, 0.3)), (0.0, 0.3));
    }

    #[test]
    fn a_faded_background_keeps_its_opacity() {
        for alpha in [0.3_f32, 0.6, 0.85] {
            for content in [0.0_f32, 0.25, 0.5, 0.9] {
                let under = under_fade(alpha, content);
                let together = alpha * content + under * (1.0 - alpha * content);
                assert!((together - alpha).abs() < 1e-5, "{alpha} at {content}: {together}");
            }
        }
        assert_eq!(under_fade(1.0, 0.5), 1.0);
    }
}
