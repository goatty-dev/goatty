//! GPUI adapter for [`goatty_term::box_drawing`].
//!
//! Geometry for box-drawing, block, Braille, Powerline, and legacy computing
//! characters lives in [`goatty_term::box_drawing`] in device pixels so every
//! frontend draws identical shapes. This module maps cells onto a snapped
//! device-pixel grid, coalesces horizontally adjacent same-color quads across
//! cells, scales paths and quads to logical [`Pixels`], and attaches cell clip
//! bounds to stroked paths.

use std::cell::RefCell;

pub use goatty_term::box_drawing::{CellRect, Strokes, is_custom};
use goatty_term::box_drawing::{PathCmd, ShapePath, ShapeRect, shapes};
use gpui::{Bounds, Hsla, Path, PathBuilder, PathStyle, Pixels, Point, StrokeOptions, point, px};

/// Convert an integer device-pixel rectangle to logical [`Bounds<Pixels>`].
#[inline]
pub fn to_bounds(rect: CellRect, scale: f32) -> Bounds<Pixels> {
    Bounds::from_corners(
        point(px(rect.x0 as f32 / scale), px(rect.y0 as f32 / scale)),
        point(px(rect.x1 as f32 / scale), px(rect.y1 as f32 / scale)),
    )
}

/// Grid geometry in device pixels so adjacent cells share exact pixel edges.
#[derive(Clone, Copy, Debug)]
pub struct CellGrid {
    origin_x_dp: f32,
    origin_y_dp: f32,
    cell_w_dp: f32,
    cell_h_dp: f32,
    pub scale: f32,
    pub strokes: Strokes,
}

impl CellGrid {
    pub fn new(origin: Point<Pixels>, cell_w: Pixels, line_height: Pixels, font_size: Pixels, scale: f32) -> Self {
        let scale = scale.max(0.01);
        let cell_w_dp = f32::from(cell_w) * scale;
        let cell_h_dp = f32::from(line_height) * scale;
        let strokes = Strokes::new(cell_w_dp, cell_h_dp, f32::from(font_size) * scale);
        Self { origin_x_dp: f32::from(origin.x) * scale, origin_y_dp: f32::from(origin.y) * scale, cell_w_dp, cell_h_dp, scale, strokes }
    }

    #[inline]
    pub fn col_x(&self, col: usize) -> i32 {
        (self.origin_x_dp + self.cell_w_dp * col as f32).round() as i32
    }

    #[inline]
    pub fn row_y(&self, row: usize) -> i32 {
        (self.origin_y_dp + self.cell_h_dp * row as f32).round() as i32
    }

    #[inline]
    pub fn cell(&self, col: usize, row: usize) -> CellRect {
        CellRect { x0: self.col_x(col), y0: self.row_y(row), x1: self.col_x(col + 1), y1: self.row_y(row + 1) }
    }

    #[inline]
    pub fn span_bounds(&self, col_start: usize, col_end: usize, row: usize) -> Bounds<Pixels> {
        to_bounds(CellRect { x0: self.col_x(col_start), y0: self.row_y(row), x1: self.col_x(col_end), y1: self.row_y(row + 1) }, self.scale)
    }
}

/// An integer device-pixel quad accumulated during prepaint.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DpRect {
    pub x0: i32,
    pub y0: i32,
    pub x1: i32,
    pub y1: i32,
    pub color: Hsla,
}

impl DpRect {
    pub fn to_bounds(self, scale: f32) -> Bounds<Pixels> {
        to_bounds(CellRect { x0: self.x0, y0: self.y0, x1: self.x1, y1: self.y1 }, scale)
    }
}

/// Push a rectangle, coalescing horizontally adjacent rectangles of identical
/// vertical span and color into one quad (so `████`, `────`, `░░░░`, etc.
/// draw in a single quad per run).
fn push_rect(out: &mut Vec<DpRect>, x0: i32, y0: i32, x1: i32, y1: i32, color: Hsla) {
    if x1 <= x0 || y1 <= y0 {
        return;
    }
    if let Some(last) = out.last_mut()
        && last.color == color
        && last.y0 == y0
        && last.y1 == y1
        && last.x1 == x0
    {
        last.x1 = x1;
        return;
    }
    out.push(DpRect { x0, y0, x1, y1, color });
}

/// A vector path paired with its color and optional snapped cell clip bounds
/// (used to clip stroked glyphs so half-stroke overhangs never bleed into
/// neighboring rows or columns).
pub struct PathDraw {
    pub path: Path,
    pub color: Hsla,
    pub clip: Option<Bounds<Pixels>>,
}

#[derive(Default)]
struct Scratch {
    rects: Vec<ShapeRect>,
    paths: Vec<ShapePath>,
}

thread_local! {
    static SCRATCH: RefCell<Scratch> = RefCell::new(Scratch::default());
}

#[inline]
fn dp_point(x: f32, y: f32, scale: f32) -> Point<Pixels> {
    point(px(x / scale), px(y / scale))
}

