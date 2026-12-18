//! The tabs' pointer gestures without UI (unit-tested): where a dragged tab
//! goes (also one dropped in from another window), switching tabs with the mouse wheel, and resizing or folding the
//! vertical tab sidebar by dragging its edge.

use std::time::{Duration, Instant};

use goatty_config::TabSettings;

/// Where tab `from` goes while the pointer, at `pos` along the strip, is
/// over tab `over`, which spans `start..end`. The tab moves once the pointer
/// crosses the middle of the tab it's over, coming from its own side. So
/// after a move the pointer is over the dragged tab itself (equal sizes), or
/// short of the other tab's middle (different sizes): it never flips back
/// and forth.
pub fn reorder_target(from: usize, over: usize, pos: f32, start: f32, end: f32) -> Option<usize> {
    let mid = (start + end) / 2.0;
    match over.cmp(&from) {
        std::cmp::Ordering::Greater if pos >= mid => Some(over),
        std::cmp::Ordering::Less if pos <= mid => Some(over),
        _ => None,
    }
}

/// A tab where the tab strip drew it: its span along the strip
/// (`start..end`) and across it (`top..bottom` for a row of tabs).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TabSpan {
    pub start: f32,
    pub end: f32,
    pub across: (f32, f32),
}

/// How long a displaced tab takes to glide into its new slot.
pub const TAB_SLIDE_DURATION: Duration = Duration::from_millis(160);
/// How long a cross-window drop slot takes to open smoothly.
pub const DROP_SLOT_DURATION: Duration = Duration::from_millis(140);

/// Cubic ease-out (`0.0..=1.0` -> `0.0..=1.0`): quick start, soft settle.
pub fn ease_out_cubic(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    1.0 - (1.0 - t).powi(3)
}

/// A tab gliding smoothly into its new position after a swap or drop-slot move
/// (FLIP: starts displaced by `from` px from its new layout position and eases
/// back to 0).
#[derive(Debug, Clone, Copy)]
pub struct TabSlide {
    pub from: f32,
    pub started: Instant,
}

impl TabSlide {
    pub fn new(from: f32, now: Instant) -> Self {
        Self { from, started: now }
    }

    /// Current visual pixel offset along the strip axis at `now`.
    pub fn offset(self, now: Instant) -> f32 {
        let elapsed = now.saturating_duration_since(self.started).as_secs_f32();
        let total = TAB_SLIDE_DURATION.as_secs_f32();
        if elapsed >= total {
            return 0.0;
        }
        let remaining = 1.0 - ease_out_cubic(elapsed / total);
        let value = self.from * remaining;
        if value.abs() < 0.25 { 0.0 } else { value }
    }

    pub fn done(self, now: Instant) -> bool {
        self.offset(now) == 0.0
    }
}

/// Progress (`0.0..=1.0`) of an opening cross-window drop slot at `now`.
pub fn drop_slot_progress(started: Instant, now: Instant) -> f32 {
    let elapsed = now.saturating_duration_since(started).as_secs_f32();
    ease_out_cubic(elapsed / DROP_SLOT_DURATION.as_secs_f32())
}

/// FLIP pixel deltas for non-dragged tabs when `dragged` moves from its old
/// visual order (`before`: `(id, start, end)`) into `after` (tab ids in new
/// visual order). `gap` is the spacing between adjacent tabs along the strip.
///
/// Each returned `(id, delta)` is the offset from the tab's new layout position
/// back to where it was before the move: positive means it shifted toward the
/// start of the strip (so it starts further forward and glides back).
pub fn reorder_slide_deltas(before: &[(u64, f32, f32)], after: &[u64], dragged: u64, gap: f32) -> Vec<(u64, f32)> {
    let Some(old_idx) = before.iter().position(|(id, _, _)| *id == dragged) else {
        return Vec::new();
    };
    let Some(new_idx) = after.iter().position(|&id| id == dragged) else {
        return Vec::new();
    };
    if old_idx == new_idx {
        return Vec::new();
    }
    let (_, d_start, d_end) = before[old_idx];
    let step = (d_end - d_start).max(0.0) + gap;
    if step <= 0.5 {
        return Vec::new();
    }
    let mut out = Vec::new();
    if new_idx > old_idx {
        // `dragged` moved forward; tabs that were between old_idx+1..=new_idx shifted backward.
        for &(id, _, _) in &before[old_idx + 1..=new_idx.min(before.len().saturating_sub(1))] {
            if id != dragged {
                out.push((id, step));
            }
        }
    } else {
        // `dragged` moved backward; tabs that were between new_idx..old_idx shifted forward.
        for &(id, _, _) in &before[new_idx..old_idx] {
            if id != dragged {
                out.push((id, -step));
            }
        }
    }
    out
}

