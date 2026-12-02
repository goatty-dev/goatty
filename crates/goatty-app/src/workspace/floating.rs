//! Floating panes: pure geometry, drag/resize maths, z-order helpers and
//! translucent cutout subtraction.
//!
//! Each tab keeps a list of floating panes overlaid above its tiled split
//! tree, in z-order (last is topmost). Their bounds are normalized (`0..1`
//! of the `#panes` area), so resizing the window scales them smoothly while
//! keeping them inside the viewport.
//!
//! When the terminal window is translucent (`terminal.opacity < 1.0`, with
//! or without `terminal.blur`), panes underneath a floating pane clip their
//! painting to [`subtract_bounds`] around the floating pane's interior so
//! native window blur shines cleanly through the floating pane with no ghost
//! text or double-blending.

use goatty_config::PaneSettings;
use gpui::{Bounds, CursorStyle, Pixels, Size, point, px};

use super::layout::{Direction, PaneId, Rect};

/// Slim header bar height at the top of a floating pane (px).
pub const HEADER_HEIGHT: f32 = 28.0;
/// Outer corner radius of a floating pane card (px).
pub const CORNER_RADIUS: f32 = 10.0;
/// Inset of the blur/transparency cutout from the floating pane's outer
/// bounds (px). For `CORNER_RADIUS = 10`, `10 * (1 - 1/sqrt(2)) = 2.93`, so
/// an inset of `3.0` lies strictly inside the rounded corners with zero
/// outside notch while keeping the entire terminal interior clear for blur.
pub const CUTOUT_INSET: f32 = 3.0;
/// Resize grab zone extending outside the floating pane border (px).
pub const RESIZE_OUTER: f32 = 5.0;
/// Resize grab zone extending inside the floating pane border (px).
pub const RESIZE_INNER: f32 = 3.0;
/// Corner resize hit area size (px).
pub const CORNER_GRAB: f32 = 14.0;
/// Minimum floating pane width in logical pixels (fits header controls + cells).
pub const MIN_WIDTH_PX: f32 = 240.0;
/// Minimum floating pane height in logical pixels (fits header + usable rows).
pub const MIN_HEIGHT_PX: f32 = 140.0;
/// Offset applied when opening an additional floating pane over an existing one.
const CASCADE_STEP: f32 = 0.035;
/// Bounds of a maximized floating pane (header double-click or `TogglePaneZoom`).
pub const MAXIMIZED_RECT: Rect = Rect { x: 0.015, y: 0.015, w: 0.97, h: 0.97 };

/// Which edge or corner of a floating pane is being resized.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ResizeEdge {
    Top,
    Bottom,
    Left,
    Right,
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

impl ResizeEdge {
    pub const ALL: [Self; 8] =
        [Self::Top, Self::Bottom, Self::Left, Self::Right, Self::TopLeft, Self::TopRight, Self::BottomLeft, Self::BottomRight];

    pub fn cursor(self) -> CursorStyle {
        match self {
            Self::Top | Self::Bottom => CursorStyle::ResizeUpDown,
            Self::Left | Self::Right => CursorStyle::ResizeLeftRight,
            Self::TopLeft | Self::BottomRight => CursorStyle::ResizeUpLeftDownRight,
            Self::TopRight | Self::BottomLeft => CursorStyle::ResizeUpRightDownLeft,
        }
    }

    pub fn moves_left(self) -> bool {
        matches!(self, Self::Left | Self::TopLeft | Self::BottomLeft)
    }

    pub fn moves_right(self) -> bool {
        matches!(self, Self::Right | Self::TopRight | Self::BottomRight)
    }

    pub fn moves_top(self) -> bool {
        matches!(self, Self::Top | Self::TopLeft | Self::TopRight)
    }

    pub fn moves_bottom(self) -> bool {
        matches!(self, Self::Bottom | Self::BottomLeft | Self::BottomRight)
    }
}

/// Center a rectangle of normalized size `(w, h)` inside `0..1`.
pub fn centered_rect(w: f32, h: f32) -> Rect {
    let w = sanitize_size(w, PaneSettings::DEFAULT_FLOATING_WIDTH);
    let h = sanitize_size(h, PaneSettings::DEFAULT_FLOATING_HEIGHT);
    Rect { x: (1.0 - w) * 0.5, y: (1.0 - h) * 0.5, w, h }
}

