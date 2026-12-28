//! A terminal frame as a flat list of things to draw.
//!
//! The UI pulls a frame into a buffer it owns, once per display refresh and
//! only after [`crate::Platform::pane_dirty`]. Rows are identified by a hash
//! of what they show: the UI keeps each row's drawing (a `RenderNode` on
//! Android) under that hash, and a row's contents are only sent when the
//! previous frame didn't have it. Scrolling by a line therefore costs one row.
//!
//! The buffer holds native-endian 32-bit words, then a pool of UTF-16 text:
//!
//! ```text
//! header        HEADER words, see `header`
//! row table     rows × [hash low, hash high, contents (word index, 0: as before)]
//! row contents  [backgrounds, runs, shapes], then
//!               backgrounds × [first column, end column, color]
//!               runs        × [column, columns, color, style, text, text length]
//!               shapes      × [column, character, color]
//! images        images × [id low, id high, x, y, width, height (f32, in cells),
//!                         u0, v0, u1, v1 (f32), layer, pixels wide, pixels high]
//! text          UTF-16; `text` above counts code units from its start
//! ```
//!
//! Colors are `0xAARRGGBB`. Rows start `above` rows over the viewport, so a
//! view between two rows (smooth scrolling) has something to show at its top.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use goatty_term::{Cell, CellFlags, CursorKind, Frame, Image, ImageLayer, Rgb, box_drawing};

/// `GMF1`.
pub const MAGIC: i32 = 0x474d_4631;
/// Bumped with every change of the layout; the UI checks it at the start.
pub const LAYOUT_VERSION: i32 = 1;
/// Words in the header.
pub const HEADER: usize = 48;
/// Rows sent above the viewport.
pub const ROWS_ABOVE: usize = 2;

/// Word positions in the header.
pub mod header {
    pub const MAGIC: usize = 0;
    pub const BYTES: usize = 1;
    pub const SEQ: usize = 2;
    pub const FLAGS: usize = 3;
    pub const COLS: usize = 4;
    pub const ROWS: usize = 5;
    pub const ABOVE: usize = 6;
    pub const DISPLAY_OFFSET: usize = 7;
    pub const HISTORY: usize = 8;
    pub const CURSOR_COL: usize = 9;
    pub const CURSOR_ROW: usize = 10;
    pub const CURSOR_SHAPE: usize = 11;
    pub const CURSOR_COLOR: usize = 12;
    pub const CURSOR_CELLS: usize = 13;
    pub const CURSOR_TEXT: usize = 14;
    pub const CURSOR_TEXT_LEN: usize = 15;
    pub const CURSOR_TEXT_STYLE: usize = 16;
    pub const CURSOR_TEXT_COLOR: usize = 17;
    pub const BACKGROUND: usize = 18;
    pub const CARET_COL: usize = 19;
    pub const CARET_ROW: usize = 20;
    pub const MODE: usize = 21;
    pub const SELECTION: usize = 22;
    pub const STATE_SEQ: usize = 26;
    pub const TABLE: usize = 27;
    pub const TABLE_ROWS: usize = 28;
    pub const IMAGES: usize = 29;
    pub const IMAGE_COUNT: usize = 30;
    pub const TEXT: usize = 31;
    pub const TEXT_LEN: usize = 32;
    pub const PREDICTION_MS: usize = 33;
    pub const UNFETCHED: usize = 34;
}

pub const FLAG_FULL: i32 = 1;
pub const FLAG_WATCHING: i32 = 1 << 1;
pub const FLAG_SELECTION: i32 = 1 << 2;
/// Output arrived below since the view was scrolled up.
pub const FLAG_NEW_OUTPUT: i32 = 1 << 3;
pub const FLAG_CONNECTED: i32 = 1 << 4;

pub const STYLE_BOLD: i32 = 1;
pub const STYLE_ITALIC: i32 = 2;
pub const STYLE_UNDERLINE: i32 = 4;
pub const STYLE_UNDERCURL: i32 = 8;
pub const STYLE_STRIKE: i32 = 16;
/// Only printable ASCII: one glyph per cell, so it can be drawn in one go.
pub const STYLE_ASCII: i32 = 32;

