//! The pane's scrollbar (#552): a narrow thumb at the right edge that shows
//! only while the view is scrolled up into the history, so it never takes a
//! column from the grid. It's drawn over the pane (in the padding, or over
//! the last column when there's none): showing it doesn't resize the
//! terminal. Dragging the thumb, or pressing anywhere on its track, scrolls
//! straight to that point of the history.
//!
//! A client mirror holds only part of the daemon's history and fetches the
//! rest as the view comes near it, so the bar counts the lines the daemon
//! still has too ([`goatty_term::Terminal::unfetched_history`]): the thumb
//! keeps its size and place while older lines arrive.

use gpui::{Bounds, Pixels, Point, point, px, size};

/// The strip at the pane's right edge that takes the pointer.
const HIT_WIDTH: f32 = 12.;
/// The thumb's width while idle, and under the pointer or while dragged.
const THIN: f32 = 4.;
const WIDE: f32 = 8.;
/// Space between the thumb and the pane's right edge, and above and below
/// the track.
const MARGIN: f32 = 2.;
const INSET: f32 = 4.;
/// The thumb never gets shorter than this, however long the history.
const MIN_THUMB: f32 = 24.;

/// Where the scrollbar is, as laid out for the last frame.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Scrollbar {
    /// The strip that takes the pointer: the pane's full height.
    hit: Bounds<Pixels>,
    track_top: Pixels,
    track_len: Pixels,
    thumb_top: Pixels,
    thumb_len: Pixels,
    /// History lines in all, fetched or not.
    history: usize,
}

impl Scrollbar {
    /// The scrollbar for a pane showing `rows` rows, `offset` lines up from
    /// the bottom of `history` lines. `None` at the bottom (unless `held`,
    /// while its thumb is dragged), without history, or when the pane is
    /// too short for a track.
    pub fn layout(pane: Bounds<Pixels>, rows: usize, history: usize, offset: usize, held: bool) -> Option<Self> {
        if history == 0 || (offset == 0 && !held) {
            return None;
        }
        let track_top = pane.top() + px(INSET);
        let track_len = pane.size.height - px(2. * INSET);
        if track_len < px(MIN_THUMB) {
            return None;
        }
        let total = (history + rows.max(1)) as f32;
        let thumb_len = (track_len * (rows.max(1) as f32 / total)).max(px(MIN_THUMB)).min(track_len);
        let offset = offset.min(history);
        let t = (history - offset) as f32 / history as f32;
        let thumb_top = track_top + (track_len - thumb_len) * t;
        let hit = Bounds::new(point(pane.right() - px(HIT_WIDTH), pane.top()), size(px(HIT_WIDTH), pane.size.height));
        Some(Self { hit, track_top, track_len, thumb_top, thumb_len, history })
    }

    /// The strip at the pane's right edge that takes the pointer.
    pub fn hit(&self) -> Bounds<Pixels> {
        self.hit
    }

    /// Whether the pointer at `p` is on the bar (its track, not only the thumb).
    pub fn contains(&self, p: Point<Pixels>) -> bool {
        self.hit.contains(&p)
    }

    /// The thumb to paint: wider under the pointer or while dragged.
    pub fn thumb(&self, active: bool) -> Bounds<Pixels> {
        let w = px(if active { WIDE } else { THIN });
        Bounds::new(point(self.hit.right() - px(MARGIN) - w, self.thumb_top), size(w, self.thumb_len))
    }

    /// Where a press at height `y` holds the thumb, from its top: where it
    /// landed on the thumb, or its middle for a press on the track (the
    /// thumb then jumps there).
    pub fn grab(&self, y: Pixels) -> Pixels {
        let on_thumb = y >= self.thumb_top && y < self.thumb_top + self.thumb_len;
        if on_thumb { y - self.thumb_top } else { self.thumb_len / 2. }
    }

    /// The view's offset from the bottom when the thumb, held `grab` from
    /// its top, is dragged to height `y`.
    pub fn offset_at(&self, y: Pixels, grab: Pixels) -> usize {
        let travel = self.track_len - self.thumb_len;
        if travel <= px(0.) {
            return 0;
        }
        let t = ((y - grab - self.track_top) / travel).clamp(0., 1.);
        self.history - (t * self.history as f32).round() as usize
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pane() -> Bounds<Pixels> {
        Bounds::new(point(px(100.), px(50.)), size(px(400.), px(208.)))
    }

    #[test]
    fn shows_only_when_scrolled_up() {
        assert_eq!(Scrollbar::layout(pane(), 20, 1000, 0, false), None);
        assert_eq!(Scrollbar::layout(pane(), 20, 0, 0, true), None, "no history, nothing to scroll");
        assert!(Scrollbar::layout(pane(), 20, 1000, 1, false).is_some());
        assert!(Scrollbar::layout(pane(), 20, 1000, 0, true).is_some(), "a drag down to the bottom keeps it");
    }

    #[test]
    fn sits_in_the_right_edge_and_the_thumb_follows_the_offset() {
        let p = pane();
        let top = Scrollbar::layout(p, 20, 1000, 1000, false).unwrap();
        let bottom = Scrollbar::layout(p, 20, 1000, 1, false).unwrap();
        let thumb = top.thumb(false);
        assert_eq!(thumb.right(), p.right() - px(MARGIN));
        assert_eq!(thumb.size.width, px(THIN));
        assert_eq!(top.thumb(true).size.width, px(WIDE));
        assert_eq!(thumb.top(), p.top() + px(INSET));
        assert!((bottom.thumb(false).bottom() - (p.bottom() - px(INSET))).abs() < px(0.5));
        // A long history gets the shortest thumb, a short one a long thumb.
        assert_eq!(thumb.size.height, px(MIN_THUMB));
        let short = Scrollbar::layout(p, 20, 20, 10, false).unwrap();
        assert_eq!(short.thumb(false).size.height, px(100.));
        // The pointer takes it at the edge, not over the rest of the pane.
        assert!(top.contains(point(p.right() - px(1.), p.top() + px(100.))));
        assert!(!top.contains(point(p.right() - px(20.), p.top() + px(100.))));
    }

    #[test]
    fn dragging_maps_the_track_onto_the_history() {
        let bar = Scrollbar::layout(pane(), 20, 1000, 500, false).unwrap();
        let grab = bar.grab(bar.thumb(false).top() + px(5.));
        assert_eq!(grab, px(5.), "held where it was pressed");
        assert_eq!(bar.offset_at(bar.thumb(false).top() + grab, grab), 500, "no move, no scroll");
        assert_eq!(bar.offset_at(px(0.), grab), 1000, "above the track: the oldest line");
        assert_eq!(bar.offset_at(px(10_000.), grab), 0, "below it: the bottom");
        // A press on the track centers the thumb there.
        let y = pane().top() + px(INSET) + px(MIN_THUMB / 2.);
        assert_eq!(bar.grab(y), px(MIN_THUMB / 2.));
        assert_eq!(bar.offset_at(y, bar.grab(y)), 1000);
    }
}