/// Place a new floating pane of size `(w, h)`, cascading slightly if another
/// floating pane already sits at the same origin.
pub fn cascaded_rect(w: f32, h: f32, existing: &[Rect]) -> Rect {
    let base = centered_rect(w, h);
    let mut rect = base;
    let max_x = (1.0 - rect.w).max(0.0);
    let max_y = (1.0 - rect.h).max(0.0);
    for step in 0..12 {
        let collides = existing.iter().any(|r| (r.x - rect.x).abs() < 0.02 && (r.y - rect.y).abs() < 0.02);
        if !collides {
            break;
        }
        let offset = (step + 1) as f32 * CASCADE_STEP;
        let nx = base.x + offset;
        let ny = base.y + offset;
        if nx <= max_x + 1e-4 && ny <= max_y + 1e-4 {
            rect.x = nx.min(max_x);
            rect.y = ny.min(max_y);
        } else {
            // Wrap toward top-left so cascading stays visible.
            let wrap = ((step + 1) as f32 * CASCADE_STEP) % (max_x.max(CASCADE_STEP) + CASCADE_STEP);
            rect.x = wrap.min(max_x);
            rect.y = (((step + 1) as f32 * CASCADE_STEP) % (max_y.max(CASCADE_STEP) + CASCADE_STEP)).min(max_y);
        }
    }
    rect
}

/// Repair a serialized or hand-edited floating rect so it is finite and inside `0..1`.
pub fn sanitize_rect(r: Rect) -> Rect {
    let w = sanitize_size(r.w, PaneSettings::DEFAULT_FLOATING_WIDTH);
    let h = sanitize_size(r.h, PaneSettings::DEFAULT_FLOATING_HEIGHT);
    let max_x = (1.0 - w).max(0.0);
    let max_y = (1.0 - h).max(0.0);
    let x = if r.x.is_finite() { r.x.clamp(0.0, max_x) } else { max_x * 0.5 };
    let y = if r.y.is_finite() { r.y.clamp(0.0, max_y) } else { max_y * 0.5 };
    Rect { x, y, w, h }
}

/// Clamp `rect` to minimum pixel dimensions and keep it strictly inside `0..1`.
pub fn clamp_rect(rect: Rect, area: Size<f32>, min_px: (f32, f32)) -> Rect {
    let (min_w, min_h) = min_fractions(area, min_px);
    let w = if rect.w.is_finite() { rect.w.clamp(min_w, 1.0) } else { PaneSettings::DEFAULT_FLOATING_WIDTH.clamp(min_w, 1.0) };
    let h = if rect.h.is_finite() { rect.h.clamp(min_h, 1.0) } else { PaneSettings::DEFAULT_FLOATING_HEIGHT.clamp(min_h, 1.0) };
    let max_x = (1.0 - w).max(0.0);
    let max_y = (1.0 - h).max(0.0);
    let x = if rect.x.is_finite() { rect.x.clamp(0.0, max_x) } else { max_x * 0.5 };
    let y = if rect.y.is_finite() { rect.y.clamp(0.0, max_y) } else { max_y * 0.5 };
    Rect { x, y, w, h }
}

/// Translate `start` by `delta_px` within `area`, clamping inside `0..1`.
pub fn move_rect(start: Rect, delta_px: (f32, f32), area: Size<f32>) -> Rect {
    if area.width <= 0.0 || area.height <= 0.0 {
        return start;
    }
    let dx = delta_px.0 / area.width;
    let dy = delta_px.1 / area.height;
    let max_x = (1.0 - start.w).max(0.0);
    let max_y = (1.0 - start.h).max(0.0);
    Rect { x: (start.x + dx).clamp(0.0, max_x), y: (start.y + dy).clamp(0.0, max_y), w: start.w, h: start.h }
}

/// Resize `start` from `edge` by `delta_px` within `area`, anchoring opposite
/// edges and keeping at least `min_px`.
pub fn resize_rect(start: Rect, edge: ResizeEdge, delta_px: (f32, f32), area: Size<f32>, min_px: (f32, f32)) -> Rect {
    if area.width <= 0.0 || area.height <= 0.0 {
        return start;
    }
    let dx = delta_px.0 / area.width;
    let dy = delta_px.1 / area.height;
    let (min_w, min_h) = min_fractions(area, min_px);

    let mut left = start.x;
    let mut right = (start.x + start.w).min(1.0);
    let mut top = start.y;
    let mut bottom = (start.y + start.h).min(1.0);

    if edge.moves_left() {
        left = (start.x + dx).clamp(0.0, (right - min_w).max(0.0));
    }
    if edge.moves_right() {
        right = (start.x + start.w + dx).clamp((left + min_w).min(1.0), 1.0);
    }
    if edge.moves_top() {
        top = (start.y + dy).clamp(0.0, (bottom - min_h).max(0.0));
    }
    if edge.moves_bottom() {
        bottom = (start.y + start.h + dy).clamp((top + min_h).min(1.0), 1.0);
    }

    Rect { x: left, y: top, w: (right - left).max(0.0), h: (bottom - top).max(0.0) }
}

