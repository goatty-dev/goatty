//! Local echo prediction (mosh-style, #16): show what the user types
//! before the host echoes it, so typing feels instant on slow links.
//!
//! The [`Predictor`] guesses where typed characters land on the client's
//! mirror [`Terminal`] and overlays them on the [`Frame`] the renderer
//! draws, underlined if they'll stand there for a while. When the host's output arrives, each guess is checked
//! against the real grid: a match is dropped (the real cell now shows it),
//! a mismatch drops every guess. Nothing is ever written to the terminal
//! itself, so a wrong guess can't corrupt it.
//!
//! Guesses are grouped in *epochs*. Any input we can't predict (Enter,
//! arrows, control keys, escape sequences) starts a new one. A new epoch is
//! *tentative*: its guesses stay hidden until the host echoes one of them.
//! So at a password prompt (echo off) nothing typed is ever shown. An epoch
//! is trusted right away only when the shell says it's at a prompt with its
//! line editor running (goatty's managed zsh, `OSC 7337;zle=1`), that prompt
//! is newer than the last unpredictable input (a key bound to a widget may
//! read a secret without echo while zle stays on), nothing we sent earlier
//! still waits for a reaction, and no shown guess was wrong since the host
//! last confirmed one.
//!
//! Guesses typed after unpredictable input can't be confirmed before the
//! host reacted to it: until then the cursor they were placed at is stale,
//! and an echo meant for an earlier guess could seem to confirm them.
//!
//! The caller decides when to predict at all (a slow link, not in the alt
//! screen) and feeds every input chunk and every output chunk through here.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use rio_vt::crosswords::pos::{Column, Line};

use crate::{CellFlags, Frame, TermMode, Terminal};

/// One guessed cell (either a predicted inserted character or a predicted
/// backspace erasure of an already-confirmed cell).
#[derive(Debug, Clone, Copy)]
struct Guess {
    /// Screen row (0 = top of the screen, independent of scrolling).
    row: usize,
    col: usize,
    ch: char,
    /// True when this guess represents a predicted Backspace erasing an
    /// already-confirmed cell (drawn as plain space without underline).
    erased: bool,
    epoch: u64,
    /// Order of creation, for the fence below.
    seq: u64,
    /// Optional v21 `InputV2::seq` linking this guess to `ServerMsg::InputAck`.
    input_seq: Option<u64>,
    sent: Instant,
    deadline: Instant,
}

/// Waiting for the host to react to input we couldn't predict.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Fence {
    /// Nothing in flight.
    Clear,
    /// Guesses up to `seq` must be resolved first (their echo comes
    /// before the reaction to the unpredictable input).
    Guesses(u64),
    /// Then any further output counts as the reaction.
    Output,
}

impl Fence {
    fn clear(self) -> bool {
        self == Fence::Clear
    }
}

#[derive(Debug, Clone)]
pub struct Predictor {
    guesses: Vec<Guess>,
    epoch: u64,
    /// Epochs up to here are shown (one of their guesses was confirmed, or
    /// they were trusted when they started).
    shown_epoch: u64,
    /// The epoch was decided to be tentative or trusted already.
    decided: bool,
    /// The next guess goes at the real cursor, not after the last guess.
    from_cursor: bool,
    fence: Fence,
    /// The last guess made before the last unpredictable input: later
    /// ones wait for the fence.
    barrier: u64,
    /// The prompt (`Terminal::prompt_generation`) that last got
    /// unpredictable input: it isn't trusted any more.
    spoiled_prompt: Option<u64>,
    /// Predicted cursor `(row, col)` from safe Left/Right movement before the
    /// host echoes the cursor move, plus its `input_seq` and expiry deadline
    /// so un-echoed cursor moves (e.g. Left at start of line) never stick (M-f).
    pred_cursor: Option<(usize, usize)>,
    pred_cursor_seq: Option<u64>,
    pred_cursor_deadline: Option<Instant>,
    /// A shown guess was wrong: trust nothing until the host confirms one.
    glitch: bool,
    seq: u64,
    /// Guesses are drawn. Off, they are still checked, which measures
    /// [`Self::echo_delay`].
    visible: bool,
    /// Guesses are underlined right away, not only once their echo is late.
    marked: bool,
    /// The last times from typing a character to its echo.
    echoes: VecDeque<Duration>,
    /// Guesses the host confirmed / that turned out wrong (for tests and
    /// statistics).
    pub confirmed: u64,
    pub wrong: u64,
}

impl Default for Predictor {
    fn default() -> Self {
        Self::new()
    }
}

/// Echoes [`Predictor::echo_delay`] is the median of: a few, so that it follows
/// a link that got slower or faster within as many keys.
const ECHOES: usize = 7;

/// A guess that stands this long is underlined, however fast the host was.
const LATE: Duration = Duration::from_millis(250);

/// What a chunk of input means to the predictor.
enum Typed {
    /// Printable, single-width characters (raw UTF-8 or decoded Kitty CSI-u).
    Chars(String),
    /// One Backspace (DEL, BS, or Kitty CSI-u 127).
    Backspace,
    /// Cursor left (safe editing key: does not spoil `zle=1` prompt trust).
    Left,
    /// Cursor right (safe editing key: does not spoil `zle=1` prompt trust).
    Right,
    /// Other safe line-editing key (`Home`, `End`, `Delete`): fences pending
    /// guesses without spoiling `zle=1` prompt trust.
    SafeEdit,
    /// Anything else (Enter, Esc, Tab, Ctrl+..., custom widgets): fences AND
    /// spoils the current prompt so secret-reading widgets never leak.
    Other,
}

