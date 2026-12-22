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
//! painting to [`subtract_bounds_snapped`] around the floating pane's interior so
//! native window blur shines cleanly through the floating pane with no ghost
//! text or double-blending.

use std::cell::Cell as StdCell;
use std::rc::Rc;

use goatty_config::PaneSettings;
use gpui::{
    AnyElement, App, AvailableSpace, Bounds, ContentMask, CursorStyle, Element, ElementId, GlobalElementId, InspectorElementId, LayoutId,
    Pixels, Size, Style, Window, point, px, relative,
};

use super::layout::{Direction, PaneId, Rect};

/// Slim header bar height at the top of a floating pane (px).
pub const HEADER_HEIGHT: f32 = 28.0;
/// Outer corner radius of a floating pane card (px), at the default roundness.
pub const CORNER_RADIUS: f32 = 10.0;

/// [`CORNER_RADIUS`] at the current roundness.
pub fn corner_radius() -> f32 {
    crate::ui::style::radius::of(CORNER_RADIUS)
}
/// Outer border thickness of a floating pane card (px).
pub const BORDER_WIDTH: f32 = 1.0;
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

/// The tiled pane just past floating pane `from`'s edge on the `dir` side
/// (probed at the middle of that edge), for `Alt+Arrow` from a floating pane
/// with no floating neighbour that way. `None` when that edge touches the
/// window's edge.
pub fn tiled_beside(from: Rect, dir: Direction, leaves: &[(PaneId, Rect)]) -> Option<PaneId> {
    const PROBE: f32 = 0.002;
    let (cx, cy) = (from.x + from.w * 0.5, from.y + from.h * 0.5);
    let (px, py) = match dir {
        Direction::Left => (from.x - PROBE, cy),
        Direction::Right => (from.x + from.w + PROBE, cy),
        Direction::Up => (cx, from.y - PROBE),
        Direction::Down => (cx, from.y + from.h + PROBE),
    };
    if !(0.0..1.0).contains(&px) || !(0.0..1.0).contains(&py) {
        return None;
    }
    leaves.iter().find(|(_, r)| px >= r.x && px < r.x + r.w && py >= r.y && py < r.y + r.h).map(|(id, _)| *id)
}

/// Round a normalized floating pane dimension to 3 decimal places and clamp
/// to the persisted settings range so `settings.json` stays tidy.
pub fn persisted_fraction(v: f32) -> f32 {
    let rounded = (v * 1000.0).round() / 1000.0;
    rounded.clamp(PaneSettings::MIN_FLOATING_SIZE, PaneSettings::MAX_FLOATING_SIZE)
}

/// Convert a normalized floating rect inside `#panes` of `area` size to
/// integer-snapped local pixel bounds (origin relative to `#panes`).
pub fn to_local_pixel_rect(rect: Rect, area: Size<Pixels>) -> Bounds<Pixels> {
    let w_total = f32::from(area.width);
    let h_total = f32::from(area.height);
    let x0 = (w_total * rect.x).round();
    let y0 = (h_total * rect.y).round();
    let x1 = (w_total * (rect.x + rect.w)).round();
    let y1 = (h_total * (rect.y + rect.h)).round();
    Bounds::new(point(px(x0), px(y0)), gpui::size(px((x1 - x0).max(0.0)), px((y1 - y0).max(0.0))))
}

/// Convert a normalized floating rect inside `panes_bounds` to window pixel
/// bounds, matching [`to_local_pixel_rect`] exactly.
pub fn to_pixel_bounds(rect: Rect, panes: Bounds<Pixels>) -> Bounds<Pixels> {
    let local = to_local_pixel_rect(rect, panes.size);
    Bounds::new(point(panes.origin.x + local.origin.x, panes.origin.y + local.origin.y), local.size)
}

/// The normalized rect of window pixel `bounds` inside `panes`: the
/// inverse of [`to_pixel_bounds`].
pub fn to_rect(bounds: Bounds<Pixels>, panes: Bounds<Pixels>) -> Rect {
    let (w, h) = (f32::from(panes.size.width), f32::from(panes.size.height));
    if w <= 0.0 || h <= 0.0 {
        return Rect::FULL;
    }
    Rect {
        x: f32::from(bounds.origin.x - panes.origin.x) / w,
        y: f32::from(bounds.origin.y - panes.origin.y) / h,
        w: f32::from(bounds.size.width) / w,
        h: f32::from(bounds.size.height) / h,
    }
}