/// What a frame needs besides the terminal's own snapshot.
#[derive(Debug, Clone, Copy, Default)]
pub struct Extras {
    pub flags: i32,
    pub state_seq: i32,
    /// `(start column, start row, end column, end row)`, rows in the viewport.
    pub selection: Option<(i32, i32, i32, i32)>,
    pub prediction_ms: Option<i32>,
    pub unfetched: usize,
}

/// Turns frames into display lists and remembers what the UI has.
#[derive(Default)]
pub struct Encoder {
    words: Vec<i32>,
    text: Vec<u16>,
    seq: i32,
    /// Hashes of the rows in the last frame that was handed out.
    sent: HashSet<u64>,
    seen: HashMap<u64, u32>,
    /// The images of the last frame, for [`Encoder::image`].
    images: Vec<Arc<Image>>,
}

fn argb(c: Rgb) -> i32 {
    (0xff00_0000 | c.to_u32()) as i32
}

/// A quick 64-bit mix (the finisher of wyhash): rows are hashed for every
/// frame, and a collision only shows until the row changes.
fn mix(a: u64, b: u64) -> u64 {
    let r = u128::from(a ^ 0xa076_1d64_78bd_642f).wrapping_mul(u128::from(b ^ 0xe703_7ed1_a0b4_28db));
    (r as u64) ^ ((r >> 64) as u64)
}

fn row_hash(frame: &Frame, row: &[Cell]) -> u64 {
    let mut h = mix(row.len() as u64, u64::from(frame.background.to_u32()));
    for cell in row {
        let look = (u64::from(cell.fg.to_u32()) << 32) | u64::from(cell.bg.to_u32());
        h = mix(
            h ^ look,
            (u64::from(cell.ch as u32) << 16) | u64::from(style_of(cell.flags) as u32) | u64::from(width_bits(cell.flags)) << 8,
        );
        for &c in frame.extra(cell) {
            h = mix(h, u64::from(c as u32) | 1 << 40);
        }
    }
    h
}

fn width_bits(flags: CellFlags) -> u32 {
    u32::from(flags.contains(CellFlags::WIDE)) | u32::from(flags.contains(CellFlags::SPACER)) << 1
}

fn style_of(flags: CellFlags) -> i32 {
    let mut s = 0;
    for (flag, bit) in [
        (CellFlags::BOLD, STYLE_BOLD),
        (CellFlags::ITALIC, STYLE_ITALIC),
        (CellFlags::STRIKE, STYLE_STRIKE),
        (CellFlags::UNDERLINE, STYLE_UNDERLINE),
    ] {
        if flags.contains(flag) {
            s |= bit;
        }
    }
    if flags.contains(CellFlags::UNDERCURL) {
        s = (s & !STYLE_UNDERLINE) | STYLE_UNDERCURL;
    }
    s
}

const DECORATED: i32 = STYLE_UNDERLINE | STYLE_UNDERCURL | STYLE_STRIKE;

impl Encoder {
    /// The UI lost its rows (a new view, another font): send all of them.
    pub fn forget(&mut self) {
        self.sent.clear();
    }

    /// Pixels of an image in the last frame.
    pub fn image(&self, id: u64) -> Option<Arc<Image>> {
        self.images.iter().find(|i| i.id == id).cloned()
    }