/// Decode a Kitty CSI-u sequence (`\x1b[code[:shifted][;mods[:event]][;text]u`)
/// or Kitty functional arrow/delete into a [`Typed`] event. Rejects Ctrl/Alt/Super
/// modifiers and key-release (`:3`) events.
fn decode_kitty(bytes: &[u8]) -> Option<Typed> {
    let body = bytes.strip_prefix(b"\x1b[")?;
    let (&last, rest) = body.split_last()?;
    let s = std::str::from_utf8(rest).ok()?;
    match last {
        b'u' => {
            let mut parts = s.split(';');
            let key_part = parts.next()?;
            let mods_part = parts.next();
            let text_part = parts.next();

            let mut mod_bits = 1u32;
            if let Some(mp) = mods_part {
                let mut ms = mp.split(':');
                if let Some(m_str) = ms.next()
                    && !m_str.is_empty()
                {
                    mod_bits = m_str.parse::<u32>().ok()?;
                }
                if let Some(ev_str) = ms.next()
                    && ev_str == "3"
                {
                    // Release event: ignore for prediction (never spoil).
                    return None;
                }
            }
            // Only unshifted (1) or Shift-only (2) produce predictable characters.
            let shift = mod_bits == 2;
            if mod_bits != 1 && mod_bits != 2 {
                return Some(Typed::Other);
            }
            let mut ks = key_part.split(':');
            let base_code = ks.next()?.parse::<u32>().ok()?;
            let shifted_code = ks.next().and_then(|v| v.parse::<u32>().ok());
            if base_code == 127 && !shift {
                return Some(Typed::Backspace);
            }
            if let Some(tp) = text_part
                && !tp.is_empty()
            {
                let mut text = String::new();
                for cp in tp.split(':') {
                    let c = char::from_u32(cp.parse::<u32>().ok()?)?;
                    if !predictable(c) {
                        return Some(Typed::Other);
                    }
                    text.push(c);
                }
                if !text.is_empty() {
                    return Some(Typed::Chars(text));
                }
            }
            let code = if shift { shifted_code.unwrap_or(base_code) } else { base_code };
            let mut ch = char::from_u32(code)?;
            if shift && shifted_code.is_none() && ch.is_ascii_lowercase() {
                ch = ch.to_ascii_uppercase();
            }
            if predictable(ch) { Some(Typed::Chars(ch.to_string())) } else { Some(Typed::Other) }
        }
        b'D' if s == "1;1" || s == "1;1:1" || s == "1;1:2" => Some(Typed::Left),
        b'C' if s == "1;1" || s == "1;1:1" || s == "1;1:2" => Some(Typed::Right),
        b'H' | b'F' if s == "1;1" || s == "1;1:1" || s == "1;1:2" => Some(Typed::SafeEdit),
        b'~' if s == "3" || s == "3;1" || s == "3;1:1" || s == "3;1:2" => Some(Typed::SafeEdit),
        _ => None,
    }
}

/// Strictly match a Kitty keyboard protocol key-release CSI sequence (event
/// type `:3` on a pure CSI parameter sequence ending in `A..=Z | ~ | u`),
/// never matching bracketed pastes such as `\x1b[200~12:30\x1b[201~`.
fn is_kitty_release(bytes: &[u8]) -> bool {
    if bytes.starts_with(b"\x1b[200~") || bytes.len() < 6 || !bytes.starts_with(b"\x1b[") {
        return false;
    }
    let last = *bytes.last().unwrap();
    if !(last.is_ascii_uppercase() || last == b'~' || last == b'u') {
        return false;
    }
    let body = &bytes[2..bytes.len() - 1];
    if !body.iter().all(|b| b.is_ascii_digit() || *b == b';' || *b == b':') {
        return false;
    }
    // Event type is the sub-parameter after `:` in the 2nd `;`-separated field.
    let Ok(s) = std::str::from_utf8(body) else { return false };
    let mut parts = s.split(';');
    let _key = parts.next();
    let Some(mod_part) = parts.next() else { return false };
    mod_part.split(':').nth(1) == Some("3")
}

fn classify(bytes: &[u8]) -> Option<Typed> {
    if bytes == b"\x7f" || bytes == b"\x08" {
        return Some(Typed::Backspace);
    }
    if matches!(bytes, b"\x1b[D" | b"\x1bOD") {
        return Some(Typed::Left);
    }
    if matches!(bytes, b"\x1b[C" | b"\x1bOC") {
        return Some(Typed::Right);
    }
    if matches!(bytes, b"\x1b[H" | b"\x1bOH" | b"\x1b[F" | b"\x1bOF" | b"\x1b[3~" | b"\x01" | b"\x05") {
        return Some(Typed::SafeEdit);
    }
    if bytes.starts_with(b"\x1b[") {
        if bytes.starts_with(b"\x1b[200~") {
            return Some(Typed::Other);
        }
        if let Some(decoded) = decode_kitty(bytes) {
            return Some(decoded);
        }
        if is_kitty_release(bytes) {
            return None;
        }
        return Some(Typed::Other);
    }
    match std::str::from_utf8(bytes) {
        Ok(s) if !s.is_empty() && s.chars().all(predictable) => Some(Typed::Chars(s.to_string())),
        _ => Some(Typed::Other),
    }
}

/// Characters we know take exactly one cell and combine with nothing:
/// ASCII, Latin-1, Latin Extended, Greek and Cyrillic letters.
fn predictable(c: char) -> bool {
    matches!(c, ' '..='~' | '\u{a0}'..='\u{24f}' | '\u{370}'..='\u{4ff}') && c != '\u{ad}'
}