/// FLIP pixel deltas for tabs when a cross-window drop placeholder of total size
/// `step` (extent + gap) moves from `old_slot` to `new_slot`.
pub fn drop_slot_slide_deltas(tab_ids: &[u64], old_slot: usize, new_slot: usize, step: f32) -> Vec<(u64, f32)> {
    if old_slot == new_slot || step <= 0.5 {
        return Vec::new();
    }
    let len = tab_ids.len();
    let old_slot = old_slot.min(len);
    let new_slot = new_slot.min(len);
    let mut out = Vec::new();
    if new_slot > old_slot {
        for &id in &tab_ids[old_slot..new_slot] {
            out.push((id, step));
        }
    } else {
        for &id in &tab_ids[new_slot..old_slot] {
            out.push((id, -step));
        }
    }
    out
}

/// Where a tab dropped in from another window goes among `tabs` (in the
/// order they're drawn) when the pointer is at `pos` along the strip and
/// `across` it: in front of the first tab whose middle is past the pointer,
/// else after the last one. `None` when the pointer isn't over the strip.
#[cfg(test)]
pub fn drop_slot(tabs: &[TabSpan], pos: f32, across: f32) -> Option<usize> {
    drop_slot_in_strip(tabs, None, pos, across)
}

/// Like [`drop_slot`], also accepting the strip container's bounds
/// `(start, end, (across_lo, across_hi))` so dropping into the empty space
/// after the last tab (e.g. below the sidebar list or right of horizontal tabs)
/// lands at the end.
pub fn drop_slot_in_strip(tabs: &[TabSpan], strip: Option<(f32, f32, (f32, f32))>, pos: f32, across: f32) -> Option<usize> {
    let in_tabs = tabs.iter().any(|t| (t.across.0..=t.across.1).contains(&across));
    let in_strip = strip.is_some_and(|(s, e, (a0, a1))| (s..=e).contains(&pos) && (a0..=a1).contains(&across));
    if !in_tabs && !in_strip {
        return None;
    }
    Some(tabs.iter().position(|t| pos < (t.start + t.end) / 2.0).unwrap_or(tabs.len()))
}

/// How far a mouse wheel turns in one notch (GPUI reports 3 lines).
const LINES_PER_NOTCH: f32 = 3.0;
/// How far a touchpad scrolls for one tab.
const PIXELS_PER_TAB: f32 = 60.0;
/// A pause this long starts the count over, so a half-finished touchpad
/// swipe doesn't switch a tab much later.
const WHEEL_RESET: Duration = Duration::from_millis(400);

/// One scroll event's vertical amount, positive when scrolling up (GPUI's
/// sign): lines from a mouse wheel, pixels from a touchpad.
#[derive(Debug, Clone, Copy)]
pub enum Wheel {
    Lines(f32),
    Pixels(f32),
}

/// Turns scroll events over the tabs into tab switches: a wheel notch is
/// one tab, a touchpad has to scroll [`PIXELS_PER_TAB`] for one.
#[derive(Debug, Default)]
pub struct WheelSwitch {
    /// Notches scrolled and not used yet (positive: up).
    pending: f32,
    last: Option<Instant>,
}