    /// Write `frame` to `out`. `Err`: the bytes it needs; nothing was handed
    /// out then, so the same frame can be asked for again.
    pub fn encode(&mut self, frame: &Frame, extras: &Extras, out: &mut [u8]) -> Result<usize, usize> {
        self.words.clear();
        self.words.resize(HEADER, 0);
        self.text.clear();
        self.seen.clear();
        let full = self.sent.is_empty();
        let rows = frame.above + frame.rows;
        let table = HEADER;
        self.words.resize(table + rows * 3, 0);
        let mut hashes = HashSet::with_capacity(rows);
        for i in 0..rows {
            let row = if i < frame.above { frame.above_row(i) } else { frame.row(i - frame.above) };
            let content = row_hash(frame, row);
            // Equal rows (blank ones, mostly) are told apart by their count:
            // a row's drawing is used at one place per frame.
            let n = self.seen.entry(content).or_insert(0);
            let hash = mix(content, u64::from(*n) + 1);
            *n += 1;
            let at = table + i * 3;
            self.words[at] = hash as u32 as i32;
            self.words[at + 1] = (hash >> 32) as u32 as i32;
            if !self.sent.contains(&hash) {
                self.words[at + 2] = self.words.len() as i32;
                self.row(frame, row);
            }
            hashes.insert(hash);
        }
        let images = self.words.len();
        for p in &frame.images {
            let layer = match p.layer {
                ImageLayer::BelowBackground => 0,
                ImageLayer::BelowText => 1,
                ImageLayer::AboveText => 2,
            };
            self.words.extend([p.image.id as u32 as i32, (p.image.id >> 32) as u32 as i32]);
            self.words.extend([p.x, p.y, p.width, p.height].map(|v| v.to_bits() as i32));
            self.words.extend(p.source.map(|v| v.to_bits() as i32));
            self.words.extend([layer, p.image.width as i32, p.image.height as i32]);
        }
        self.header(frame, extras, full, table, rows, images);

        let text_at = self.words.len() * 4;
        let bytes = text_at + self.text.len() * 2;
        if out.len() < bytes {
            return Err(bytes);
        }
        self.seq = self.seq.wrapping_add(1);
        self.words[header::SEQ] = self.seq;
        self.words[header::BYTES] = bytes as i32;
        for (dst, w) in out.as_chunks_mut::<4>().0.iter_mut().zip(&self.words) {
            *dst = w.to_ne_bytes();
        }
        for (dst, u) in out[text_at..].as_chunks_mut::<2>().0.iter_mut().zip(&self.text) {
            *dst = u.to_ne_bytes();
        }
        self.sent = hashes;
        self.images.clear();
        self.images.extend(frame.images.iter().map(|p| p.image.clone()));
        Ok(bytes)
    }

    fn header(&mut self, frame: &Frame, extras: &Extras, full: bool, table: usize, rows: usize, images: usize) {
        use header as h;
        let mut cursor = [-1, 0, 0, 0, 1, 0, 0, 0, 0];
        if let Some(c) = &frame.cursor {
            let cell = frame.row(c.row).get(c.col).copied();
            let text = self.text.len();
            let mut style = 0;
            if let Some(cell) = cell
                && cell.ch != ' '
            {
                push_char(&mut self.text, cell.ch);
                frame.extra(&cell).iter().for_each(|&ch| push_char(&mut self.text, ch));
                style = style_of(cell.flags);
            }
            let shape = match c.shape {
                CursorKind::Block => 0,
                CursorKind::Underline => 1,
                CursorKind::Beam => 2,
            };
            let under = cell.map_or(frame.background, |c| c.bg);
            cursor = [
                c.col as i32,
                c.row as i32,
                shape,
                argb(frame.cursor_color),
                if c.wide { 2 } else { 1 },
                text as i32,
                (self.text.len() - text) as i32,
                style,
                argb(under),
            ];
        }
        let (caret_col, caret_row) = frame.caret.map_or((-1, -1), |(c, r)| (c as i32, r as i32));
        let sel = extras.selection.unwrap_or((-1, -1, -1, -1));
        let w = &mut self.words;
        w[h::MAGIC] = MAGIC;
        w[h::FLAGS] = extras.flags | if full { FLAG_FULL } else { 0 } | if extras.selection.is_some() { FLAG_SELECTION } else { 0 };
        w[h::COLS] = frame.cols as i32;
        w[h::ROWS] = frame.rows as i32;
        w[h::ABOVE] = frame.above as i32;
        w[h::DISPLAY_OFFSET] = frame.display_offset as i32;
        w[h::HISTORY] = frame.history as i32;
        w[h::CURSOR_COL..=h::CURSOR_TEXT_COLOR].copy_from_slice(&cursor);
        w[h::BACKGROUND] = argb(frame.background);
        w[h::CARET_COL] = caret_col;
        w[h::CARET_ROW] = caret_row;
        w[h::MODE] = frame.mode.bits() as i32;
        w[h::SELECTION..h::SELECTION + 4].copy_from_slice(&[sel.0, sel.1, sel.2, sel.3]);
        w[h::STATE_SEQ] = extras.state_seq;
        w[h::TABLE] = table as i32;
        w[h::TABLE_ROWS] = rows as i32;
        w[h::IMAGES] = images as i32;
        w[h::IMAGE_COUNT] = frame.images.len() as i32;
        w[h::TEXT] = w.len() as i32 * 4;
        w[h::TEXT_LEN] = self.text.len() as i32;
        w[h::PREDICTION_MS] = extras.prediction_ms.unwrap_or(-1);
        w[h::UNFETCHED] = extras.unfetched as i32;
    }

