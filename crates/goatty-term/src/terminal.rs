//! [`Terminal`]: one VT state machine (rio-vt `Crosswords` + parser) behind
//! a cheap, thread-safe handle.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};

use parking_lot::Mutex;
use rio_vt::ansi::CursorShape;
use rio_vt::crosswords::grid::Scroll;
use rio_vt::crosswords::grid::row::SemanticPrompt;
use rio_vt::crosswords::pos::{Column, Line, Pos, Side};
use rio_vt::crosswords::{Crosswords, CrosswordsSize};
use rio_vt::event::WindowId;
use rio_vt::performer::handler::Processor;
use rio_vt::selection::{Selection, SelectionType};

use crate::graphics;
use crate::listener::Listener;
use crate::marks::{Mark, MarkScanner, ShellState};
use crate::status::{self, Applied, ProgramStatus, Report};
use crate::{Palette, TermMode, UiEvent};

/// Grid size in cells plus the pixel size (for TIOCSWINSZ / XTWINOPS).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TermSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl TermSize {
    pub fn new(cols: u16, rows: u16) -> Self {
        Self { cols, rows, cell_width: 8, cell_height: 16 }
    }
    fn to_crosswords(self) -> CrosswordsSize {
        let mut s = CrosswordsSize::new(self.cols.max(1) as usize, self.rows.max(1) as usize);
        s.square_width = self.cell_width as u32;
        s.square_height = self.cell_height as u32;
        s.width = self.cols as u32 * self.cell_width as u32;
        s.height = self.rows as u32 * self.cell_height as u32;
        s
    }
}

pub(crate) type Term = Crosswords<Listener>;

pub(crate) struct Inner {
    pub(crate) term: Mutex<Term>,
    /// Lock order: `parser`, `term`, `lines`.
    pub(crate) parser: Mutex<Parser>,
    size: Arc<AtomicU32>,
    /// The cell size in pixels, packed (width << 16 | height).
    cell: Arc<AtomicU32>,
    /// For the marks rio-vt doesn't report (see `marks`).
    ui: flume::Sender<UiEvent>,
    /// The answer to the OSC 7501 probe goes here, in stream order with
    /// rio-vt's replies (only when this terminal answers queries).
    replies: flume::Sender<Vec<u8>>,
    answer_queries: bool,
    /// What programs said about themselves (OSC 7501, OSC 9;4); shared
    /// with the listener, which gets the progress reports. Lock order:
    /// after `term`.
    pub(crate) status: Arc<Mutex<status::Store>>,
    /// What the shell last said ([`ShellState`] as a byte). Changed with
    /// the terminal locked (in `feed`), so it matches the grid under the lock.
    pub(crate) shell: AtomicU8,
    /// Commands started (OSC 133;C) since this terminal was created: tells
    /// commands apart where indices shift (the scrollback drops old ones).
    pub(crate) started: AtomicU64,
    /// The shell said at its prompt that goatty's command-line widgets are
    /// bound (`OSC 7337;zle=1`); cleared when a command starts.
    pub(crate) zle: AtomicBool,
    /// How many times the shell said `zle=1`: once per prompt (local echo
    /// prediction tells a fresh prompt from the one input went to).
    pub(crate) prompts: AtomicU64,
    /// How many prompts the shell marked (`OSC 133 ; A`), any shell.
    pub(crate) marked_prompts: AtomicU64,
    /// The git branch the shell last reported (`OSC 7337;git=`), and how
    /// many times it changed.
    pub(crate) git: Mutex<Option<String>>,
    git_changes: AtomicU64,
    /// Which host line each row shows (clients; see `history`).
    pub(crate) lines: Mutex<crate::history::LineMap>,
    /// The primary screen's kitty keyboard flags when it last switched to
    /// the alternate screen: what a snapshot taken in the alternate screen
    /// restores for it (rio-vt keeps the inactive screen's flags private).
    pub(crate) primary_kitty: AtomicU8,
    /// ConPTY / Windows win32-input-mode (`CSI ? 9001 h` / `l`), tracked
    /// alongside rio-vt because rio-vt does not implement mode 9001.
    pub(crate) win32_input: AtomicBool,
    /// A program chose the cursor's shape; `false`: it's the terminal's
    /// default. Changed with the terminal locked.
    pub(crate) cursor_chosen: AtomicBool,
    /// The host line the scrollback starts at since it was last erased
    /// (`CSI 3 J`, a reset); 0: never. Changed with the terminal locked.
    pub(crate) cleared_at: AtomicU64,
    /// The rows the primary screen had evicted after the last output, to
    /// notice an erase right after leaving the alternate screen.
    evicted_seen: AtomicU64,
    /// The pixels of the images placed (see `graphics`); shared with the
    /// listener, which gets rio-vt's uploads. Lock order: after `term`.
    pub(crate) images: Arc<Mutex<graphics::Store>>,
    /// Image transmissions already encoded for snapshots.
    pub(crate) encoded: Mutex<graphics::EncodeCache>,
}