impl Predictor {
    pub fn new() -> Self {
        Self {
            guesses: Vec::new(),
            epoch: 1,
            shown_epoch: 0,
            decided: false,
            from_cursor: true,
            fence: Fence::Clear,
            barrier: 0,
            spoiled_prompt: None,
            pred_cursor: None,
            pred_cursor_seq: None,
            pred_cursor_deadline: None,
            glitch: false,
            seq: 0,
            visible: true,
            marked: true,
            echoes: VecDeque::new(),
            confirmed: 0,
            wrong: 0,
        }
    }

    /// Forget every guess (prediction got turned off, the screen was
    /// resized, the link dropped). The next input starts a tentative epoch.
    /// Input still waiting for the host's reaction keeps waiting: only
    /// output resolves the fence.
    pub fn reset(&mut self) {
        self.guesses.clear();
        self.clear_pred_cursor();
        self.new_epoch();
    }

    fn clear_pred_cursor(&mut self) {
        self.pred_cursor = None;
        self.pred_cursor_seq = None;
        self.pred_cursor_deadline = None;
    }

    /// Record input that was sent (or queued for offline replay) without being
    /// predicted (e.g. while disconnected or while the cursor was hidden),
    /// fencing and spoiling the prompt so a subsequent password cannot leak (H4).
    pub fn fence_unpredicted(&mut self, term: &Terminal, bytes: &[u8]) {
        if classify(bytes).is_none() {
            return;
        }
        self.guesses.clear();
        self.clear_pred_cursor();
        self.unpredictable(term, true);
    }

    fn new_epoch(&mut self) {
        self.epoch += 1;
        self.decided = false;
        self.from_cursor = true;
    }

    /// Draw guesses or only check them. Switching forgets the guesses
    /// made so far (they were made under the other choice).
    pub fn set_visible(&mut self, on: bool) {
        if on != self.visible {
            self.visible = on;
            self.reset();
            // Wrong guesses nobody saw don't count.
            self.glitch = false;
        }
    }

    /// Underline guesses right away (`true`), or only those still there when
    /// something is drawn [`LATE`]: for a host that answers soon the line
    /// would only flicker.
    pub fn set_marked(&mut self, on: bool) {
        self.marked = on;
    }

    /// Whether any guess is shown.
    pub fn showing(&self) -> bool {
        self.visible && (self.guesses.iter().any(|g| g.epoch <= self.shown_epoch) || self.pred_cursor.is_some())
    }

    /// How long the host takes to echo a typed character (the median of the
    /// last few, which one hiccup of the Wi-Fi doesn't move), once one was
    /// echoed. Unlike the link's round trip it includes a slow host and an
    /// `ssh` running inside the session.
    pub fn echo_delay(&self) -> Option<Duration> {
        let mut all: Vec<Duration> = self.echoes.iter().copied().collect();
        all.sort_unstable();
        all.get(all.len().saturating_sub(1) / 2).copied()
    }

    fn sample_echo(&mut self, d: Duration) {
        if self.echoes.len() == ECHOES {
            self.echoes.pop_front();
        }
        self.echoes.push_back(d);
    }

    /// When the oldest guess or cursor prediction gives up waiting for its
    /// echo; call [`Self::expire`] then.
    pub fn deadline(&self) -> Option<Instant> {
        let g = self.guesses.iter().map(|g| g.deadline).min();
        match (g, self.pred_cursor_deadline) {
            (Some(a), Some(b)) => Some(a.min(b)),
            (a, b) => a.or(b),
        }
    }

    /// Input sent to the host (`bytes` as written, one key or paste per
    /// call). `timeout`: how long to wait for an echo (a few round trips).
    pub fn input(&mut self, term: &Terminal, bytes: &[u8], now: Instant, timeout: Duration) {
        self.input_with_seq(term, bytes, None, now, timeout);
    }