/// Approximate the interior of a rounded rectangle (`card`, `border` width,
/// outer corner `radius`) with three overlapping axis-aligned rectangles that
/// reach all the way to the inner edge of the 1 px border along all four
/// straight edges while staying strictly inside the rounded corners.
pub fn rounded_interior_rects(card: Bounds<Pixels>, border: f32, radius: f32) -> [Bounds<Pixels>; 3] {
    let b = px(border);
    let r = px(radius.max(border));
    let diag = px((radius * (1.0 - std::f32::consts::FRAC_1_SQRT_2)).ceil().max(border));
    let inset_xy = |ix: Pixels, iy: Pixels| {
        let w = (card.size.width - ix * 2.0).max(px(0.));
        let h = (card.size.height - iy * 2.0).max(px(0.));
        Bounds::new(point(card.origin.x + ix, card.origin.y + iy), gpui::size(w, h))
    };
    [inset_xy(b, r), inset_xy(r, b), inset_xy(diag, diag)]
}

/// Collect the rounded interior cutout rectangles for every floating pane in
/// `rects` mapped against `panes`.
pub fn rounded_cutout_holes(rects: &[Rect], panes: Bounds<Pixels>) -> Vec<Bounds<Pixels>> {
    if panes.size.width <= px(0.) || panes.size.height <= px(0.) {
        return Vec::new();
    }
    let mut holes = Vec::with_capacity(rects.len() * 3);
    for r in rects {
        let card = to_pixel_bounds(*r, panes);
        holes.extend(rounded_interior_rects(card, BORDER_WIDTH, corner_radius()));
    }
    holes
}

/// Fixed-height full-width container that clips its built child element around
/// translucent floating panes stacked above it (cutting out both pixels and
/// hitboxes per disjoint device-pixel strip).
pub struct CutoutBox {
    height: Pixels,
    panes_bounds: Rc<StdCell<Bounds<Pixels>>>,
    cutouts: Vec<Rect>,
    build: Box<dyn FnMut(usize) -> AnyElement>,
}

pub fn cutout_box(
    height: Pixels,
    panes_bounds: Rc<StdCell<Bounds<Pixels>>>,
    cutouts: Vec<Rect>,
    build: impl FnMut(usize) -> AnyElement + 'static,
) -> CutoutBox {
    CutoutBox { height, panes_bounds, cutouts, build: Box::new(build) }
}

impl Element for CutoutBox {
    type RequestLayoutState = ();
    type PrepaintState = Vec<(Bounds<Pixels>, AnyElement)>;

    fn id(&self) -> Option<ElementId> {
        None
    }

    fn source_location(&self) -> Option<&'static core::panic::Location<'static>> {
        None
    }

    fn request_layout(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        window: &mut Window,
        cx: &mut App,
    ) -> (LayoutId, ()) {
        let mut style = Style { flex_shrink: 0.0, ..Default::default() };
        style.size.width = relative(1.0).into();
        style.size.height = self.height.into();
        (window.request_layout(style, [], cx), ())
    }

    fn prepaint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        bounds: Bounds<Pixels>,
        _: &mut (),
        window: &mut Window,
        cx: &mut App,
    ) -> Self::PrepaintState {
        let panes = self.panes_bounds.get();
        let holes = rounded_cutout_holes(&self.cutouts, panes);
        let strips = subtract_bounds_snapped(bounds, &holes, window.scale_factor());
        let avail = gpui::size(AvailableSpace::Definite(bounds.size.width), AvailableSpace::Definite(bounds.size.height));
        let mut painted = Vec::with_capacity(strips.len());
        for (ix, strip) in strips.into_iter().enumerate() {
            let mut el = (self.build)(ix);
            window.with_content_mask(Some(ContentMask { bounds: strip }), |window| {
                el.prepaint_as_root(bounds.origin, avail, window, cx);
            });
            painted.push((strip, el));
        }
        painted
    }

    fn paint(
        &mut self,
        _id: Option<&GlobalElementId>,
        _inspector_id: Option<&InspectorElementId>,
        _bounds: Bounds<Pixels>,
        _: &mut (),
        prepaint_state: &mut Self::PrepaintState,
        window: &mut Window,
        cx: &mut App,
    ) {
        for (strip, mut el) in prepaint_state.drain(..) {
            window.with_content_mask(Some(ContentMask { bounds: strip }), |window| {
                el.paint(window, cx);
            });
        }
    }
}