/// rio-vt's parser plus the scanner for the OSC 133 marks it ignores; both
/// see every byte, in order.
#[derive(Default)]
pub(crate) struct Parser {
    vt: Processor,
    marks: MarkScanner,
    /// The marks found in the chunk being fed (kept for its allocation).
    found: Vec<(usize, Mark)>,
}

/// How far up from where a command starts (OSC 133;C) to look for its
/// prompt's first row. A prompt plus a long multi-line command fits.
const MAX_PROMPT_ROWS: i32 = 200;

/// Shared handle to one terminal state machine. Cheap to clone.
#[derive(Clone)]
pub struct Terminal {
    pub(crate) inner: Arc<Inner>,
    /// Shared with the listener, which answers color queries from it.
    palette: SharedPalette,
}

/// A palette that can be swapped while the terminal runs (theme changes).
pub(crate) type SharedPalette = Arc<parking_lot::RwLock<Arc<Palette>>>;

/// Receivers returned by [`Terminal::new`].
pub struct TerminalChannels {
    pub replies: flume::Receiver<Vec<u8>>,
    pub ui: flume::Receiver<UiEvent>,
}

pub const DEFAULT_SCROLLBACK: usize = 10_000;

impl Terminal {
    pub fn new(size: TermSize, answer_queries: bool, palette: Arc<Palette>) -> (Self, TerminalChannels) {
        let (rtx, rrx) = flume::unbounded();
        let (utx, urx) = flume::unbounded();
        let packed = Arc::new(AtomicU32::new(pack(size)));
        let palette: SharedPalette = Arc::new(parking_lot::RwLock::new(palette));
        let status = Arc::new(Mutex::new(status::Store::default()));
        let images = Arc::new(Mutex::new(graphics::Store::default()));
        let cell = Arc::new(AtomicU32::new(pack_cell(size)));
        let listener = Listener {
            replies: rtx.clone(),
            ui: utx.clone(),
            answer_queries,
            palette: palette.clone(),
            size: packed.clone(),
            cell: cell.clone(),
            status: status.clone(),
            images: images.clone(),
        };
        let term = Crosswords::new(size.to_crosswords(), CursorShape::Block, listener, WindowId::from(0), 0, DEFAULT_SCROLLBACK);
        let inner = Inner {
            term: Mutex::new(term),
            parser: Mutex::new(Parser::default()),
            size: packed,
            cell,
            ui: utx,
            replies: rtx,
            answer_queries,
            status,
            shell: AtomicU8::new(0),
            started: AtomicU64::new(0),
            zle: AtomicBool::new(false),
            prompts: AtomicU64::new(0),
            marked_prompts: AtomicU64::new(0),
            git: Mutex::new(None),
            git_changes: AtomicU64::new(0),
            lines: Mutex::new(Default::default()),
            primary_kitty: AtomicU8::new(0),
            win32_input: AtomicBool::new(false),
            cursor_chosen: AtomicBool::new(false),
            cleared_at: AtomicU64::new(0),
            evicted_seen: AtomicU64::new(0),
            images,
            encoded: Mutex::default(),
        };
        (Self { inner: Arc::new(inner), palette }, TerminalChannels { replies: rrx, ui: urx })
    }

    /// The palette colors resolve against.
    pub fn palette(&self) -> Arc<Palette> {
        self.palette.read().clone()
    }

    /// Switch palettes (theme change). Takes effect on the next frame and
    /// for the next color query (OSC 4/10/11).
    pub fn set_palette(&self, palette: Arc<Palette>) {
        *self.palette.write() = palette;
    }

    /// The cursor shape used until the application asks for another
    /// (DECSCUSR), and after it resets. Applies right away unless a program
    /// has chosen one.
    pub fn set_default_cursor(&self, kind: crate::CursorKind) {
        let shape = match kind {
            crate::CursorKind::Block => CursorShape::Block,
            crate::CursorKind::Beam => CursorShape::Beam,
            crate::CursorKind::Underline => CursorShape::Underline,
        };
        let mut t = self.inner.term.lock();
        if !self.inner.cursor_chosen.load(Ordering::Relaxed) {
            t.cursor_shape = shape;
        }
        t.default_cursor_shape = shape;
    }