    /// Like [`Self::input`], attaching an optional v21 `input_seq` so
    /// [`Self::on_input_ack`] can confirm or clear predictions without relying
    /// purely on wall-clock timers across 3G jitter.
    pub fn input_with_seq(&mut self, term: &Terminal, bytes: &[u8], input_seq: Option<u64>, now: Instant, timeout: Duration) {
        let mode = term.mode();
        let Some(typed) = classify(bytes) else {
            return;
        };
        // Mosh++ TUI safety gate: never predict when the cursor is hidden
        // (menus, htop, less, spinners), AND still fence + spoil the prompt
        // so Enter/commands typed while the cursor is hidden cannot let a
        // subsequent password leak once the cursor reappears (H4).
        if !mode.contains(TermMode::SHOW_CURSOR) {
            self.guesses.clear();
            self.clear_pred_cursor();
            self.unpredictable(term, true);
            return;
        }
        let in_tui = mode.intersects(TermMode::ALT_SCREEN | TermMode::KITTY_KEYBOARD);
        let trusted_prompt =
            !in_tui && !self.glitch && self.fence.clear() && term.line_editing() && self.spoiled_prompt != Some(term.prompt_generation());

        match typed {
            Typed::Chars(text) => {
                self.clear_pred_cursor();
                if !self.decided {
                    self.decided = true;
                    // In TUIs (`ALT_SCREEN | KITTY_KEYBOARD`), every new epoch
                    // starts tentative until 1 char confirms at the cursor.
                    if trusted_prompt {
                        self.shown_epoch = self.epoch;
                    }
                }
                let (row, mut col, cols) = match (self.from_cursor, self.guesses.last()) {
                    (false, Some(g)) if !g.erased => (g.row, g.col + 1, term.size().0 as usize),
                    (false, Some(g)) if g.erased => (g.row, g.col, term.size().0 as usize),
                    _ => term.with_term(|t| (t.grid.cursor.pos.row.0.max(0) as usize, t.grid.cursor.pos.col.0, t.columns())),
                };
                self.from_cursor = false;
                for ch in text.chars() {
                    // Wrapping depends on the application: stop at the
                    // last column and wait for the host.
                    if col + 1 >= cols {
                        self.unpredictable(term, true);
                        return;
                    }
                    self.seq += 1;
                    self.guesses.push(Guess {
                        row,
                        col,
                        ch,
                        erased: false,
                        epoch: self.epoch,
                        seq: self.seq,
                        input_seq,
                        sent: now,
                        deadline: now + timeout,
                    });
                    col += 1;
                }
            }
            Typed::Backspace => match self.guesses.last() {
                // Taking back an unechoed inserted guess: host echoes both and
                // the cell ends up as before.
                Some(g) if !self.from_cursor && g.epoch == self.epoch && !g.erased => {
                    self.guesses.pop();
                }
                _ => {
                    // Backspace into already-confirmed cells on the current line
                    // (only when this epoch is already trusted/shown and col > 0).
                    let (row, cur_col) = match (self.from_cursor, self.guesses.last()) {
                        (false, Some(g)) if g.erased => (g.row, g.col),
                        _ => term.with_term(|t| (t.grid.cursor.pos.row.0.max(0) as usize, t.grid.cursor.pos.col.0)),
                    };
                    if !self.decided && trusted_prompt {
                        self.decided = true;
                        self.shown_epoch = self.epoch;
                    }
                    let shown_now = self.epoch <= self.shown_epoch;
                    if shown_now && cur_col > 0 {
                        self.clear_pred_cursor();
                        self.from_cursor = false;
                        self.seq += 1;
                        self.guesses.push(Guess {
                            row,
                            col: cur_col - 1,
                            ch: ' ',
                            erased: true,
                            epoch: self.epoch,
                            seq: self.seq,
                            input_seq,
                            sent: now,
                            deadline: now + timeout,
                        });
                    } else {
                        // Safe editing key: fence without spoiling `zle=1` prompt.
                        self.unpredictable(term, false);
                    }
                }
            },
            Typed::Left => {
                if self.guesses.is_empty() && (trusted_prompt || self.epoch <= self.shown_epoch) {
                    let (row, col) = self
                        .pred_cursor
                        .unwrap_or_else(|| term.with_term(|t| (t.grid.cursor.pos.row.0.max(0) as usize, t.grid.cursor.pos.col.0)));
                    if col > 0 {
                        self.pred_cursor = Some((row, col - 1));
                        self.pred_cursor_seq = input_seq;
                        self.pred_cursor_deadline = Some(now + timeout);
                    }
                }
                self.unpredictable(term, false);
            }
            Typed::Right => {
                if self.guesses.is_empty() && (trusted_prompt || self.epoch <= self.shown_epoch) {
                    let cols = term.size().0 as usize;
                    let (row, col) = self
                        .pred_cursor
                        .unwrap_or_else(|| term.with_term(|t| (t.grid.cursor.pos.row.0.max(0) as usize, t.grid.cursor.pos.col.0)));
                    if col + 1 < cols {
                        self.pred_cursor = Some((row, col + 1));
                        self.pred_cursor_seq = input_seq;
                        self.pred_cursor_deadline = Some(now + timeout);
                    }
                }
                self.unpredictable(term, false);
            }
            Typed::SafeEdit => {
                self.clear_pred_cursor();
                self.unpredictable(term, false);
            }
            Typed::Other => {
                self.clear_pred_cursor();
                self.unpredictable(term, true);
            }
        }
    }

    /// Input whose effect we can't fully guess: wait for the host's reaction.
    /// `spoil`: true for general unpredictable input (Enter, Esc, Tab, Ctrl+...,
    /// custom widgets) so secret-reading widgets cannot leak; false for safe
    /// cursor/editing keys (`Left`, `Right`, `Home`, `End`, `Backspace`, `Delete`).
    fn unpredictable(&mut self, term: &Terminal, spoil: bool) {
        self.new_epoch();
        self.barrier = self.seq;
        self.fence = if self.guesses.iter().any(|g| g.seq <= self.barrier) { Fence::Guesses(self.seq) } else { Fence::Output };
        if spoil {
            self.spoiled_prompt = Some(term.prompt_generation());
        }
    }

    /// Daemon acknowledged `InputV2` up to `ack_seq` (after `ECHO_ACK_DELAY` on
    /// `Lane::Session`, so any resulting echo output was already fed to `term`).
    /// Any guess with `input_seq <= ack_seq` still unresolved was genuinely not
    /// echoed by the remote program (password prompt, vim normal mode, etc.).
    /// Returns `true` if a visible prediction disappeared (caller should redraw).
    pub fn on_input_ack(&mut self, _term: &Terminal, ack_seq: u64, _now: Instant) -> bool {
        let mut changed = false;
        if self.pred_cursor.is_some() && self.pred_cursor_seq.is_none_or(|s| s <= ack_seq) {
            let was_vis = self.visible;
            self.clear_pred_cursor();
            changed |= was_vis;
        }
        let stale = self.guesses.iter().any(|g| g.input_seq.is_some_and(|s| s <= ack_seq));
        if !stale {
            return changed;
        }
        let was_showing = self.showing();
        if self.visible && self.guesses.iter().any(|g| g.input_seq.is_some_and(|s| s <= ack_seq) && g.epoch <= self.shown_epoch) {
            self.wrong += 1;
            self.glitch = true;
        }
        self.guesses.clear();
        self.clear_pred_cursor();
        self.new_epoch();
        if matches!(self.fence, Fence::Guesses(_)) {
            self.fence = Fence::Output;
        }
        was_showing || changed
    }

