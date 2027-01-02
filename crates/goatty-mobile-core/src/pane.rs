//! One terminal on the phone: the local copy of a goattyd session, input on
//! its way there, and the frames the UI draws. Ported from goatty's desktop
//! client (`goatty-app/src/session.rs`), so both behave alike.

use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicI32, AtomicU64, Ordering};
use std::sync::{Arc, LazyLock, Weak};
use std::time::{Duration, Instant};

use goatty_client::{AttachRequest, Connection, History, InputFlags, PaneSink, ScreenPatchData, StreamMode, TermEventKind, TopLineCause};
use goatty_config::{LocalEcho, PasteConfirm, ProgramCopy};
use goatty_proto::WinSize;
use goatty_term::input::{self, LineEdit, MouseAction, MouseButton};
use goatty_term::paste::{self, PasteRisk};
use goatty_term::predict::Predictor;
use goatty_term::{
    BlockedKind, Frame, HistoryRows, Palette, ProgramStatus, PromptJump, PromptJumped, SelectKind, SelectionRange, StatusRecord,
    StatusState, TermMode, TermSize, Terminal, UiEvent,
};
use parking_lot::{Mutex, RwLock};

use crate::agent::{self, Identity};
use crate::conn::HostConn;
use crate::icons::{ProgramIcon, is_shell};
use crate::input::{KeyCode, KeyInput, KeyMods};
use crate::keybar::KeyAction;
use crate::links::{self, FoundLink, LinkMark, LinkTarget, Resolved};
use crate::output::Output;
use crate::platform::{PaneEvent, Topic};
use crate::render::{self, Encoder, Extras};
use crate::settings::TabMark;
use crate::workspace::Event;
use crate::{CoreError, Ctx, chord};

/// The panes by id, for the drawing calls that come without an object.
static PANES: LazyLock<RwLock<HashMap<u64, Weak<Pane>>>> = LazyLock::new(Default::default);
static NEXT_ID: AtomicU64 = AtomicU64::new(1);

pub fn by_id(id: u64) -> Option<Arc<Pane>> {
    PANES.read().get(&id)?.upgrade()
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PaneLink {
    Connected,
    Reconnecting,
    /// Reconnecting needs the user (a password, a fingerprint).
    NeedsUser,
    /// The session can't be shown anymore.
    Lost {
        why: String,
    },
    Exited {
        code: Option<u32>,
    },
}

/// What a coding agent (or any program) says about itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum ProgramState {
    Idle,
    Working,
    /// Waits for the user.
    Blocked,
    Done,
    Error,
}

/// What a waiting program waits for.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum WaitsFor {
    Permission,
    Answer,
    SignIn,
}

/// What happened in a tab while it wasn't on screen, least first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, uniffi::Enum)]
pub enum Activity {
    Output,
    /// A command finished well, …
    Finished,
    /// … or not.
    Failed,
    Bell,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ProgramReport {
    /// The program's name for people.
    pub app: Option<String>,
    pub state: ProgramState,
    /// Known only for some programs that wait.
    #[uniffi(default = None)]
    pub waits_for: Option<WaitsFor>,
    pub title: Option<String>,
    pub message: Option<String>,
    pub percent: Option<u8>,
}

/// Everything around the terminal's contents.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct PaneView {
    pub id: u64,
    pub host_id: String,
    pub session: u64,
    pub title: String,
    pub process: Option<String>,
    pub cwd: Option<String>,
    pub link: PaneLink,
    /// Another client sets the session's size, and it's shown at that size.
    pub watching: bool,
    pub cols: u32,
    pub rows: u32,
    pub git_branch: Option<String>,
    pub report: Option<ProgramReport>,
    /// goatty's shell waits at its prompt, so its line can be edited.
    pub line_editing: bool,
    /// The program handles taps and drags itself.
    pub uses_mouse: bool,
    pub full_screen: bool,
    pub icon: ProgramIcon,
    /// Something other than the shell runs in it.
    pub busy: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CellSize {
    pub cols: u32,
    pub rows: u32,
    /// A cell in pixels, for images.
    pub cell_width: u32,
    pub cell_height: u32,
}

impl CellSize {
    /// A part of it, for a pane of a split.
    pub(crate) fn part(self, w: f32, h: f32) -> Self {
        let part = |n: u32, share: f32| ((n as f32 * share) as u32).max(1);
        Self { cols: part(self.cols, w), rows: part(self.rows, h), ..self }
    }