    /// Whether the application currently holds a synchronized output batch
    /// (DEC mode 2026). Used by `StateSync` to avoid tearing mid-frame.
    pub fn synchronized_output(&self) -> bool {
        let mut t = self.inner.term.lock();
        if t.synchronized_output() {
            if t.sync_update_expired(rio_vt::time::Instant::now()) {
                t.end_sync_update();
                return false;
            }
            return true;
        }
        false
    }

    /// Compact fingerprint of the active screen's inline image state (Kitty
    /// direct/virtual placements + sixel/iTerm2 atlas placements + store
    /// generation). Returns `0` when no images are active on the current screen
    /// so `StateSync` detects image additions, moves, and removals in O(1) for
    /// text-only panes.
    pub fn graphics_fingerprint(&self) -> u64 {
        use std::hash::{Hash, Hasher};
        let t = self.inner.term.lock();
        let g = &t.graphics;
        if g.kitty_placements.is_empty() && g.kitty_virtual_placements.is_empty() && g.atlas_placements.is_empty() {
            return 0;
        }
        let store_gen = self.inner.images.lock().generation();
        let mut h = std::collections::hash_map::DefaultHasher::new();
        store_gen.hash(&mut h);
        g.kitty_images.len().hash(&mut h);
        g.kitty_placements.len().hash(&mut h);
        let mut kitty_keys: Vec<_> = g.kitty_placements.keys().copied().collect();
        kitty_keys.sort_unstable();
        for key in kitty_keys {
            if let Some(p) = g.kitty_placements.get(&key) {
                key.hash(&mut h);
                p.dest_row.hash(&mut h);
                p.dest_col.hash(&mut h);
                p.requested_columns.hash(&mut h);
                p.rows.hash(&mut h);
                p.z_index.hash(&mut h);
            }
        }
        g.kitty_virtual_placements.len().hash(&mut h);
        let mut virt_keys: Vec<_> = g.kitty_virtual_placements.keys().copied().collect();
        virt_keys.sort_unstable();
        for key in virt_keys {
            if let Some(v) = g.kitty_virtual_placements.get(&key) {
                key.hash(&mut h);
                v.columns.hash(&mut h);
                v.rows.hash(&mut h);
            }
        }
        g.atlas_placements.len().hash(&mut h);
        for p in &g.atlas_placements {
            p.image_key.hash(&mut h);
            p.abs_row.hash(&mut h);
            p.col.hash(&mut h);
            p.columns.hash(&mut h);
            p.rows.hash(&mut h);
        }
        let fp = h.finish();
        if fp == 0 { 1 } else { fp }
    }

    /// Feed raw PTY output. Returns `true` if a redraw should be scheduled
    /// (false while the application holds a synchronized update, mode 2026).
    pub fn feed(&self, bytes: &[u8]) -> bool {
        let mut parser = self.inner.parser.lock();
        let parser = &mut *parser;
        parser.found.clear();
        parser.marks.scan(bytes, |end, mark| parser.found.push((end, mark)));
        let mut term = self.inner.term.lock();
        let before = if on_alt(&term) { self.inner.evicted_seen.load(Ordering::Relaxed) } else { term.grid.lines_evicted() };
        // Up to each mark, then the mark at the cursor it was printed at.
        let mut at = 0;
        for (end, mark) in parser.found.drain(..) {
            parser.vt.advance(&mut *term, &bytes[at..end]);
            at = end;
            self.apply_mark(&mut term, mark);
        }
        parser.vt.advance(&mut *term, &bytes[at..]);
        self.note_cleared(&term, before);
        if term.synchronized_output() {
            if term.sync_update_expired(rio_vt::time::Instant::now()) {
                term.end_sync_update();
                return true;
            }
            return false;
        }
        true
    }

    /// Rows leave the scrollback one by one once it's full, or all at once
    /// when it's erased. `before`: the primary screen's evicted rows before
    /// the last output. (The alternate screen has no scrollback to erase.)
    fn note_cleared(&self, t: &Term, before: u64) {
        if on_alt(t) {
            return;
        }
        let now = t.grid.lines_evicted();
        self.inner.evicted_seen.store(now, Ordering::Relaxed);
        if now > before && t.history_size() < DEFAULT_SCROLLBACK {
            self.inner.cleared_at.store(now, Ordering::Relaxed);
            self.inner.lines.lock().erased(now);
        }
    }

