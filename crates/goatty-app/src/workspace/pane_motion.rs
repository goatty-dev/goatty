//! Motion for the active tab's panes: a floating pane zooms in when it
//! opens, morphs into its pill when it's minimized and back out of the
//! pill when it's shown again, and a new split pane slides in from the
//! pane it split off. However it happened (a shortcut, the palette, a pill,
//! another window's layout), [`Motion::begin`] finds it by comparing what
//! the tab shows with the last frame. Another change while one runs picks
//! up from where the pane is drawn. With `reduce_motion` nothing moves.
//!
//! No terminal is resized for it: a pane is laid out where it ends up from
//! the first frame, so it takes keys at once and its program starts at its
//! final size. A floating pane's card is clipped to the morphing shape and
//! fades, over a frame (fill, border, shadow) drawn at that shape
//! ([`Morph`]); a minimized one keeps being drawn until it reaches its pill,
//! which then fades in. A new split pane's content is shifted and clipped
//! inside its own slot, under a cover of the terminal's background.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::{Duration, Instant};

use gpui::{
    AnyElement, App, Bounds, BoxShadow, ContentMask, Corners, Element, ElementId, GlobalElementId, Hitbox, HitboxBehavior, Hsla,
    InspectorElementId, IntoElement, LayoutId, Pixels, Point, Rgba, Styled, Window, canvas, fill, point, px, size,
};

use super::floating;
use super::layout::{PaneId, Rect};
use super::tab_motion::{ease_out_cubic, lerp};

/// A new floating pane zooming in.
pub(super) const OPEN: Duration = Duration::from_millis(140);
/// A floating pane morphing into its pill or back out of it.
pub(super) const MORPH: Duration = Duration::from_millis(190);
/// A new split pane sliding in.
pub(super) const SLIDE: Duration = Duration::from_millis(130);
/// How big a new floating pane starts, of its size.
const OPEN_FROM: f32 = 0.92;
/// How far a new split pane's content starts from where it ends (px).
const SLIDE_BY: f32 = 18.0;
/// How much of a new split pane the cover hides at first.
const SLIDE_COVER: f32 = 0.7;
/// Of a minimize, when the pill starts to fade in (and the frame out).
const HAND_OVER: f32 = 0.7;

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

/// Where a morph starts or ends.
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
            Kind::Open => ease_out_cubic(self.p),
            Kind::Restore => ease_out_cubic((self.p - 0.2) / 0.8),
            Kind::Minimize => 1.0 - ease_out_cubic(self.p / 0.5),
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
    /// Where its content starts from (a unit step), toward the pane it split off.
    dir: (f32, f32),
    p: f32,
}