    /// The host's output was fed into `term`: check the guesses against it.
    pub fn output(&mut self, term: &Terminal, now: Instant) {
        self.clear_pred_cursor();
        // Checked before this chunk resolves guesses: the reaction comes in
        // a later chunk than the last echo before it.
        if self.fence == Fence::Output {
            self.fence = Fence::Clear;
        }
        if !self.guesses.is_empty() {
            let shown = self.shown_epoch;
            // Before the host reacted to unpredictable input, guesses typed
            // after it can't be checked.
            let (fenced, barrier) = (!self.fence.clear(), self.barrier);
            let mut failed = None;
            let mut confirmed_epoch = None;
            let mut echoed = None;
            term.with_term(|t| {
                let cur = t.grid.cursor.pos;
                let (crow, ccol) = (cur.row.0, cur.col.0);
                let rows = t.screen_lines();
                self.guesses.retain(|g| {
                    if failed.is_some() {
                        return true;
                    }
                    if g.row >= rows || crow != g.row as i32 {
                        // The cursor left the line (a new prompt, output,
                        // a redraw): what's left can't be checked.
                        failed = Some(false);
                        return true;
                    }
                    if fenced && g.seq > barrier {
                        return true;
                    }
                    if g.erased {
                        if ccol > g.col {
                            return true;
                        }
                        let ch = t.grid[Line(g.row as i32)][Column(g.col)].c();
                        if ch == ' ' || ch == '\0' {
                            self.confirmed += 1;
                            echoed = Some(g.sent);
                            confirmed_epoch = Some(confirmed_epoch.unwrap_or(0).max(g.epoch));
                            false
                        } else {
                            failed = Some(g.epoch <= shown);
                            true
                        }
                    } else {
                        if ccol <= g.col {
                            return true;
                        }
                        let ch = t.grid[Line(g.row as i32)][Column(g.col)].c();
                        if ch == g.ch {
                            self.confirmed += 1;
                            echoed = Some(g.sent);
                            confirmed_epoch = Some(confirmed_epoch.unwrap_or(0).max(g.epoch));
                            false
                        } else {
                            failed = Some(g.epoch <= shown);
                            true
                        }
                    }
                });
            });
            if let Some(sent) = echoed {
                self.sample_echo(now.saturating_duration_since(sent));
            }
            if let Some(e) = confirmed_epoch
                && e > self.shown_epoch
            {
                // The host echoes this epoch's typing: show the rest, and
                // trust it again.
                self.shown_epoch = e;
                self.glitch = false;
            }
            if let Some(was_shown) = failed {
                if was_shown {
                    self.wrong += 1;
                    self.glitch = true;
                }
                self.guesses.clear();
                self.new_epoch();
            }
        }
        if let Fence::Guesses(seq) = self.fence
            && self.guesses.first().is_none_or(|g| g.seq > seq)
        {
            self.fence = Fence::Output;
        }
    }

    /// Drop guesses (and predicted cursor moves) whose echo didn't come in
    /// time. Returns whether anything shown disappeared (redraw).
    pub fn expire(&mut self, now: Instant) -> bool {
        let mut cursor_expired = false;
        if self.pred_cursor.is_some() && self.pred_cursor_deadline.is_some_and(|d| d <= now) {
            self.clear_pred_cursor();
            cursor_expired = self.visible;
        }
        if !self.guesses.iter().any(|g| g.deadline <= now) {
            return cursor_expired;
        }
        let shown = self.showing();
        if self.visible && self.guesses.iter().any(|g| g.deadline <= now && g.epoch <= self.shown_epoch) {
            // A shown guess never got its echo: the host does something
            // else with what we type.
            self.wrong += 1;
            self.glitch = true;
        }
        self.guesses.clear();
        self.clear_pred_cursor();
        self.new_epoch();
        if matches!(self.fence, Fence::Guesses(_)) {
            self.fence = Fence::Output;
        }
        shown || cursor_expired
    }

    /// Draw the shown guesses and the cursor after them.
    pub fn overlay(&self, frame: &mut Frame) {
        self.overlay_at(frame, Instant::now());
    }

