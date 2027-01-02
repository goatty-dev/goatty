//! Semantic screen-state diffing (`ScreenPatch`) for low-bandwidth links (#v21).
//!
//! Instead of shipping raw PTY escape sequences (which re-render entire TUI
//! screens 20–60 times/sec over 3G), the daemon lazily attaches a
//! [`StateTracker`] ONLY to sessions that have `StateSync` subscribers (zero
//! cost on local/direct/Raw sessions).
//!
//! Key invariants (incorporating the adversarial review findings):
//! * Uses `rio-vt`'s `Row::dirty` bit to skip untouched rows in O(1), and
//!   hashes **resolved** cell contents + `grid.style_of(&sq)` + hyperlink +
//!   `WRAPLINE` + `semantic_prompt` (never raw `style_id`/`extras_id`, whose
//!   freed side-table slots are reused).
//! * Emits cumulative patches keyed by `(epoch, base_generation, generation)`
//!   so multiple frames coalesce automatically at the link's RTT without
//!   stop-and-wait stalls, and stateless `AttachResume(epoch, generation)`
//!   uses the exact same `build_patch` path with zero server-side resume cache.
//! * Sets `WRAPLINE` and `semantic_prompt` directly on the receiver's grid
//!   rows (avoiding `OSC 133;A` replay side effects, stale prompt marks, or
//!   accidental bottom-row wraps).

use std::collections::VecDeque;
use std::collections::hash_map::DefaultHasher;
use std::fmt::Write as _;
use std::hash::{Hash, Hasher};
use std::sync::atomic::Ordering;

use rio_vt::ansi::CursorShape;
use rio_vt::crosswords::grid::row::SemanticPrompt;
use rio_vt::crosswords::pos::{Column, Line, Pos};
use rio_vt::crosswords::style::Style;

use crate::history::TopLineCause;
use crate::snapshot::{ShellInfo, write_cleared, write_kitty_flags, write_modes, write_row, write_shell_state};
use crate::terminal::{Term, with_primary};
use crate::{TermMode, TermSize, Terminal};

/// Max recent scroll records retained for cumulative `scroll_up` calculation.
const MAX_SCROLL_HISTORY: usize = 64;

/// OSC 133 semantic prompt mark on a viewport row (mirrors wire `SemanticPromptKind`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum RowMark {
    #[default]
    None,
    Prompt,
    Input,
    Output,
}

impl RowMark {
    fn from_rio(sp: SemanticPrompt) -> Self {
        match sp {
            SemanticPrompt::None => Self::None,
            SemanticPrompt::Prompt => Self::Prompt,
            SemanticPrompt::PromptContinuation => Self::Input,
        }
    }

    fn to_rio(self) -> SemanticPrompt {
        match self {
            Self::None | Self::Output => SemanticPrompt::None,
            Self::Prompt => SemanticPrompt::Prompt,
            Self::Input => SemanticPrompt::PromptContinuation,
        }
    }
}

/// Authoritative cursor state carried in [`ScreenPatch`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct CursorPatch {
    pub row: u16,
    pub col: u16,
    pub visible: bool,
    /// 0=Block, 1=Underline, 2=Beam, 3=HollowBlock, 4=Hidden,
    /// [`SHAPE_DEFAULT`]: no program chose one, the client's own applies.
    pub shape: u8,
    pub blinking: bool,
}

/// A client from before this existed shows a block for it, as it did.
const SHAPE_DEFAULT: u8 = 5;

fn shape_to_u8(shape: CursorShape) -> u8 {
    match shape {
        CursorShape::Block => 0,
        CursorShape::Underline => 1,
        CursorShape::Beam => 2,
        CursorShape::Hidden => 4,
    }
}

fn u8_to_shape(v: u8) -> CursorShape {
    match v {
        1 => CursorShape::Underline,
        2 => CursorShape::Beam,
        4 => CursorShape::Hidden,
        _ => CursorShape::Block,
    }
}

/// One changed viewport row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowPatch {
    pub row: u16,
    pub wrap: bool,
    pub mark: RowMark,
    pub vt: Vec<u8>,
}

/// Cumulative semantic screen patch from `base_generation` to `generation`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ScreenPatch {
    pub epoch: u64,
    pub base_generation: u64,
    pub generation: u64,
    pub cols: u16,
    pub rows: u16,
    pub alt_screen: bool,
    pub top_line: u64,
    pub scroll_up: u16,
    pub dirty_rows: Vec<RowPatch>,
    pub cursor: CursorPatch,
    pub mode_bits: u32,
    pub kitty_flags: u8,
    pub primary_kitty_flags: u8,
    pub title: Option<String>,
    pub extra_vt: Vec<u8>,
}

/// Per-session state tracker, allocated lazily ONLY when `StateSync`
/// subscribers exist on the session.
pub struct StateTracker {
    epoch: u64,
    generation: u64,
    cols: u16,
    rows: u16,
    alt_screen: bool,
    top_line: u64,
    /// Resolved row hashes (`0` means uninitialized / force rehash).
    row_hashes: Vec<u64>,
    /// Generation at which each viewport row last changed.
    row_gen: Vec<u64>,
    /// Cached canonical `RowPatch` for each viewport row.
    row_patches: Vec<RowPatch>,
    cursor: CursorPatch,
    cursor_gen: u64,
    mode_bits: u32,
    kitty_flags: u8,
    primary_kitty_flags: u8,
    mode_gen: u64,
    title: String,
    title_gen: u64,
    last_shell: Option<ShellInfo>,
    last_status_vt: String,
    last_cleared: u64,
    extra_vt: Vec<u8>,
    extra_gen: u64,
    /// `(generation, scroll_up_lines, max_scrolled_row_gen)` for verified
    /// cumulative scroll calculation. A client at `client_gen` may only apply
    /// incremental `scroll_up` when every scrolled-off row had
    /// `row_gen <= client_gen` (meaning the client already has that exact row).
    scroll_history: VecDeque<(u64, u16, u64)>,
    /// Generation before which `scroll_history` has been evicted.
    oldest_scroll_gen: u64,
    /// Most recent generation where scrollback jumped discontinuously (lines
    /// were written and scrolled off between two samples). Any client behind
    /// this generation must receive a full viewport patch (`scroll_up = 0`) so
    /// stale viewport rows are never pushed into client scrollback.
    last_gap_gen: u64,
}