#[derive(Debug, Default)]
struct State {
    last: Option<Snapshot>,
    floats: HashMap<PaneId, Float>,
    slides: HashMap<PaneId, Slide>,
    /// Where each pill is laid out this frame.
    pills: HashMap<PaneId, Bounds<Pixels>>,
    /// And on the last one (the cards prepaint before the pills).
    last_pills: HashMap<PaneId, Bounds<Pixels>>,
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
            _ => {
                s.floats.clear();
                s.slides.clear();
            }
        }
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
        !s.floats.is_empty() || !s.slides.is_empty()
    }

    /// Whether floating pane `id` morphs this frame (it's drawn, clipped,
    /// through [`Motion::morph`], and nothing cuts a hole for it).
    pub fn morphing(&self, id: PaneId) -> bool {
        self.0.borrow().floats.contains_key(&id)
    }

    /// Whether minimized pane `id` is still on its way to its pill.
    pub fn leaving(&self, id: PaneId) -> bool {
        self.0.borrow().floats.get(&id).is_some_and(|f| f.kind == Kind::Minimize)
    }

    /// How opaque floating pane `id`'s content is while it morphs.
    pub fn content(&self, id: PaneId) -> Option<f32> {
        self.0.borrow().floats.get(&id).map(Float::content)
    }

    /// How opaque pane `id`'s pill is, while the pane is on its way there.
    pub fn pill_opacity(&self, id: PaneId) -> Option<f32> {
        let s = self.0.borrow();
        let f = s.floats.get(&id).filter(|f| f.kind == Kind::Minimize)?;
        Some(((f.p - HAND_OVER) / (1.0 - HAND_OVER)).clamp(0.0, 1.0))
    }

    /// A new split pane's content offset (px) and how much of it the cover
    /// hides, while it slides in.
    pub fn slide(&self, id: PaneId) -> Option<(Point<Pixels>, f32)> {
        let s = self.0.borrow();
        let sl = s.slides.get(&id)?;
        let left = 1.0 - ease_out_cubic(sl.p);
        Some((point(px(sl.dir.0 * SLIDE_BY * left), px(sl.dir.1 * SLIDE_BY * left)), SLIDE_COVER * left))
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

    /// Floating pane `id`'s card (`child`, laid out where the pane is),
    /// drawn clipped to the morphing shape over a frame that looks `look`.
    pub fn morph(&self, id: PaneId, child: AnyElement, look: Look) -> Morph {
        Morph { state: self.0.clone(), id, child, look }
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
            // Picks up from where it's drawn, if it's moving.
            let shown = self.floats.remove(&id).and_then(|f| f.shown);
            let (from, look_from) = match (shown, kind) {
                (Some((at, look)), _) => (Source::At(at), look),
                (None, Kind::Restore) => match self.last_pills.get(&id) {
                    Some(&pill) => (Source::At(pill), 1.0),
                    None => (Source::Scaled(OPEN_FROM), 0.0),
                },
                (None, Kind::Open) => (Source::Scaled(OPEN_FROM), 0.0),
                (None, Kind::Minimize) => (Source::Scaled(1.0), 0.0),
            };
            self.floats.insert(id, Float { kind, started: now, from, look_from, p: 0.0, shown: None });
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
            let dir = from.map_or((0.0, 0.0), |(_, o)| {
                let (ox, oy) = center(o);
                let (dx, dy) = (ox - cx, oy - cy);
                if dx.abs() >= dy.abs() { (dx.signum(), 0.0) } else { (0.0, dy.signum()) }
            });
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

fn mix_color(a: Hsla, b: Hsla, t: f32) -> Hsla {
    let (a, b) = (Rgba::from(a), Rgba::from(b));
    Hsla::from(Rgba { r: mix(a.r, b.r, t), g: mix(a.g, b.g, t), b: mix(a.b, b.b, t), a: mix(a.a, b.a, t) })
}

/// A floating pane's card drawn clipped to its morphing shape, over that
/// shape's frame. Laid out as the card is.
pub(super) struct Morph {
    state: Rc<RefCell<State>>,
    id: PaneId,
    child: AnyElement,
    look: Look,
}

pub(super) struct MorphFrame {
    at: Bounds<Pixels>,
    look: f32,
    frame: f32,
    content: f32,
    _block: Option<Hitbox>,
}

impl Element for Morph {
    type RequestLayoutState = ();
    type PrepaintState = Option<MorphFrame>;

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
    ) -> Option<MorphFrame> {
        let placed = {
            let mut guard = self.state.borrow_mut();
            let s = &mut *guard;
            let pill = s.last_pills.get(&self.id).copied();
            s.floats.get_mut(&self.id).map(|f| {
                let e = ease_out_cubic(f.p);
                let from = match f.from {
                    Source::Scaled(by) => scaled(bounds, by),
                    Source::At(at) => at,
                };
                // A minimized pane heads for its pill (laid out from the second frame on).
                let to = match f.kind {
                    Kind::Minimize => pill.unwrap_or(from),
                    Kind::Open | Kind::Restore => bounds,
                };
                let at = lerp(from, to, e);
                let look = mix(f.look_from, f.look_to(), e);
                f.shown = Some((at, look));
                MorphFrame { at, look, frame: f.frame(), content: f.content(), _block: None }
            })
        };
        let Some(mut placed) = placed else {
            self.child.prepaint(window, cx);
            return None;
        };
        window.with_content_mask(Some(ContentMask { bounds: placed.at }), |window| self.child.prepaint(window, cx));
        // Whatever is on its way out takes no clicks.
        if self.state.borrow().floats.get(&self.id).is_some_and(|f| f.kind == Kind::Minimize) {
            placed._block = Some(window.insert_hitbox(placed.at, HitboxBehavior::BlockMouse));
        }
        Some(placed)
    }

    fn paint(
        &mut self,
        _: Option<&GlobalElementId>,
        _: Option<&InspectorElementId>,
        _: Bounds<Pixels>,
        _: &mut (),
        placed: &mut Option<MorphFrame>,
        window: &mut Window,
        cx: &mut App,
    ) {
        let Some(m) = placed else {
            self.child.paint(window, cx);
            return;
        };
        paint_frame(window, m, &self.look);
        window.with_content_mask(Some(ContentMask { bounds: m.at }), |window| self.child.paint(window, cx));
    }
}

/// The morph's frame: its shadow (outside it only, as a see-through card's
/// is), its fill and its border, at `m.at`.
fn paint_frame(window: &mut Window, m: &MorphFrame, look: &Look) {
    let at = m.at;
    if at.size.width <= px(0.) || at.size.height <= px(0.) || m.frame <= 0.0 {
        return;
    }
    let round = f32::from(at.size.width.min(at.size.height)) * 0.5;
    let radius = mix(look.card_radius, look.pill_radius, m.look).min(round).max(0.0);
    let radii = Corners::all(px(radius));

    let strength = m.frame * (1.0 - 0.7 * m.look);
    let shadows: Vec<BoxShadow> =
        look.shadows.iter().map(|s| BoxShadow { color: s.color.opacity(s.color.a * strength), ..s.clone() }).collect();
    let holes = floating::rounded_interior_rects(at, floating::BORDER_WIDTH, radius);
    for strip in floating::subtract_bounds_snapped(at.dilate(px(28.)), &holes, window.scale_factor()) {
        window.with_content_mask(Some(ContentMask { bounds: strip }), |window| window.paint_drop_shadows(at, radii, &shadows));
    }

    // The content fades in over the fill: together they're as opaque as
    // the fill alone, also on a see-through window.
    let mut fill_color = mix_color(look.card_fill, look.pill_fill, m.look);
    let (a, o) = (fill_color.a, m.content.clamp(0.0, 1.0));
    if a < 0.999 && a * o < 0.999 {
        fill_color.a = a * (1.0 - o) / (1.0 - a * o);
    }
    fill_color.a *= m.frame;
    let border = mix_color(look.card_border, look.pill_border, m.look);
    let border = border.opacity(border.a * m.frame);
    window.paint_quad(fill(at, fill_color).corner_radii(radii).border_widths(px(floating::BORDER_WIDTH)).border_color(border));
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

    #[test]
    fn a_new_floating_pane_zooms_in_and_settles() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(Some(snap(&[], &[(1, R)], 1)), false, t0);
        assert!(!m.animating());
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0);
        assert_eq!(kind(&m, 2), Some(Kind::Open));
        assert_eq!(m.content(2), Some(0.0));
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0 + OPEN / 2);
        assert!(m.content(2).is_some_and(|c| c > 0.5 && c < 1.0), "eased out");
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0 + OPEN);
        assert!(!m.animating(), "done within {OPEN:?}");
    }

    #[test]
    fn minimizing_morphs_into_the_pill_and_showing_morphs_back() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0);
        m.begin(Some(snap(&[(2, true)], &[(1, R)], 1)), false, t0);
        assert!(m.leaving(2));
        assert_eq!(m.pill_opacity(2), Some(0.0), "the pill waits for the pane");
        let pill = Bounds::new(point(px(900.), px(700.)), size(px(120.), px(24.)));
        m.0.borrow_mut().pills.insert(2, pill);
        m.begin(Some(snap(&[(2, true)], &[(1, R)], 1)), false, t0 + MORPH.mul_f32(0.85));
        assert!(m.pill_opacity(2).is_some_and(|o| o > 0.0 && o < 1.0), "the pill fades in as the pane arrives");
        assert!(m.content(2).is_some_and(|c| c == 0.0));
        m.begin(Some(snap(&[(2, true)], &[(1, R)], 1)), false, t0 + MORPH);
        assert!(!m.animating() && !m.leaving(2));

        // Shown again: from the pill it was laid out as on the last frame.
        m.0.borrow_mut().pills.insert(2, pill);
        let t1 = t0 + MORPH * 2;
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t1);
        assert_eq!(kind(&m, 2), Some(Kind::Restore));
        let f = &m.0.borrow().floats[&2];
        assert!(matches!(f.from, Source::At(b) if b == pill) && f.look_from == 1.0);
    }

    #[test]
    fn showing_a_pane_on_its_way_out_turns_it_around_where_it_is() {
        let m = Motion::default();
        let t0 = Instant::now();
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0);
        m.begin(Some(snap(&[(2, true)], &[(1, R)], 1)), false, t0);
        let mid = Bounds::new(point(px(400.), px(300.)), size(px(300.), px(200.)));
        m.0.borrow_mut().floats.get_mut(&2).unwrap().shown = Some((mid, 0.5));
        m.begin(Some(snap(&[(2, false)], &[(1, R)], 2)), false, t0 + MORPH / 2);
        let f = &m.0.borrow().floats[&2];
        assert_eq!(f.kind, Kind::Restore);
        assert!(matches!(f.from, Source::At(b) if b == mid) && f.look_from == 0.5, "no jump");
    }

    #[test]
    fn a_new_split_pane_slides_from_the_pane_it_split_off() {
        let m = Motion::default();
        let t0 = Instant::now();
        let left = Rect { x: 0.0, y: 0.0, w: 0.5, h: 1.0 };
        let right = Rect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 };
        m.begin(Some(snap(&[], &[(1, R)], 1)), false, t0);
        m.begin(Some(snap(&[], &[(1, left), (2, right)], 2)), false, t0);
        let (offset, cover) = m.slide(2).expect("slides");
        assert_eq!(offset, point(px(-SLIDE_BY), px(0.)), "from the left, where pane 1 is");
        assert_eq!(cover, SLIDE_COVER);
        assert!(m.slide(1).is_none(), "the pane it split off doesn't move");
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
}