/// Keyboard resize of a floating pane (`Alt+Shift+Arrow`): Right/Down grow,
/// Left/Up shrink, keeping the pane centered around its current center when
/// possible and clamped inside `0..1`.
pub fn resize_keyboard(rect: Rect, dir: Direction, step: f32, area: Size<f32>, min_px: (f32, f32)) -> Rect {
    let (min_w, min_h) = min_fractions(area, min_px);
    let (cx, cy) = (rect.x + rect.w * 0.5, rect.y + rect.h * 0.5);
    let (mut w, mut h) = (rect.w, rect.h);
    match dir {
        Direction::Right => w = (w + step).clamp(min_w, 1.0),
        Direction::Left => w = (w - step).clamp(min_w, 1.0),
        Direction::Down => h = (h + step).clamp(min_h, 1.0),
        Direction::Up => h = (h - step).clamp(min_h, 1.0),
    }
    let x = (cx - w * 0.5).clamp(0.0, (1.0 - w).max(0.0));
    let y = (cy - h * 0.5).clamp(0.0, (1.0 - h).max(0.0));
    Rect { x, y, w, h }
}

/// Nearest floating pane in direction `dir` from `from` (for `Alt+Arrow`
/// navigation among multiple floating panes).
pub fn neighbor(panes: &[(PaneId, Rect)], from: PaneId, dir: Direction) -> Option<PaneId> {
    let (_, src) = *panes.iter().find(|(id, _)| *id == from)?;
    let (sx, sy) = (src.x + src.w * 0.5, src.y + src.h * 0.5);
    panes
        .iter()
        .filter(|(id, _)| *id != from)
        .filter_map(|(id, r)| {
            let (cx, cy) = (r.x + r.w * 0.5, r.y + r.h * 0.5);
            let (dx, dy) = (cx - sx, cy - sy);
            let primary = match dir {
                Direction::Left => -dx,
                Direction::Right => dx,
                Direction::Up => -dy,
                Direction::Down => dy,
            };
            if primary <= 1e-4 {
                return None;
            }
            let secondary = match dir {
                Direction::Left | Direction::Right => dy.abs(),
                Direction::Up | Direction::Down => dx.abs(),
            };
            // Favor panes aligned along the chosen direction.
            Some((*id, primary + secondary * 2.0))
        })
        .min_by(|a, b| a.1.total_cmp(&b.1))
        .map(|(id, _)| id)
}

/// Round a normalized floating pane dimension to 3 decimal places and clamp
/// to the persisted settings range so `settings.json` stays tidy.
pub fn persisted_fraction(v: f32) -> f32 {
    let rounded = (v * 1000.0).round() / 1000.0;
    rounded.clamp(PaneSettings::MIN_FLOATING_SIZE, PaneSettings::MAX_FLOATING_SIZE)
}

/// Convert a normalized floating rect inside `panes_bounds` to pixel bounds.
pub fn to_pixel_bounds(rect: Rect, panes: Bounds<Pixels>) -> Bounds<Pixels> {
    let x = panes.origin.x + panes.size.width * rect.x;
    let y = panes.origin.y + panes.size.height * rect.y;
    let w = panes.size.width * rect.w;
    let h = panes.size.height * rect.h;
    Bounds::new(point(x, y), gpui::size(w, h))
}

/// Inset pixel bounds by `inset` on every side (clamping to non-negative size).
pub fn inset_bounds(bounds: Bounds<Pixels>, inset: Pixels) -> Bounds<Pixels> {
    let w = (bounds.size.width - inset * 2.0).max(px(0.));
    let h = (bounds.size.height - inset * 2.0).max(px(0.));
    Bounds::new(point(bounds.origin.x + inset, bounds.origin.y + inset), gpui::size(w, h))
}