impl Default for StateTracker {
    fn default() -> Self {
        Self::new()
    }
}

impl StateTracker {
    /// Create a fresh tracker with a unique non-zero starting epoch so a
    /// daemon restart never collides with a client's pre-restart epoch.
    pub fn new() -> Self {
        let seed = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(1)
            .wrapping_mul(0x9e37_79b9_7f4a_7c15)
            | 1;
        Self {
            epoch: seed,
            generation: 0,
            cols: 0,
            rows: 0,
            alt_screen: false,
            top_line: 0,
            row_hashes: Vec::new(),
            row_gen: Vec::new(),
            row_patches: Vec::new(),
            cursor: CursorPatch::default(),
            cursor_gen: 0,
            mode_bits: 0,
            kitty_flags: 0,
            primary_kitty_flags: 0,
            mode_gen: 0,
            title: String::new(),
            title_gen: 0,
            last_shell: None,
            last_status_vt: String::new(),
            last_cleared: 0,
            extra_vt: Vec::new(),
            extra_gen: 0,
            scroll_history: VecDeque::new(),
            oldest_scroll_gen: 0,
            last_gap_gen: 0,
        }
    }

    pub fn epoch(&self) -> u64 {
        self.epoch
    }

    pub fn generation(&self) -> u64 {
        self.generation
    }

    /// Sample `term`'s authoritative grid, updating cached dirty rows and
    /// advancing `(epoch, generation)` if anything visible changed.
    /// Returns `true` when state changed (or on initial sample).
    pub fn sample(&mut self, term: &Terminal) -> bool {
        let shell_info = term.shell_info();
        let status_vt = term.status_vt_snapshot();
        let primary_kitty = term.primary_kitty();
        let win32_input = term.win32_input();

        term.with_term(|t| {
            // These change with the terminal locked, along with the rows.
            let cleared = term.cleared_at();
            let chosen = term.inner.cursor_chosen.load(Ordering::Relaxed);
            let cols = t.columns() as u16;
            let rows = t.screen_lines() as u16;
            let mut mode = TermMode::of(t);
            if win32_input {
                mode |= TermMode::WIN32_INPUT_MODE;
            }
            let alt_screen = mode.contains(TermMode::ALT_SCREEN);
            let top_line = with_primary(t, |pt| pt.grid.lines_evicted() + pt.history_size() as u64);
            let cursor = CursorPatch {
                row: t.grid.cursor.pos.row.0.max(0) as u16,
                col: t.grid.cursor.pos.col.0 as u16,
                visible: mode.contains(TermMode::SHOW_CURSOR),
                shape: if chosen { shape_to_u8(t.cursor_shape) } else { SHAPE_DEFAULT },
                blinking: t.blinking_cursor,
            };
            let mode_bits = mode.bits();
            let kitty_flags = mode.kitty_flags();

            let reset_epoch = self.generation == 0
                || cols != self.cols
                || rows != self.rows
                || alt_screen != self.alt_screen
                || (!alt_screen && top_line < self.top_line);

            if reset_epoch {
                self.epoch = self.epoch.wrapping_add(1).max(1);
                self.generation = 1;
                self.cols = cols;
                self.rows = rows;
                self.alt_screen = alt_screen;
                self.top_line = top_line;
                self.scroll_history.clear();
                self.oldest_scroll_gen = 1;
                self.last_gap_gen = 0;
                self.row_hashes.clear();
                self.row_gen.clear();
                self.row_patches.clear();
                self.row_hashes.reserve(rows as usize);
                self.row_gen.reserve(rows as usize);
                self.row_patches.reserve(rows as usize);

                for r in 0..rows as usize {
                    let line = Line(r as i32);
                    let h = hash_row(t, line, cols as usize);
                    let patch = encode_row_patch(t, line, r as u16, cols as usize);
                    t.grid[line].dirty = false;
                    self.row_hashes.push(h);
                    self.row_gen.push(1);
                    self.row_patches.push(patch);
                }

                self.cursor = cursor;
                self.cursor_gen = 1;
                self.mode_bits = mode_bits;
                self.kitty_flags = kitty_flags;
                self.primary_kitty_flags = primary_kitty;
                self.mode_gen = 1;
                self.title = t.title.clone();
                self.title_gen = 1;
                self.extra_vt = build_extra_vt(shell_info, &status_vt, cleared);
                self.last_shell = Some(shell_info);
                self.last_status_vt = status_vt;
                self.last_cleared = cleared;
                self.extra_gen = 1;
                return true;
            }

            // Detect primary-screen scrolling since the previous sample.
            // Only emit incremental `scroll_up` when EVERY scrolled-off line
            // in the daemon's history still matches the row hash that was at
            // `0..shift` on the previous sample — guaranteeing we never push
            // blank or stale client rows into scrollback (H1) and never shift
            // fixed scroll-region footers (C6).
            let delta_top = if !alt_screen { top_line.saturating_sub(self.top_line) } else { 0 };
            let rows_usize = rows as usize;
            let mut scroll_up: u16 = 0;
            let mut max_scrolled_gen: u64 = 0;
            let mut scroll_gap = false;
            if delta_top > 0 {
                let shift = delta_top as usize;
                let exact_scroll = shift < rows_usize
                    && t.history_size() >= shift
                    && (0..shift).all(|i| {
                        let hist_line = Line(-(shift as i32) + i as i32);
                        hash_row(t, hist_line, cols as usize) == self.row_hashes[i]
                    });
                if exact_scroll {
                    scroll_up = delta_top as u16;
                    max_scrolled_gen = self.row_gen[..shift].iter().copied().max().unwrap_or(0);
                    self.row_hashes.rotate_left(shift);
                    self.row_gen.rotate_left(shift);
                    self.row_patches.rotate_left(shift);
                    for (r, rp) in self.row_patches.iter_mut().enumerate().take(rows_usize - shift) {
                        rp.row = r as u16;
                    }
                    for r in (rows_usize - shift)..rows_usize {
                        self.row_hashes[r] = 0;
                        self.row_patches[r].row = r as u16;
                    }
                } else {
                    // Lines were written and scrolled off between samples (or a
                    // full screen scrolled). Leave client scrollback untouched
                    // and record a gap so `LineMap` + `FetchHistory` fills the
                    // exact missing lines on demand.
                    scroll_gap = true;
                }
            }

            // Always hash every visible row unconditionally — rio-vt does not
            // set `Row::dirty` on full-screen or scroll-region scrolls (C6).
            let mut changed_rows: Vec<(usize, u64, RowPatch)> = Vec::new();
            for (r, &prev_hash) in self.row_hashes.iter().enumerate().take(rows_usize) {
                let line = Line(r as i32);
                let h = hash_row(t, line, cols as usize);
                t.grid[line].dirty = false;
                if prev_hash == 0 || h != prev_hash {
                    let patch = encode_row_patch(t, line, r as u16, cols as usize);
                    changed_rows.push((r, h, patch));
                }
            }

            let cursor_changed = cursor != self.cursor;
            let mode_changed = mode_bits != self.mode_bits || kitty_flags != self.kitty_flags || primary_kitty != self.primary_kitty_flags;
            let title_changed = t.title != self.title;
            let extra_changed = self.last_shell != Some(shell_info) || self.last_status_vt != status_vt || self.last_cleared != cleared;

            if scroll_up == 0
                && !scroll_gap
                && changed_rows.is_empty()
                && !cursor_changed
                && !mode_changed
                && !title_changed
                && !extra_changed
            {
                return false;
            }

            self.generation += 1;
            let g = self.generation;
            self.top_line = top_line;

            if scroll_gap {
                self.last_gap_gen = g;
            } else if scroll_up > 0 {
                if self.scroll_history.len() >= MAX_SCROLL_HISTORY
                    && let Some((evicted_gen, _, _)) = self.scroll_history.pop_front()
                {
                    self.oldest_scroll_gen = self.oldest_scroll_gen.max(evicted_gen);
                }
                self.scroll_history.push_back((g, scroll_up, max_scrolled_gen));
            }

            for (r, h, patch) in changed_rows {
                self.row_hashes[r] = h;
                self.row_gen[r] = g;
                self.row_patches[r] = patch;
            }
            if cursor_changed {
                self.cursor = cursor;
                self.cursor_gen = g;
            }
            if mode_changed {
                self.mode_bits = mode_bits;
                self.kitty_flags = kitty_flags;
                self.primary_kitty_flags = primary_kitty;
                self.mode_gen = g;
            }
            if title_changed {
                self.title = t.title.clone();
                self.title_gen = g;
            }
            if extra_changed {
                self.extra_vt = build_extra_vt(shell_info, &status_vt, cleared);
                self.last_shell = Some(shell_info);
                self.last_status_vt = status_vt;
                self.last_cleared = cleared;
                self.extra_gen = g;
            }
            true
        })
    }

