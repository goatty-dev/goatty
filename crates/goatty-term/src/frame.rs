//! Renderer-facing plain data: a [`Frame`] is a resolved copy of the visible
//! grid, filled once per frame by [`Terminal::snapshot_into`]. No rio-vt
//! types appear here, so renderers depend only on this crate's API.

use rio_vt::ansi::CursorShape;
use rio_vt::crosswords::pos::{Column, Line, Pos};
use rio_vt::crosswords::style::StyleFlags;

use crate::graphics::{self, PlaceholderCell};
use crate::{FrameImage, Rgb, TermMode, Terminal};

impl Terminal {
    /// Copy everything a renderer needs for one frame into `frame`, reusing
    /// its allocations. Colors are resolved to RGB here so the renderer
    /// never needs rio-vt types.
    pub fn snapshot_into(&self, frame: &mut Frame) {
        self.snapshot_with_above(frame, 0);
    }

    /// Like [`Self::snapshot_into`], with up to `above` more rows of scrollback before the
    /// first visible one (for smooth scrolling, where part of the next row shows).
    ///
    /// `frame.above` is clamped to the history above the current view (`history - display_offset`,
    /// and `0` on the alternate screen). `frame.rows`, `frame.row(r)`, `cursor`, `caret`, and
    /// `images` stay in viewport coordinates; images and kitty Unicode placeholders in the extra
    /// rows are included with negative `y`.
    pub fn snapshot_with_above(&self, frame: &mut Frame, above: usize) {
        let t = self.inner.term.lock();
        let cols = t.columns();
        let rows = t.screen_lines();
        let display_offset = t.display_offset();
        let offset = display_offset as i32;
        let history = t.history_size();
        let colors = *t.colors();
        let pal = &*self.palette();
        let selection = t.selection.as_ref().and_then(|s| s.to_range(&t));
        let mut mode = TermMode::of(&t);
        if self.win32_input() {
            mode |= TermMode::WIN32_INPUT_MODE;
        }
        let above = if mode.contains(TermMode::ALT_SCREEN) { 0 } else { above.min(history.saturating_sub(display_offset)) };

        frame.cols = cols;
        frame.rows = rows;
        frame.above = above;
        frame.display_offset = display_offset;
        frame.history = history;
        frame.background = pal.resolve(rio_vt::config::colors::AnsiColor::Named(rio_vt::config::colors::NamedColor::Background), &colors);
        frame.cells.clear();
        frame.cells.reserve(cols * (above + rows));
        frame.extra_text.clear();
        let mut placeholders = Vec::new();

        for r in 0..(above + rows) {
            let line = Line(r as i32 - above as i32 - offset);
            let row = &t.grid[line];
            for c in 0..cols {
                let sq = row[Column(c)];
                let style = t.grid.style_of(&sq);
                let mut fg = pal.resolve_fg(style.fg, style.flags, &colors);
                let mut bg = pal.resolve(style.bg, &colors);
                if style.flags.contains(StyleFlags::INVERSE) {
                    std::mem::swap(&mut fg, &mut bg);
                }
                let pos = Pos::new(line, Column(c));
                let selected = selection.as_ref().is_some_and(|s| s.contains(pos));
                if selected {
                    fg = pal.selection_fg;
                    bg = pal.selection_bg;
                }
                let mut ch = sq.c();
                if graphics::is_placeholder(ch) {
                    // A kitty Unicode placeholder: a piece of an image, not text.
                    let mut marks = ['\0'; 3];
                    let mut n = 0;
                    for m in t.grid.cell_text(pos).skip(1).take(3) {
                        marks[n] = m;
                        n += 1;
                    }
                    placeholders.push(PlaceholderCell {
                        row: r,
                        col: c,
                        fg: style.fg,
                        underline: style.underline_color,
                        marks,
                        n_marks: n as u8,
                    });
                    frame.cells.push(Cell { ch: ' ', fg, bg, flags: CellFlags::empty(), extra: 0 });
                    continue;
                }
                if ch == '\0' || style.flags.contains(StyleFlags::HIDDEN) {
                    ch = ' ';
                }
                let mut extra = 0u32;
                if sq.has_grapheme() {
                    let start = frame.extra_text.len();
                    frame.extra_text.extend(t.grid.cell_text(pos).skip(1));
                    let len = frame.extra_text.len() - start;
                    extra = ((start as u32) << 8) | (len.min(255) as u32);
                }
                let mut flags = CellFlags::empty();
                if sq.is_wide() {
                    flags |= CellFlags::WIDE;
                }
                if sq.is_spacer() || sq.is_leading_spacer() {
                    flags |= CellFlags::SPACER;
                }
                let sf = style.flags;
                if sf.contains(StyleFlags::BOLD) {
                    flags |= CellFlags::BOLD;
                }
                if sf.contains(StyleFlags::ITALIC) {
                    flags |= CellFlags::ITALIC;
                }
                if sf.intersects(StyleFlags::ALL_UNDERLINES) {
                    flags |= CellFlags::UNDERLINE;
                }
                if sf.contains(StyleFlags::UNDERCURL) {
                    flags |= CellFlags::UNDERCURL;
                }
                if sf.contains(StyleFlags::STRIKEOUT) {
                    flags |= CellFlags::STRIKE;
                }
                if sf.contains(StyleFlags::DIM) {
                    flags |= CellFlags::DIM;
                }
                frame.cells.push(Cell { ch, fg, bg, flags, extra });
            }
        }

        let cur = t.cursor();
        let row = cur.pos.row.0 + offset;
        let in_view = row >= 0 && (row as usize) < rows;
        frame.caret = in_view.then_some((cur.pos.col.0, row as usize));
        frame.cursor = if matches!(cur.content, CursorShape::Hidden) {
            None
        } else {
            in_view.then(|| Cursor {
                col: cur.pos.col.0,
                row: row as usize,
                shape: match cur.content {
                    CursorShape::Underline => CursorKind::Underline,
                    CursorShape::Beam => CursorKind::Beam,
                    _ => CursorKind::Block,
                },
                wide: t.grid[cur.pos].is_wide(),
            })
        };
        frame.cursor_color = pal.cursor;
        frame.mode = mode;
        graphics::collect(&t, &mut self.inner.images.lock(), &placeholders, above, &mut frame.images);
    }
}
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CellFlags(u16);