    fn row(&mut self, frame: &Frame, row: &[Cell]) {
        let start = self.words.len();
        self.words.extend([0, 0, 0]);

        // Backgrounds, unless it's the page's own.
        let mut c = 0;
        while c < row.len() {
            let bg = row[c].bg;
            let end = c + row[c..].iter().take_while(|x| x.bg == bg).count();
            if bg != frame.background {
                self.words.extend([c as i32, end as i32, argb(bg)]);
                self.words[start] += 1;
            }
            c = end;
        }

        let mut c = 0;
        while c < row.len() {
            let cell = &row[c];
            let style = style_of(cell.flags);
            let plain = |x: &Cell| (' '..='~').contains(&x.ch) && x.extra == 0 && width_bits(x.flags) == 0;
            if plain(cell) {
                if cell.ch == ' ' && style & DECORATED == 0 {
                    c += 1;
                    continue;
                }
                let same = |x: &Cell| plain(x) && x.fg == cell.fg && style_of(x.flags) == style;
                let mut end = c + row[c..].iter().take_while(|x| same(x)).count();
                if style & DECORATED == 0 {
                    // Spaces at the end draw nothing; long gaps split a run,
                    // so a status line's halves don't share one.
                    end = c + run_length(&row[c..end]);
                }
                let text = self.text.len();
                self.text.extend(row[c..end].iter().map(|x| x.ch as u16));
                let cells = (end - c) as i32;
                self.words.extend([c as i32, cells, argb(cell.fg), style | STYLE_ASCII, text as i32, cells]);
                self.words[start + 1] += 1;
                c = end;
                continue;
            }
            if cell.flags.contains(CellFlags::SPACER) {
                c += 1;
                continue;
            }
            let cells = if cell.flags.contains(CellFlags::WIDE) { 2 } else { 1 };
            if cell.extra == 0 && box_drawing::is_custom(cell.ch) {
                c += 1;
                continue;
            }
            let text = self.text.len();
            push_char(&mut self.text, cell.ch);
            frame.extra(cell).iter().for_each(|&ch| push_char(&mut self.text, ch));
            let len = (self.text.len() - text) as i32;
            self.words.extend([c as i32, cells, argb(cell.fg), style, text as i32, len]);
            self.words[start + 1] += 1;
            c += cells as usize;
        }

        // Lines and blocks drawn as geometry, so they join without gaps.
        for (c, cell) in row.iter().enumerate() {
            if cell.extra == 0 && !cell.ch.is_ascii() && box_drawing::is_custom(cell.ch) {
                self.words.extend([c as i32, cell.ch as i32, argb(cell.fg)]);
                self.words[start + 2] += 1;
            }
        }
    }
}

/// Cells of `cells` (which starts with text) until a gap of four spaces, or
/// the last character.
fn run_length(cells: &[Cell]) -> usize {
    let mut end = 0;
    for (i, c) in cells.iter().enumerate() {
        if c.ch != ' ' {
            if i >= end + 4 && end > 0 {
                break;
            }
            end = i + 1;
        }
    }
    end
}