    /// Build a cumulative [`ScreenPatch`] bringing a subscriber from
    /// `(client_epoch, client_gen)` up to the latest sampled state.
    /// Returns `None` if the client is already current.
    pub fn build_patch(&self, client_epoch: u64, client_gen: u64) -> Option<ScreenPatch> {
        if self.generation == 0 {
            return None;
        }
        if client_epoch == self.epoch && client_gen >= self.generation {
            return None;
        }

        let full = if client_epoch != self.epoch || client_gen == 0 || client_gen < self.oldest_scroll_gen || client_gen < self.last_gap_gen
        {
            true
        } else {
            let mut cum_scroll: u32 = 0;
            let mut unverified = false;
            for &(g, s, max_scrolled_gen) in &self.scroll_history {
                if g > client_gen {
                    if max_scrolled_gen > client_gen {
                        unverified = true;
                        break;
                    }
                    cum_scroll += u32::from(s);
                }
            }
            unverified || cum_scroll >= u32::from(self.rows)
        };

        if full {
            return Some(ScreenPatch {
                epoch: self.epoch,
                base_generation: 0,
                generation: self.generation,
                cols: self.cols,
                rows: self.rows,
                alt_screen: self.alt_screen,
                top_line: self.top_line,
                scroll_up: 0,
                dirty_rows: self.row_patches.clone(),
                cursor: self.cursor,
                mode_bits: self.mode_bits,
                kitty_flags: self.kitty_flags,
                primary_kitty_flags: self.primary_kitty_flags,
                title: Some(self.title.clone()),
                extra_vt: self.extra_vt.clone(),
            });
        }

        let scroll_up: u16 =
            self.scroll_history.iter().filter(|&&(g, _, _)| g > client_gen).map(|&(_, s, _)| s).fold(0u16, u16::saturating_add);

        let dirty_rows: Vec<RowPatch> =
            self.row_patches.iter().enumerate().filter(|&(r, _)| self.row_gen[r] > client_gen).map(|(_, rp)| rp.clone()).collect();

        Some(ScreenPatch {
            epoch: self.epoch,
            base_generation: client_gen,
            generation: self.generation,
            cols: self.cols,
            rows: self.rows,
            alt_screen: self.alt_screen,
            top_line: self.top_line,
            scroll_up,
            dirty_rows,
            cursor: self.cursor,
            mode_bits: self.mode_bits,
            kitty_flags: self.kitty_flags,
            primary_kitty_flags: self.primary_kitty_flags,
            title: (self.title_gen > client_gen).then(|| self.title.clone()),
            extra_vt: if self.extra_gen > client_gen { self.extra_vt.clone() } else { Vec::new() },
        })
    }
}

