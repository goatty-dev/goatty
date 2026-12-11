//! Where a window's toasts go, and the rules of swiping one away, without
//! any UI: the layer feeds in the cards' measured heights and the pointer,
//! and animates towards what comes out.
//!
//! Collapsed, the toasts are a deck: the newest in front at full width, up
//! to two older ones peeking out above it, each a step narrower, showing
//! only their edge. Expanded (the pointer is over them, or one is being
//! dragged), they fan out into a column, newest at the bottom, as far up
//! as the window has room: older cards that don't fit wait, hidden, behind
//! the topmost one that does.

/// How far each card behind the front one peeks out above it.
pub const PEEK: f32 = 11.;
/// How much narrower each card behind the front one is, on each side.
pub const INSET: f32 = 12.;
/// Between cards when expanded.
pub const GAP: f32 = 10.;
/// Cards shown in the collapsed deck (the front one included); the others
/// wait, hidden, behind the last.
pub const DEPTH: usize = 3;
/// A card's height before it was measured.
pub const UNMEASURED: f32 = 64.;

/// A card's target in the layer, from the layer's bottom edge.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Place {
    /// The card's bottom above the layer's.
    pub y: f32,
    /// Narrower by this much on each side.
    pub inset: f32,
    /// The card's height: `None` for its natural height. Cards behind the
    /// front one take its height, so only their top edge peeks out.
    pub height: Option<f32>,
    /// 1 shown, 0 hidden.
    pub shown: f32,
    /// How much of the card's content shows (none behind the front card).
    pub reveal: f32,
}

/// Where each visible card goes. `heights` are their natural heights
/// (`None` until measured), oldest first; the last is the newest, in front.
/// `room` is how tall the expanded column may get (the window's height
/// less margins); the front card always shows.
pub fn places(heights: &[Option<f32>], expanded: bool, room: f32) -> Vec<Place> {
    let n = heights.len();
    let front = heights.last().copied().flatten();
    let mut above = 0.;
    // Where the topmost card that fits sits: the rest wait behind it.
    let mut last_fit = 0.;
    let mut out = vec![Place { y: 0., inset: 0., height: None, shown: 1., reveal: 1. }; n];
    for (i, &h) in heights.iter().enumerate().rev() {
        let depth = n - 1 - i;
        out[i] = if expanded {
            let top = above + h.unwrap_or(UNMEASURED);
            if depth > 0 && top > room {
                // No room: hidden, and nothing past it gets room either.
                above = f32::INFINITY;
                Place { y: last_fit, inset: 0., height: h, shown: 0., reveal: 0. }
            } else {
                let p = Place { y: above, inset: 0., height: h, shown: 1., reveal: 1. };
                last_fit = above;
                above = top + GAP;
                p
            }
        } else {
            let step = depth.min(DEPTH - 1) as f32;
            Place {
                y: step * PEEK,
                inset: step * INSET,
                height: if depth == 0 { h } else { front.or(h) },
                shown: if depth < DEPTH { 1. } else { 0. },
                reveal: if depth == 0 { 1. } else { 0. },
            }
        };
    }
    out
}

/// Pulled further than this (a share of the card's width), a card goes.
const SWIPE_DISTANCE: f32 = 0.33;
/// Flicked faster than this (px/s), a card goes however far it moved.
const SWIPE_VELOCITY: f32 = 650.;
/// Moved less than this (px), a press is a click, not a drag.
pub const DRAG_SLOP: f32 = 4.;

/// Released at `dx` (px from where it was grabbed) moving at `velocity`
/// (px/s): the direction it leaves in (+1 right, -1 left), or `None` to
/// spring back.
pub fn swipe_away(dx: f32, velocity: f32, width: f32) -> Option<f32> {
    let far = dx.abs() >= width * SWIPE_DISTANCE;
    // A flick counts only in the direction the card already moved.
    let flicked = velocity.abs() >= SWIPE_VELOCITY && velocity.signum() == dx.signum() && dx.abs() >= DRAG_SLOP;
    (far || flicked).then(|| dx.signum())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collapsed_is_a_deck_with_the_newest_in_front() {
        let p = places(&[Some(80.), Some(60.), Some(100.), Some(70.)], false, 1000.);
        // Front: natural height, everything shows.
        assert_eq!(p[3], Place { y: 0., inset: 0., height: Some(70.), shown: 1., reveal: 1. });
        // Behind: the front's height, a step up and narrower, content hidden.
        assert_eq!(p[2], Place { y: PEEK, inset: INSET, height: Some(70.), shown: 1., reveal: 0. });
        assert_eq!(p[1], Place { y: 2. * PEEK, inset: 2. * INSET, height: Some(70.), shown: 1., reveal: 0. });
        // Past the deck's depth: hidden behind the last one shown.
        assert_eq!(p[0].shown, 0.);
        assert_eq!((p[0].y, p[0].inset), (p[1].y, p[1].inset));
    }

    #[test]
    fn expanded_is_a_column() {
        let p = places(&[Some(80.), None, Some(70.)], true, 1000.);
        assert_eq!(p[2].y, 0.);
        assert_eq!(p[1].y, 70. + GAP);
        assert_eq!(p[0].y, 70. + GAP + UNMEASURED + GAP);
        assert!(p.iter().all(|p| p.inset == 0. && p.shown == 1. && p.reveal == 1.));
        assert_eq!(p[0].height, Some(80.));
    }

    #[test]
    fn unmeasured_front_leaves_heights_alone() {
        let p = places(&[Some(80.), None], false, 1000.);
        assert_eq!(p[1].height, None);
        assert_eq!(p[0].height, Some(80.), "until the front is measured, a card keeps its own");
        assert!(places(&[], false, 1000.).is_empty());
    }

    #[test]
    fn expanded_column_stays_in_the_window() {
        // Four 120 px cards in 300 px: the front two fit, the others wait
        // hidden behind the second.
        let p = places(&[Some(120.); 4], true, 300.);
        assert_eq!((p[3].y, p[3].shown), (0., 1.));
        assert_eq!((p[2].y, p[2].shown), (120. + GAP, 1.));
        for old in &p[..2] {
            assert_eq!((old.y, old.shown, old.reveal), (120. + GAP, 0., 0.));
        }
        // The front card shows even in a window shorter than it.
        assert_eq!(places(&[Some(120.), Some(400.)], true, 300.)[1].shown, 1.);
        // A card that doesn't fit hides the ones above it too, even if they would.
        let p = places(&[Some(10.), Some(200.), Some(120.)], true, 300.);
        assert_eq!(p[1].shown, 0.);
        assert_eq!(p[0].shown, 0.);
    }

    #[test]
    fn swipes() {
        let w = 360.;
        assert_eq!(swipe_away(200., 0., w), Some(1.));
        assert_eq!(swipe_away(-200., 0., w), Some(-1.));
        assert_eq!(swipe_away(40., 100., w), None, "a short, slow pull springs back");
        assert_eq!(swipe_away(40., 900., w), Some(1.), "a flick goes");
        assert_eq!(swipe_away(40., -900., w), None, "a flick back towards the start doesn't");
        assert_eq!(swipe_away(1., 2000., w), None, "a click isn't a flick");
    }
}