fn push_char(out: &mut Vec<u16>, c: char) {
    out.extend_from_slice(c.encode_utf16(&mut [0; 2]));
}

#[cfg(test)]
mod tests {
    use goatty_term::{Palette, TermSize, Terminal};

    use super::*;

    struct View {
        words: Vec<i32>,
        text: Vec<u16>,
    }

    impl View {
        fn of(buf: &[u8]) -> Self {
            let words: Vec<i32> = buf.as_chunks::<4>().0.iter().map(|b| i32::from_ne_bytes(*b)).collect();
            assert_eq!(words[header::MAGIC], MAGIC);
            assert_eq!(words[header::BYTES] as usize, buf.len());
            let text = buf[words[header::TEXT] as usize..].as_chunks::<2>().0.iter().map(|b| u16::from_ne_bytes(*b)).collect();
            Self { words, text }
        }

        fn at(&self, i: usize) -> i32 {
            self.words[i]
        }

        fn contents(&self, row: usize) -> usize {
            self.words[self.at(header::TABLE) as usize + (row + self.at(header::ABOVE) as usize) * 3 + 2] as usize
        }

        fn new_rows(&self) -> usize {
            (0..self.at(header::TABLE_ROWS) as usize).filter(|r| self.at(self.at(header::TABLE) as usize + r * 3 + 2) != 0).count()
        }

        /// `(column, columns, text, style)` of each run.
        fn runs(&self, row: usize) -> Vec<(i32, i32, String, i32)> {
            let at = self.contents(row);
            let first = at + 3 + self.at(at) as usize * 3;
            (0..self.at(at + 1) as usize)
                .map(|i| {
                    let r = &self.words[first + i * 6..][..6];
                    (r[0], r[1], String::from_utf16_lossy(&self.text[r[4] as usize..][..r[5] as usize]), r[3])
                })
                .collect()
        }

        fn backgrounds(&self, row: usize) -> Vec<(i32, i32, u32)> {
            let at = self.contents(row);
            (0..self.at(at) as usize).map(|i| &self.words[at + 3 + i * 3..][..3]).map(|b| (b[0], b[1], b[2] as u32)).collect()
        }

        fn shapes(&self, row: usize) -> Vec<(i32, char)> {
            let at = self.contents(row);
            let first = at + 3 + self.at(at) as usize * 3 + self.at(at + 1) as usize * 6;
            (0..self.at(at + 2) as usize)
                .map(|i| &self.words[first + i * 3..][..3])
                .map(|s| (s[0], char::from_u32(s[1] as u32).unwrap()))
                .collect()
        }
    }

    struct Rig {
        term: Terminal,
        encoder: Encoder,
        frame: Frame,
    }

    impl Rig {
        fn new(cols: u16, rows: u16) -> Self {
            let (term, _) = Terminal::new(TermSize::new(cols, rows), false, Arc::new(Palette::default()));
            Self { term, encoder: Encoder::default(), frame: Frame::default() }
        }

        fn pull(&mut self) -> View {
            self.term.snapshot_with_above(&mut self.frame, ROWS_ABOVE);
            let mut buf = vec![0; 1 << 20];
            let n = self.encoder.encode(&self.frame, &Extras::default(), &mut buf).unwrap();
            View::of(&buf[..n])
        }
    }

    #[test]
    fn groups_ascii_and_keeps_other_clusters_apart() {
        let mut rig = Rig::new(40, 3);
        rig.term.feed("ab c\x1b[1md\x1b[0m 漢é\x1b[4m  \x1b[0m x".as_bytes());
        let v = rig.pull();
        let runs = v.runs(0);
        let of = |i: usize| (runs[i].0, runs[i].1, runs[i].2.as_str(), runs[i].3);
        assert_eq!(of(0), (0, 4, "ab c", STYLE_ASCII));
        assert_eq!(of(1), (4, 1, "d", STYLE_ASCII | STYLE_BOLD));
        assert_eq!(of(2), (6, 2, "漢", 0));
        assert_eq!(of(3), (8, 1, "é", 0));
        assert_eq!(of(4), (9, 2, "  ", STYLE_ASCII | STYLE_UNDERLINE), "underlined spaces are drawn");
        assert_eq!(of(5), (12, 1, "x", STYLE_ASCII));
        assert!(v.runs(1).is_empty());
    }