fn build_extra_vt(shell: ShellInfo, status_vt: &str, cleared: u64) -> Vec<u8> {
    let mut out = String::new();
    write_cleared(cleared, &mut out);
    write_shell_state(shell, &mut out);
    out.push_str(status_vt);
    out.into_bytes()
}

/// Hash a row's **resolved** visual content (characters, graphemes, resolved
/// `Style` values, hyperlinks, `WRAPLINE`, and `semantic_prompt`). Never
/// hashes raw `style_id` or `extras_id` since rio-vt reuses freed side-table IDs.
fn hash_row(t: &Term, line: Line, cols: usize) -> u64 {
    let mut h = DefaultHasher::new();
    let row = &t.grid[line];
    std::mem::discriminant(&row.semantic_prompt).hash(&mut h);
    if cols > 0 {
        row[Column(cols - 1)].wrapline().hash(&mut h);
    }
    for c in 0..cols {
        let sq = row[Column(c)];
        let ch = sq.c();
        ch.hash(&mut h);
        sq.is_wide().hash(&mut h);
        sq.is_spacer().hash(&mut h);
        sq.is_leading_spacer().hash(&mut h);
        if sq.has_grapheme() {
            let pos = Pos::new(line, Column(c));
            for extra in t.grid.cell_text(pos).skip(1) {
                extra.hash(&mut h);
            }
        }
        let style = t.grid.style_of(&sq);
        style.fg.hash(&mut h);
        style.bg.hash(&mut h);
        style.underline_color.hash(&mut h);
        style.flags.bits().hash(&mut h);
        if sq.has_hyperlink()
            && let Some(link) = t.cell_hyperlink(line, Column(c))
        {
            link.id().hash(&mut h);
            link.uri().hash(&mut h);
        }
    }
    // Never return 0 (reserved as "uninitialized" sentinel).
    let digest = h.finish();
    if digest == 0 { 1 } else { digest }
}

/// Serialize one viewport row into canonical VT bytes (SGR + text + OSC 8).
fn encode_row_patch(t: &Term, line: Line, row_idx: u16, cols: usize) -> RowPatch {
    let row = &t.grid[line];
    let wrap = cols > 0 && row[Column(cols - 1)].wrapline();
    let mark = RowMark::from_rio(row.semantic_prompt);
    let mut out = String::new();
    let mut current = Style::default();
    let _ = write_row(t, line, cols, wrap, &mut current, &mut out);
    RowPatch { row: row_idx, wrap, mark, vt: out.into_bytes() }
}