/// Subtract `cutouts` from `bounds`, returning disjoint rectangles covering
/// `bounds \ union(cutouts)`. Used to punch clean holes in translucent panes
/// and drop shadows beneath floating panes so native OS blur shows through
/// with no double-blending or ghost text.
pub fn subtract_bounds(bounds: Bounds<Pixels>, cutouts: &[Bounds<Pixels>]) -> Vec<Bounds<Pixels>> {
    if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return Vec::new();
    }
    let mut regions = vec![bounds];
    for &cut in cutouts {
        if cut.size.width <= px(0.) || cut.size.height <= px(0.) {
            continue;
        }
        let mut next = Vec::with_capacity(regions.len());
        for r in regions {
            let ix = r.intersect(&cut);
            if ix.size.width <= px(0.) || ix.size.height <= px(0.) {
                next.push(r);
                continue;
            }
            if ix.top() > r.top() {
                next.push(Bounds::from_corners(r.origin, point(r.right(), ix.top())));
            }
            if ix.bottom() < r.bottom() {
                next.push(Bounds::from_corners(point(r.left(), ix.bottom()), r.bottom_right()));
            }
            if ix.left() > r.left() {
                next.push(Bounds::from_corners(point(r.left(), ix.top()), point(ix.left(), ix.bottom())));
            }
            if ix.right() < r.right() {
                next.push(Bounds::from_corners(point(ix.right(), ix.top()), point(r.right(), ix.bottom())));
            }
        }
        regions = next;
        if regions.is_empty() {
            break;
        }
    }
    regions
}

fn sanitize_size(v: f32, default: f32) -> f32 {
    if v.is_finite() { v.clamp(PaneSettings::MIN_FLOATING_SIZE, PaneSettings::MAX_FLOATING_SIZE) } else { default }
}