    fn overlay_at(&self, frame: &mut Frame, now: Instant) {
        if !self.visible || !frame.mode.contains(TermMode::SHOW_CURSOR) {
            return;
        }
        let mut cursor = self.pred_cursor.map(|(r, c)| (r + frame.display_offset, c));
        for g in self.guesses.iter().filter(|g| g.epoch <= self.shown_epoch) {
            let row = g.row + frame.display_offset;
            if row >= frame.rows || g.col >= frame.cols {
                continue;
            }
            let cell = &mut frame.cells[(frame.above + row) * frame.cols + g.col];
            cell.ch = g.ch;
            cell.extra = 0;
            let mut flags = if !g.erased && (self.marked || now.saturating_duration_since(g.sent) >= LATE) {
                CellFlags::UNDERLINE
            } else {
                CellFlags::empty()
            };
            for keep in [CellFlags::BOLD, CellFlags::ITALIC, CellFlags::DIM] {
                if cell.flags.contains(keep) {
                    flags |= keep;
                }
            }
            cell.flags = flags;
            cursor = Some((row, if g.erased { g.col } else { g.col + 1 }));
        }
        if let (Some((row, col)), Some(cur)) = (cursor, frame.cursor.as_mut())
            && row < frame.rows
        {
            cur.row = row;
            cur.col = col.min(frame.cols - 1);
            cur.wide = false;
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use super::*;
    use crate::{Palette, TermSize};

    const T: Duration = Duration::from_secs(1);

    fn term() -> Terminal {
        Terminal::new(TermSize::new(20, 5), false, Arc::new(Palette::default())).0
    }

    /// A prompt from goatty's managed zsh: line editor bound.
    fn zle_prompt(t: &Terminal) {
        t.feed(b"\x1b]133;A\x07$ \x1b]7337;zle=1\x07");
    }

    fn shown(p: &Predictor, t: &Terminal) -> String {
        let mut f = Frame::default();
        t.snapshot_into(&mut f);
        p.overlay(&mut f);
        f.row(0).iter().filter(|c| c.flags.contains(CellFlags::UNDERLINE)).map(|c| c.ch).collect()
    }

    fn cursor(p: &Predictor, t: &Terminal) -> (usize, usize) {
        let mut f = Frame::default();
        t.snapshot_into(&mut f);
        p.overlay(&mut f);
        let c = f.cursor.unwrap();
        (c.row, c.col)
    }

    fn feed(p: &mut Predictor, t: &Terminal, bytes: &[u8]) {
        t.feed(bytes);
        p.output(t, Instant::now());
    }

    #[test]
    fn trusted_at_a_zle_prompt_and_confirmed_by_the_echo() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        p.input(&t, b"l", now, T);
        p.input(&t, b"s", now, T);
        assert_eq!(shown(&p, &t), "ls");
        assert_eq!(cursor(&p, &t), (0, 4));
        feed(&mut p, &t, b"l");
        assert_eq!(shown(&p, &t), "s");
        feed(&mut p, &t, b"s");
        assert_eq!(shown(&p, &t), "");
        assert_eq!((p.confirmed, p.wrong), (2, 0));
    }

    #[test]
    fn hidden_until_the_host_echoes_without_shell_integration() {
        let t = term();
        t.feed(b"$ ");
        let mut p = Predictor::new();
        let now = Instant::now();
        p.input(&t, b"a", now, T);
        p.input(&t, b"b", now, T);
        assert_eq!(shown(&p, &t), "");
        feed(&mut p, &t, b"a");
        // The host echoes: the rest of the epoch shows.
        assert_eq!(shown(&p, &t), "b");
        p.input(&t, b"c", now, T);
        assert_eq!(shown(&p, &t), "bc");
    }

    #[test]
    fn password_prompts_never_show_what_is_typed() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        for b in [&b"s"[..], b"u", b"d", b"o"] {
            p.input(&t, b, now, T);
        }
        feed(&mut p, &t, b"sudo");
        p.input(&t, b"\r", now, T);
        // The command runs and asks for a password, echo off.
        feed(&mut p, &t, b"\r\n\x1b]133;C\x07[sudo] password: ");
        for b in [&b"h"[..], b"u", b"n", b"t", b"e", b"r"] {
            p.input(&t, b, now, T);
            assert_eq!(shown(&p, &t), "");
        }
        // No echo ever comes; the guesses time out unseen.
        assert!(!p.expire(now + T));
        assert_eq!(p.wrong, 0);
    }