impl Terminal {
    /// Apply a cumulative [`ScreenPatch`] from a v21 `StateSync` daemon onto
    /// this mirror terminal.
    ///
    /// Directly sets `WRAPLINE` and `semantic_prompt` on patched rows without
    /// replaying `OSC 133;A` side effects, preserves primary scrollback when
    /// `0 < scroll_up < rows`, and updates `LineMap` so on-demand history
    /// fetching continues to work seamlessly.
    pub fn apply_screen_patch(&self, patch: &ScreenPatch) -> bool {
        let (cur_cols, cur_rows) = self.size();
        if patch.cols > 0 && patch.rows > 0 && (cur_cols != patch.cols || cur_rows != patch.rows) {
            let (cw, ch) = self.cell_size();
            self.resize(TermSize { cols: patch.cols, rows: patch.rows, cell_width: cw, cell_height: ch });
        }

        // 1. Align active screen (primary vs alternate).
        let cur_alt = self.mode().contains(TermMode::ALT_SCREEN);
        if patch.alt_screen != cur_alt {
            let mut sw = String::new();
            if patch.alt_screen {
                write_kitty_flags(patch.primary_kitty_flags, &mut sw);
                sw.push_str("\x1b[?1049h");
            } else {
                sw.push_str("\x1b[?1049l");
            }
            self.feed(sw.as_bytes());
        }

        // 2. Apply full viewport clear or incremental scroll_up directly on the grid.
        let rows = patch.rows as usize;
        let cols = patch.cols as usize;
        if patch.base_generation == 0 {
            self.with_term(|t| {
                let template = rio_vt::crosswords::square::Square::default();
                for r in 0..rows.min(t.screen_lines()) {
                    let line = Line(r as i32);
                    t.grid[line].reset(&template);
                    t.grid[line].semantic_prompt = SemanticPrompt::None;
                }
            });
        } else if patch.scroll_up > 0 && (patch.scroll_up as usize) < rows {
            self.with_term(|t| {
                let region = Line(0)..Line(t.screen_lines() as i32);
                t.grid.scroll_up(&region, patch.scroll_up as usize);
            });
        }

        // 3. Paint each dirty row with autowrap disabled (`\x1b[?7l`) so writing
        //    column `cols - 1` never wraps onto or scrolls row `r + 1`.
        if !patch.dirty_rows.is_empty() {
            let mut buf = Vec::with_capacity(patch.dirty_rows.iter().map(|r| r.vt.len() + 24).sum::<usize>() + 32);
            // Reset scroll region, origin mode, pen, and disable autowrap temporarily.
            buf.extend_from_slice(b"\x1b[r\x1b[?6l\x1b[?7l\x1b[0m");
            for rp in &patch.dirty_rows {
                if (rp.row as usize) >= rows {
                    continue;
                }
                // CUP to (row+1, 1), reset SGR, clear entire row, then write cells.
                let prefix = format!("\x1b[{};1H\x1b[0m\x1b[2K", rp.row + 1);
                buf.extend_from_slice(prefix.as_bytes());
                buf.extend_from_slice(&rp.vt);
            }
            buf.extend_from_slice(b"\x1b[0m");
            self.feed(&buf);

            // Stamp `WRAPLINE` and `semantic_prompt` directly on the grid rows
            // so soft wraps and OSC 133 marks match the daemon exactly without
            // triggering `OSC 133;A` prompt-counter/status side effects.
            self.with_term(|t| {
                let t_rows = t.screen_lines();
                let t_cols = t.columns();
                for rp in &patch.dirty_rows {
                    let r = rp.row as usize;
                    if r >= t_rows {
                        continue;
                    }
                    let line = Line(r as i32);
                    t.grid[line].semantic_prompt = rp.mark.to_rio();
                    if t_cols > 0 {
                        t.grid[line][Column(t_cols - 1)].set_wrapline(rp.wrap);
                    }
                }
            });
        }

        // 4. Apply supplemental shell/status/git VT if present.
        if !patch.extra_vt.is_empty() {
            self.feed(&patch.extra_vt);
        }

        // 5. Restore authoritative modes, kitty keyboard flags, cursor, and title.
        let mode = TermMode::from_bits_truncate(patch.mode_bits);
        let mut tail = String::with_capacity(128);
        // Reset mouse modes before re-enabling the active subset.
        tail.push_str("\x1b[?9l\x1b[?1000l\x1b[?1002l\x1b[?1003l\x1b[?1005l\x1b[?1006l");
        self.with_term(|t| {
            write_modes(t, mode, &mut tail);
        });
        write_kitty_flags(patch.kitty_flags, &mut tail);
        // Cursor position & visibility.
        let r = (patch.cursor.row as usize).min(rows.saturating_sub(1)) + 1;
        let c = (patch.cursor.col as usize).min(cols.saturating_sub(1)) + 1;
        let _ = write!(tail, "\x1b[0m\x1b[{r};{c}H");
        tail.push_str(if patch.cursor.visible { "\x1b[?25h" } else { "\x1b[?25l" });
        self.feed(tail.as_bytes());

        self.with_term(|t| {
            let chosen = patch.cursor.shape != SHAPE_DEFAULT;
            t.cursor_shape = if chosen { u8_to_shape(patch.cursor.shape) } else { t.default_cursor_shape };
            self.inner.cursor_chosen.store(chosen, Ordering::Relaxed);
            t.blinking_cursor = patch.cursor.blinking;
            if let Some(title) = &patch.title {
                t.title = title.clone();
            }
        });

        // 6. Keep `LineMap` aligned with the host's primary top line.
        // Calling `set_top_line(..., Resync)` unconditionally is a no-op when
        // continuous (`normalize` collapses continuous anchors) and accurately
        // records a fetchable gap whenever `top_line` jumped past skipped lines.
        if !patch.alt_screen {
            self.set_top_line(patch.top_line, TopLineCause::Resync);
        }
        true
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{Frame, Palette};

    fn screen_lines(t: &Terminal) -> Vec<String> {
        let mut f = Frame::default();
        t.snapshot_into(&mut f);
        (0..f.rows).map(|r| f.row(r).iter().map(|c| c.ch).collect::<String>().trim_end().to_string()).collect()
    }

    #[test]
    fn tui_full_redraw_emits_only_changed_rows() {
        let size = TermSize::new(40, 10);
        let (daemon, _) = Terminal::new(size, true, Arc::new(Palette::default()));
        let (client, _) = Terminal::new(size, false, Arc::new(Palette::default()));
        let mut tracker = StateTracker::new();

        // Enter alt screen and draw 10-row TUI.
        daemon.feed(b"\x1b[?1049h");
        for r in 1..=10 {
            daemon.feed(format!("\x1b[{r};1H\x1b[32mRow {r:02} static panel text\x1b[0m").as_bytes());
        }
        assert!(tracker.sample(&daemon));
        let p1 = tracker.build_patch(0, 0).expect("initial full patch");
        assert_eq!(p1.base_generation, 0);
        assert_eq!(p1.dirty_rows.len(), 10);
        client.apply_screen_patch(&p1);
        assert_eq!(screen_lines(&client), screen_lines(&daemon));

        // TUI re-renders ALL 10 rows identically except row 3 (spinner) and row 8 (timer).
        for r in 1..=10 {
            let line = match r {
                3 => format!("\x1b[{r};1H\x1b[33mRow 03 spinner: /\x1b[0m\x1b[K"),
                8 => format!("\x1b[{r};1H\x1b[36mRow 08 elapsed: 1.2s\x1b[0m\x1b[K"),
                _ => format!("\x1b[{r};1H\x1b[32mRow {r:02} static panel text\x1b[0m"),
            };
            daemon.feed(line.as_bytes());
        }
        assert!(tracker.sample(&daemon));
        let p2 = tracker.build_patch(p1.epoch, p1.generation).expect("incremental patch");
        assert_eq!(p2.base_generation, p1.generation);
        assert_eq!(p2.dirty_rows.len(), 2, "only the 2 visually changed rows should be sent");
        assert_eq!(p2.dirty_rows.iter().map(|r| r.row).collect::<Vec<_>>(), vec![2, 7]);

        client.apply_screen_patch(&p2);
        assert_eq!(screen_lines(&client), screen_lines(&daemon));
    }

    #[test]
    fn cumulative_patch_merges_missed_generations_and_preserves_scrollback_and_wraps() {
        let size = TermSize::new(12, 4);
        let (daemon, _) = Terminal::new(size, true, Arc::new(Palette::default()));
        let (client, _) = Terminal::new(size, false, Arc::new(Palette::default()));
        let mut tracker = StateTracker::new();

        daemon.feed(b"\x1b]133;A\x07$ ls\r\n0123456789abcdef\r\n");
        assert!(tracker.sample(&daemon));
        let p1 = tracker.build_patch(0, 0).unwrap();
        client.apply_screen_patch(&p1);
        assert_eq!(screen_lines(&client), screen_lines(&daemon));
        // Soft-wrap flag on the wrapped row is preserved.
        let d_wrap = daemon.with_term(|t| t.grid[Line(1)][Column(11)].wrapline());
        let c_wrap = client.with_term(|t| t.grid[Line(1)][Column(11)].wrapline());
        assert!(d_wrap && c_wrap, "WRAPLINE must survive ScreenPatch");
        // Semantic prompt mark on row 0 is preserved.
        assert_eq!(client.with_term(|t| t.grid[Line(0)].semantic_prompt), SemanticPrompt::Prompt);

        // Two intermediate generations happen while the client is behind (e.g. tunnel blackout).
        daemon.feed(b"line A\r\n");
        assert!(tracker.sample(&daemon));
        daemon.feed(b"line B\r\n");
        assert!(tracker.sample(&daemon));

        // Client catches up directly from p1.generation in ONE cumulative patch.
        let p_cum = tracker.build_patch(p1.epoch, p1.generation).unwrap();
        assert_eq!(p_cum.epoch, p1.epoch);
        assert_eq!(p_cum.base_generation, p1.generation);
        client.apply_screen_patch(&p_cum);
        assert_eq!(screen_lines(&client), screen_lines(&daemon));
        assert!(client.history_size() > 0, "scrolling via ScreenPatch must push lines into scrollback");
    }

    /// A daemon's terminal and a mirror fed only with its patches.
    struct Synced {
        daemon: Terminal,
        client: Terminal,
        tracker: StateTracker,
        at: (u64, u64),
    }

    impl Synced {
        fn new() -> Self {
            let size = TermSize::new(20, 5);
            let daemon = Terminal::new(size, true, Arc::new(Palette::default())).0;
            let client = Terminal::new(size, false, Arc::new(Palette::default())).0;
            Self { daemon, client, tracker: StateTracker::new(), at: (0, 0) }
        }

        fn sync(&mut self) {
            self.tracker.sample(&self.daemon);
            if let Some(p) = self.tracker.build_patch(self.at.0, self.at.1) {
                self.client.apply_screen_patch(&p);
                self.at = (p.epoch, p.generation);
            }
            assert_eq!(screen_lines(&self.client), screen_lines(&self.daemon));
        }

        fn feed(&mut self, bytes: &[u8]) {
            self.daemon.feed(bytes);
            self.sync();
        }

        fn lines(&mut self, range: std::ops::Range<usize>) {
            range.for_each(|i| self.feed(format!("line {i}\r\n").as_bytes()));
        }

        /// All there is to scroll to, fetched.
        fn scrollback(&self) -> Vec<String> {
            self.client.scroll(i32::MAX / 2);
            while let Some(w) = self.client.wanted_history(100) {
                assert!(self.client.insert_history(w.before, &self.daemon.history_rows(w.before, w.count as usize)));
                self.client.scroll(i32::MAX / 2);
            }
            self.client.scroll(i32::MIN / 2);
            let text = |t: &Terminal| t.transcript().lines.into_iter().map(|l| l.text.trim_end().to_string()).collect::<Vec<_>>();
            assert_eq!(text(&self.client), text(&self.daemon));
            text(&self.client)
        }
    }

    const CLEAR: &[u8] = b"\x1b[H\x1b[2J\x1b[3J";

    #[test]
    fn clearing_the_screen_erases_the_mirrors_scrollback() {
        let mut s = Synced::new();
        s.lines(0..30);
        assert!(s.client.history_size() > 0);
        s.feed(CLEAR);
        assert_eq!((s.client.history_size(), s.client.unfetched_history()), (0, 0));
        // And it stays away, whatever comes next.
        s.lines(30..50);
        assert!(s.client.history_size() > 0);
        assert_eq!(s.scrollback().first().unwrap(), "line 30");
        s.feed(b"\x1b[3J");
        assert_eq!((s.client.history_size(), s.client.unfetched_history()), (0, 0), "the scrollback alone");
    }

    #[test]
    fn output_right_after_a_clear_is_kept() {
        let mut s = Synced::new();
        s.lines(0..30);
        s.daemon.feed(CLEAR);
        for i in 30..60 {
            s.daemon.feed(format!("line {i}\r\n").as_bytes());
        }
        s.sync();
        assert!(s.client.unfetched_history() > 0);
        assert_eq!(s.scrollback().first().unwrap(), "line 30");
    }

    #[test]
    fn a_clear_around_the_alternate_screen_or_while_away_arrives() {
        let mut s = Synced::new();
        s.lines(0..30);
        // Cleared and into a full-screen program before the next patch.
        s.daemon.feed(CLEAR);
        s.feed(b"\x1b[?1049hfull screen");
        s.feed(b"\x1b[?1049l");
        assert_eq!((s.client.history_size(), s.client.unfetched_history()), (0, 0));
        // Cleared by the output that leaves it.
        s.lines(0..30);
        s.feed(b"\x1b[?1049hfull screen");
        s.feed(b"\x1b[?1049l\x1b[H\x1b[2J\x1b[3J");
        assert_eq!((s.client.history_size(), s.client.unfetched_history()), (0, 0));
        // Leaving a full-screen program alone erases nothing.
        s.lines(0..30);
        let had = s.client.history_size();
        s.feed(b"\x1b[?1049hfull screen");
        s.feed(b"\x1b[?1049l");
        assert_eq!(s.client.history_size(), had);
        // A snapshot for a client that missed the clear.
        s.daemon.feed(CLEAR);
        s.client.feed(&s.daemon.resync_snapshot());
        s.client.set_top_line(s.daemon.top_line().unwrap(), TopLineCause::Resync);
        assert_eq!((s.client.history_size(), s.client.unfetched_history()), (0, 0));
        // And for one that attaches: nothing older to scroll to.
        s.client.feed(&s.daemon.reattach_snapshot());
        s.client.set_top_line(s.daemon.top_line().unwrap(), TopLineCause::Attach);
        assert_eq!((s.client.history_size(), s.client.unfetched_history()), (0, 0));
    }

    #[test]
    fn the_clients_cursor_shape_applies_until_a_program_chooses() {
        use crate::CursorKind;
        let mut s = Synced::new();
        let shape = |t: &Terminal| {
            let mut f = Frame::default();
            t.snapshot_into(&mut f);
            f.cursor.map(|c| c.shape)
        };
        s.client.set_default_cursor(CursorKind::Beam);
        s.feed(b"$ ");
        assert_eq!(shape(&s.client), Some(CursorKind::Beam), "the daemon's own default is a block");
        s.feed(b"\x1b[2 q");
        assert_eq!(shape(&s.client), Some(CursorKind::Block), "a program asked for a block");
        s.client.set_default_cursor(CursorKind::Underline);
        assert_eq!(shape(&s.client), Some(CursorKind::Block), "and keeps it");
        s.feed(b"\x1b[0 q");
        assert_eq!(shape(&s.client), Some(CursorKind::Underline), "back to the setting");
        s.client.set_default_cursor(CursorKind::Beam);
        s.feed(b"ls");
        assert_eq!(shape(&s.client), Some(CursorKind::Beam), "a changed setting applies at once");
    }

    #[test]
    fn alt_screen_and_resize_bump_epoch() {
        let size = TermSize::new(20, 5);
        let (daemon, _) = Terminal::new(size, true, Arc::new(Palette::default()));
        let mut tracker = StateTracker::new();

        daemon.feed(b"hello primary");
        assert!(tracker.sample(&daemon));
        let e1 = tracker.epoch();

        // Alt screen bumps epoch.
        daemon.feed(b"\x1b[?1049hALT");
        assert!(tracker.sample(&daemon));
        let e2 = tracker.epoch();
        assert_ne!(e1, e2);

        // Resize bumps epoch.
        daemon.resize(TermSize::new(30, 8));
        assert!(tracker.sample(&daemon));
        let e3 = tracker.epoch();
        assert_ne!(e2, e3);
    }

    #[test]
    fn alt_screen_and_scroll_region_footer_never_miss_rows() {
        let size = TermSize::new(30, 8);
        let (daemon, _) = Terminal::new(size, true, Arc::new(Palette::default()));
        let (client, _) = Terminal::new(size, false, Arc::new(Palette::default()));
        let mut tracker = StateTracker::new();

        // 1) Alt screen full-screen scroll (C6: less/vim/man).
        daemon.feed(b"\x1b[?1049h\x1b[H");
        for i in 1..=8 {
            daemon.feed(format!("alt-row-{i}\r\n").as_bytes());
        }
        tracker.sample(&daemon);
        let p1 = tracker.build_patch(0, 0).unwrap();
        client.apply_screen_patch(&p1);
        assert_eq!(screen_lines(&client), screen_lines(&daemon));

        // Scroll one line in alt screen.
        daemon.feed(b"alt-row-9");
        tracker.sample(&daemon);
        let p2 = tracker.build_patch(p1.epoch, p1.generation).unwrap();
        client.apply_screen_patch(&p2);
        assert_eq!(screen_lines(&client), screen_lines(&daemon));

        // 2) Primary screen with a scroll region (rows 1..6) and 2-row fixed footer (rows 7..8).
        daemon.feed(b"\x1b[?1049l\x1b[2J\x1b[H\x1b[1;6r");
        for i in 1..=6 {
            daemon.feed(format!("\x1b[{i};1Hbody-{i}").as_bytes());
        }
        daemon.feed(b"\x1b[7;1Hfooter-1\x1b[8;1Hfooter-2\x1b[6;1H");
        tracker.sample(&daemon);
        let p3 = tracker.build_patch(p2.epoch, p2.generation).unwrap();
        client.apply_screen_patch(&p3);
        assert_eq!(screen_lines(&client), screen_lines(&daemon));

        // Scroll inside the region while footer stays put.
        daemon.feed(b"\r\nbody-7\r\nbody-8");
        tracker.sample(&daemon);
        let p4 = tracker.build_patch(p3.epoch, p3.generation).unwrap();
        client.apply_screen_patch(&p4);
        assert_eq!(screen_lines(&client), screen_lines(&daemon));
    }

    #[test]
    fn fast_scroll_records_fetchable_history_gap_without_blank_rows() {
        let size = TermSize::new(30, 10);
        let (daemon, _) = Terminal::new(size, true, Arc::new(Palette::default()));
        let (client, _) = Terminal::new(size, false, Arc::new(Palette::default()));
        let mut tracker = StateTracker::new();

        // Initial prompt on row 0, rows 1..9 blank.
        daemon.feed(b"$ seq 1 18");
        tracker.sample(&daemon);
        let p1 = tracker.build_patch(0, 0).unwrap();
        client.apply_screen_patch(&p1);
        assert_eq!(screen_lines(&client), screen_lines(&daemon));

        // Burst of 18 lines between two samples (H1 repro).
        daemon.feed(b"\r\n");
        for i in 1..=18 {
            daemon.feed(format!("line-{i:02}\r\n").as_bytes());
        }
        daemon.feed(b"$ ");
        tracker.sample(&daemon);
        let p2 = tracker.build_patch(p1.epoch, p1.generation).unwrap();
        client.apply_screen_patch(&p2);
        assert_eq!(screen_lines(&client), screen_lines(&daemon));

        // Client must NOT have pushed blank rows into scrollback, and `wanted_history`
        // must offer the exact missing range so `FetchHistory` fills all 10 scrolled lines.
        let mut fetches = 0;
        while let Some(wanted) = client.wanted_history(20) {
            let rows = daemon.history_rows(wanted.before, wanted.count as usize);
            assert!(!rows.data.is_empty(), "daemon must serve missing history rows");
            assert!(client.insert_history(wanted.before, &rows));
            fetches += 1;
            assert!(fetches < 10);
        }
        assert!(fetches > 0, "wanted_history must detect the skipped scrollback gap");
        assert_eq!(client.history_size(), daemon.history_size());
        // Compare EVERY history row + visible row between daemon and client!
        let all_rows = |t: &Terminal| -> Vec<String> {
            t.with_term(|t| {
                let hist = t.history_size() as i32;
                let rows = t.screen_lines() as i32;
                let cols = t.columns();
                (-hist..rows)
                    .map(|r| {
                        (0..cols)
                            .map(|c| {
                                let ch = t.grid[Line(r)][Column(c)].c();
                                if ch == '\0' { ' ' } else { ch }
                            })
                            .collect::<String>()
                            .trim_end()
                            .to_string()
                    })
                    .collect()
            })
        };
        assert_eq!(all_rows(&client), all_rows(&daemon));
    }

    #[test]
    fn differential_fuzz_state_sync_matches_daemon_screen_and_scrollback() {
        let size = TermSize::new(24, 8);
        let (daemon, _) = Terminal::new(size, true, Arc::new(Palette::default()));
        let (client, _) = Terminal::new(size, false, Arc::new(Palette::default()));
        let mut tracker = StateTracker::new();

        // Deterministic xorshift64 PRNG so failures reproduce deterministically.
        let mut rng: u64 = 0x5eed_cafe_1234_5678;
        let mut next_u64 = || {
            rng ^= rng << 13;
            rng ^= rng >> 7;
            rng ^= rng << 17;
            rng
        };

        let mut cur_epoch = 0u64;
        let mut cur_gen = 0u64;
        let mut in_alt = false;

        for step in 0..250u32 {
            // Feed 1..=3 random VT operations per step.
            let ops = 1 + (next_u64() % 3);
            for _ in 0..ops {
                match next_u64() % 11 {
                    0..=2 => {
                        // Plain / colored lines with newlines (triggers scrolling).
                        let fg = 30 + (next_u64() % 8);
                        let lines = 1 + (next_u64() % 5);
                        for k in 0..lines {
                            daemon.feed(format!("\x1b[{fg}ms{step}-{k}-text\x1b[0m\r\n").as_bytes());
                        }
                    }
                    3 => {
                        // Cursor positioning + overwrite + clear-to-EOL.
                        let r = 1 + (next_u64() % 8);
                        let c = 1 + (next_u64() % 20);
                        daemon.feed(format!("\x1b[{r};{c}H\x1b[1mX{step}\x1b[K").as_bytes());
                    }
                    4 => {
                        // Scroll region (DECSTBM) + footer write + scroll inside region.
                        if !in_alt {
                            daemon.feed(b"\x1b[1;6r\x1b[7;1HFTR-A\x1b[K\x1b[8;1HFTR-B\x1b[K\x1b[6;1H\r\nreg-line\x1b[r");
                        }
                    }
                    5 => {
                        // Wide (CJK) characters and wrapped long lines.
                        daemon.feed(format!("日本語wide-{step:03}-0123456789abcdef\r\n").as_bytes());
                    }
                    6 => {
                        // Toggle alternate screen occasionally.
                        if next_u64().is_multiple_of(3) {
                            in_alt = !in_alt;
                            daemon.feed(if in_alt { b"\x1b[?1049h\x1b[HALT-SCREEN" } else { b"\x1b[?1049l" });
                        }
                    }
                    7 => {
                        // Toggle cursor visibility, app cursor, bracketed paste.
                        let vis = if next_u64().is_multiple_of(2) { "h" } else { "l" };
                        let app = if next_u64().is_multiple_of(2) { "h" } else { "l" };
                        daemon.feed(format!("\x1b[?25{vis}\x1b[?1{app}").as_bytes());
                    }
                    8 => {
                        // OSC 133 prompt mark + title.
                        daemon.feed(format!("\x1b]2;title-{step}\x07\x1b]133;A\x07$ ").as_bytes());
                    }
                    9 => {
                        // Burst of 12 lines (multi-screen scroll gap).
                        for k in 0..12 {
                            daemon.feed(format!("burst-{step}-{k}\r\n").as_bytes());
                        }
                    }
                    _ => {
                        // Erase in display / line.
                        daemon.feed(b"\x1b[2J\x1b[Hcleared");
                    }
                }
            }

            tracker.sample(&daemon);
            // Simulate pacing: sometimes skip delivering a generation so
            // cumulative multi-generation diffs are exercised too.
            if step % 3 == 1 && step < 249 {
                continue;
            }
            if let Some(patch) = tracker.build_patch(cur_epoch, cur_gen) {
                cur_epoch = patch.epoch;
                cur_gen = patch.generation;
                client.apply_screen_patch(&patch);
                assert_eq!(screen_lines(&client), screen_lines(&daemon), "screen mismatch at step {step}");
                assert_eq!(client.mode().contains(TermMode::ALT_SCREEN), daemon.mode().contains(TermMode::ALT_SCREEN));
                assert_eq!(client.mode().contains(TermMode::SHOW_CURSOR), daemon.mode().contains(TermMode::SHOW_CURSOR));
                assert_eq!(client.mode().contains(TermMode::APP_CURSOR), daemon.mode().contains(TermMode::APP_CURSOR));
            }
        }

        // Return to primary screen and verify scrollback matches daemon after
        // filling any recorded history gaps via `FetchHistory`.
        if in_alt {
            daemon.feed(b"\x1b[?1049l");
            tracker.sample(&daemon);
            if let Some(patch) = tracker.build_patch(cur_epoch, cur_gen) {
                client.apply_screen_patch(&patch);
            }
        }
        assert_eq!(screen_lines(&client), screen_lines(&daemon));
        let mut fetches = 0;
        while let Some(wanted) = client.wanted_history(10_000) {
            let rows = daemon.history_rows(wanted.before, wanted.count as usize);
            if rows.data.is_empty() {
                break;
            }
            assert!(client.insert_history(wanted.before, &rows));
            fetches += 1;
            assert!(fetches < 50, "history fetch loop did not converge");
        }
        let tail_history = |t: &Terminal, n: usize| -> Vec<String> {
            t.with_term(|t| {
                let take = t.history_size().min(n) as i32;
                let cols = t.columns();
                (-take..0)
                    .map(|r| {
                        (0..cols)
                            .map(|c| {
                                let ch = t.grid[Line(r)][Column(c)].c();
                                if ch == '\0' { ' ' } else { ch }
                            })
                            .collect::<String>()
                            .trim_end()
                            .to_string()
                    })
                    .collect()
            })
        };
        let check_len = daemon.history_size().min(client.history_size()).min(200);
        assert_eq!(client.history_size(), daemon.history_size(), "full history size must match after FetchHistory");
        assert_eq!(tail_history(&client, check_len), tail_history(&daemon, check_len));
    }
}