impl WheelSwitch {
    /// Feed one scroll event at `now`. Returns how many tabs to move:
    /// positive is forward (scrolling down), negative back.
    pub fn feed(&mut self, wheel: Wheel, now: Instant) -> isize {
        let notches = match wheel {
            Wheel::Lines(l) => l / LINES_PER_NOTCH,
            Wheel::Pixels(p) => p / PIXELS_PER_TAB,
        };
        let stale = self.last.is_none_or(|t| now.duration_since(t) > WHEEL_RESET);
        // Turning the other way starts over at once.
        if stale || notches.signum() != self.pending.signum() {
            self.pending = 0.0;
        }
        self.last = Some(now);
        self.pending += notches;
        // A high-resolution wheel's partial notches add up; rounding the
        // last bit up keeps 0.999… from never arriving.
        let whole = (self.pending + self.pending.signum() * 1e-3).trunc();
        self.pending -= whole;
        -(whole as isize)
    }
}

/// Width of the folded sidebar: a rail of icons. Wide enough that a host
/// group's tinted box around a tile (`sidebar::rail_tint`) has as much room
/// on its left as on its right, where the card's corner ring takes 8 px.
pub const RAIL_WIDTH: f32 = 62.0;
/// Dragging the edge further left than this folds the sidebar.
const FOLD_BELOW: f32 = 96.0;
/// Dragging a folded sidebar's edge past this unfolds it (the gap to
/// [`FOLD_BELOW`] keeps it from flickering between the two).
const UNFOLD_ABOVE: f32 = 120.0;
/// The sidebar never takes more than this share of the window.
const MAX_SHARE: f32 = 0.45;

/// The vertical tab sidebar's size.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Sidebar {
    /// The unfolded width (kept while folded, for unfolding).
    pub width: f32,
    pub folded: bool,
}

impl Sidebar {
    /// The widest the sidebar gets in a window `window` px wide.
    pub fn max_width(window: f32) -> f32 {
        (window * MAX_SHARE).clamp(TabSettings::MIN_SIDEBAR_WIDTH, TabSettings::MAX_SIDEBAR_WIDTH)
    }

    /// How wide it's drawn in a window `window` px wide.
    pub fn drawn_width(self, window: f32) -> f32 {
        if self.folded { RAIL_WIDTH } else { self.width.min(Self::max_width(window)) }
    }