fn min_fractions(area: Size<f32>, min_px: (f32, f32)) -> (f32, f32) {
    let min_w = if area.width > 0.0 { (min_px.0.max(MIN_WIDTH_PX) / area.width).clamp(0.1, 1.0) } else { PaneSettings::MIN_FLOATING_SIZE };
    let min_h =
        if area.height > 0.0 { (min_px.1.max(MIN_HEIGHT_PX) / area.height).clamp(0.1, 1.0) } else { PaneSettings::MIN_FLOATING_SIZE };
    (min_w, min_h)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn close(a: f32, b: f32) -> bool {
        (a - b).abs() < 1e-3
    }

    #[test]
    fn centered_and_cascaded_placement() {
        let c = centered_rect(0.7, 0.6);
        assert!(close(c.x, 0.15) && close(c.y, 0.2) && close(c.w, 0.7) && close(c.h, 0.6));

        let c2 = cascaded_rect(0.7, 0.6, &[c]);
        assert!(close(c2.x, c.x + CASCADE_STEP));
        assert!(close(c2.y, c.y + CASCADE_STEP));
        assert!(c2.x + c2.w <= 1.0 + 1e-4 && c2.y + c2.h <= 1.0 + 1e-4);

        // Large pane that barely fits stays clamped inside 0..1 when cascading.
        let big = centered_rect(0.95, 0.95);
        let big2 = cascaded_rect(0.95, 0.95, &[big]);
        assert!(big2.x >= 0.0 && big2.y >= 0.0 && big2.x + big2.w <= 1.0 + 1e-4 && big2.y + big2.h <= 1.0 + 1e-4);
    }

    #[test]
    fn moving_clamps_to_window() {
        let area = gpui::size(1000.0, 600.0);
        let start = Rect { x: 0.2, y: 0.2, w: 0.5, h: 0.5 };
        let moved = move_rect(start, (100.0, -60.0), area);
        assert!(close(moved.x, 0.3) && close(moved.y, 0.1) && close(moved.w, 0.5) && close(moved.h, 0.5));

        let clamped_hi = move_rect(start, (900.0, 900.0), area);
        assert!(close(clamped_hi.x, 0.5) && close(clamped_hi.y, 0.5));

        let clamped_lo = move_rect(start, (-900.0, -900.0), area);
        assert!(close(clamped_lo.x, 0.0) && close(clamped_lo.y, 0.0));
    }

    #[test]
    fn resizing_from_all_edges_anchors_opposite_and_clamps_min() {
        let area = gpui::size(1000.0, 600.0);
        let start = Rect { x: 0.2, y: 0.2, w: 0.6, h: 0.6 };
        let min_px = (MIN_WIDTH_PX, MIN_HEIGHT_PX);

        // Drag right edge right by 100px: left stays at 0.2, width grows by 0.1.
        let r = resize_rect(start, ResizeEdge::Right, (100.0, 0.0), area, min_px);
        assert!(close(r.x, 0.2) && close(r.w, 0.7) && close(r.y, 0.2) && close(r.h, 0.6));

        // Drag top-left corner inward past minimum: opposite corner (0.8, 0.8) stays fixed.
        let r = resize_rect(start, ResizeEdge::TopLeft, (900.0, 900.0), area, min_px);
        assert!(close(r.x + r.w, 0.8));
        assert!(close(r.y + r.h, 0.8));
        assert!(close(r.w, MIN_WIDTH_PX / 1000.0));
        assert!(close(r.h, MIN_HEIGHT_PX / 600.0));

        // Drag bottom-right corner past window edge: clamped at 1.0.
        let r = resize_rect(start, ResizeEdge::BottomRight, (500.0, 500.0), area, min_px);
        assert!(close(r.x, 0.2) && close(r.y, 0.2) && close(r.w, 0.8) && close(r.h, 0.8));
    }

    #[test]
    fn keyboard_resize_grows_and_shrinks() {
        let area = gpui::size(1000.0, 600.0);
        let start = Rect { x: 0.2, y: 0.2, w: 0.6, h: 0.6 };
        let wider = resize_keyboard(start, Direction::Right, 0.1, area, (MIN_WIDTH_PX, MIN_HEIGHT_PX));
        assert!(close(wider.w, 0.7) && close(wider.x, 0.15));
        let narrower = resize_keyboard(start, Direction::Left, 0.1, area, (MIN_WIDTH_PX, MIN_HEIGHT_PX));
        assert!(close(narrower.w, 0.5) && close(narrower.x, 0.25));
    }

    #[test]
    fn neighbor_picks_closest_in_direction() {
        let panes = vec![
            (1, Rect { x: 0.05, y: 0.1, w: 0.3, h: 0.3 }),
            (2, Rect { x: 0.55, y: 0.1, w: 0.3, h: 0.3 }),
            (3, Rect { x: 0.55, y: 0.55, w: 0.3, h: 0.3 }),
        ];
        assert_eq!(neighbor(&panes, 1, Direction::Right), Some(2));
        assert_eq!(neighbor(&panes, 2, Direction::Left), Some(1));
        assert_eq!(neighbor(&panes, 2, Direction::Down), Some(3));
        assert_eq!(neighbor(&panes, 3, Direction::Up), Some(2));
        assert_eq!(neighbor(&panes, 1, Direction::Left), None);
    }

    #[test]
    fn subtract_bounds_punches_disjoint_strips() {
        let full = Bounds::new(point(px(0.), px(0.)), gpui::size(px(100.), px(100.)));
        let hole = Bounds::new(point(px(20.), px(30.)), gpui::size(px(40.), px(50.)));
        let strips = subtract_bounds(full, &[hole]);
        assert_eq!(strips.len(), 4);
        let total_area: f32 = strips.iter().map(|b| f32::from(b.size.width) * f32::from(b.size.height)).sum();
        assert!(close(total_area, 100.0 * 100.0 - 40.0 * 50.0));
        for s in &strips {
            let ix = s.intersect(&hole);
            assert!(ix.size.width <= px(0.) || ix.size.height <= px(0.));
        }

        // Completely covered returns empty.
        assert!(subtract_bounds(hole, &[full]).is_empty());
        // Disjoint cutout leaves bounds unchanged.
        let away = Bounds::new(point(px(200.), px(200.)), gpui::size(px(20.), px(20.)));
        assert_eq!(subtract_bounds(full, &[away]), vec![full]);
    }

    #[test]
    fn sanitize_repairs_bad_values() {
        let bad = Rect { x: f32::NAN, y: -5.0, w: 0.01, h: 5.0 };
        let s = sanitize_rect(bad);
        assert!(close(s.w, PaneSettings::MIN_FLOATING_SIZE));
        assert!(close(s.h, PaneSettings::MAX_FLOATING_SIZE));
        assert!(s.x >= 0.0 && s.x + s.w <= 1.0 + 1e-4);
        assert!(s.y >= 0.0 && s.y + s.h <= 1.0 + 1e-4);
    }
}