    #[test]
    fn a_wrong_guess_drops_everything_and_stops_trusting() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        p.input(&t, b"j", now, T);
        p.input(&t, b"k", now, T);
        assert_eq!(shown(&p, &t), "jk");
        // The application did something else with the keys.
        feed(&mut p, &t, b"xy");
        assert_eq!(shown(&p, &t), "");
        assert_eq!(p.wrong, 1);
        // Not trusted any more, even at a zle prompt…
        p.input(&t, b"a", now, T);
        assert_eq!(shown(&p, &t), "");
        // …until the host confirms a guess.
        feed(&mut p, &t, b"a");
        p.input(&t, b"b", now, T);
        assert_eq!(shown(&p, &t), "b");
    }

    #[test]
    fn unpredictable_input_waits_for_the_hosts_reaction() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        p.input(&t, b"a", now, T);
        p.input(&t, b"\x1b[D", now, T); // Left
        p.input(&t, b"b", now, T);
        // `b`'s place depends on how the host handles Left: hidden.
        assert_eq!(shown(&p, &t), "a");
        feed(&mut p, &t, b"a");
        // The echo of `a` isn't the reaction to Left yet.
        let mut early = p.clone();
        early.input(&t, b"c", now, T);
        assert_eq!(shown(&early, &t), "");
        // zsh moves left, then inserts `b` before `a`.
        feed(&mut p, &t, b"\x08");
        feed(&mut p, &t, b"ba\x08");
        assert_eq!(p.wrong, 0);
        // `b` waited for the reaction to Left, then its echo confirmed it:
        // the rest of its epoch shows, at the real cursor.
        p.input(&t, b"c", now, T);
        assert_eq!(shown(&p, &t), "c");
        assert_eq!(cursor(&p, &t), (0, 4));
    }

    #[test]
    fn backspace_takes_back_an_unechoed_guess() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        p.input(&t, b"a", now, T);
        p.input(&t, b"b", now, T);
        p.input(&t, b"\x7f", now, T);
        assert_eq!(shown(&p, &t), "a");
        assert_eq!(cursor(&p, &t), (0, 3));
        feed(&mut p, &t, b"ab\x08 \x08");
        assert_eq!(shown(&p, &t), "");
        assert_eq!(p.wrong, 0);
    }

    #[test]
    fn stops_before_the_last_column() {
        let t = term();
        t.feed(&[b'x'; 17]);
        t.feed(b"\x1b]7337;zle=1\x07");
        let mut p = Predictor::new();
        let now = Instant::now();
        p.input(&t, b"ab", now, T);
        p.input(&t, b"c", now, T);
        let mut f = Frame::default();
        t.snapshot_into(&mut f);
        p.overlay(&mut f);
        let row: String = f.row(0).iter().map(|c| c.ch).collect();
        assert_eq!(row.trim_end(), "xxxxxxxxxxxxxxxxxab");
    }

    #[test]
    fn a_missing_echo_times_out() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        p.input(&t, b"a", now, T);
        assert!(!p.expire(now));
        assert!(p.expire(now + T));
        assert_eq!(shown(&p, &t), "");
        assert_eq!(p.wrong, 1);
    }

    #[test]
    fn a_new_line_drops_what_cannot_be_checked() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        p.input(&t, b"a", now, T);
        feed(&mut p, &t, b"\r\noutput\r\n");
        assert_eq!(shown(&p, &t), "");
        assert_eq!(p.wrong, 0);
    }

    #[test]
    fn hidden_guesses_measure_the_echo_delay() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        p.set_visible(false);
        let now = Instant::now();
        p.input(&t, b"a", now, T);
        assert_eq!(shown(&p, &t), "");
        t.feed(b"a");
        p.output(&t, now + Duration::from_millis(80));
        assert_eq!(p.echo_delay(), Some(Duration::from_millis(80)));
        p.input(&t, b"b", now, T);
        t.feed(b"b");
        p.output(&t, now + Duration::from_millis(160));
        assert_eq!(p.echo_delay(), Some(Duration::from_millis(80)), "one slow echo says nothing yet");
        // Shown from the next guess on.
        p.set_visible(true);
        p.input(&t, b"c", now, T);
        assert_eq!(shown(&p, &t), "c");
    }

    #[test]
    fn guesses_of_a_fast_host_are_underlined_only_when_late() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        p.set_marked(false);
        let now = Instant::now();
        p.input(&t, b"l", now, T);
        let first = |at: Instant| {
            let mut f = Frame::default();
            t.snapshot_into(&mut f);
            p.overlay_at(&mut f, at);
            let c = f.row(0)[2];
            (c.ch, c.flags.contains(CellFlags::UNDERLINE))
        };
        assert_eq!(first(now), ('l', false));
        assert_eq!(first(now + LATE), ('l', true));
    }

    #[test]
    fn the_echo_delay_follows_the_link_but_not_a_hiccup() {
        let ms = Duration::from_millis;
        let mut p = Predictor::new();
        for d in [400, 12, 14, 90, 11, 13, 15] {
            p.sample_echo(ms(d));
        }
        assert_eq!(p.echo_delay(), Some(ms(14)), "the first one and a stall stand out");
        for _ in 0..4 {
            p.sample_echo(ms(120));
        }
        assert_eq!(p.echo_delay(), Some(ms(120)), "a slow network now");
    }

    fn type_each(p: &mut Predictor, t: &Terminal, keys: &[u8], now: Instant) {
        for k in keys {
            p.input(t, std::slice::from_ref(k), now, T);
        }
    }

    #[test]
    fn password_typeahead_is_not_confirmed_by_the_commands_echo() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        // All typed before the host echoes anything.
        type_each(&mut p, &t, b"sudo\rsecret", now);
        assert_eq!(shown(&p, &t), "sudo");
        // The echo of the command's `s` lands where the password's `s` was
        // guessed too; it must not confirm it.
        feed(&mut p, &t, b"s");
        assert_eq!(shown(&p, &t), "udo");
        feed(&mut p, &t, b"udo");
        feed(&mut p, &t, b"\r\n\x1b]133;C\x07[sudo] password: ");
        assert_eq!(shown(&p, &t), "");
        p.expire(now + T);
        assert_eq!(shown(&p, &t), "");
    }

    #[test]
    fn a_widget_reading_without_echo_at_the_prompt_is_not_trusted() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        // A key bound to a widget that asks for a passphrase (`read -s`):
        // zle stays on, no new prompt.
        p.input(&t, b"\x1bp", now, T);
        feed(&mut p, &t, b"Passphrase: ");
        type_each(&mut p, &t, b"hunter2", now);
        assert_eq!(shown(&p, &t), "");
        // The next prompt is trusted again.
        p.input(&t, b"\r", now, T);
        feed(&mut p, &t, b"\r\n");
        t.feed(b"\x1b[H\x1b[2J");
        zle_prompt(&t);
        p.output(&t, now);
        p.input(&t, b"l", now, T);
        assert_eq!(shown(&p, &t), "l");
    }

    #[test]
    fn turning_drawing_on_keeps_waiting_for_the_hosts_reaction() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        p.set_visible(false);
        let now = Instant::now();
        type_each(&mut p, &t, b"sudo\r", now);
        // The echo delay crossed the threshold: drawing turns on before
        // the host reacted to Enter (zle is still on).
        p.set_visible(true);
        p.input(&t, b"x", now, T);
        assert_eq!(shown(&p, &t), "");
    }

    #[test]
    fn tui_tentative_prediction_works_in_alt_screen_and_kitty_and_stops_when_cursor_hidden() {
        let t = term();
        // Enter alt screen + Kitty keyboard (disambiguate + all keys) with visible cursor.
        t.feed(b"\x1b[?1049h\x1b[?25h\x1b[>9u> ");
        let mut p = Predictor::new();
        let now = Instant::now();

        // First char in TUI is tentative (hidden until confirmed).
        p.input_with_seq(&t, b"\x1b[104u", Some(1), now, T); // 'h'
        p.input_with_seq(&t, b"\x1b[105u", Some(2), now, T); // 'i'
        assert_eq!(shown(&p, &t), "", "first TUI char must start tentative");

        // Host echoes 'h' -> epoch confirms, 'i' shows immediately!
        feed(&mut p, &t, b"h");
        assert_eq!(shown(&p, &t), "i");
        p.input_with_seq(&t, b"\x1b[33u", Some(3), now, T); // '!'
        assert_eq!(shown(&p, &t), "i!");

        // Esc resets to tentative (e.g. exiting vim insert mode -> normal mode j/k never predict).
        p.input_with_seq(&t, b"\x1b[27u", Some(4), now, T);
        feed(&mut p, &t, b"i!");
        p.input_with_seq(&t, b"\x1b[106u", Some(5), now, T); // 'j' in normal mode
        assert_eq!(shown(&p, &t), "", "after Esc, TUI keys must be tentative again");

        // InputAck(5) arrives with no echo -> cleanly dropped without glitching shown text.
        assert!(!p.on_input_ack(&t, 5, now));
        assert_eq!(p.wrong, 0);

        // Hidden cursor (htop / menu): never predicts at all.
        t.feed(b"\x1b[?25l");
        p.input_with_seq(&t, b"a", Some(6), now, T);
        assert_eq!(shown(&p, &t), "");
    }

    #[test]
    fn backspace_into_confirmed_and_left_right_keep_zle_prompt_trusted() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        // Type and confirm "abc".
        p.input(&t, b"abc", now, T);
        feed(&mut p, &t, b"abc");
        assert_eq!(cursor(&p, &t), (0, 5));

        // Backspace into confirmed 'c' erases it immediately and moves cursor left.
        p.input(&t, b"\x7f", now, T);
        assert_eq!(cursor(&p, &t), (0, 4));
        feed(&mut p, &t, b"\x08 \x08");
        assert_eq!(p.wrong, 0);

        // Left arrow moves predicted cursor left and does NOT spoil zle prompt.
        p.input(&t, b"\x1b[D", now, T);
        assert_eq!(cursor(&p, &t), (0, 3));
        feed(&mut p, &t, b"\x08");
        // Typing after Left on the same zle prompt stays trusted!
        p.input(&t, b"z", now, T);
        assert_eq!(shown(&p, &t), "z");
    }

    #[test]
    fn input_ack_clears_unconfirmed_shown_guess_cleanly() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();
        p.input_with_seq(&t, b"a", Some(10), now, Duration::from_secs(8));
        assert_eq!(shown(&p, &t), "a");
        // Ack for earlier seq 9 does not disturb seq 10.
        assert!(!p.on_input_ack(&t, 9, now));
        assert_eq!(shown(&p, &t), "a");
        // Ack for seq 10 arrives without echo -> clears prediction immediately!
        assert!(p.on_input_ack(&t, 10, now));
        assert_eq!(shown(&p, &t), "");
        assert_eq!(p.wrong, 1);
    }

    #[test]
    fn hidden_cursor_and_offline_input_spoil_prompt_against_password_leak() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();

        // H4 case 1: Enter while cursor is hidden must spoil prompt so password
        // typed after cursor returns is NOT predicted immediately.
        t.feed(b"\x1b[?25l");
        p.input_with_seq(&t, b"\r", Some(1), now, T);
        t.feed(b"\x1b[?25h");
        p.input_with_seq(&t, b"s3", Some(2), now, T);
        assert_eq!(shown(&p, &t), "", "password after hidden-cursor Enter must never leak");

        // H4 case 2: offline `fence_unpredicted` (e.g. `sudo cmd\r` typed during
        // blackout) must spoil prompt across reconnect.
        zle_prompt(&t);
        p.fence_unpredicted(&t, b"sudo ls\r");
        p.reset(); // reconnect resets guesses but keeps spoiled_prompt + fence
        p.input_with_seq(&t, b"pw", Some(3), now, T);
        assert_eq!(shown(&p, &t), "", "password after offline command must never leak");
    }

    #[test]
    fn predicted_cursor_clears_on_ack_and_expiry_and_paste_with_colon3_fences() {
        let t = term();
        zle_prompt(&t);
        let mut p = Predictor::new();
        let now = Instant::now();

        // M-f: Left at prompt boundary clears on InputAck and on expire.
        p.input_with_seq(&t, b"\x1b[D", Some(1), now, T);
        assert_eq!(cursor(&p, &t), (0, 1));
        assert!(p.on_input_ack(&t, 1, now));
        assert_eq!(cursor(&p, &t), (0, 2));

        let mut p2 = Predictor::new();
        p2.input_with_seq(&t, b"\x1b[D", Some(2), now, Duration::from_millis(50));
        assert_eq!(cursor(&p2, &t), (0, 1));
        assert!(p2.expire(now + Duration::from_millis(100)));
        assert_eq!(cursor(&p2, &t), (0, 2));

        // Low: bracketed paste containing `:3` (e.g. "12:30") must NOT be
        // misclassified as a Kitty key release!
        let mut p3 = Predictor::new();
        p3.input(&t, b"\x1b[200~12:30\x1b[201~", now, T);
        p3.input(&t, b"x", now, T);
        assert_eq!(shown(&p3, &t), "", "paste with ':3' must fence and spoil prompt");
    }
}