    fn term(self) -> TermSize {
        let n = |v: u32| v.min(u16::MAX.into()) as u16;
        TermSize { cols: n(self.cols.max(2)), rows: n(self.rows.max(1)), cell_width: n(self.cell_width), cell_height: n(self.cell_height) }
    }
}

/// Where a scroll gesture went.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Scrolled {
    /// goatty's history moved; `at_end`: it can't go further that way.
    History { at_end: bool },
    /// The program got it (wheel events or arrow keys).
    Program,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Jumped {
    Moved,
    /// Older output is on its way: try again when it's there.
    Fetching,
    /// There's nothing further that way.
    End,
    /// The shell doesn't mark its prompts, or a full-screen program runs.
    NoPrompts,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Granularity {
    Character,
    Word,
    Line,
}

/// Cells in the viewport; rows above it are negative, below it past the last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct CellPos {
    pub col: u32,
    pub row: i32,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct Selected {
    pub start: CellPos,
    /// The last cell, included.
    pub end: CellPos,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MouseKey {
    None,
    Left,
    Middle,
    Right,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum MousePhase {
    Press,
    Release,
    Move,
}

/// Why a paste deserves a look.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PasteWarning {
    /// Every line runs as soon as it arrives.
    RunsCommands {
        commands: u32,
    },
    Multiline {
        lines: u32,
    },
    ControlCharacters {
        count: u32,
    },
    /// Invisible characters, or ones that reorder the text.
    HiddenCharacters {
        count: u32,
    },
    /// `curl … | sh`
    DownloadToShell,
    Large {
        bytes: u64,
    },
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Pasted {
    Sent,
    Nothing,
    /// Ask first, then paste with `confirmed`.
    Confirm {
        warnings: Vec<PasteWarning>,
    },
}

/// What goatty's shell can do with the line being typed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum LineAction {
    /// Sent back as [`PaneEvent::CommandLine`].
    Report,
    ToggleSudo,
    OpenEditor,
    Clear,
    ClearScreen,
    ClearAll,
}

/// What a tap on the key bar needs the UI to do.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum BarResult {
    Done,
    /// Run this app action ([`crate::keybar::APP_ACTIONS`]).
    App {
        action: String,
    },
}

#[derive(Default)]
struct Meta {
    title: Option<String>,
    process: Option<String>,
    cwd: Option<String>,
}

/// How long an unfinished frame may keep the last one on screen.
const HOLD_LIMIT: Duration = Duration::from_millis(150);

/// How many sizes of its own a pane remembers: a keyboard and a bar that come
/// and go while the network does.
const OWN_SIZES: usize = 6;

/// After attaching, output isn't news for this long.
const QUIET: Duration = Duration::from_secs(3);

#[derive(Default)]
struct Drawing {
    frame: Frame,
    encoder: Encoder,
    /// `bytes_in` when the view was last at the bottom.
    seen: u64,
}

#[derive(uniffi::Object)]
pub struct Pane {
    id: u64,
    pub(crate) host: Arc<HostConn>,
    ctx: Arc<Ctx>,
    conn: Arc<Connection>,
    session: AtomicU64,
    sink: Arc<dyn PaneSink>,
    terminal: Terminal,
    events: flume::Receiver<UiEvent>,
    link: Mutex<PaneLink>,
    meta: Mutex<Meta>,
    bytes_in: AtomicU64,
    /// The UI was told to pull a frame and hasn't yet.
    dirty: AtomicBool,
    /// Counts changes of what [`Pane::view`] returns.
    state_seq: AtomicI32,
    fetching: AtomicBool,
    /// Lock order: `size`, then `predictor`, then the terminal.
    predictor: Mutex<Predictor>,
    /// The view's size, as last given to [`Self::resize`].
    size: Mutex<TermSize>,
    /// Another client controls the session's size: the terminal stays at the
    /// session's size.
    watching: AtomicBool,
    /// The link broke while this client set the size, and it isn't known yet
    /// who sets it on the new one.
    had_size: AtomicBool,
    /// The last sizes this client asked for, newest last. What it asks for
    /// while the link is dead never arrives.
    own_sizes: Mutex<Vec<(u16, u16)>>,
    drawing: Mutex<Drawing>,
    /// Since when a program holds back a frame it's still writing
    /// (synchronized output). Locked while the terminal takes output.
    held: Mutex<Option<Instant>>,
    focused: AtomicBool,
    seen: Mutex<Seen>,
    /// Held hardware Kitty/Win32 keys on this pane, released on focus-out.
    held_keys: Mutex<Vec<u32>>,
    /// Timestamp of the last Android/iOS soft-keyboard backspace so continuous
    /// held-delete bursts can be tagged `InputFlags::REPEAT` and gated on 3G.
    last_soft_delete: Mutex<Option<Instant>>,
}

/// What the user has seen of a pane, for the marks on its tab.
#[derive(Default)]
struct Seen {
    on_screen: bool,
    mark: Option<Activity>,
    /// The newest report they saw; `done` and `error` go away then.
    report: u64,
    /// The first output after attaching is what was there before.
    quiet_until: Option<Instant>,
}

/// goatty-client's reader thread feeds the pane through this.
struct Sink(Weak<Pane>);

impl PaneSink for Sink {
    fn feed(&self, bytes: &[u8]) {
        if let Some(p) = self.0.upgrade() {
            p.ingest(bytes);
        }
    }

    fn event(&self, event: goatty_client::PaneEvent) {
        if let Some(p) = self.0.upgrade() {
            p.link_event(event);
        }
    }

    fn top_line(&self, line: u64, cause: TopLineCause) {
        if let Some(p) = self.0.upgrade() {
            let cause = match cause {
                TopLineCause::Attach => goatty_term::TopLineCause::Attach,
                TopLineCause::Resync => goatty_term::TopLineCause::Resync,
                TopLineCause::Resize => goatty_term::TopLineCause::Resize,
            };
            p.terminal.set_top_line(line, cause);
        }
    }

    fn history(&self, history: Option<History>) {
        let Some(p) = self.0.upgrade() else { return };
        if let Some(h) = history {
            p.terminal.insert_history(h.before, &HistoryRows { first: h.first, oldest: h.oldest, data: h.data });
        }
        p.fetching.store(false, Ordering::Release);
        // The next frame asks for more if the view is still near a gap.
        p.wake();
    }

    fn term_event(&self, event: TermEventKind) {
        if let Some(p) = self.0.upgrade() {
            p.handle_term_event(event);
        }
    }

    fn screen_patch(&self, patch: ScreenPatchData) {
        if let Some(p) = self.0.upgrade() {
            p.apply_screen_patch(patch);
        }
    }

    fn input_ack(&self, ack_seq: u64) {
        if let Some(p) = self.0.upgrade()
            && p.predictor.lock().on_input_ack(&p.terminal, ack_seq, Instant::now())
        {
            p.wake();
        }
    }
}

/// The report that deserves the most attention among those `keep` accepts.
fn report(status: &ProgramStatus, process: Option<&str>, keep: impl Fn(&StatusRecord) -> bool) -> Option<ProgramReport> {
    if let Some(r) = status.top(keep) {
        return Some(ProgramReport {
            app: agent::who(r, status, process).as_ref().map(|w: &Identity| w.name().to_string()),
            state: match r.state {
                StatusState::Idle => ProgramState::Idle,
                StatusState::Working => ProgramState::Working,
                StatusState::Blocked => ProgramState::Blocked,
                StatusState::Done => ProgramState::Done,
                StatusState::Error => ProgramState::Error,
            },
            waits_for: r.kind.map(|k| match k {
                BlockedKind::Permission => WaitsFor::Permission,
                BlockedKind::Question => WaitsFor::Answer,
                BlockedKind::Auth => WaitsFor::SignIn,
            }),
            title: r.title.clone(),
            message: r.msg.clone(),
            percent: r.progress,
        });
    }
    let p = status.progress?;
    let state = if p.state == goatty_term::ProgressState::Error { ProgramState::Error } else { ProgramState::Working };
    Some(ProgramReport { app: None, state, waits_for: None, title: None, message: None, percent: p.percent })
}

fn win(s: TermSize) -> WinSize {
    WinSize { cols: s.cols, rows: s.rows, cell_width: s.cell_width, cell_height: s.cell_height }
}

fn palette_list(p: &Palette) -> Vec<u32> {
    let mut v: Vec<u32> = p.ansi.iter().map(|c| c.to_u32()).collect();
    v.extend([p.foreground, p.background, p.cursor, p.selection_fg, p.selection_bg].map(|c| c.to_u32()));
    v
}

impl Pane {
    fn new(host: &Arc<HostConn>, ctx: &Arc<Ctx>, conn: &Arc<Connection>, session: u64, size: TermSize) -> Arc<Self> {
        let id = NEXT_ID.fetch_add(1, Ordering::Relaxed);
        // The daemon's terminal answers queries; this one only shows.
        let (terminal, channels) = Terminal::new(size, false, Arc::new(Palette::default()));
        let pane = Arc::new_cyclic(|me: &Weak<Pane>| Self {
            id,
            host: host.clone(),
            ctx: ctx.clone(),
            conn: conn.clone(),
            session: AtomicU64::new(session),
            sink: Arc::new(Sink(me.clone())),
            terminal,
            events: channels.ui,
            link: Mutex::new(PaneLink::Connected),
            meta: Mutex::default(),
            bytes_in: AtomicU64::new(0),
            dirty: AtomicBool::new(false),
            state_seq: AtomicI32::new(1),
            fetching: AtomicBool::new(false),
            predictor: Mutex::new(Predictor::new()),
            size: Mutex::new(size),
            watching: AtomicBool::new(false),
            had_size: AtomicBool::new(false),
            own_sizes: Mutex::new(vec![(size.cols, size.rows)]),
            drawing: Mutex::default(),
            held: Mutex::default(),
            focused: AtomicBool::new(false),
            seen: Mutex::new(Seen { quiet_until: Some(Instant::now() + QUIET), ..Seen::default() }),
            held_keys: Mutex::default(),
            last_soft_delete: Mutex::default(),
        });
        PANES.write().insert(id, Arc::downgrade(&pane));
        pane
    }

    /// Start a new shell, or the program `argv` without one. Blocks.
    pub(crate) fn create(
        host: &Arc<HostConn>,
        ctx: &Arc<Ctx>,
        size: CellSize,
        cwd: Option<String>,
        argv: Option<Vec<String>>,
    ) -> Result<Arc<Self>, CoreError> {
        let conn = host.connection().ok_or(CoreError::NotConnected)?;
        let size = size.term();
        let pane = Self::new(host, ctx, &conn, 0, size);
        let id = match argv {
            Some(argv) => conn.run(win(size), cwd, argv, pane.sink.clone())?,
            None => conn.create(win(size), cwd, pane.sink.clone())?,
        };
        pane.session.store(id, Ordering::Release);
        pane.apply_settings();
        Ok(pane)
    }

    /// Show a session that's running already. Blocks.
    pub(crate) fn attach(host: &Arc<HostConn>, ctx: &Arc<Ctx>, session: u64, size: CellSize) -> Result<Arc<Self>, CoreError> {
        let conn = host.connection().ok_or(CoreError::NotConnected)?;
        let size = size.term();
        let pane = Self::new(host, ctx, &conn, session, size);
        let request = AttachRequest { session, size: win(size), sink: pane.sink.clone() };
        conn.attach_many(vec![request]).pop().unwrap_or(Ok(()))?;
        pane.apply_settings();
        Ok(pane)
    }

    /// [`Self::attach`] for several sessions of a host in one go.
    pub(crate) fn attach_all(
        host: &Arc<HostConn>,
        ctx: &Arc<Ctx>,
        conn: &Arc<Connection>,
        wanted: &[(u64, CellSize)],
    ) -> Vec<(u64, anyhow::Result<Arc<Self>>)> {
        let panes: Vec<_> = wanted.iter().map(|&(session, size)| Self::new(host, ctx, conn, session, size.term())).collect();
        let request = |p: &Arc<Self>| AttachRequest { session: p.session(), size: win(*p.size.lock()), sink: p.sink.clone() };
        let results = conn.attach_many(panes.iter().map(request).collect());
        let done = panes.into_iter().zip(results).map(|(p, r)| {
            let session = p.session();
            (session, r.map(|()| p))
        });
        done.inspect(|(_, r)| {
            if let Ok(p) = r {
                p.apply_settings();
            }
        })
        .collect()
    }

    /// Let another window have the size: attach again, behind it. Blocks.
    pub(crate) fn yield_size(&self) {
        if self.watching.load(Ordering::Acquire) || *self.link.lock() != PaneLink::Connected {
            return;
        }
        self.seen.lock().quiet_until = Some(Instant::now() + QUIET);
        self.detach();
        let request = AttachRequest { session: self.session(), size: win(*self.size.lock()), sink: self.sink.clone() };
        if let Some(Err(e)) = self.conn.attach_many(vec![request]).pop() {
            log::info!("attaching session {} again: {e:#}", self.session());
        } else if self.conn.supports_low_net() {
            // Re-apply StateSync / StatusOnly immediately after reattach (M-h).
            let mode = if self.ctx.foreground.load(Ordering::Acquire) && self.seen.lock().on_screen {
                StreamMode::StateSync
            } else {
                StreamMode::StatusOnly
            };
            self.set_stream_mode(mode);
        }
    }

    /// Whether this is about the connection the host has now.
    pub(crate) fn is_on(&self, conn: &Arc<Connection>) -> bool {
        Arc::ptr_eq(&self.conn, conn)
    }

    /// The user sees it, or not anymore.
    pub(crate) fn set_on_screen(&self, on: bool) -> bool {
        let latest = self.terminal.program_status().latest;
        let mut seen = self.seen.lock();
        let changed = seen.on_screen != on || (on && (seen.mark.is_some() || seen.report != latest));
        seen.on_screen = on;
        if on {
            (seen.mark, seen.report) = (None, latest);
        }
        changed
    }

    fn mark(&self, activity: Activity) -> bool {
        let mut seen = self.seen.lock();
        let early = seen.quiet_until.is_some_and(|t| Instant::now() < t);
        if early || seen.on_screen && self.ctx.foreground.load(Ordering::Acquire) || seen.mark >= Some(activity) {
            return false;
        }
        seen.mark = Some(activity);
        true
    }

    /// What happened since it was last on screen, as far as the settings care.
    pub(crate) fn activity(&self) -> Option<Activity> {
        let mark = self.seen.lock().mark?;
        let settings = self.ctx.settings.read();
        let tabs = &settings.view_marks();
        match mark {
            Activity::Bell => tabs.0,
            Activity::Finished | Activity::Failed => tabs.1 != TabMark::Off,
            Activity::Output => tabs.1 == TabMark::Output,
        }
        .then_some(mark)
    }

    /// Its report for a tab: `done` and `error` only until they were seen.
    pub(crate) fn news(&self, view: &PaneView) -> Option<ProgramReport> {
        let status = self.terminal.program_status();
        let seen = self.seen.lock().report;
        let old = |r: &goatty_term::StatusRecord| matches!(r.state, StatusState::Done | StatusState::Error) && r.seq <= seen;
        if status.records.is_empty() { view.report.clone() } else { report(&status, view.process.as_deref(), |r| !old(r)) }
    }

    /// Who a report of its programs is from.
    pub(crate) fn identity(&self, record: &StatusRecord) -> Option<Identity> {
        let process = self.meta.lock().process.clone();
        agent::who(record, &self.terminal.program_status(), process.as_deref())
    }

    /// The size it was last asked to have, to ask for it again.
    pub(crate) fn wanted_size(&self) -> CellSize {
        let s = *self.size.lock();
        CellSize { cols: s.cols.into(), rows: s.rows.into(), cell_width: s.cell_width.into(), cell_height: s.cell_height.into() }
    }

    /// Theme, cursor and input settings, at the start and when they change.
    pub(crate) fn apply_settings(&self) {
        let (palette, cursor, echo) = {
            let s = self.ctx.settings.read();
            (s.palette(), s.cursor(), s.local_echo())
        };
        let colors = palette_list(&palette);
        self.terminal.set_palette(Arc::new(palette));
        self.terminal.set_default_cursor(cursor);
        self.conn.set_palette(self.session(), colors);
        if echo == LocalEcho::Never {
            self.predictor.lock().reset();
        }
        self.wake();
    }

    pub(crate) fn session(&self) -> u64 {
        self.session.load(Ordering::Acquire)
    }

    pub(crate) fn exited(&self) -> bool {
        matches!(*self.link.lock(), PaneLink::Exited { .. })
    }

    /// Stop showing it here; the session keeps running.
    pub(crate) fn detach(&self) {
        self.conn.detach_sink(self.session(), &self.sink);
    }

    /// Switch how the daemon streams updates for this pane (`Raw`, `StateSync`,
    /// or `StatusOnly`). No-op on v20 daemons.
    pub(crate) fn set_stream_mode(&self, mode: StreamMode) -> bool {
        self.conn.set_stream_mode(self.session(), mode)
    }

    /// End the session. Blocks.
    pub(crate) fn kill(&self) -> Result<(), CoreError> {
        if !self.exited() {
            self.conn.kill(self.session())?;
        }
        Ok(())
    }

    // ---- what comes from the host ----

    pub(crate) fn wake(&self) {
        // Nobody looks: it's drawn when the app comes back.
        if self.ctx.foreground.load(Ordering::Acquire) && !self.dirty.swap(true, Ordering::AcqRel) {
            self.ctx.platform.pane_dirty(self.id);
        }
    }

    /// Something [`Pane::view`] returns changed.
    fn state_changed(&self) {
        self.state_seq.fetch_add(1, Ordering::AcqRel);
        self.ctx.changed(Topic::Panes);
    }

    fn ingest(&self, bytes: &[u8]) {
        self.bytes_in.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        let before = (self.terminal.mode().intersects(TermMode::MOUSE_MODE | TermMode::ALT_SCREEN), self.terminal.line_editing());
        let redraw = {
            let mut held = self.held.lock();
            let redraw = self.terminal.feed(bytes);
            *held = if redraw { None } else { held.or(Some(Instant::now())) };
            redraw
        };
        self.predictor.lock().output(&self.terminal, Instant::now());
        let after = (self.terminal.mode().intersects(TermMode::MOUSE_MODE | TermMode::ALT_SCREEN), self.terminal.line_editing());
        let marked = self.mark(Activity::Output);
        if self.drain_events() || before != after {
            self.state_changed();
        } else if marked {
            self.ctx.changed(Topic::Workspaces);
        }
        if redraw {
            self.wake();
        }
    }

    /// Handle what programs told the terminal. True if the view changed.
    fn drain_events(&self) -> bool {
        let mut changed = false;
        let tell = |e| self.ctx.platform.pane_event(self.id, e);
        for event in self.events.try_iter() {
            match event {
                UiEvent::Title(t) => {
                    self.meta.lock().title = Some(t);
                    changed = true;
                }
                UiEvent::ResetTitle => {
                    self.meta.lock().title = None;
                    changed = true;
                }
                UiEvent::Bell => {
                    changed |= self.mark(Activity::Bell);
                    tell(PaneEvent::Bell);
                }
                // The primary selection is a desktop thing.
                UiEvent::ClipboardStore { text, .. } => {
                    let allowed = self.ctx.settings.read().program_copy();
                    tell(match allowed {
                        ProgramCopy::Deny => PaneEvent::CopyDenied,
                        p => PaneEvent::Copy { text, notify: p == ProgramCopy::Notify },
                    });
                }
                UiEvent::Notification { title, body } => self.ctx.send(Event::Asked { pane: self.id, title, body }),
                UiEvent::CommandLine(text) => tell(PaneEvent::CommandLine { text }),
                UiEvent::CommandFinished { exit } => {
                    self.mark(if exit.is_none_or(|e| e == 0) { Activity::Finished } else { Activity::Failed });
                    changed = true;
                }
                UiEvent::Status { news } => {
                    self.ctx.send(Event::Status { pane: self.id, news });
                    changed = true;
                }
                UiEvent::CwdChanged => changed = true,
                UiEvent::Exit => {}
            }
        }
        changed
    }

    /// Apply a v21 cumulative `ScreenPatch` onto the mirror terminal.
    fn apply_screen_patch(&self, wire: ScreenPatchData) {
        let est_bytes: usize = wire.dirty_rows.iter().map(|r| r.vt.len()).sum::<usize>() + wire.extra_vt.len();
        self.bytes_in.fetch_add(est_bytes as u64, Ordering::Relaxed);
        let before = (self.terminal.mode().intersects(TermMode::MOUSE_MODE | TermMode::ALT_SCREEN), self.terminal.line_editing());
        let patch = wire_to_term_patch(wire);
        let redraw = self.terminal.apply_screen_patch(&patch);
        *self.held.lock() = None;
        self.predictor.lock().output(&self.terminal, Instant::now());
        let after = (self.terminal.mode().intersects(TermMode::MOUSE_MODE | TermMode::ALT_SCREEN), self.terminal.line_editing());
        let marked = self.mark(Activity::Output);
        if self.drain_events() || before != after {
            self.state_changed();
        } else if marked {
            self.ctx.changed(Topic::Workspaces);
        }
        if redraw {
            self.wake();
        }
    }

    /// Handle a v21 out-of-band `TermEvent` (delivered in `StatusOnly` and
    /// `StateSync` modes when raw PTY bytes are not being streamed).
    fn handle_term_event(&self, event: TermEventKind) {
        let tell = |e| self.ctx.platform.pane_event(self.id, e);
        let mut changed = false;
        match event {
            TermEventKind::Bell => {
                changed |= self.mark(Activity::Bell);
                tell(PaneEvent::Bell);
            }
            TermEventKind::Title(t) => {
                self.meta.lock().title = if t.is_empty() { None } else { Some(t) };
                changed = true;
            }
            TermEventKind::Notification { title, body } => {
                self.ctx.send(Event::Asked { pane: self.id, title, body });
            }
            TermEventKind::CommandFinished { exit_code } => {
                self.mark(if exit_code.is_none_or(|e| e == 0) { Activity::Finished } else { Activity::Failed });
                changed = true;
            }
            TermEventKind::CommandLine { line } => {
                tell(PaneEvent::CommandLine { text: line });
            }
            TermEventKind::ClipboardStore { data, .. } => {
                let text = String::from_utf8_lossy(&data).into_owned();
                let allowed = self.ctx.settings.read().program_copy();
                tell(match allowed {
                    ProgramCopy::Deny => PaneEvent::CopyDenied,
                    p => PaneEvent::Copy { text, notify: p == ProgramCopy::Notify },
                });
            }
            TermEventKind::StatusVt(vt) => {
                self.terminal.feed(vt.as_bytes());
                let _ = self.drain_events();
                changed = true;
            }
        }
        if changed {
            self.state_changed();
        }
    }

    fn link_event(&self, event: goatty_client::PaneEvent) {
        use goatty_client::PaneEvent as E;
        match event {
            E::Resynced { skipped } => log::debug!("resynced, {skipped} bytes skipped"),
            E::Disconnected(_) => {
                *self.link.lock() = PaneLink::Reconnecting;
                self.predictor.lock().reset();
                if !self.watching.load(Ordering::Acquire) {
                    self.had_size.store(true, Ordering::Release);
                }
            }
            E::NeedsReconnect(_) => *self.link.lock() = PaneLink::NeedsUser,
            E::Reconnected => {
                self.predictor.lock().reset();
                self.seen.lock().quiet_until = Some(Instant::now() + QUIET);
                *self.link.lock() = PaneLink::Connected;
                // A daemon from before size control says nothing about it.
                if !self.conn.supports_size_control() {
                    self.set_controlling();
                }
            }
            E::SizeControl { controlling: true, .. } => {
                self.had_size.store(false, Ordering::Release);
                self.set_controlling();
            }
            // On a new network the old link dies without saying so, and
            // goattyd waits a minute before it believes that. Until then the
            // size belongs to a client that was us.
            E::SizeControl { cols, rows, .. }
                if self.had_size.swap(false, Ordering::AcqRel) && self.own_sizes.lock().contains(&(cols, rows)) =>
            {
                self.reclaim_size();
            }
            E::SizeControl { cols, rows, .. } => {
                let size = self.size.lock();
                let news = !self.watching.swap(true, Ordering::AcqRel);
                if self.terminal.size() != (cols, rows) {
                    self.predictor.lock().reset();
                    self.terminal.resize(TermSize { cols, rows, ..*size });
                }
                drop(size);
                if news {
                    self.ctx.platform.pane_event(self.id, PaneEvent::Watching);
                }
            }
            E::Lost(why) => *self.link.lock() = PaneLink::Lost { why },
            E::Exited(code) => {
                *self.link.lock() = PaneLink::Exited { code };
                self.ctx.platform.pane_event(self.id, PaneEvent::Exited { code });
                self.ctx.send(Event::PaneEnded { pane: self.id, code });
            }
            E::Process(name) => self.meta.lock().process = name,
            E::Cwd(cwd) => self.meta.lock().cwd = cwd,
        }
        self.state_changed();
        self.wake();
    }

    /// Fetch older output the daemon has when the view is near it.
    fn fill_history(&self) {
        if self.fetching.swap(true, Ordering::AcqRel) {
            return;
        }
        let margin = self.terminal.size().1 as usize * 2;
        let sent = self.terminal.wanted_history(margin).is_some_and(|w| self.conn.fetch_history(self.session(), w.before, w.count));
        if !sent {
            self.fetching.store(false, Ordering::Release);
        }
    }

    // ---- what goes to the host ----

    /// Input from the user. Whoever types sets the session's size.
    fn write(&self, bytes: &[u8]) {
        self.write_v2(bytes, InputFlags::NONE, None);
    }

    /// v21 sequenced input with sticky-key repeat gating and blackout replay.
    fn write_v2(&self, bytes: &[u8], flags: InputFlags, key_id: Option<u32>) -> Option<u64> {
        if bytes.is_empty() {
            return None;
        }
        self.claim_size();
        if *self.link.lock() == PaneLink::NeedsUser {
            // Input has nowhere to go: Enter tries again, with questions.
            if bytes.contains(&b'\r') {
                self.host.connect();
            }
            return None;
        }
        let seq = self.conn.input_v2(self.session(), bytes, flags, key_id);
        if !flags.contains(InputFlags::RELEASE) && (seq.is_some() || !flags.contains(InputFlags::REPEAT)) {
            self.predict(bytes, seq);
        }
        seq
    }

    /// Typing: also ends a selection and goes back to the prompt.
    fn typed(&self, bytes: &[u8]) {
        self.typed_v2(bytes, InputFlags::NONE, None);
    }

    fn typed_v2(&self, bytes: &[u8], flags: InputFlags, key_id: Option<u32>) {
        if bytes.is_empty() {
            return;
        }
        self.terminal.selection_clear();
        self.terminal.scroll_to_bottom();
        self.write_v2(bytes, flags, key_id);
        self.wake();
    }

    fn release_held_keys(&self) {
        let ids: Vec<u32> = std::mem::take(&mut *self.held_keys.lock());
        if ids.is_empty() {
            return;
        }
        let mode = self.terminal.mode();
        for id in ids {
            if let Some(bytes) = input::encode_release_from_key_id(id, mode) {
                self.write_v2(&bytes, InputFlags::RELEASE, Some(id));
            }
        }
    }

    /// Guess the echo of input on its way there. See `Session::predict` in
    /// goatty-app.
    fn predict(&self, bytes: &[u8], input_seq: Option<u64>) {
        let setting = self.ctx.settings.read().local_echo();
        let connected = *self.link.lock() == PaneLink::Connected;
        let mode = self.terminal.mode();
        let mut p = self.predictor.lock();
        if setting == LocalEcho::Never {
            if p.deadline().is_some() {
                p.reset();
            }
            return;
        }
        // Fence and spoil prompt for offline (replaying) or hidden-cursor input
        // so passwords typed after reconnect or cursor restore never leak (H4).
        if !connected || !mode.contains(TermMode::SHOW_CURSOR) {
            p.fence_unpredicted(&self.terminal, bytes);
            return;
        }
        let slow = self.conn.rtt().max(p.echo_delay());
        p.set_visible(setting.wanted(slow));
        // One slow ping says little about typing, if its echoes were measured.
        let marked = setting.marked(p.echo_delay().or(self.conn.rtt()));
        p.set_marked(marked);
        // When v21 `InputAck` drives mismatch clearing, give the wall-clock
        // fallback generous headroom so 3G jitter never falsely triggers `glitch`.
        let base_timeout = slow.unwrap_or_default() * 3 + Duration::from_millis(400);
        let timeout = if input_seq.is_some() { base_timeout.max(Duration::from_secs(8)) } else { base_timeout };
        p.input_with_seq(&self.terminal, bytes, input_seq, Instant::now(), timeout);
    }

    // ---- lines for the prompt ----

    pub(crate) fn is_powershell(&self) -> bool {
        let process = self.meta.lock().process.as_deref().unwrap_or_default().to_ascii_lowercase();
        matches!(process.trim_end_matches(".exe"), "pwsh" | "powershell")
    }

    /// What would get a line instead of the shell.
    pub(crate) fn program_in_front(&self) -> Option<String> {
        let v = self.view();
        // Without goattyd nobody knows the program, only that it fills the screen.
        (v.busy || v.full_screen).then(|| v.process.filter(|p| !is_shell(p)).unwrap_or_else(|| "A program".into()))
    }

    /// Run `line` at the prompt, instead of what's typed there already.
    pub(crate) fn run_line(&self, line: &str) {
        let known = self.line_edit(LineAction::Clear);
        // Ctrl+E Ctrl+U: to the end, then delete it all. Windows' shells
        // have other keys for that.
        if !known && !self.is_powershell() && self.conn.host().os != "windows" {
            self.write(b"\x05\x15");
        }
        self.compose(line.into(), true);
    }

    pub(crate) fn type_text(&self, text: &str) {
        let none = KeyMods::default();
        self.typed(&crate::input::encode_text(text, none, none, self.terminal.mode(), self.key_options()));
    }

    pub(crate) fn press(&self, key: &KeyInput) {
        self.typed(&crate::input::encode_tap(key, self.terminal.mode(), self.key_options()));
    }

    /// Take the size back, as soon as the new link has the session.
    fn reclaim_size(&self) {
        let (conn, session) = (self.conn.clone(), self.session());
        std::thread::spawn(move || {
            for _ in 0..40 {
                if conn.take_size(session) {
                    return;
                }
                std::thread::sleep(Duration::from_millis(50));
            }
        });
    }

    /// This client sets the session's size (again).
    fn set_controlling(&self) {
        let size = self.size.lock();
        if !self.watching.swap(false, Ordering::AcqRel) {
            return;
        }
        if self.terminal.size() != (size.cols, size.rows) {
            self.predictor.lock().reset();
            self.terminal.resize(*size);
        }
        self.conn.resize(self.session(), win(*size));
    }

    fn key_options(&self) -> input::KeyOptions {
        self.ctx.settings.read().key_options()
    }

    /// The key bar's modifiers, used up by this key.
    fn take_modifiers(&self) -> (KeyMods, KeyMods) {
        let (before, taken, after) = {
            let mut m = self.ctx.modifiers.lock();
            let before = m.states();
            let taken = m.take();
            (before, taken, m.states())
        };
        if before != after {
            self.ctx.changed(Topic::Modifiers);
        }
        taken
    }

    fn cwd(&self) -> Option<String> {
        let told = self.meta.lock().cwd.clone();
        told.or_else(|| self.terminal.current_directory().map(|p| p.to_string_lossy().into_owned()))
    }

    // ---- frames ----

    /// Write the current frame to `out` (see [`crate::render`]). `forget`:
    /// the UI has none of the earlier rows. `Err`: the bytes it needs.
    pub fn frame(&self, out: &mut [u8], forget: bool) -> Result<usize, usize> {
        // Before reading, so changes from here on ask for another frame.
        self.dirty.store(false, Ordering::Release);
        let mut d = self.drawing.lock();
        let d = &mut *d;
        if forget {
            d.encoder.forget();
        }
        self.predictor.lock().expire(Instant::now());
        let held = {
            let held = self.held.lock();
            let left = held.map(|since| HOLD_LIMIT.saturating_sub(since.elapsed())).filter(|left| !left.is_zero());
            // The last whole frame stays while the next one is being written,
            // unless the user asked for something else.
            let (cols, rows) = self.terminal.size();
            let same = !forget
                && (d.frame.cols, d.frame.rows) == (cols.into(), rows.into())
                && d.frame.display_offset == self.terminal.display_offset();
            let left = left.filter(|_| same);
            if left.is_none() {
                self.terminal.snapshot_with_above(&mut d.frame, render::ROWS_ABOVE);
            }
            left
        };
        if held.is_none() && d.frame.mode.contains(TermMode::SHOW_CURSOR) {
            self.predictor.lock().overlay(&mut d.frame);
        }
        let bytes = self.bytes_in.load(Ordering::Relaxed);
        let unfetched = self.terminal.unfetched_history();
        if d.frame.display_offset == 0 {
            d.seen = bytes;
        }
        // Scrolled up, or nothing here to scroll into though the host has
        // more: after a clear followed by a lot of output at once.
        if d.frame.display_offset > 0 || (d.frame.history == 0 && unfetched > 0) {
            self.fill_history();
        }
        let mut flags = 0;
        for (on, flag) in [
            (self.watching.load(Ordering::Acquire), render::FLAG_WATCHING),
            (bytes > d.seen, render::FLAG_NEW_OUTPUT),
            (*self.link.lock() == PaneLink::Connected, render::FLAG_CONNECTED),
        ] {
            if on {
                flags |= flag;
            }
        }
        let predicted = self.predictor.lock().deadline().map(|t| t.saturating_duration_since(Instant::now()));
        let extras = Extras {
            flags,
            state_seq: self.state_seq.load(Ordering::Acquire),
            selection: self.terminal.selection_range().map(|r| (r.start.0 as i32, r.start.1, r.end.0 as i32, r.end.1)),
            prediction_ms: predicted.into_iter().chain(held).min().map(|left| left.as_millis() as i32),
            unfetched,
        };
        d.encoder.encode(&d.frame, &extras, out)
    }

    /// An image of the last frame.
    pub fn image(&self, id: u64) -> Option<Arc<goatty_term::Image>> {
        self.drawing.lock().encoder.image(id)
    }

    fn wheel(&self, lines: i32, pos: CellPos, mods: KeyMods) -> Option<Vec<u8>> {
        let mode = self.terminal.mode();
        let steps = lines.unsigned_abs().min(100) as usize;
        if mode.intersects(TermMode::MOUSE_MODE) {
            let button = if lines > 0 { MouseButton::WheelUp } else { MouseButton::WheelDown };
            let one = input::encode_mouse(button, MouseAction::Press, pos.col as usize, pos.row.max(0) as usize, mods.into(), mode);
            return Some(one.unwrap_or_default().repeat(steps));
        }
        if mode.contains(TermMode::ALT_SCREEN | TermMode::ALTERNATE_SCROLL) {
            let code = if lines > 0 { KeyCode::Up } else { KeyCode::Down };
            let one = crate::input::encode_key(&KeyInput::press(code, KeyMods::default()), mode, self.key_options());
            return Some(one.unwrap_or_default().repeat(steps));
        }
        None
    }

    fn scroll(&self, lines: i32) -> Scrolled {
        let before = self.terminal.display_offset();
        self.terminal.scroll(lines);
        let moved = self.terminal.display_offset() != before;
        if moved {
            self.wake();
        }
        Scrolled::History { at_end: !moved }
    }
}

impl Drop for Pane {
    fn drop(&mut self) {
        PANES.write().remove(&self.id);
    }
}

#[uniffi::export]
impl Pane {
    pub fn id(&self) -> u64 {
        self.id
    }

    pub fn view(&self) -> PaneView {
        let meta = self.meta.lock();
        let status = self.terminal.program_status();
        let report = report(&status, meta.process.as_deref(), |_| true);
        let icon = agent::icon(&status, meta.process.as_deref());
        let (cols, rows) = self.terminal.size();
        let mode = self.terminal.mode();
        let (title, process, cwd) = (meta.title.clone(), meta.process.clone(), meta.cwd.clone());
        drop(meta);
        let busy = process.as_deref().is_some_and(|p| !is_shell(p)) && !self.exited();
        PaneView {
            id: self.id,
            host_id: self.host.id.clone(),
            session: self.session(),
            title: title.filter(|t| !t.trim().is_empty()).or_else(|| process.clone()).unwrap_or_else(|| "Shell".into()),
            process,
            cwd: cwd.or_else(|| self.cwd()),
            link: self.link.lock().clone(),
            watching: self.watching.load(Ordering::Acquire),
            cols: cols.into(),
            rows: rows.into(),
            git_branch: self.terminal.git_branch(),
            report,
            line_editing: self.terminal.line_editing(),
            uses_mouse: mode.intersects(TermMode::MOUSE_MODE),
            full_screen: mode.contains(TermMode::ALT_SCREEN),
            icon,
            busy,
        }
    }

    // ---- typing ----

    /// A key of a hardware keyboard. Returns false if nothing was sent.
    pub fn key(&self, mut key: KeyInput) -> bool {
        if key.phase != crate::input::KeyPhase::Release {
            key.mods = key.mods.or(self.take_modifiers().0);
        }
        let mode = self.terminal.mode();
        let wants_release = mode.intersects(TermMode::KITTY_EVENT_TYPES | TermMode::WIN32_INPUT_MODE);
        let kid = wants_release.then(|| crate::input::key_id(&key)).flatten();
        match crate::input::encode_key(&key, mode, self.key_options()) {
            Some(bytes) if key.phase == crate::input::KeyPhase::Release => {
                if let Some(id) = kid {
                    // Match on the low 24-bit base key code so releasing a
                    // modifier (e.g. Ctrl) before the key still clears it.
                    self.held_keys.lock().retain(|&k| (k & 0x00ff_ffff) != (id & 0x00ff_ffff));
                }
                self.write_v2(&bytes, InputFlags::RELEASE, kid);
            }
            Some(bytes) => {
                let mut flags = if key.phase == crate::input::KeyPhase::Repeat { InputFlags::REPEAT } else { InputFlags::NONE };
                let urgent = matches!(bytes.as_slice(), b"\x03" | b"\x1a")
                    || (key.mods.ctrl && matches!(&key.code, KeyCode::Text { text } if matches!(text.as_str(), "c" | "C" | "z" | "Z")));
                if urgent {
                    flags = flags.union(InputFlags::URGENT);
                }
                if let Some(id) = kid {
                    let mut held = self.held_keys.lock();
                    if !held.contains(&id) {
                        if held.len() >= 16 {
                            held.clear();
                        }
                        held.push(id);
                    }
                }
                self.typed_v2(&bytes, flags, kid);
            }
            None => return false,
        }
        true
    }

    /// What the soft keyboard changed: take back `delete` characters, then
    /// type `text`.
    pub fn text(&self, delete: u32, text: String) {
        let (mode, opts) = (self.terminal.mode(), self.key_options());
        let (first, rest) = if delete == 0 && text.is_empty() { Default::default() } else { self.take_modifiers() };
        let mut out = Vec::new();
        for i in 0..delete {
            let mods = if i == 0 { first } else { rest };
            out.extend(crate::input::encode_tap(&KeyInput::press(KeyCode::Backspace, mods), mode, opts));
        }
        let first = if delete == 0 { first } else { rest };
        out.extend(crate::input::encode_text(&text, first, rest, mode, opts));
        // Android/iOS soft keyboards emit rapid `text(1, "")` bursts when the
        // user holds Backspace; gate consecutive deletes within 120 ms as REPEAT.
        let mut flags = InputFlags::NONE;
        let now = Instant::now();
        if delete > 0 && text.is_empty() {
            let mut last = self.last_soft_delete.lock();
            if last.is_some_and(|t| now.saturating_duration_since(t) < Duration::from_millis(120)) {
                flags = InputFlags::REPEAT;
            }
            *last = Some(now);
        } else {
            *self.last_soft_delete.lock() = None;
        }
        self.typed_v2(&out, flags, None);
    }

    /// A key on the key bar, or one of its variants. `repeat`: it's held.
    pub fn bar(&self, action: KeyAction, repeat: bool) -> BarResult {
        let (mode, opts) = (self.terminal.mode(), self.key_options());
        match action {
            KeyAction::Key { key } => {
                if let Some(mut k) = chord::parse(&key) {
                    k.mods = k.mods.or(self.take_modifiers().0);
                    k.phase = if repeat { crate::input::KeyPhase::Repeat } else { crate::input::KeyPhase::Press };
                    let bytes = crate::input::encode_tap(&k, mode, opts);
                    let mut flags = if repeat { InputFlags::REPEAT } else { InputFlags::NONE };
                    if matches!(bytes.as_slice(), b"\x03" | b"\x1a") {
                        flags = flags.union(InputFlags::URGENT);
                    }
                    self.typed_v2(&bytes, flags, None);
                }
            }
            KeyAction::Text { text } => {
                // Escape is a key here, not a control character to drop.
                let mut out = Vec::new();
                for (i, part) in text.split('\u{1b}').enumerate() {
                    if i > 0 {
                        out.extend(crate::input::encode_tap(&KeyInput::press(KeyCode::Escape, KeyMods::default()), mode, opts));
                    }
                    out.extend(crate::input::encode_text(part, KeyMods::default(), KeyMods::default(), mode, opts));
                }
                self.typed(&out);
            }
            KeyAction::App { action } => return BarResult::App { action },
            KeyAction::Modifier { .. } | KeyAction::Arrows => {}
        }
        BarResult::Done
    }

    /// A finished text from the composer, as a paste, with Enter if wanted.
    pub fn compose(&self, text: String, enter: bool) {
        let mode = self.terminal.mode();
        let mut bytes = if text.is_empty() { Vec::new() } else { input::encode_paste(&text, mode) };
        self.typed(&bytes);
        if enter {
            bytes = crate::input::encode_tap(&KeyInput::press(KeyCode::Enter, KeyMods::default()), mode, self.key_options());
            self.typed(&bytes);
        }
    }

    pub fn paste(&self, text: String, confirmed: bool) -> Pasted {
        if text.is_empty() {
            return Pasted::Nothing;
        }
        let mode = self.terminal.mode();
        if !confirmed {
            let risks = paste::check(&text, mode);
            let ask = match self.ctx.settings.read().confirm_paste() {
                PasteConfirm::Never => false,
                PasteConfirm::Suspicious => risks.iter().any(PasteRisk::is_suspicious),
                PasteConfirm::Multiline => !risks.is_empty(),
            };
            if ask {
                return Pasted::Confirm { warnings: risks.iter().map(PasteWarning::from).collect() };
            }
        }
        self.typed(&input::encode_paste(&text, mode));
        Pasted::Sent
    }

    /// What [`Pane::paste`] would warn about, for a text changed since.
    pub fn paste_warnings(&self, text: &str) -> Vec<PasteWarning> {
        paste::check(text, self.terminal.mode()).iter().map(PasteWarning::from).collect()
    }

    /// Needs goatty's shell at its prompt ([`PaneView::line_editing`]).
    pub fn line_edit(&self, action: LineAction) -> bool {
        if !self.terminal.line_editing() {
            return false;
        }
        let edit = match action {
            LineAction::Report => LineEdit::Report,
            LineAction::ToggleSudo => LineEdit::ToggleSudo,
            LineAction::OpenEditor => LineEdit::OpenEditor,
            LineAction::Clear => LineEdit::Clear,
            LineAction::ClearScreen => LineEdit::ClearScreen,
            LineAction::ClearAll => LineEdit::ClearAll,
        };
        let process = self.meta.lock().process.as_deref().unwrap_or_default().to_ascii_lowercase();
        let keys = if matches!(process.as_str(), "pwsh" | "powershell") { edit.powershell_keys() } else { edit.keys() };
        self.write(keys);
        true
    }

    /// The view got or lost the keyboard; some programs want to know.
    pub fn focus(&self, on: bool) {
        if !on {
            self.release_held_keys();
        }
        if self.focused.swap(on, Ordering::AcqRel) != on && self.terminal.mode().contains(TermMode::FOCUS_IN_OUT) {
            self.conn.input(self.session(), if on { b"\x1b[I" } else { b"\x1b[O" });
        }
    }

    // ---- pointing ----

    /// A mouse button or movement for the program. False if it doesn't want
    /// any.
    pub fn mouse(&self, key: MouseKey, phase: MousePhase, at: CellPos, mods: KeyMods) -> bool {
        let button = match key {
            MouseKey::None => MouseButton::None,
            MouseKey::Left => MouseButton::Left,
            MouseKey::Middle => MouseButton::Middle,
            MouseKey::Right => MouseButton::Right,
        };
        let action = match phase {
            MousePhase::Press => MouseAction::Press,
            MousePhase::Release => MouseAction::Release,
            MousePhase::Move => MouseAction::Motion,
        };
        let mods = if phase == MousePhase::Press { mods.or(self.take_modifiers().0) } else { mods };
        let mode = self.terminal.mode();
        match input::encode_mouse(button, action, at.col as usize, at.row.max(0) as usize, mods.into(), mode) {
            Some(bytes) => {
                let flags = if phase == MousePhase::Move { InputFlags::REPEAT } else { InputFlags::NONE };
                self.write_v2(&bytes, flags, None);
                true
            }
            None => mode.intersects(TermMode::MOUSE_MODE),
        }
    }

    /// Scroll by `lines` (positive: towards older output), the way the
    /// program in front wants it.
    pub fn scroll_at(&self, lines: i32, at: CellPos, mods: KeyMods) -> Scrolled {
        match self.wheel(lines, at, mods) {
            Some(bytes) => {
                // Wheel/alternate-scroll steps act like repeated arrow presses:
                // gate them via REPEAT when the link is congested.
                self.write_v2(&bytes, InputFlags::REPEAT, None);
                Scrolled::Program
            }
            None => self.scroll(lines),
        }
    }

    /// Scroll goatty's own history, whatever runs.
    pub fn scroll_history(&self, lines: i32) -> Scrolled {
        self.scroll(lines)
    }

    pub fn scroll_to(&self, offset: u32) {
        self.terminal.scroll_to_offset(offset as usize);
        self.wake();
    }

    pub fn scroll_to_bottom(&self) {
        self.terminal.scroll_to_bottom();
        self.wake();
    }

    pub fn jump_prompt(&self, previous: bool) -> Jumped {
        let jumped = self.terminal.scroll_to_prompt(if previous { PromptJump::Previous } else { PromptJump::Next });
        self.wake();
        match jumped {
            PromptJumped::Moved => Jumped::Moved,
            PromptJumped::Fetching => Jumped::Fetching,
            PromptJumped::Boundary => Jumped::End,
            PromptJumped::NoPrompts => Jumped::NoPrompts,
        }
    }

    // ---- selection ----

    /// Select the character, word or line at `at`.
    pub fn select(&self, at: CellPos, by: Granularity) -> Option<Selected> {
        let kind = match by {
            Granularity::Character => SelectKind::Simple,
            Granularity::Word => SelectKind::Word,
            Granularity::Line => SelectKind::Line,
        };
        let row = at.row.max(0) as usize;
        self.terminal.selection_start(at.col as usize, row, kind, false);
        self.terminal.selection_update(at.col as usize, row, true);
        self.wake();
        self.selection()
    }

    /// Drag the selection's moving end to `at` (it grows by what
    /// [`Self::select`] started with).
    pub fn select_to(&self, at: CellPos) -> Option<Selected> {
        self.terminal.selection_update(at.col as usize, at.row.max(0) as usize, true);
        self.wake();
        self.selection()
    }

    /// Select from cell to cell, both included, in any order: dragging a
    /// handle.
    pub fn select_range(&self, anchor: CellPos, head: CellPos) -> Option<Selected> {
        self.terminal.select_range((anchor.col as usize, anchor.row), (head.col as usize, head.row));
        self.wake();
        self.selection()
    }

    pub fn select_all(&self) {
        let (cols, rows) = self.terminal.size();
        let top = -((self.terminal.history_size() - self.terminal.display_offset()) as i32);
        let bottom = rows as i32 - 1 + self.terminal.display_offset() as i32;
        self.terminal.select_range((0, top), (cols.saturating_sub(1).into(), bottom));
        self.wake();
    }

    pub fn selection(&self) -> Option<Selected> {
        let pos = |(col, row): (usize, i32)| CellPos { col: col as u32, row };
        self.terminal.selection_range().map(|SelectionRange { start, end }| Selected { start: pos(start), end: pos(end) })
    }

    pub fn selection_text(&self) -> Option<String> {
        self.terminal.selection_text()
    }

    pub fn clear_selection(&self) {
        self.terminal.selection_clear();
        self.wake();
    }

    // ---- links and files ----

    /// The link at a cell, before it's looked up: quick, for marking it.
    pub fn link_marks(&self, at: CellPos) -> Vec<LinkMark> {
        let link = if at.row < 0 { None } else { self.terminal.link_at(at.col as usize, at.row as usize) };
        link.map(|l| marks(&l)).unwrap_or_default()
    }

    /// The link at a cell. Paths are looked up on the computer: blocks.
    pub fn link_at(&self, at: CellPos) -> Option<FoundLink> {
        if at.row < 0 {
            return None;
        }
        let link = self.terminal.link_at(at.col as usize, at.row as usize)?;
        let target = match links::resolve(&link, &self.conn.host().hostname) {
            Resolved::Nothing => return None,
            Resolved::Target(t) => t,
            Resolved::Path(paths) => {
                if !self.conn.supports_remote_files() {
                    return None;
                }
                let info = self.conn.stat_path(Some(self.session()), self.cwd(), paths).ok().flatten()?;
                LinkTarget::Remote {
                    line: link.line,
                    column: link.column,
                    can_download: !info.is_dir && info.size <= self.ctx.settings.read().max_download(),
                    path: info.path,
                    is_dir: info.is_dir,
                    size: info.size,
                }
            }
        };
        Some(FoundLink { text: link.target.clone(), target, marks: marks(&link) })
    }

    /// Copy a file from the computer into the app's cache; returns where.
    /// Blocks.
    pub fn download(&self, path: String) -> Result<String, CoreError> {
        let max = self.ctx.settings.read().max_download();
        let (full, data) = self.conn.read_file(&path, max)?;
        let name = full.rsplit(['/', '\\']).next().filter(|n| !n.is_empty() && *n != "..").unwrap_or("file");
        let dir = self.ctx.dir.join("downloads").join(crate::new_id());
        std::fs::create_dir_all(&dir).map_err(CoreError::failed)?;
        let file = dir.join(name);
        std::fs::write(&file, data).map_err(CoreError::failed)?;
        Ok(file.to_string_lossy().into_owned())
    }

    /// Everything the terminal holds, as text.
    pub fn output(&self) -> Arc<Output> {
        Output::new(self.terminal.transcript())
    }

    /// The rows on screen as text, for screen readers.
    pub fn screen_text(&self) -> Vec<String> {
        let mut frame = Frame::default();
        self.terminal.snapshot_into(&mut frame);
        let line = |r: usize| {
            let mut out = String::new();
            for cell in frame.row(r).iter().filter(|c| !c.flags.contains(goatty_term::CellFlags::SPACER)) {
                // The blank cells after a tab are its width.
                out.push(if cell.ch == '\t' { ' ' } else { cell.ch });
                out.extend(frame.extra(cell));
            }
            out.truncate(out.trim_end().len());
            out
        };
        (0..frame.rows).map(line).collect()
    }

    // ---- size and life ----

    /// The view's size. The terminal follows unless another client controls
    /// the session's size.
    pub fn resize(&self, size: CellSize) {
        let new = size.term();
        let mut size = self.size.lock();
        if *size == new || !win(new).is_sane() {
            return;
        }
        *size = new;
        {
            let mut own = self.own_sizes.lock();
            if own.len() == OWN_SIZES {
                own.remove(0);
            }
            own.push((new.cols, new.rows));
        }
        if !self.watching.load(Ordering::Acquire) {
            self.predictor.lock().reset();
            self.terminal.resize(new);
        }
        drop(size);
        self.conn.resize(self.session(), win(new));
        self.wake();
    }

    /// Take the session's size from the client that has it.
    pub fn claim_size(&self) {
        if self.watching.load(Ordering::Acquire) {
            self.conn.take_size(self.session());
        }
    }

    /// Predicted characters timed out, or a program didn't finish its frame:
    /// call it at the frame's deadline.
    pub fn expire_predictions(&self) {
        let guess = self.predictor.lock().expire(Instant::now());
        let unfinished = self.held.lock().is_some_and(|since| since.elapsed() >= HOLD_LIMIT);
        if guess || unfinished {
            self.wake();
        }
    }
}

impl From<&PasteRisk> for PasteWarning {
    fn from(risk: &PasteRisk) -> Self {
        match *risk {
            PasteRisk::RunsCommands { commands } => Self::RunsCommands { commands: commands as u32 },
            PasteRisk::Multiline { lines } => Self::Multiline { lines: lines as u32 },
            PasteRisk::ControlChars { count } => Self::ControlCharacters { count: count as u32 },
            PasteRisk::HiddenChars { count } => Self::HiddenCharacters { count: count as u32 },
            PasteRisk::DownloadToShell => Self::DownloadToShell,
            PasteRisk::Large { bytes } => Self::Large { bytes: bytes as u64 },
        }
    }
}

fn marks(link: &goatty_term::Link) -> Vec<LinkMark> {
    link.spans.iter().map(|s| LinkMark { row: s.row as u32, start: s.cols.start as u32, end: s.cols.end as u32 }).collect()
}

/// A copied command that was wrapped over several lines, as one line.
#[uniffi::export]
pub fn join_lines(text: &str) -> String {
    paste::join_lines(text)
}

fn wire_to_term_patch(w: ScreenPatchData) -> goatty_term::patch::ScreenPatch {
    use goatty_proto::SemanticPromptKind;
    use goatty_term::patch::{CursorPatch, RowMark, RowPatch, ScreenPatch};
    ScreenPatch {
        epoch: w.epoch,
        base_generation: w.base_generation,
        generation: w.generation,
        cols: w.cols,
        rows: w.rows,
        alt_screen: w.alt_screen,
        top_line: w.top_line,
        scroll_up: w.scroll_up,
        dirty_rows: w
            .dirty_rows
            .into_iter()
            .map(|r| RowPatch {
                row: r.row,
                wrap: r.wrap,
                mark: match r.mark {
                    SemanticPromptKind::None => RowMark::None,
                    SemanticPromptKind::Prompt => RowMark::Prompt,
                    SemanticPromptKind::Input => RowMark::Input,
                    SemanticPromptKind::Output => RowMark::Output,
                },
                vt: r.vt,
            })
            .collect(),
        cursor: CursorPatch {
            row: w.cursor.row,
            col: w.cursor.col,
            visible: w.cursor.visible,
            shape: w.cursor.shape,
            blinking: w.cursor.blinking,
        },
        mode_bits: w.mode_bits,
        kitty_flags: w.kitty_flags,
        primary_kitty_flags: w.primary_kitty_flags,
        title: w.title,
        extra_vt: w.extra_vt,
    }
}
