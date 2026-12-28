//! Draws the core's display lists with escape sequences: a second, simple
//! reader of the format besides the phone's.

use std::collections::HashMap;
use std::fmt::Write as _;

use goatty_mobile_core::render::{self, header as h};

/// The rows of the last frame, as the phone's view keeps them.
#[derive(Default)]
pub struct Painter {
    rows: HashMap<u64, Row>,
}

#[derive(Clone, Default)]
struct Row {
    /// Per column: text (empty beside a wide character), color, background,
    /// style.
    cells: Vec<(String, u32, Option<u32>, i32)>,
}

pub struct Picture {
    /// The viewport's rows as text.
    pub text: Vec<String>,
    /// The same with colors, cursor included.
    pub ansi: String,
    pub flags: i32,
    /// Rows this frame brought along.
    pub fresh: usize,
}

fn words(bytes: &[u8]) -> Vec<i32> {
    bytes.as_chunks::<4>().0.iter().map(|b| i32::from_ne_bytes(*b)).collect()
}

impl Painter {
    pub fn paint(&mut self, bytes: &[u8]) -> Picture {
        let w = words(bytes);
        assert_eq!(w[h::MAGIC], render::MAGIC, "not a frame");
        let units: Vec<u16> = bytes[w[h::TEXT] as usize..].as_chunks::<2>().0.iter().map(|b| u16::from_ne_bytes(*b)).collect();
        let (cols, above) = (w[h::COLS] as usize, w[h::ABOVE] as usize);
        let mut rows = HashMap::new();
        let mut order = Vec::new();
        let mut fresh = 0;
        for i in 0..w[h::TABLE_ROWS] as usize {
            let at = w[h::TABLE] as usize + i * 3;
            let hash = u64::from(w[at] as u32) | u64::from(w[at + 1] as u32) << 32;
            let row = if w[at + 2] == 0 {
                self.rows.get(&hash).cloned().expect("the last frame had this row")
            } else {
                fresh += 1;
                Row::read(&w, &units, w[at + 2] as usize, cols)
            };
            rows.insert(hash, row);
            order.push(hash);
        }
        self.rows = rows;
        let (mut text, mut ansi) = (Vec::new(), String::from("\x1b[?25l"));
        for (r, hash) in order[above..].iter().enumerate() {
            let row = &self.rows[hash];
            text.push(row.cells.iter().map(|c| c.0.as_str()).collect::<String>().trim_end().to_string());
            let _ = write!(ansi, "\x1b[{};1H", r + 1);
            row.ansi(&mut ansi);
        }
        if w[h::CURSOR_COL] >= 0 {
            let _ = write!(ansi, "\x1b[{};{}H\x1b[?25h", w[h::CURSOR_ROW] + 1, w[h::CURSOR_COL] + 1);
        }
        Picture { text, ansi, flags: w[h::FLAGS], fresh }
    }
}

impl Row {
    fn read(w: &[i32], units: &[u16], at: usize, cols: usize) -> Self {
        let mut cells = vec![(" ".to_string(), 0xffff_ffff, None, 0); cols];
        let (backgrounds, runs, shapes) = (w[at] as usize, w[at + 1] as usize, w[at + 2] as usize);
        let mut p = at + 3;
        for _ in 0..backgrounds {
            for cell in &mut cells[w[p] as usize..w[p + 1] as usize] {
                cell.2 = Some(w[p + 2] as u32);
            }
            p += 3;
        }
        for _ in 0..runs {
            let (col, n, color, style) = (w[p] as usize, w[p + 1] as usize, w[p + 2] as u32, w[p + 3]);
            let text = String::from_utf16_lossy(&units[w[p + 4] as usize..(w[p + 4] + w[p + 5]) as usize]);
            if style & render::STYLE_ASCII != 0 {
                for (cell, c) in cells[col..col + n].iter_mut().zip(text.chars()) {
                    *cell = (c.to_string(), color, cell.2, style);
                }
            } else {
                for cell in &mut cells[col..col + n] {
                    *cell = (String::new(), color, cell.2, style);
                }
                cells[col].0 = text;
            }
            p += 6;
        }
        for _ in 0..shapes {
            let cell = &mut cells[w[p] as usize];
            *cell = (char::from_u32(w[p + 1] as u32).unwrap_or(' ').to_string(), w[p + 2] as u32, cell.2, 0);
            p += 3;
        }
        Self { cells }
    }

    fn ansi(&self, out: &mut String) {
        let mut last = None;
        for (text, fg, bg, style) in &self.cells {
            let look = (*fg, *bg, *style & !render::STYLE_ASCII);
            if last != Some(look) {
                last = Some(look);
                let rgb = |c: u32| format!("{};{};{}", c >> 16 & 255, c >> 8 & 255, c & 255);
                let _ = write!(out, "\x1b[0;38;2;{}m", rgb(*fg));
                if let Some(bg) = bg {
                    let _ = write!(out, "\x1b[48;2;{}m", rgb(*bg));
                }
                for (bit, code) in [(1, 1), (2, 3), (4, 4), (8, 4), (16, 9)] {
                    if style & bit != 0 {
                        let _ = write!(out, "\x1b[{code}m");
                    }
                }
            }
            out.push_str(text);
        }
        out.push_str("\x1b[0m\x1b[K");
    }
}