    /// The sidebar (`self` so far) while its edge is dragged to `x` (from
    /// the window's left edge) in a window `window` px wide, by a drag that
    /// started at `start`. Folding keeps the width from before the drag,
    /// not the narrowest one the drag passed on its way.
    pub fn dragged_to(self, x: f32, window: f32, start: Sidebar) -> Self {
        let folded = if self.folded { x < UNFOLD_ABOVE } else { x < FOLD_BELOW };
        if folded {
            return Self { width: start.width, folded };
        }
        Self { width: x.round().clamp(TabSettings::MIN_SIDEBAR_WIDTH, Self::max_width(window)), folded }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reorder_moves_past_the_middle_only() {
        // Tabs of 100 px: dragging tab 0 right over tab 1 (100..200).
        assert_eq!(reorder_target(0, 1, 120.0, 100.0, 200.0), None);
        assert_eq!(reorder_target(0, 1, 150.0, 100.0, 200.0), Some(1));
        // Dragging tab 2 left over tab 0 (0..100).
        assert_eq!(reorder_target(2, 0, 80.0, 0.0, 100.0), None);
        assert_eq!(reorder_target(2, 0, 40.0, 0.0, 100.0), Some(0));
        // Over itself: nothing.
        assert_eq!(reorder_target(1, 1, 150.0, 100.0, 200.0), None);
    }

    #[test]
    fn drops_from_another_window_land_between_tabs() {
        // Three tabs of 100 px in a strip 0..32 high.
        let tabs: Vec<TabSpan> =
            (0..3).map(|i| TabSpan { start: i as f32 * 100.0, end: (i + 1) as f32 * 100.0, across: (0.0, 32.0) }).collect();
        assert_eq!(drop_slot(&tabs, 10.0, 16.0), Some(0));
        assert_eq!(drop_slot(&tabs, 60.0, 16.0), Some(1));
        assert_eq!(drop_slot(&tabs, 249.0, 16.0), Some(2));
        assert_eq!(drop_slot(&tabs, 290.0, 16.0), Some(3));
        // Past the last tab, still on the strip: at the end.
        assert_eq!(drop_slot(&tabs, 900.0, 16.0), Some(3));
        // Over the panes: no place in the strip.
        assert_eq!(drop_slot(&tabs, 60.0, 300.0), None);
        // A window whose tab strip isn't drawn.
        assert_eq!(drop_slot(&[], 60.0, 16.0), None);
    }

    #[test]
    fn reorder_is_stable_with_different_sizes() {
        // A (0..50) dragged right over a wide B (50..200): moves at 125.
        assert_eq!(reorder_target(0, 1, 126.0, 50.0, 200.0), Some(1));
        // Now B is 0..150 and A 150..200; the pointer at 126 is over B,
        // which comes before A: only left of B's middle (75) moves back.
        assert_eq!(reorder_target(1, 0, 126.0, 0.0, 150.0), None);
    }

    #[test]
    fn a_wheel_notch_is_one_tab() {
        let t = Instant::now();
        let mut w = WheelSwitch::default();
        // Down is forward.
        assert_eq!(w.feed(Wheel::Lines(-3.0), t), 1);
        assert_eq!(w.feed(Wheel::Lines(-3.0), t), 1);
        assert_eq!(w.feed(Wheel::Lines(3.0), t), -1);
        // Two notches in one event (a fast spin).
        assert_eq!(w.feed(Wheel::Lines(6.0), t), -2);
        // A high-resolution wheel: thirds of a notch add up.
        let mut w = WheelSwitch::default();
        assert_eq!(w.feed(Wheel::Lines(-1.0), t), 0);
        assert_eq!(w.feed(Wheel::Lines(-1.0), t), 0);
        assert_eq!(w.feed(Wheel::Lines(-1.0), t), 1);
    }

    #[test]
    fn touchpads_scroll_a_distance_per_tab() {
        let t = Instant::now();
        let mut w = WheelSwitch::default();
        let steps: isize = (0..10).map(|_| w.feed(Wheel::Pixels(-15.0), t)).sum();
        assert_eq!(steps, 2, "150 px is two tabs");
        // Turning around starts over.
        assert_eq!(w.feed(Wheel::Pixels(40.0), t), 0);
        assert_eq!(w.feed(Wheel::Pixels(30.0), t), -1);
        // A pause forgets what was left.
        let mut w = WheelSwitch::default();
        assert_eq!(w.feed(Wheel::Pixels(-50.0), t), 0);
        assert_eq!(w.feed(Wheel::Pixels(-50.0), t + Duration::from_secs(1)), 0);
        assert_eq!(w.feed(Wheel::Pixels(-20.0), t + Duration::from_secs(1)), 1);
    }

    #[test]
    fn sidebar_resizes_within_limits() {
        let s = Sidebar { width: 220.0, folded: false };
        assert_eq!(s.dragged_to(300.4, 1600.0, s), Sidebar { width: 300.0, folded: false }, "whole pixels");
        assert_eq!(s.dragged_to(130.0, 1600.0, s).width, TabSettings::MIN_SIDEBAR_WIDTH);
        assert_eq!(s.dragged_to(900.0, 1600.0, s).width, TabSettings::MAX_SIDEBAR_WIDTH);
        // A narrow window caps it at 45 %.
        assert_eq!(s.dragged_to(400.0, 600.0, s).width, 270.0);
        assert_eq!(Sidebar { width: 400.0, folded: false }.drawn_width(600.0), 270.0);
    }

    #[test]
    fn sidebar_folds_and_unfolds_with_hysteresis() {
        let start = Sidebar { width: 260.0, folded: false };
        // On its way left the drag passes the narrowest width…
        let narrow = start.dragged_to(140.0, 1600.0, start);
        assert_eq!(narrow.width, TabSettings::MIN_SIDEBAR_WIDTH);
        // …but folding keeps the width from before the drag, for unfolding.
        let folded = narrow.dragged_to(90.0, 1600.0, start);
        assert_eq!(folded, Sidebar { width: 260.0, folded: true });
        assert_eq!(folded.drawn_width(1600.0), RAIL_WIDTH);
        // Between the thresholds it stays as it is.
        assert!(folded.dragged_to(110.0, 1600.0, start).folded);
        assert!(!narrow.dragged_to(110.0, 1600.0, start).folded);
        assert_eq!(folded.dragged_to(125.0, 1600.0, start), Sidebar { width: TabSettings::MIN_SIDEBAR_WIDTH, folded: false });
    }

    #[test]
    fn tab_slide_eases_out_to_zero() {
        let t0 = Instant::now();
        let slide = TabSlide::new(48.0, t0);
        assert_eq!(slide.offset(t0), 48.0);
        assert!(!slide.done(t0));
        let mid = slide.offset(t0 + TAB_SLIDE_DURATION / 2);
        // Cubic ease-out is past 50% at halfway, so less than half of 48px remains.
        assert!(mid > 0.0 && mid < 12.0, "expected cubic ease-out mid offset, got {mid}");
        assert_eq!(slide.offset(t0 + TAB_SLIDE_DURATION), 0.0);
        assert!(slide.done(t0 + TAB_SLIDE_DURATION));
    }

    #[test]
    fn reorder_slide_deltas_shift_only_crossed_tabs() {
        let before = vec![(1, 0.0, 44.0), (2, 46.0, 90.0), (3, 92.0, 136.0), (4, 138.0, 182.0)];
        // Tab 1 moves past 2 and 3: 2 and 3 slide up (+46px from below).
        let after = vec![2, 3, 1, 4];
        assert_eq!(reorder_slide_deltas(&before, &after, 1, 2.0), vec![(2, 46.0), (3, 46.0)]);
        // Tab 4 moves before 2: 2 and 3 slide down (-46px from above).
        let after_back = vec![1, 4, 2, 3];
        assert_eq!(reorder_slide_deltas(&before, &after_back, 4, 2.0), vec![(2, -46.0), (3, -46.0)]);
        // No change: no slides.
        assert!(reorder_slide_deltas(&before, &[1, 2, 3, 4], 2, 2.0).is_empty());
    }

    #[test]
    fn drop_slot_slide_deltas_shift_tabs_across_moving_placeholder() {
        let ids = [10, 20, 30];
        assert_eq!(drop_slot_slide_deltas(&ids, 0, 2, 46.0), vec![(10, 46.0), (20, 46.0)]);
        assert_eq!(drop_slot_slide_deltas(&ids, 3, 1, 46.0), vec![(20, -46.0), (30, -46.0)]);
        assert!(drop_slot_slide_deltas(&ids, 1, 1, 46.0).is_empty());
    }

    #[test]
    fn drop_slot_in_strip_covers_empty_space_after_tabs() {
        let tabs = vec![TabSpan { start: 0.0, end: 44.0, across: (8.0, 220.0) }, TabSpan { start: 46.0, end: 90.0, across: (8.0, 220.0) }];
        let strip = Some((0.0, 400.0, (0.0, 228.0)));
        assert_eq!(drop_slot_in_strip(&tabs, strip, 10.0, 100.0), Some(0));
        assert_eq!(drop_slot_in_strip(&tabs, strip, 30.0, 100.0), Some(1));
        assert_eq!(drop_slot_in_strip(&tabs, strip, 250.0, 100.0), Some(2));
        // Outside strip horizontally -> None.
        assert_eq!(drop_slot_in_strip(&tabs, strip, 250.0, 300.0), None);
        // Empty tabs list but inside strip -> Some(0).
        assert_eq!(drop_slot_in_strip(&[], strip, 50.0, 100.0), Some(0));
    }
}