    /// Mark the cursor's row for a prompt mark, or note the shell's state.
    fn apply_mark(&self, t: &mut Term, mark: Mark) {
        let row = t.grid.cursor.pos.row;
        match mark {
            Mark::PromptStart => {
                t.grid[row].semantic_prompt = SemanticPrompt::Prompt;
                self.set_shell(ShellState::Prompt);
                self.inner.marked_prompts.fetch_add(1, Ordering::Relaxed);
                // The program that reported is gone.
                if self.inner.status.lock().prompt() {
                    let _ = self.inner.ui.send(UiEvent::Status { news: None });
                }
            }
            Mark::PromptContinuation => {
                if t.grid[row].semantic_prompt == SemanticPrompt::None {
                    t.grid[row].semantic_prompt = SemanticPrompt::PromptContinuation;
                }
            }
            Mark::CommandStart => {
                // The rows between the prompt's first row and here are the
                // rest of the prompt and the command line: mark them, so the
                // output is everything after them up to the next prompt.
                let top = -(t.history_size() as i32);
                let stop = (row.0 - MAX_PROMPT_ROWS).max(top);
                let prompt = (stop..row.0).rev().find(|&r| t.grid[Line(r)].semantic_prompt == SemanticPrompt::Prompt);
                if let Some(prompt) = prompt {
                    for r in prompt + 1..row.0 {
                        let line = &mut t.grid[Line(r)];
                        if line.semantic_prompt == SemanticPrompt::None {
                            line.semantic_prompt = SemanticPrompt::PromptContinuation;
                        }
                    }
                }
                self.set_shell(ShellState::Running);
                self.inner.zle.store(false, Ordering::Relaxed);
                self.inner.started.fetch_add(1, Ordering::Relaxed);
            }
            Mark::Restore(state, started) => {
                // The session's own count: after an attach both count the
                // same `C`s, so a resync changes it only for commands this
                // client missed (not for the marks the snapshot replays).
                if let Some(n) = started {
                    self.inner.started.store(n, Ordering::Relaxed);
                }
                self.set_shell(state);
            }
            Mark::CommandFinished(exit) => {
                self.set_shell(ShellState::Finished);
                let _ = self.inner.ui.send(UiEvent::CommandFinished { exit });
            }
            Mark::Zle(on) => {
                self.inner.zle.store(on, Ordering::Relaxed);
                if on {
                    self.inner.prompts.fetch_add(1, Ordering::Relaxed);
                }
            }
            Mark::Line(line) => {
                let _ = self.inner.ui.send(UiEvent::CommandLine(line));
            }
            Mark::Git(branch) => {
                let mut git = self.inner.git.lock();
                if *git != branch {
                    *git = branch;
                    self.inner.git_changes.fetch_add(1, Ordering::Release);
                }
            }
            Mark::ScreenSwitch => {
                let mode = TermMode::of(t);
                if !mode.contains(TermMode::ALT_SCREEN) {
                    self.inner.primary_kitty.store(mode.kitty_flags(), Ordering::Relaxed);
                }
            }
            Mark::Win32InputMode(on) => {
                self.inner.win32_input.store(on, Ordering::Relaxed);
            }
            Mark::CursorShape(chosen) => self.inner.cursor_chosen.store(chosen, Ordering::Relaxed),
            Mark::Cleared(line) => self.inner.lines.lock().cleared(line),
            Mark::Status(Report::Probe) => {
                if self.inner.answer_queries {
                    let _ = self.inner.replies.send(status::PROBE_REPLY.to_vec());
                }
            }
            Mark::Status(report) => {
                let news = match self.inner.status.lock().apply(report) {
                    Applied::Unchanged => return,
                    Applied::Changed => None,
                    Applied::News(record) => Some(record),
                };
                let _ = self.inner.ui.send(UiEvent::Status { news });
            }
            Mark::Reset => {
                self.inner.win32_input.store(false, Ordering::Relaxed);
                self.inner.cursor_chosen.store(false, Ordering::Relaxed);
                self.inner.lines.lock().reset();
                if self.inner.status.lock().reset() {
                    let _ = self.inner.ui.send(UiEvent::Status { news: None });
                }
            }
        }
    }