impl CellFlags {
    pub const WIDE: Self = Self(1);
    pub const SPACER: Self = Self(1 << 1);
    pub const BOLD: Self = Self(1 << 2);
    pub const ITALIC: Self = Self(1 << 3);
    pub const UNDERLINE: Self = Self(1 << 4);
    pub const UNDERCURL: Self = Self(1 << 5);
    pub const STRIKE: Self = Self(1 << 6);
    pub const DIM: Self = Self(1 << 7);
    pub const fn empty() -> Self {
        Self(0)
    }
    pub fn contains(self, o: Self) -> bool {
        self.0 & o.0 == o.0
    }
}

impl std::ops::BitOrAssign for CellFlags {
    fn bitor_assign(&mut self, o: Self) {
        self.0 |= o.0
    }
}

/// One resolved cell. 16 bytes; a 300x100 frame is ~480 KB.
#[derive(Debug, Clone, Copy)]
pub struct Cell {
    pub ch: char,
    pub fg: Rgb,
    pub bg: Rgb,
    pub flags: CellFlags,
    /// Packed (offset << 8 | len) into `Frame::extra_text` for combining marks.
    pub extra: u32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CursorKind {
    Block,
    Underline,
    Beam,
}

#[derive(Debug, Clone, Copy)]
pub struct Cursor {
    pub col: usize,
    pub row: usize,
    pub shape: CursorKind,
    pub wide: bool,
}

pub struct Frame {
    pub cols: usize,
    pub rows: usize,
    /// Extra scrollback rows preceding the viewport in `cells` (`0..=history - display_offset`).
    pub above: usize,
    pub display_offset: usize,
    pub history: usize,
    pub cells: Vec<Cell>,
    pub extra_text: Vec<char>,
    pub cursor: Option<Cursor>,
    /// The cursor cell (col, row) while it's in view, shown or hidden:
    /// where input-method composition goes.
    pub caret: Option<(usize, usize)>,
    pub cursor_color: Rgb,
    pub background: Rgb,
    pub mode: TermMode,
    /// The images on screen, in paint order (see [`FrameImage`]).
    pub images: Vec<FrameImage>,
}

impl Frame {
    pub fn row(&self, r: usize) -> &[Cell] {
        let start = (self.above + r) * self.cols;
        &self.cells[start..start + self.cols]
    }
    /// Extra scrollback row `i` (`0..self.above`), topmost first, before
    /// viewport row 0.
    pub fn above_row(&self, i: usize) -> &[Cell] {
        assert!(i < self.above, "above_row index {i} out of bounds (above = {})", self.above);
        let start = i * self.cols;
        &self.cells[start..start + self.cols]
    }
    pub fn extra(&self, cell: &Cell) -> &[char] {
        if cell.extra == 0 {
            return &[];
        }
        let start = (cell.extra >> 8) as usize;
        let len = (cell.extra & 0xff) as usize;
        &self.extra_text[start..start + len]
    }
}

impl Default for Frame {
    fn default() -> Self {
        Self {
            cols: 0,
            rows: 0,
            above: 0,
            display_offset: 0,
            history: 0,
            cells: Vec::new(),
            extra_text: Vec::new(),
            cursor: None,
            caret: None,
            cursor_color: Rgb::default(),
            background: Rgb::default(),
            mode: TermMode::empty(),
            images: Vec::new(),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::time::{Duration, Instant};

    use super::*;
    use crate::predict::Predictor;
    use crate::{Palette, SelectKind, TermSize};

    fn term(cols: u16, rows: u16) -> Terminal {
        Terminal::new(TermSize { cols, rows, cell_width: 10, cell_height: 20 }, false, Arc::new(Palette::default())).0
    }

    fn row_text(cells: &[Cell]) -> String {
        cells.iter().map(|c| c.ch).collect::<String>().trim_end().to_string()
    }

    fn feed_lines(t: &Terminal, n: usize) {
        for i in 0..n {
            if i > 0 {
                t.feed(b"\r\n");
            }
            t.feed(format!("line {i}").as_bytes());
        }
    }

    fn b64_rgba(w: usize, h: usize, px: [u8; 4]) -> String {
        let mut out = String::new();
        crate::graphics::base64_into(&px.repeat(w * h), &mut out);
        out
    }

    fn rect(i: &FrameImage) -> (f32, f32, f32, f32) {
        let r = |v: f32| (v * 100.0).round() / 100.0;
        (r(i.x), r(i.y), r(i.width), r(i.height))
    }

    #[test]
    fn above_clamped_with_empty_history() {
        let t = term(20, 4);
        t.feed(b"hello");
        let mut f = Frame::default();
        t.snapshot_with_above(&mut f, 3);
        assert_eq!(f.above, 0);
        assert_eq!(f.rows, 4);
        assert_eq!(f.history, 0);
        assert_eq!(f.cells.len(), 20 * 4);
        assert_eq!(row_text(f.row(0)), "hello");
    }

    #[test]
    fn above_clamped_at_top_of_history() {
        let t = term(20, 4);
        // 7 lines in a 4-row terminal => history == 3 (lines 0, 1, 2).
        feed_lines(&t, 7);
        assert_eq!(t.history_size(), 3);

        // At bottom (offset 0), requesting 10 clamps to 3.
        let mut f = Frame::default();
        t.snapshot_with_above(&mut f, 10);
        assert_eq!(f.above, 3);
        assert_eq!(f.rows, 4);
        assert_eq!(row_text(f.above_row(0)), "line 0");
        assert_eq!(row_text(f.above_row(1)), "line 1");
        assert_eq!(row_text(f.above_row(2)), "line 2");
        assert_eq!(row_text(f.row(0)), "line 3");

        // Scrolled up 2 (offset 2): only 1 row left above.
        t.scroll(2);
        t.snapshot_with_above(&mut f, 5);
        assert_eq!(f.above, 1);
        assert_eq!(row_text(f.above_row(0)), "line 0");
        assert_eq!(row_text(f.row(0)), "line 1");

        // Scrolled all the way to the top (offset == history): 0 rows above.
        t.scroll(1);
        assert_eq!(t.display_offset(), 3);
        t.snapshot_with_above(&mut f, 5);
        assert_eq!(f.above, 0);
        assert_eq!(f.cells.len(), 20 * 4);
        assert_eq!(row_text(f.row(0)), "line 0");
    }

    #[test]
    fn extra_rows_and_viewport_rows_at_bottom_and_scrolled() {
        let t = term(20, 4);
        // 10 lines => history == 6 (lines 0..6), viewport == lines 6..10.
        feed_lines(&t, 10);
        assert_eq!(t.history_size(), 6);

        let mut plain = Frame::default();
        let mut extra = Frame::default();
        t.snapshot_into(&mut plain);
        t.snapshot_with_above(&mut extra, 2);

        assert_eq!(plain.above, 0);
        assert_eq!(extra.above, 2);
        assert_eq!(extra.rows, plain.rows);
        assert_eq!(row_text(extra.above_row(0)), "line 4");
        assert_eq!(row_text(extra.above_row(1)), "line 5");
        for r in 0..plain.rows {
            assert_eq!(row_text(extra.row(r)), row_text(plain.row(r)));
        }
        assert_eq!(extra.caret, plain.caret);
        assert_eq!(extra.cursor.map(|c| (c.col, c.row, c.shape, c.wide)), plain.cursor.map(|c| (c.col, c.row, c.shape, c.wide)));

        // Scrolled up by 3: viewport shows lines 3..7, extra 2 above are lines 1, 2.
        t.scroll(3);
        t.snapshot_into(&mut plain);
        t.snapshot_with_above(&mut extra, 2);

        assert_eq!(extra.above, 2);
        assert_eq!(row_text(extra.above_row(0)), "line 1");
        assert_eq!(row_text(extra.above_row(1)), "line 2");
        for r in 0..plain.rows {
            assert_eq!(row_text(extra.row(r)), row_text(plain.row(r)));
        }
        assert_eq!(extra.caret, plain.caret);
        assert_eq!(extra.cursor.map(|c| (c.col, c.row)), plain.cursor.map(|c| (c.col, c.row)));
    }

    #[test]
    fn alternate_screen_gives_zero_above() {
        let t = term(20, 4);
        feed_lines(&t, 10);
        assert!(t.history_size() > 0);
        t.feed(b"\x1b[?1049h\x1b[Halt screen");

        let mut f = Frame::default();
        t.snapshot_with_above(&mut f, 3);
        assert_eq!(f.above, 0);
        assert_eq!(f.rows, 4);
        assert_eq!(f.cells.len(), 20 * 4);
        assert_eq!(row_text(f.row(0)), "alt screen");
    }

    #[test]
    fn selection_colors_apply_to_extra_rows() {
        let pal = Arc::new(Palette::default());
        let t = Terminal::new(TermSize::new(20, 4), false, pal.clone()).0;
        feed_lines(&t, 8);
        // Scroll up 1 so "line 3" is at viewport row 0, select it, then scroll back down.
        t.scroll(1);
        t.selection_start(0, 0, SelectKind::Line, false);
        t.scroll_to_bottom();

        let mut f = Frame::default();
        t.snapshot_with_above(&mut f, 1);
        assert_eq!(f.above, 1);
        assert_eq!(row_text(f.above_row(0)), "line 3");
        assert_eq!(f.above_row(0)[0].fg, pal.selection_fg);
        assert_eq!(f.above_row(0)[0].bg, pal.selection_bg);
        assert_ne!(f.row(0)[0].bg, pal.selection_bg);
    }

    #[test]
    fn images_in_extra_rows_have_negative_y_and_partial_matches_plain() {
        let t = term(20, 4);
        // Place a 1-row direct image on line 0, then push it 1 row above the viewport.
        t.feed(format!("\x1b_Ga=T,f=32,s=10,v=20,i=1;{}\x1b\\", b64_rgba(10, 20, [1, 2, 3, 255])).as_bytes());
        // Place a 2-row image on line 3 (row 3), then scroll 1 line so it spans rows -1..1 (Wait: push 4 newlines total).
        t.feed(b"\r\n\r\n\r\n\r\n");
        let mut plain = Frame::default();
        let mut extra = Frame::default();
        t.snapshot_into(&mut plain);
        t.snapshot_with_above(&mut extra, 1);
        assert!(plain.images.is_empty(), "1-row image scrolled just above viewport");
        assert_eq!(extra.images.len(), 1);
        assert_eq!(rect(&extra.images[0]), (0.0, -1.0, 1.0, 1.0));

        // Partly visible image: 3-row image with 1 row above viewport and 2 inside.
        let t2 = term(20, 4);
        t2.feed(format!("\x1b[2;1H\x1b_Ga=T,f=32,s=10,v=60,i=2;{}\x1b\\", b64_rgba(10, 60, [4, 5, 6, 255])).as_bytes());
        t2.feed(b"\r\n\r\n");
        t2.snapshot_into(&mut plain);
        t2.snapshot_with_above(&mut extra, 1);
        assert_eq!(plain.images.len(), 1);
        assert_eq!(extra.images.len(), 1);
        assert_eq!(rect(&extra.images[0]), rect(&plain.images[0]));
        assert_eq!(extra.images[0].source, plain.images[0].source);

        // Kitty Unicode placeholder in the extra row above the viewport.
        let t3 = term(20, 4);
        t3.feed(format!("\x1b_Ga=T,U=1,q=2,f=32,s=10,v=20,i=42,c=1,r=1;{}\x1b\\", b64_rgba(10, 20, [7, 8, 9, 255])).as_bytes());
        t3.feed("\x1b[38;5;42m\u{10EEEE}\u{0305}\u{0305}\x1b[39m".as_bytes());
        t3.feed(b"\r\n\r\n\r\n\r\n");
        t3.snapshot_into(&mut plain);
        t3.snapshot_with_above(&mut extra, 1);
        assert!(plain.images.is_empty());
        assert_eq!(extra.images.len(), 1);
        assert_eq!(rect(&extra.images[0]), (0.0, -1.0, 1.0, 1.0));
    }

    #[test]
    fn predictor_overlay_skips_above_rows() {
        let t = term(20, 4);
        feed_lines(&t, 6);
        t.feed(b"\r\n\x1b]133;A\x07$ \x1b]7337;zle=1\x07");
        let mut p = Predictor::new();
        p.input(&t, b"ls", Instant::now(), Duration::from_secs(1));

        let mut f = Frame::default();
        t.snapshot_with_above(&mut f, 2);
        p.overlay(&mut f);
        assert_eq!(f.above, 2);
        assert_eq!(row_text(f.above_row(0)), "line 1");
        assert_eq!(row_text(f.above_row(1)), "line 2");
        assert_eq!(row_text(f.row(3)), "$ ls");
        assert_eq!(f.cursor.map(|c| (c.row, c.col)), Some((3, 4)));
    }
}
