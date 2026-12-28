//! Box drawing, blocks and Powerline separators as numbers, for a UI to keep
//! as paths. The geometry is goatty's.
//!
//! ```text
//! [rectangles, × (left, top, right, bottom, alpha),
//!  paths, × (stroke width or -1 to fill, commands,
//!            × (0 move, x, y | 1 line, x, y | 2 curve, x1, y1, x2, y2, x, y | 3 close))]
//! ```

use goatty_term::box_drawing::{self, CellRect, PathCmd, Strokes};

/// Empty for a character that is drawn as text.
pub fn encode(ch: char, width: f32, height: f32, font_size: f32) -> Vec<f32> {
    let (mut rects, mut paths) = (Vec::new(), Vec::new());
    let cell = CellRect { x0: 0, y0: 0, x1: width.round() as i32, y1: height.round() as i32 };
    if !box_drawing::shapes(ch, cell, &Strokes::new(width, height, font_size), &mut rects, &mut paths) {
        return vec![];
    }
    let mut out = vec![rects.len() as f32];
    for r in &rects {
        out.extend([r.rect.x0, r.rect.y0, r.rect.x1, r.rect.y1].map(|v| v as f32));
        out.push(r.alpha);
    }
    out.push(paths.len() as f32);
    for p in &paths {
        out.extend([p.stroke.unwrap_or(-1.0), p.cmds.len() as f32]);
        for c in &p.cmds {
            match *c {
                PathCmd::MoveTo { x, y } => out.extend([0.0, x, y]),
                PathCmd::LineTo { x, y } => out.extend([1.0, x, y]),
                PathCmd::CubicTo { c1, c2, x, y } => out.extend([2.0, c1.0, c1.1, c2.0, c2.1, x, y]),
                PathCmd::Close => out.push(3.0),
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_goes_from_edge_to_edge() {
        let s = encode('─', 10.0, 20.0, 16.0);
        assert!(s[0] >= 1.0, "{s:?}");
        assert_eq!((s[1], s[3]), (0.0, 10.0));
        assert!(encode('a', 10.0, 20.0, 16.0).is_empty());
        assert!(!encode('╭', 10.0, 20.0, 16.0).is_empty());
    }
}