    /// What the programs running here said about themselves: OSC 7501
    /// records (coding agents working, waiting for the user, done) and the
    /// last OSC 9;4 progress report. [`UiEvent::Status`] says when it changed.
    pub fn program_status(&self) -> ProgramStatus {
        self.inner.status.lock().status()
    }

    /// The git branch of the shell's directory (or, detached, its commit),
    /// as goatty's managed shell last reported it at a prompt
    /// (`OSC 7337;git=`); `None` outside a repository or without it.
    pub fn git_branch(&self) -> Option<String> {
        self.inner.git.lock().clone()
    }

    /// Counts the changes of [`Self::git_branch`]: cheap to compare on
    /// every wake-up.
    pub fn git_changes(&self) -> u64 {
        self.inner.git_changes.load(Ordering::Acquire)
    }

    /// Whether the shell waits at a prompt with goatty's command-line
    /// widgets bound (the managed zsh with shell integration, #186): then
    /// [`crate::input::LineEdit`] keys work.
    pub fn line_editing(&self) -> bool {
        self.inner.zle.load(Ordering::Relaxed) && self.shell_state() != ShellState::Running
    }

    /// Counts the prompts any shell with shell integration marked so far
    /// (`OSC 133 ; A`): once it's above zero, the shell reads what's typed.
    pub fn prompts_marked(&self) -> u64 {
        self.inner.marked_prompts.load(Ordering::Relaxed)
    }

    /// Counts the prompts with line editing (`zle=1`) so far.
    pub(crate) fn prompt_generation(&self) -> u64 {
        self.inner.prompts.load(Ordering::Relaxed)
    }

    /// What the snapshots carry about the shell.
    pub(crate) fn shell_info(&self) -> crate::snapshot::ShellInfo {
        (self.shell_state(), self.commands_started(), self.inner.zle.load(Ordering::Relaxed))
    }

    /// Whether the shell reported a command that hasn't finished yet (needs
    /// shell integration).
    pub fn command_running(&self) -> bool {
        self.shell_state() == ShellState::Running
    }

    /// Read it with the terminal locked to match the grid.
    pub(crate) fn shell_state(&self) -> ShellState {
        ShellState::from_u8(self.inner.shell.load(Ordering::Relaxed))
    }

    /// Commands started so far (see `Inner::started`).
    pub(crate) fn commands_started(&self) -> u64 {
        self.inner.started.load(Ordering::Relaxed)
    }

    fn set_shell(&self, state: ShellState) {
        self.inner.shell.store(state.to_u8(), Ordering::Relaxed);
    }

    pub fn resize(&self, size: TermSize) {
        let old = self.inner.size.swap(pack(size), Ordering::Relaxed);
        self.inner.cell.store(pack_cell(size), Ordering::Relaxed);
        self.inner.term.lock().resize(size.to_crosswords());
        self.line_map_resized(old >> 16 != size.cols as u32);
    }

    /// The cell size in pixels last given to [`Self::resize`] (0 when
    /// unknown): what images are sized with.
    pub fn cell_size(&self) -> (u16, u16) {
        let p = self.inner.cell.load(Ordering::Relaxed);
        ((p >> 16) as u16, (p & 0xffff) as u16)
    }

    pub fn size(&self) -> (u16, u16) {
        let p = self.inner.size.load(Ordering::Relaxed);
        ((p >> 16) as u16, (p & 0xffff) as u16)
    }

    /// Run `f` with the terminal locked. Keep it short: the I/O thread is
    /// blocked meanwhile. Crate-private so rio-vt types never leak out.
    pub(crate) fn with_term<R>(&self, f: impl FnOnce(&mut Term) -> R) -> R {
        f(&mut self.inner.term.lock())
    }

    pub fn mode(&self) -> TermMode {
        let mut mode = TermMode::of(&self.inner.term.lock());
        if self.inner.win32_input.load(Ordering::Relaxed) {
            mode |= TermMode::WIN32_INPUT_MODE;
        }
        mode
    }

    pub(crate) fn win32_input(&self) -> bool {
        self.inner.win32_input.load(Ordering::Relaxed)
    }

    /// Scrollback lines currently held (primary screen).
    pub fn history_size(&self) -> usize {
        self.inner.term.lock().history_size()
    }

    pub fn title(&self) -> String {
        self.inner.term.lock().title.clone()
    }

    /// How many rows the view is scrolled up from the bottom (0 at the bottom).
    pub fn display_offset(&self) -> usize {
        self.inner.term.lock().display_offset()
    }