/// Subtract `cutouts` from `bounds` in integer device pixels (at display
/// `scale`) and return logical bounds nudged inward by 0.25 device pixels so
/// GPUI's outward-rounding `cover_bounds` (`floor` on min, `ceil` on max)
/// recovers the exact disjoint, seam-free device-pixel partition at every
/// display scale (including fractional scales like 1.25x and 1.5x).
pub fn subtract_bounds_snapped(bounds: Bounds<Pixels>, cutouts: &[Bounds<Pixels>], scale: f32) -> Vec<Bounds<Pixels>> {
    if bounds.size.width <= px(0.) || bounds.size.height <= px(0.) {
        return Vec::new();
    }
    let scale = if scale.is_finite() && scale > 0.0 { scale } else { 1.0 };
    #[derive(Clone, Copy, PartialEq, Eq)]
    struct IRect {
        l: i32,
        t: i32,
        r: i32,
        b: i32,
    }
    let to_outer = |b: Bounds<Pixels>| IRect {
        l: (f32::from(b.left()) * scale).floor() as i32,
        t: (f32::from(b.top()) * scale).floor() as i32,
        r: (f32::from(b.right()) * scale).ceil() as i32,
        b: (f32::from(b.bottom()) * scale).ceil() as i32,
    };
    let to_hole = |b: Bounds<Pixels>| IRect {
        l: (f32::from(b.left()) * scale).round() as i32,
        t: (f32::from(b.top()) * scale).round() as i32,
        r: (f32::from(b.right()) * scale).round() as i32,
        b: (f32::from(b.bottom()) * scale).round() as i32,
    };
    let outer = to_outer(bounds);
    if outer.r <= outer.l || outer.b <= outer.t {
        return Vec::new();
    }
    let mut regions = vec![outer];
    for &cut in cutouts {
        if cut.size.width <= px(0.) || cut.size.height <= px(0.) {
            continue;
        }
        let c = to_hole(cut);
        if c.r <= c.l || c.b <= c.t {
            continue;
        }
        let mut next = Vec::with_capacity(regions.len());
        for r in regions {
            let il = r.l.max(c.l);
            let it = r.t.max(c.t);
            let ir = r.r.min(c.r);
            let ib = r.b.min(c.b);
            if ir <= il || ib <= it {
                next.push(r);
                continue;
            }
            if it > r.t {
                next.push(IRect { l: r.l, t: r.t, r: r.r, b: it });
            }
            if ib < r.b {
                next.push(IRect { l: r.l, t: ib, r: r.r, b: r.b });
            }
            if il > r.l {
                next.push(IRect { l: r.l, t: it, r: il, b: ib });
            }
            if ir < r.r {
                next.push(IRect { l: ir, t: it, r: r.r, b: ib });
            }
        }
        regions = next;
        if regions.is_empty() {
            break;
        }
    }
    regions
        .into_iter()
        .filter(|r| r.r > r.l && r.b > r.t)
        .map(|r| {
            // Nudge inward by 0.25 device px so GPUI's floor/ceil cover_bounds
            // maps [l, r) × [t, b) back to the exact same integer pixels with
            // zero 1 px overlap or gap along shared strip boundaries.
            let l = (r.l as f32 + 0.25) / scale;
            let t = (r.t as f32 + 0.25) / scale;
            let right = (r.r as f32 - 0.25) / scale;
            let bottom = (r.b as f32 - 0.25) / scale;
            Bounds::from_corners(point(px(l), px(t)), point(px(right), px(bottom)))
        })
        .collect()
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
    fn tiled_beside_finds_the_split_pane_past_an_edge() {
        let leaves = vec![(10, Rect { x: 0.0, y: 0.0, w: 0.5, h: 1.0 }), (11, Rect { x: 0.5, y: 0.0, w: 0.5, h: 1.0 })];
        let float = Rect { x: 0.2, y: 0.2, w: 0.5, h: 0.5 };
        assert_eq!(tiled_beside(float, Direction::Left, &leaves), Some(10));
        assert_eq!(tiled_beside(float, Direction::Right, &leaves), Some(11));
        // Up probes above the middle of the top edge (x = 0.45).
        assert_eq!(tiled_beside(float, Direction::Up, &leaves), Some(10));
        // A pane flush against the window edge has nothing beyond it.
        assert_eq!(tiled_beside(Rect { x: 0.0, y: 0.2, w: 0.5, h: 0.5 }, Direction::Left, &leaves), None);
        // A maximized pane still reaches the split behind its thin margin.
        assert_eq!(tiled_beside(MAXIMIZED_RECT, Direction::Right, &leaves), Some(11));
    }

    #[test]
    fn subtract_bounds_snapped_partitions_device_pixels_without_seams() {
        let full = Bounds::new(point(px(0.), px(0.)), gpui::size(px(100.), px(100.)));
        let hole = Bounds::new(point(px(20.3), px(30.7)), gpui::size(px(40.2), px(50.1)));
        // Verify across integer and fractional display scales that GPUI's
        // outward-rounding cover_bounds (`floor` on min, `ceil` on max) yields
        // zero overlap and zero gap between strips.
        for scale in [1.0_f32, 1.25, 1.5, 1.75, 2.0] {
            let strips = subtract_bounds_snapped(full, &[hole], scale);
            assert_eq!(strips.len(), 4);
            let snapped: Vec<(i32, i32, i32, i32)> = strips
                .iter()
                .map(|s| {
                    (
                        (f32::from(s.left()) * scale).floor() as i32,
                        (f32::from(s.top()) * scale).floor() as i32,
                        (f32::from(s.right()) * scale).ceil() as i32,
                        (f32::from(s.bottom()) * scale).ceil() as i32,
                    )
                })
                .collect();
            for i in 0..snapped.len() {
                for j in (i + 1)..snapped.len() {
                    let a = snapped[i];
                    let b = snapped[j];
                    let overlap_w = (a.2.min(b.2) - a.0.max(b.0)).max(0);
                    let overlap_h = (a.3.min(b.3) - a.1.max(b.1)).max(0);
                    assert_eq!(overlap_w * overlap_h, 0, "strips overlapped at scale {scale}: {a:?} vs {b:?}");
                }
            }
            let hl = (f32::from(hole.left()) * scale).round() as i32;
            let ht = (f32::from(hole.top()) * scale).round() as i32;
            let hr = (f32::from(hole.right()) * scale).round() as i32;
            let hb = (f32::from(hole.bottom()) * scale).round() as i32;
            let total_px: i32 = snapped.iter().map(|s| (s.2 - s.0) * (s.3 - s.1)).sum();
            let expected = (100.0 * scale).ceil() as i32 * (100.0 * scale).ceil() as i32 - (hr - hl) * (hb - ht);
            assert_eq!(total_px, expected, "total area mismatch at scale {scale}");
        }

        // Completely covered returns empty.
        assert!(subtract_bounds_snapped(hole, &[full], 1.0).is_empty());
        // Disjoint cutout leaves one strip covering `full`.
        let away = Bounds::new(point(px(200.), px(200.)), gpui::size(px(20.), px(20.)));
        assert_eq!(subtract_bounds_snapped(full, &[away], 1.0).len(), 1);
    }

    #[test]
    fn rounded_interior_reaches_straight_borders_and_stays_inside_corners() {
        let card = Bounds::new(point(px(10.), px(20.)), gpui::size(px(200.), px(120.)));
        let rects = rounded_interior_rects(card, BORDER_WIDTH, CORNER_RADIUS);
        // Straight left/right reach 1px inside border.
        assert_eq!(rects[0].left(), px(11.));
        assert_eq!(rects[0].right(), px(209.));
        // Straight top/bottom reach 1px inside border.
        assert_eq!(rects[1].top(), px(21.));
        assert_eq!(rects[1].bottom(), px(139.));
        // Every corner of every interior rect lies strictly inside the rounded card.
        let r = CORNER_RADIUS;
        let cx_l = 10.0 + r;
        let cx_r = 210.0 - r;
        let cy_t = 20.0 + r;
        let cy_b = 140.0 - r;
        for b in rects {
            for (x, y) in [
                (f32::from(b.left()), f32::from(b.top())),
                (f32::from(b.right()), f32::from(b.top())),
                (f32::from(b.left()), f32::from(b.bottom())),
                (f32::from(b.right()), f32::from(b.bottom())),
            ] {
                let dx = if x < cx_l {
                    cx_l - x
                } else if x > cx_r {
                    x - cx_r
                } else {
                    0.0
                };
                let dy = if y < cy_t {
                    cy_t - y
                } else if y > cy_b {
                    y - cy_b
                } else {
                    0.0
                };
                assert!(dx * dx + dy * dy <= r * r + 1e-3, "corner ({x}, {y}) poked outside rounded card");
            }
        }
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