fn build_path(shape: &ShapePath, scale: f32) -> Option<Path> {
    let mut b = match shape.stroke {
        Some(width_dp) => PathBuilder::default().with_style(PathStyle::Stroke(StrokeOptions {
            line_width: width_dp / scale,
            miter_limit: 1.5,
            ..Default::default()
        })),
        None => PathBuilder::fill(),
    };
    for &cmd in &shape.cmds {
        match cmd {
            PathCmd::MoveTo { x, y } => b.move_to(dp_point(x, y, scale)),
            PathCmd::LineTo { x, y } => b.line_to(dp_point(x, y, scale)),
            PathCmd::CubicTo { c1, c2, x, y } => {
                b.cubic_bezier_to(dp_point(x, y, scale), dp_point(c1.0, c1.1, scale), dp_point(c2.0, c2.1, scale));
            }
            PathCmd::Close => b.close(),
        }
    }
    b.build().ok()
}

/// Emit quads and/or vector paths for `ch` inside `cell`. Returns `true` if
/// `ch` was handled (including empty Braille `U+2800` which draws nothing).
pub fn draw(ch: char, cell: CellRect, grid: &CellGrid, color: Hsla, rects: &mut Vec<DpRect>, paths: &mut Vec<PathDraw>) -> bool {
    if !is_custom(ch) {
        return false;
    }
    SCRATCH.with(|scratch| {
        let mut s = scratch.borrow_mut();
        s.rects.clear();
        s.paths.clear();
        let Scratch { rects: shape_rects, paths: shape_paths } = &mut *s;
        if !shapes(ch, cell, &grid.strokes, shape_rects, shape_paths) {
            return false;
        }
        for r in shape_rects.iter() {
            let c = if r.alpha < 1.0 { color.opacity(r.alpha) } else { color };
            push_rect(rects, r.rect.x0, r.rect.y0, r.rect.x1, r.rect.y1, c);
        }
        for shape in shape_paths.iter() {
            if let Some(path) = build_path(shape, grid.scale) {
                let clip = shape.stroke.is_some().then(|| to_bounds(cell, grid.scale));
                paths.push(PathDraw { path, color, clip });
            }
        }
        true
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn test_grid(cell_w: f32, line_height: f32, font_size: f32, scale: f32) -> CellGrid {
        CellGrid::new(point(px(6.0), px(6.0)), px(cell_w), px(line_height), px(font_size), scale)
    }

    #[test]
    fn adjacent_cells_share_exact_device_pixel_edges() {
        for (cw, lh, scale) in [(8.4, 18.0, 1.0), (28.8, 60.0, 1.0), (8.4, 18.0, 1.25), (8.4, 18.0, 1.5), (8.4, 18.0, 2.0)] {
            let g = test_grid(cw, lh, 14.0, scale);
            for col in 0..40 {
                let a = g.cell(col, 3);
                let b = g.cell(col + 1, 3);
                assert_eq!(a.x1, b.x0, "horizontal seam between col {col} and {}", col + 1);
            }
            for row in 0..20 {
                let a = g.cell(5, row);
                let b = g.cell(5, row + 1);
                assert_eq!(a.y1, b.y0, "vertical seam between row {row} and {}", row + 1);
            }
        }
    }

    #[test]
    fn adjacent_full_blocks_coalesce_with_zero_gaps() {
        let g = test_grid(8.4, 18.0, 14.0, 1.0);
        let c = gpui::white();
        let mut rects = Vec::new();
        let mut paths = Vec::new();
        for col in 0..16 {
            assert!(draw('█', g.cell(col, 0), &g, c, &mut rects, &mut paths));
        }
        assert!(paths.is_empty());
        assert_eq!(rects.len(), 1, "16 adjacent full blocks merge into one quad");
        assert_eq!(rects[0].x0, g.col_x(0));
        assert_eq!(rects[0].x1, g.col_x(16));
        assert_eq!(rects[0].y0, g.row_y(0));
        assert_eq!(rects[0].y1, g.row_y(1));
    }

    #[test]
    fn stroked_paths_carry_cell_clip_bounds() {
        let g = test_grid(8.4, 18.0, 14.0, 1.0);
        let cell = g.cell(2, 1);
        let c = gpui::white();
        for ch in ['╭', '╱', '\u{E0B1}', '\u{E0B5}', '\u{E0B9}'] {
            let (mut rects, mut paths) = (Vec::new(), Vec::new());
            assert!(draw(ch, cell, &g, c, &mut rects, &mut paths));
            assert_eq!(paths.len(), 1);
            assert_eq!(paths[0].clip, Some(to_bounds(cell, g.scale)), "stroked U+{:04X} must be clipped to cell", ch as u32);
        }
        // Filled Powerline shapes stay strictly inside the cell and need no clip.
        for ch in ['\u{E0B0}', '\u{E0B4}', '\u{E0B8}'] {
            let (mut rects, mut paths) = (Vec::new(), Vec::new());
            assert!(draw(ch, cell, &g, c, &mut rects, &mut paths));
            assert_eq!(paths.len(), 1);
            assert_eq!(paths[0].clip, None);
        }
    }

    #[test]
    fn to_bounds_scales_device_pixels() {
        let cell = CellRect { x0: 10, y0: 20, x1: 30, y1: 60 };
        let b = to_bounds(cell, 2.0);
        assert_eq!(b.origin, point(px(5.0), px(10.0)));
        assert_eq!(b.size.width, px(10.0));
        assert_eq!(b.size.height, px(20.0));
        let dp = DpRect { x0: 10, y0: 20, x1: 30, y1: 60, color: gpui::white() };
        assert_eq!(dp.to_bounds(2.0), b);
    }
}