    pub fn scroll(&self, delta_lines: i32) {
        self.inner.term.lock().scroll_display(Scroll::Delta(delta_lines));
    }

    /// Show the view `offset` lines up from the bottom (clamped to the
    /// history), as a scrollbar drag sets it.
    pub fn scroll_to_offset(&self, offset: usize) {
        let mut t = self.inner.term.lock();
        let delta = offset.min(t.history_size()) as i64 - t.display_offset() as i64;
        if delta != 0 {
            t.scroll_display(Scroll::Delta(delta as i32));
        }
    }

    pub fn scroll_to_bottom(&self) {
        let mut t = self.inner.term.lock();
        if t.display_offset() != 0 {
            t.scroll_display(Scroll::Bottom);
        }
    }

    // ---- selection -------------------------------------------------------

    /// Start a selection at a *viewport* cell (row 0 = top of what's visible).
    pub fn selection_start(&self, col: usize, row: usize, kind: SelectKind, right_half: bool) {
        let mut t = self.inner.term.lock();
        let pos = viewport_to_grid(&t, col, row);
        let side = if right_half { Side::Right } else { Side::Left };
        let ty = match kind {
            SelectKind::Simple => SelectionType::Simple,
            SelectKind::Word => SelectionType::Semantic,
            SelectKind::Line => SelectionType::Lines,
        };
        t.selection = Some(Selection::new(ty, pos, side));
        t.mark_fully_damaged();
    }

    pub fn selection_update(&self, col: usize, row: usize, right_half: bool) {
        let mut t = self.inner.term.lock();
        let pos = viewport_to_grid(&t, col, row);
        let side = if right_half { Side::Right } else { Side::Left };
        if let Some(sel) = t.selection.as_mut() {
            sel.update(pos, side);
        }
        t.mark_fully_damaged();
    }

    pub fn selection_clear(&self) {
        let mut t = self.inner.term.lock();
        if t.selection.take().is_some() {
            t.mark_fully_damaged();
        }
    }

    pub fn selection_text(&self) -> Option<String> {
        let t = self.inner.term.lock();
        t.selection_to_string().filter(|s| !s.is_empty())
    }

    pub fn has_selection(&self) -> bool {
        let t = self.inner.term.lock();
        t.selection.as_ref().is_some_and(|s| !s.is_empty())
    }

    /// The cells selected now, in reading order. `None` without a selection (or an empty one).
    pub fn selection_range(&self) -> Option<SelectionRange> {
        let t = self.inner.term.lock();
        let range = t.selection.as_ref().and_then(|s| s.to_range(&t))?;
        let cols = t.columns();
        let top = -(t.history_size() as i32);
        let bottom = t.screen_lines() as i32 - 1;
        if range.end.row.0 < top || range.start.row.0 > bottom {
            return None;
        }
        let last_col = cols.saturating_sub(1);
        let mut start = Pos::new(Line(range.start.row.0.clamp(top, bottom)), Column(range.start.col.0.min(last_col)));
        let mut end = Pos::new(Line(range.end.row.0.clamp(top, bottom)), Column(range.end.col.0.min(last_col)));
        expand_wide_ends(&t, &mut start, &mut end);
        let offset = t.display_offset() as i32;
        Some(SelectionRange { start: (start.col.0, start.row.0 + offset), end: (end.col.0, end.row.0 + offset) })
    }

    /// Select from `anchor` to `head` (both included, in either order, viewport coordinates as in
    /// [`SelectionRange`], clamped to the grid including the scrollback). [`Self::selection_update`]
    /// then moves `head`.
    pub fn select_range(&self, anchor: (usize, i32), head: (usize, i32)) {
        let mut t = self.inner.term.lock();
        let mut a = clamp_viewport_to_grid(&t, anchor.0, anchor.1);
        let mut h = clamp_viewport_to_grid(&t, head.0, head.1);
        if a <= h {
            expand_wide_ends(&t, &mut a, &mut h);
        } else {
            expand_wide_ends(&t, &mut h, &mut a);
        }
        let mut sel = Selection::new(SelectionType::Simple, a, Side::Left);
        sel.update(h, Side::Right);
        sel.include_all();
        t.selection = Some(sel);
        t.mark_fully_damaged();
    }
}

pub(crate) fn pack(s: TermSize) -> u32 {
    ((s.cols as u32) << 16) | s.rows as u32
}