    #[test]
    fn long_gaps_split_runs() {
        let mut rig = Rig::new(40, 2);
        rig.term.feed(b"left   mid     right");
        let runs = rig.pull().runs(0);
        assert_eq!(runs.iter().map(|r| (r.0, r.2.as_str())).collect::<Vec<_>>(), [(0, "left   mid"), (15, "right")]);
    }

    #[test]
    fn backgrounds_and_shapes() {
        let mut rig = Rig::new(20, 2);
        rig.term.feed("a\x1b[48;2;1;2;3mbc\x1b[0m─█".as_bytes());
        let v = rig.pull();
        assert_eq!(v.backgrounds(0), [(1, 3, 0xff01_0203)]);
        assert_eq!(v.shapes(0), [(3, '─'), (4, '█')]);
        assert_eq!(v.runs(0).len(), 1, "drawn as shapes, not as text");
    }

    #[test]
    fn unchanged_rows_are_not_sent_again() {
        let mut rig = Rig::new(20, 5);
        rig.term.feed(b"one\r\ntwo\r\nthree\r\nfour\r\nfive");
        let v = rig.pull();
        assert_eq!(v.at(header::FLAGS) & FLAG_FULL, FLAG_FULL);
        assert_eq!(v.new_rows(), v.at(header::TABLE_ROWS) as usize);
        let v = rig.pull();
        assert_eq!((v.new_rows(), v.at(header::FLAGS) & FLAG_FULL), (0, 0));
        rig.term.feed(b"\r\nsix");
        assert_eq!(rig.pull().new_rows(), 1, "scrolling costs one row");
        rig.encoder.forget();
        let v = rig.pull();
        assert_eq!(v.new_rows(), v.at(header::TABLE_ROWS) as usize);
    }

    #[test]
    fn a_small_buffer_loses_nothing() {
        let mut rig = Rig::new(20, 5);
        rig.term.feed(b"hello");
        rig.term.snapshot_with_above(&mut rig.frame, ROWS_ABOVE);
        let need = rig.encoder.encode(&rig.frame, &Extras::default(), &mut [0; 64]).unwrap_err();
        let mut buf = vec![0; need];
        assert_eq!(rig.encoder.encode(&rig.frame, &Extras::default(), &mut buf), Ok(need));
        assert_eq!(View::of(&buf).runs(0)[0].2, "hello");
    }

    #[test]
    fn the_cursor_comes_with_its_cell() {
        let mut rig = Rig::new(20, 3);
        rig.term.feed("x漢\x1b[2D".as_bytes());
        let v = rig.pull();
        assert_eq!((v.at(header::CURSOR_COL), v.at(header::CURSOR_ROW), v.at(header::CURSOR_CELLS)), (1, 0, 2));
        let (at, len) = (v.at(header::CURSOR_TEXT) as usize, v.at(header::CURSOR_TEXT_LEN) as usize);
        assert_eq!(String::from_utf16_lossy(&v.text[at..at + len]), "漢");
        rig.term.feed(b"\x1b[?25l");
        assert_eq!(rig.pull().at(header::CURSOR_COL), -1);
    }

    #[test]
    fn rows_above_the_viewport_come_along() {
        let mut rig = Rig::new(20, 3);
        rig.term.feed(b"1\r\n2\r\n3\r\n4\r\n5");
        let v = rig.pull();
        assert_eq!(v.at(header::ABOVE), 2);
        let table = v.at(header::TABLE) as usize;
        assert_ne!(v.at(table + 2), 0);
        assert_eq!(v.runs(0)[0].2, "3", "row 0 is still the viewport's first");
        rig.term.scroll(1);
        assert_eq!(rig.pull().at(header::ABOVE), 1, "only what the history has");
    }
}