pub(crate) fn pack_cell(s: TermSize) -> u32 {
    ((s.cell_width as u32) << 16) | s.cell_height as u32
}

fn on_alt(t: &Term) -> bool {
    TermMode::from_rio(t.mode()).contains(TermMode::ALT_SCREEN)
}

/// Run `f` with the primary screen in `t.grid`, even while the alternate
/// screen is active (rio-vt keeps the inactive grid private). Switching back
/// to the alternate screen clears it, so its grid and selection are saved and
/// restored around `f`. (`swap_alt` also resets the primary grid's
/// `saved_cursor` to `cursor`, which `1049h` already did on entry; `inactive_grid`
/// cannot be accessed without it.)
pub(crate) fn with_primary<R>(t: &mut Term, f: impl FnOnce(&mut Term) -> R) -> R {
    if !TermMode::from_rio(t.mode()).contains(TermMode::ALT_SCREEN) {
        return f(t);
    }
    let alt = t.grid.clone();
    let selection = t.selection.take();
    t.swap_alt();
    let r = f(t);
    // Entering the alternate screen drops its sixel/iTerm2 images (it
    // starts blank); keep them, they're still on it.
    let inactive = &mut t.graphics.kitty_inactive_screen;
    let atlas = (std::mem::take(&mut inactive.atlas_placements), std::mem::take(&mut inactive.atlas_key_refs));
    t.swap_alt();
    (t.graphics.atlas_placements, t.graphics.atlas_key_refs) = atlas;
    t.grid = alt;
    t.selection = selection;
    r
}

fn viewport_to_grid(t: &Term, col: usize, row: usize) -> Pos {
    let offset = t.display_offset() as i32;
    let row = row.min(t.screen_lines().saturating_sub(1));
    let col = col.min(t.columns().saturating_sub(1));
    Pos::new(Line(row as i32 - offset), Column(col))
}

fn clamp_viewport_to_grid(t: &Term, col: usize, row: i32) -> Pos {
    let offset = t.display_offset() as i32;
    let top = -(t.history_size() as i32);
    let bottom = t.screen_lines() as i32 - 1;
    let line = row.saturating_sub(offset).clamp(top, bottom);
    let col = col.min(t.columns().saturating_sub(1));
    Pos::new(Line(line), Column(col))
}

/// Snap reading-order selection endpoints so a wide character at either end is
/// covered completely (leading cell at `start`, trailing spacer at `end`).
fn expand_wide_ends(t: &Term, start: &mut Pos, end: &mut Pos) {
    let cols = t.columns();
    if start.col.0 > 0 && t.grid[start.row][start.col].is_spacer() {
        start.col = Column(start.col.0 - 1);
    }
    if end.col.0 + 1 < cols && t.grid[end.row][end.col].is_wide() && t.grid[end.row][Column(end.col.0 + 1)].is_spacer() {
        end.col = Column(end.col.0 + 1);
    }
}

/// A selection's first and last cell, both included, in viewport coordinates:
/// `(col, row)`, where rows above the viewport are negative and rows below it are `>= rows`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SelectionRange {
    pub start: (usize, i32),
    pub end: (usize, i32),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SelectKind {
    Simple,
    Word,
    Line,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn term(cols: u16, rows: u16) -> Terminal {
        Terminal::new(TermSize::new(cols, rows), false, Arc::new(Palette::default())).0
    }

    #[test]
    fn selection_range_simple_word_and_line() {
        let t = term(20, 4);
        t.feed(b"hello world\r\nsecond line");

        assert_eq!(t.selection_range(), None);

        // Empty simple selection (click without drag).
        t.selection_start(2, 0, SelectKind::Simple, false);
        assert_eq!(t.selection_range(), None);

        // Simple selection across "llo wo".
        t.selection_update(7, 0, true);
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (2, 0), end: (7, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("llo wo"));

        // Word selection expands to the whole word "world".
        t.selection_start(8, 0, SelectKind::Word, false);
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (6, 0), end: (10, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("world"));

        // Line selection expands to the entire row.
        t.selection_start(3, 1, SelectKind::Line, false);
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (0, 1), end: (19, 1) }));
        assert_eq!(t.selection_text().as_deref(), Some("second line\n"));

        t.selection_clear();
        assert_eq!(t.selection_range(), None);
    }

    #[test]
    fn select_range_anchor_before_equal_and_after_head() {
        let t = term(20, 4);
        t.feed(b"abcdef\r\nghijkl");

        // Forward (anchor < head).
        t.select_range((1, 0), (4, 0));
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (1, 0), end: (4, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("bcde"));

        // Single cell (anchor == head).
        t.select_range((2, 0), (2, 0));
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (2, 0), end: (2, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("c"));

        // Reversed (anchor > head): reported in reading order, both included.
        t.select_range((3, 1), (2, 0));
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (2, 0), end: (3, 1) }));
        assert_eq!(t.selection_text().as_deref(), Some("cdef\nghij"));
    }

    #[test]
    fn selection_above_viewport_and_after_output_and_user_scroll() {
        let t = term(20, 4);
        for i in 0..8 {
            if i > 0 {
                t.feed(b"\r\n");
            }
            t.feed(format!("line {i}").as_bytes());
        }
        // History has lines 0..4; viewport shows lines 4..8.
        // Select from "line 2" (row -2) through "line 4" (row 0).
        t.select_range((0, -2), (5, 0));
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (0, -2), end: (5, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("line 2\nline 3\nline 4"));

        // User scrolls up by 2: lines 2..6 are in view, so rows shift down by +2.
        t.scroll(2);
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (0, 0), end: (5, 2) }));
        assert_eq!(t.selection_text().as_deref(), Some("line 2\nline 3\nline 4"));

        // Scroll up 2 more (to top): selection ends at row 4 (>= rows, below viewport).
        t.scroll(2);
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (0, 2), end: (5, 4) }));
        assert_eq!(t.selection_text().as_deref(), Some("line 2\nline 3\nline 4"));

        // Back to bottom, select on-screen "line 5" (row 1), then let output scroll it up.
        t.scroll_to_bottom();
        t.select_range((0, 1), (5, 1));
        assert_eq!(t.selection_text().as_deref(), Some("line 5"));

        t.feed(b"\r\nline 8\r\nline 9");
        // Output scrolled 2 rows up, so row 1 moved to row -1 (above viewport).
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (0, -1), end: (5, -1) }));
        assert_eq!(t.selection_text().as_deref(), Some("line 5"));
    }

    #[test]
    fn selection_wide_characters_at_ends() {
        let t = term(20, 4);
        // Columns: 0='a', 1..=2='中', 3='b', 4..=5='文', 6='c'
        t.feed("a中b文c".as_bytes());

        // Start on trailing spacer of '中' (col 2), end on leading cell of '文' (col 4).
        t.select_range((2, 0), (4, 0));
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (1, 0), end: (5, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("中b文"));

        // Reversed (anchor > head) landing on wide-char halves.
        t.select_range((4, 0), (2, 0));
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (1, 0), end: (5, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("中b文"));

        // Single wide character from either half.
        t.select_range((1, 0), (1, 0));
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (1, 0), end: (2, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("中"));

        t.select_range((2, 0), (2, 0));
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (1, 0), end: (2, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("中"));

        // Same agreement for mouse-style selection_start + selection_update.
        t.selection_start(2, 0, SelectKind::Simple, false);
        t.selection_update(4, 0, true);
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (1, 0), end: (5, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("中b文"));
    }

    #[test]
    fn select_range_clamps_to_grid_and_scrollback() {
        let t = term(10, 4);
        for i in 0..6 {
            if i > 0 {
                t.feed(b"\r\n");
            }
            t.feed(format!("r{i}").as_bytes());
        }
        // History == 2 (rows -2, -1); screen rows 0..4; cols 0..10.
        t.select_range((0, i32::MIN), (usize::MAX, i32::MAX));
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (0, -2), end: (9, 3) }));
        assert_eq!(t.selection_text().as_deref(), Some("r0\nr1\nr2\nr3\nr4\nr5"));
    }

    #[test]
    fn selection_update_after_select_range_moves_head() {
        let t = term(20, 4);
        t.feed(b"0123456789");

        // Forward: anchor=2, head=5, then move head to 7.
        t.select_range((2, 0), (5, 0));
        assert_eq!(t.selection_text().as_deref(), Some("2345"));
        t.selection_update(7, 0, true);
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (2, 0), end: (7, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("234567"));

        // Reversed: anchor=6, head=3, then move head left to 1.
        t.select_range((6, 0), (3, 0));
        assert_eq!(t.selection_text().as_deref(), Some("3456"));
        t.selection_update(1, 0, false);
        assert_eq!(t.selection_range(), Some(SelectionRange { start: (1, 0), end: (6, 0) }));
        assert_eq!(t.selection_text().as_deref(), Some("123456"));
    }
}
