//! One shell session: its PTY, its authoritative terminal, and the
//! connections subscribed to its output (with per-subscriber flow control).

use std::collections::VecDeque;
use std::io::Read;
#[cfg(unix)]
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd, RawFd};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, AtomicUsize, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use std::time::{Duration, Instant};

use goatty_proto::{
    CursorSnapshot, Frame, ReqId, RowPatch as WireRowPatch, ScreenPatchData, SemanticPromptKind, ServerMsg, SessionId, SessionInfo,
    StreamMode, StreamOpts, TermEventKind, TopLineCause, WinSize, encode,
};
use goatty_term::patch::{RowMark, ScreenPatch, StateTracker};
use goatty_term::process::ForegroundWatch;
use goatty_term::pty::{Pty, PtyInput, PtyReader};
use goatty_term::{MediaRewriter, TermSize, Terminal, UiEvent};
#[cfg(unix)]
use parking_lot::Condvar;
use parking_lot::Mutex;

use crate::client::{Outbound, try_acquire_worker};
use crate::flow::FlowControl;
use crate::server::Daemon;
#[cfg(unix)]
use crate::systemd::StoredPty;

const MODE_RAW: u8 = 0;
const MODE_STATE_SYNC: u8 = 1;
const MODE_STATUS_ONLY: u8 = 2;

fn mode_to_u8(mode: StreamMode) -> u8 {
    match mode {
        StreamMode::Raw => MODE_RAW,
        StreamMode::StateSync => MODE_STATE_SYNC,
        StreamMode::StatusOnly => MODE_STATUS_ONLY,
    }
}

fn u8_to_mode(v: u8) -> StreamMode {
    match v {
        MODE_STATE_SYNC => StreamMode::StateSync,
        MODE_STATUS_ONLY => StreamMode::StatusOnly,
        _ => StreamMode::Raw,
    }
}

/// Max concurrent `ScreenPatch` frames allowed in flight per `StateSync` subscriber.
const MAX_STATE_IN_FLIGHT: u32 = 2;
/// Minimum interval between consecutive `StateSync` flushes for a busy session
/// (first echo after idle flushes immediately with 0 ms wait).
const STATE_COALESCE_INTERVAL: Duration = Duration::from_millis(32);
/// Max hold time waiting for a DEC mode 2026 synchronized update to finish
/// before sampling anyway so a misbehaving app cannot freeze the screen.
const SYNC_HOLD_DEADLINE: Duration = Duration::from_millis(32);
/// Safety-valve timeout if a `StateAck` is delayed across a stall.
const STATE_ACK_SAFETY: Duration = Duration::from_secs(2);

fn to_wire_patch(p: ScreenPatch) -> ScreenPatchData {
    ScreenPatchData {
        epoch: p.epoch,
        base_generation: p.base_generation,
        generation: p.generation,
        cols: p.cols,
        rows: p.rows,
        alt_screen: p.alt_screen,
        top_line: p.top_line,
        scroll_up: p.scroll_up,
        dirty_rows: p
            .dirty_rows
            .into_iter()
            .map(|r| WireRowPatch {
                row: r.row,
                wrap: r.wrap,
                mark: match r.mark {
                    RowMark::None => SemanticPromptKind::None,
                    RowMark::Prompt => SemanticPromptKind::Prompt,
                    RowMark::Input => SemanticPromptKind::Input,
                    RowMark::Output => SemanticPromptKind::Output,
                },
                vt: r.vt,
            })
            .collect(),
        cursor: CursorSnapshot {
            row: p.cursor.row,
            col: p.cursor.col,
            visible: p.cursor.visible,
            shape: p.cursor.shape,
            blinking: p.cursor.blinking,
        },
        mode_bits: p.mode_bits,
        kitty_flags: p.kitty_flags,
        primary_kitty_flags: p.primary_kitty_flags,
        title: p.title,
        extra_vt: p.extra_vt,
    }
}

/// Max concurrent OSC 7 `canonicalize` worker threads per session (bounds
/// thread leaks if a slow or unavailable mount stalls filesystem resolution).
const MAX_OSC_CWD_WORKERS: usize = 4;

/// Per-subscriber adapter onto the connection's shared [`FlowControl`].
///
/// Tracks this subscriber's own `sent`/`acked` watermarks and unacknowledged
/// zstd-compressed snapshot byte ranges so:
/// * compressed bytes stay attributed to their exact stream positions until
///   acknowledged or released (even across interleaved panes and epochs), and
/// * releasing remaining `in_flight` bytes on session exit or subscriber drop
///   is atomic and idempotent.
struct SubFlow {
    fc: Arc<FlowControl>,
    state: Mutex<SubFlowState>,
}

#[derive(Default)]
struct SubFlowState {
    released: bool,
    sent: u64,
    acked: u64,
    compressed_ranges: VecDeque<(u64, u64)>,
}

impl SubFlow {
    fn new(fc: Arc<FlowControl>) -> Self {
        Self { fc, state: Mutex::new(SubFlowState::default()) }
    }

    fn window(&self) -> u64 {
        self.fc.window()
    }

    fn on_send(&self, stream_len: u64, compressed: bool) {
        let mut st = self.state.lock();
        if st.released {
            return;
        }
        let start = st.sent;
        let end = start.saturating_add(stream_len);
        st.sent = end;
        if compressed {
            st.compressed_ranges.push_back((start, end));
        }
        self.fc.on_send(stream_len);
    }

    fn on_ack(&self, consumed: u64, lagged: bool) -> Option<u32> {
        let mut st = self.state.lock();
        if st.released {
            return None;
        }
        let prev = st.acked;
        let next = consumed.min(st.sent);
        if next <= prev {
            return None;
        }
        let delta = next - prev;
        let mut compressed_delta = 0u64;
        while let Some(&(start, end)) = st.compressed_ranges.front() {
            if end <= prev {
                st.compressed_ranges.pop_front();
                continue;
            }
            if start >= next {
                break;
            }
            let overlap_start = start.max(prev);
            let overlap_end = end.min(next);
            compressed_delta = compressed_delta.saturating_add(overlap_end.saturating_sub(overlap_start));
            if end <= next {
                st.compressed_ranges.pop_front();
            } else {
                break;
            }
        }
        st.acked = next;
        self.fc.on_ack(delta, compressed_delta, lagged)
    }

    fn release(&self) {
        let mut st = self.state.lock();
        if st.released {
            return;
        }
        st.released = true;
        let remaining = st.sent.saturating_sub(st.acked);
        st.compressed_ranges.clear();
        self.fc.on_drop_in_flight(remaining);
    }
}

/// One connection's subscription to one session.
///
/// Flow control: `sent` counts stream bytes queued for this subscriber,
/// `acked` what the client reported as consumed. When `sent - acked` would
/// exceed the active window (`flow`, or `fixed_window` for local sockets), the
/// subscriber goes `lagging`: raw output is skipped (counted in `skipped`)
/// until the client has consumed everything, then it gets one `Resync`
/// snapshot of the current screen and streaming resumes.
pub(crate) struct Subscriber {
    conn: u64,
    session: SessionId,
    tx: flume::Sender<Outbound>,
    fixed_window: u64,
    flow: Option<SubFlow>,
    sent: AtomicU64,
    acked: AtomicU64,
    lagging: AtomicBool,
    skipped: AtomicU64,
    /// The client speaks v11: it gets `TopLine`s.
    lines: bool,
    /// The client speaks v13: it gets `Cwd` updates.
    cwd: bool,
    /// The client speaks v14: it gets `SizeControl` and only sets the size
    /// while it controls the session. Older clients take control with every
    /// `Attach` and `Resize` (they can't watch at another client's size).
    size_ctl: bool,
    /// The size this client last asked for (`Attach`, `Resize`): the
    /// session's size whenever it controls it.
    wanted: Mutex<WinSize>,
    /// Compress snapshots (the connection sent `Compress`).
    pub(crate) zstd: AtomicBool,
    /// Continuous streaming zstd is active on this connection (`CompressionMode::Stream`).
    /// When true, `SubFlow::on_send` marks stream bytes as compressed so
    /// highly-compressible floods cannot inflate `FlowControl`'s window on 3G.
    pub(crate) stream_zstd: AtomicBool,
    /// Defer inline images in snapshots (`SetStreamPolicy { defer_images }`).
    pub(crate) defer_images: AtomicBool,
    /// Active stream delivery mode (`MODE_RAW`, `MODE_STATE_SYNC`, `MODE_STATUS_ONLY`).
    mode: AtomicU8,
    /// v21 `StateSync`: last epoch sent to this subscriber.
    state_epoch: AtomicU64,
    /// v21 `StateSync`: highest generation sent to this subscriber in `state_epoch`.
    state_sent_gen: AtomicU64,
    /// v21 `StateSync`: highest generation acknowledged via `ClientMsg::StateAck`.
    state_acked_gen: AtomicU64,
    /// v21 `StateSync`: unacknowledged `ScreenPatch` frames currently in flight.
    state_in_flight: AtomicU32,
    /// v21 `StateSync`: timestamp of last sent `ScreenPatch` (for pacing / safety valve).
    state_sent_at: Mutex<Option<Instant>>,
    /// v21 `StateSync`: last `Terminal::graphics_fingerprint()` delivered to this
    /// subscriber so inline images trigger a `Resync` when added/moved/removed.
    last_graphics_fp: AtomicU64,
    /// v21 `StateSync`: pending `(seq, written_at)` `InputAck`s held until a
    /// `ScreenPatch` sampled at least `ECHO_ACK_DELAY` after `written_at` has
    /// been sent on this session's lane (H3).
    pending_input_acks: Mutex<VecDeque<(u64, Instant)>>,
}

/// What a connection's subscriptions get besides the stream.
#[derive(Debug, Clone, Copy, Default)]
pub(crate) struct SubFeatures {
    pub(crate) lines: bool,
    pub(crate) zstd: bool,
    pub(crate) stream_zstd: bool,
    pub(crate) defer_images: bool,
    pub(crate) cwd: bool,
    pub(crate) size_ctl: bool,
    pub(crate) flow_control: bool,
}

/// Connection-level context passed to [`Session::subscribe`].
#[derive(Clone, Copy)]
pub(crate) struct SubConn<'a> {
    pub(crate) id: u64,
    pub(crate) features: SubFeatures,
    pub(crate) flow: &'a Arc<FlowControl>,
    pub(crate) tx: &'a flume::Sender<Outbound>,
}

impl Drop for Subscriber {
    fn drop(&mut self) {
        self.release_flow();
    }
}

impl Subscriber {
    pub(crate) fn stream_mode(&self) -> StreamMode {
        u8_to_mode(self.mode.load(Ordering::Relaxed))
    }

    fn window(&self) -> u64 {
        self.flow.as_ref().map_or(self.fixed_window, SubFlow::window)
    }

    fn release_flow(&self) {
        if let Some(flow) = &self.flow {
            flow.release();
        }
    }

    fn push(&self, frame: Frame, stream_len: usize) -> bool {
        self.push_stream(frame, stream_len, false)
    }

    fn push_stream(&self, frame: Frame, stream_len: usize, compressed: bool) -> bool {
        if stream_len > 0 {
            let is_compressed = compressed || self.stream_zstd.load(Ordering::Relaxed);
            // Update `flow` before publishing `sent` so any `Ack` clamped to
            // `sent` always observes the corresponding `on_send`.
            if let Some(flow) = &self.flow {
                flow.on_send(stream_len as u64, is_compressed);
            }
            self.sent.fetch_add(stream_len as u64, Ordering::AcqRel);
        }
        let ok = self.tx.send(Outbound::session(frame, self.session)).is_ok();
        if !ok {
            self.release_flow();
        }
        ok
    }

    fn in_flight(&self) -> u64 {
        self.sent.load(Ordering::Acquire).saturating_sub(self.acked.load(Ordering::Acquire))
    }

    /// A snapshot message, encoded and compressed on the connection's writer
    /// thread so zstd never runs while holding the session's `subs` lock (M4).
    fn push_snapshot(&self, msg: ServerMsg) {
        let zstd = self.zstd.load(Ordering::Relaxed);
        let stream_len = msg.stream_len();
        let compressed = (zstd && msg.payload_len() >= 1024) || self.stream_zstd.load(Ordering::Relaxed);
        if stream_len > 0 {
            if let Some(flow) = &self.flow {
                flow.on_send(stream_len as u64, compressed);
            }
            self.sent.fetch_add(stream_len as u64, Ordering::AcqRel);
        }
        let ok = self.tx.send(Outbound::encode_session(msg, self.session, zstd)).is_ok();
        if !ok {
            self.release_flow();
        }
    }
}

#[derive(Default)]
pub(crate) struct CwdState {
    /// The session's current working directory (OSC 7 preferred to preserve
    /// symlinks, with `/proc/<pid>/cwd` fallback).
    pub(crate) current: Option<String>,
    /// Last `/proc/<pid>/cwd` reflected in `current` (directly or via the
    /// canonical target of an OSC 7 path), so a subsequent foreground probe
    /// doesn't clobber a symlinked OSC 7 path when `/proc` didn't change.
    pub(crate) last_proc: Option<PathBuf>,
    /// Monotonic sequence assigned to each OSC 7 event on the output pump.
    pub(crate) osc_seq: u64,
    /// Monotonic counter incremented when `last_proc` changes via a `/proc`
    /// probe, so a slow OSC 7 worker cannot overwrite a newer non-OSC `cd`.
    pub(crate) proc_seq: u64,
}

impl CwdState {
    /// Record a `/proc/<pid>/cwd` observation. Returns `Some(new_cwd)` when
    /// `current` changed and subscribers should be notified.
    fn apply_proc(&mut self, proc_cwd: PathBuf) -> Option<Option<String>> {
        if self.last_proc.as_ref() == Some(&proc_cwd) {
            return None;
        }
        self.last_proc = Some(proc_cwd.clone());
        self.proc_seq = self.proc_seq.wrapping_add(1);
        let next = proc_cwd.to_string_lossy().into_owned();
        if self.current.as_deref() == Some(next.as_str()) {
            return None;
        }
        self.current = Some(next.clone());
        Some(Some(next))
    }

    /// Assign a sequence number to an incoming OSC 7 event on the output pump.
    fn begin_osc(&mut self) -> (u64, u64) {
        self.osc_seq = self.osc_seq.wrapping_add(1);
        (self.osc_seq, self.proc_seq)
    }

    /// Record an OSC 7 report together with its canonical physical path if the
    /// `(seq, expected_proc_seq)` snapshot is still current.
    /// Never marks an unrelated `/proc/<pid>/cwd` observed later as already
    /// reflected by this OSC report. Returns `Some(new_cwd)` when `current`
    /// changed and subscribers should be notified.
    fn apply_osc(
        &mut self,
        seq: u64,
        expected_proc_seq: u64,
        osc_cwd: String,
        canonical_target: Option<PathBuf>,
    ) -> Option<Option<String>> {
        if seq != self.osc_seq {
            return None;
        }
        if self.proc_seq != expected_proc_seq && (canonical_target.is_none() || self.last_proc.as_ref() != canonical_target.as_ref()) {
            return None;
        }
        self.last_proc = canonical_target;
        if self.current.as_deref() == Some(osc_cwd.as_str()) {
            return None;
        }
        self.current = Some(osc_cwd.clone());
        Some(Some(osc_cwd))
    }
}

/// Coordinates serialized CWD state (`OSC 7` + `/proc/<pid>/cwd`), subscriber
/// notifications, and off-pump OSC 7 canonicalization workers.
pub(crate) struct CwdCoordinator {
    session_id: SessionId,
    subs: Arc<Mutex<Vec<Arc<Subscriber>>>>,
    daemon: Weak<Daemon>,
    state: Mutex<CwdState>,
    workers: Arc<AtomicUsize>,
}

impl CwdCoordinator {
    pub(crate) fn new(
        session_id: SessionId,
        subs: Arc<Mutex<Vec<Arc<Subscriber>>>>,
        daemon: Weak<Daemon>,
        current: Option<String>,
        last_proc: Option<PathBuf>,
    ) -> Self {
        Self {
            session_id,
            subs,
            daemon,
            state: Mutex::new(CwdState { current, last_proc, osc_seq: 0, proc_seq: 0 }),
            workers: Arc::new(AtomicUsize::new(0)),
        }
    }

    pub(crate) fn current(&self) -> Option<String> {
        self.state.lock().current.clone()
    }

    fn notify_update(&self, update: impl FnOnce(&mut CwdState) -> Option<Option<String>>) {
        // Lock order matches `subscribe`: `subs` before `state`, so updates
        // and subscriber notifications cannot interleave out of order.
        let subs = self.subs.lock();
        let next = {
            let mut state = self.state.lock();
            update(&mut state)
        };
        let Some(cwd) = next else { return };
        if let Some(d) = self.daemon.upgrade() {
            d.mark_sessions_dirty();
        }
        let Ok(frame) = encode(&ServerMsg::Cwd { session: self.session_id, cwd }) else { return };
        for sub in subs.iter() {
            if sub.cwd {
                sub.push(frame.clone(), 0);
            }
        }
    }

    pub(crate) fn apply_proc(&self, proc_cwd: Option<PathBuf>) {
        let Some(path) = proc_cwd else { return };
        self.notify_update(|state| state.apply_proc(path));
    }

    pub(crate) fn apply_osc_async(self: &Arc<Self>, cwd: String) {
        self.apply_osc_with(cwd, |path| std::fs::canonicalize(path).ok());
    }

    pub(crate) fn apply_osc_with(self: &Arc<Self>, cwd: String, canonicalize: impl FnOnce(&str) -> Option<PathBuf> + Send + 'static) {
        let (seq, proc_seq) = {
            let mut state = self.state.lock();
            if self.workers.load(Ordering::Acquire) == 0 && state.last_proc.is_some() && state.current.as_deref() == Some(cwd.as_str()) {
                return;
            }
            state.begin_osc()
        };
        let Some(guard) = try_acquire_worker(&self.workers, MAX_OSC_CWD_WORKERS) else {
            self.notify_update(|state| state.apply_osc(seq, proc_seq, cwd, None));
            return;
        };
        let weak = Arc::downgrade(self);
        let worker_cwd = cwd.clone();
        if let Err(e) = std::thread::Builder::new().name(format!("s{}-cwd", self.session_id)).spawn(move || {
            let _guard = guard;
            let Some(coord) = weak.upgrade() else { return };
            if coord.state.lock().osc_seq != seq {
                return;
            }
            // Release strong ref before blocking filesystem I/O so an exit on
            // a hung mount does not keep session/coordinator state alive.
            drop(coord);
            let canonical = canonicalize(&worker_cwd);
            let Some(coord) = weak.upgrade() else { return };
            coord.notify_update(|state| state.apply_osc(seq, proc_seq, worker_cwd, canonical));
        }) {
            log::warn!("session {}: couldn't spawn cwd worker: {e}", self.session_id);
            self.notify_update(|state| state.apply_osc(seq, proc_seq, cwd, None));
        }
    }
}

pub(crate) struct Session {
    pub(crate) id: SessionId,
    pub(crate) daemon: Weak<Daemon>,
    pub(crate) term: Terminal,
    /// Process control (kill, wait, foreground). Never held across I/O.
    pub(crate) pty: Mutex<Pty>,
    /// Input writes, through their own handle on the master: a write blocks
    /// while the program doesn't read, and that mustn't hold up `pty`
    /// (closing the tab of a hung program, #233).
    pub(crate) input: Mutex<PtyInput>,
    /// Held while feeding + broadcasting, so taking a snapshot and
    /// (un)subscribing are atomic with respect to the output stream: no gap,
    /// no overlap. Also acquired before `cwd.state` when notifying CWD changes.
    pub(crate) subs: Arc<Mutex<Vec<Arc<Subscriber>>>>,
    /// Number of subscribers in `StateSync` or `StatusOnly` that need
    /// out-of-band `ServerMsg::TermEvent` forwarding. Zero on local `Raw`-only
    /// sessions so the output hot path does zero extra work.
    pub(crate) event_subs: AtomicUsize,
    /// Number of subscribers in `StreamMode::StateSync`. Zero on local `Raw`
    /// sessions -> `state_tracker` stays `None` and the output hot path pays
    /// one relaxed load.
    pub(crate) state_sync_subs: AtomicUsize,
    /// Set when terminal output or resize dirtied this session for `StateSync`.
    pub(crate) state_dirty: AtomicBool,
    /// Lazily allocated semantic diff tracker (only created once a `StateSync`
    /// subscriber attaches).
    pub(crate) state_tracker: Mutex<Option<StateTracker>>,
    /// Timestamp when DEC mode 2026 synchronized output started holding back a
    /// `StateSync` sample (bounded by [`SYNC_HOLD_DEADLINE`]).
    pub(crate) sync_hold_since: Mutex<Option<Instant>>,
    pub(crate) created_unix: u64,
    /// The foreground program, kept current by `fg` (see [`Session::watch_foreground`]).
    pub(crate) process: Mutex<Option<String>>,
    /// Serialized working directory state (`OSC 7` + `/proc/<pid>/cwd`).
    pub(crate) cwd: Arc<CwdCoordinator>,
    pub(crate) fg: OnceLock<ForegroundWatch>,
    /// goatty's managed shell (zsh handles reload requests).
    pub(crate) managed: bool,
    /// Lets a restart stop the output pump between two reads (Unix only).
    #[cfg(unix)]
    pub(crate) pause: Pause,
    /// The process and the PTY master/resizer, known without taking a lock.
    pub(crate) pid: Option<u32>,
    #[cfg(unix)]
    pub(crate) master_fd: RawFd,
    #[cfg(windows)]
    pub(crate) resizer: goatty_term::pty::PtyResizer,
    /// Terminal UI events (used to observe OSC 7 `CwdChanged`).
    pub(crate) ui_events: flume::Receiver<UiEvent>,
    /// The terminal's query answers on their way to the PTY: the replies
    /// thread's queue and how many it took and wrote, so a restart can wait
    /// until none is left behind.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub(crate) replies: flume::Receiver<Vec<u8>>,
    pub(crate) replies_taken: AtomicU64,
    pub(crate) replies_written: AtomicU64,
    /// The connection that sets the session's size (#12). Guarded by
    /// `subs`' order: only changed while `subs` is held.
    pub(crate) controller: Mutex<Option<u64>>,
    /// The connection that created the session, until it subscribes: it
    /// gets control even when another client attached in between. `None`
    /// for restored sessions. Changed while `subs` is held.
    pub(crate) creator: Mutex<Option<u64>>,
    /// Exit code once the session has finished (`Some(code)`). Read and written
    /// only while `subs` is held so a subscriber racing with `finish` never
    /// misses `ServerMsg::Exited`.
    pub(crate) exited: Mutex<Option<Option<u32>>>,
    /// v21: highest accepted `InputV2::seq` per connection lineage token,
    /// bounded to the most recent 32 lineages for exactly-once replay across
    /// cellular blackouts and reconnects.
    pub(crate) input_seqs: Mutex<VecDeque<([u8; 16], u64)>>,
}

#[cfg(unix)]
impl Session {
    /// No query answer waits to be written.
    pub(crate) fn replies_idle(&self) -> bool {
        self.replies.is_empty() && self.replies_taken.load(Ordering::SeqCst) == self.replies_written.load(Ordering::SeqCst)
    }

    /// How the session's PTY is named in systemd's fd store.
    pub(crate) fn stored(&self) -> StoredPty {
        StoredPty { id: self.id, created_unix: self.created_unix, managed: self.managed }
    }
}

/// Stopping the output pump without losing output: once it's paused, every
/// byte it read is in the terminal, and the rest waits in the PTY for
/// whoever reads it next (the next goattyd, after a restart).
#[cfg(unix)]
pub(crate) struct Pause {
    requested: AtomicBool,
    /// The pump is parked.
    parked: Mutex<bool>,
    changed: Condvar,
    /// Wakes the pump out of `poll`.
    wake_rx: OwnedFd,
    wake_tx: OwnedFd,
}

#[cfg(unix)]
impl Pause {
    pub(crate) fn new() -> std::io::Result<Self> {
        let (wake_rx, wake_tx) = std::io::pipe()?;
        let (wake_rx, wake_tx) = (OwnedFd::from(wake_rx), OwnedFd::from(wake_tx));
        for fd in [&wake_rx, &wake_tx] {
            // SAFETY: plain fcntl calls on an open fd.
            let ok = unsafe {
                let flags = libc::fcntl(fd.as_raw_fd(), libc::F_GETFL);
                flags >= 0 && libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, flags | libc::O_NONBLOCK) == 0
            };
            if !ok {
                return Err(std::io::Error::last_os_error());
            }
        }
        Ok(Self { requested: AtomicBool::new(false), parked: Mutex::new(false), changed: Condvar::new(), wake_rx, wake_tx })
    }

    /// Ask the pump to stop and wait until it has (or `timeout` passed).
    /// True when it's parked, or already gone.
    pub(crate) fn pause(&self, timeout: Duration) -> bool {
        self.requested.store(true, Ordering::SeqCst);
        // SAFETY: writing one byte from a valid buffer to our own pipe.
        unsafe { libc::write(self.wake_tx.as_raw_fd(), [1u8].as_ptr().cast(), 1) };
        let deadline = Instant::now() + timeout;
        let mut parked = self.parked.lock();
        while !*parked {
            if self.changed.wait_until(&mut parked, deadline).timed_out() {
                return *parked;
            }
        }
        true
    }

    /// Let the pump go on (the restart didn't happen).
    pub(crate) fn resume(&self) {
        // Under the lock, so the pump can't miss the wake-up.
        let _parked = self.parked.lock();
        self.requested.store(false, Ordering::SeqCst);
        self.changed.notify_all();
    }

    /// Pump side: park while a pause is requested.
    fn park_if_requested(&self) {
        let mut buf = [0u8; 16];
        // SAFETY: draining our own non-blocking pipe into a valid buffer.
        while unsafe { libc::read(self.wake_rx.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) } > 0 {}
        if !self.requested.load(Ordering::SeqCst) {
            return;
        }
        let mut parked = self.parked.lock();
        *parked = true;
        self.changed.notify_all();
        while self.requested.load(Ordering::SeqCst) {
            self.changed.wait(&mut parked);
        }
        *parked = false;
    }

    /// Pump side: it's gone for good (EOF), which counts as parked.
    fn finished(&self) {
        *self.parked.lock() = true;
        self.changed.notify_all();
    }
}

impl Session {
    /// Start tracking the foreground program and working directory: subscribers
    /// get `ServerMsg::Process` and `ServerMsg::Cwd` whenever they change.
    pub(crate) fn watch_foreground(self: &Arc<Self>) -> std::io::Result<()> {
        let probe = {
            let s: Weak<Self> = Arc::downgrade(self);
            move || {
                let s = s.upgrade()?;
                let name = s.pty.lock().foreground_name();
                let proc_cwd = s.proc_cwd();
                s.maybe_update_proc_cwd(proc_cwd);
                name
            }
        };
        let on_change = {
            let s: Weak<Self> = Arc::downgrade(self);
            move |name: Option<String>| {
                if let Some(s) = s.upgrade() {
                    s.set_process(name);
                }
            }
        };
        let watch = ForegroundWatch::spawn(format!("s{}-fg", self.id), probe, on_change)?;
        let _ = self.fg.set(watch);
        Ok(())
    }

    /// Something happened on the PTY: look at the foreground again soon.
    pub(crate) fn poke_foreground(&self) {
        if let Some(w) = self.fg.get() {
            w.poke();
        }
    }

    fn set_process(&self, name: Option<String>) {
        *self.process.lock() = name.clone();
        if let Some(d) = self.daemon.upgrade() {
            d.mark_sessions_dirty();
        }
        let Ok(frame) = encode(&ServerMsg::Process { session: self.id, name }) else { return };
        // Not stream data: doesn't count against the flow-control window.
        for sub in self.subs.lock().iter() {
            sub.push(frame.clone(), 0);
        }
    }

    fn proc_cwd(&self) -> Option<PathBuf> {
        goatty_term::process::cwd(self.pid?)
    }

    pub(crate) fn current_cwd(&self) -> Option<String> {
        self.cwd.current().or_else(|| self.proc_cwd().map(|p| p.to_string_lossy().into_owned()))
    }

    fn maybe_update_proc_cwd(&self, proc_cwd: Option<PathBuf>) {
        self.cwd.apply_proc(proc_cwd);
    }

    pub(crate) fn set_osc_cwd(&self, cwd: String) {
        self.cwd.apply_osc_async(cwd);
    }

    /// Record `seq` for `lineage` (v21 `InputV2` exactly-once deduplication).
    /// Returns `(true, seq)` when `seq` is fresh and should be written to the
    /// PTY, or `(false, highest_seen)` when `seq` was already processed (e.g.
    /// replayed after a cellular blackout before its `InputAck` arrived).
    pub(crate) fn accept_input_seq(&self, lineage: [u8; 16], seq: u64) -> (bool, u64) {
        if seq == 0 {
            return (true, 0);
        }
        let mut map = self.input_seqs.lock();
        if let Some(pos) = map.iter().position(|(tok, _)| *tok == lineage) {
            let (_, last) = map[pos];
            if seq <= last {
                return (false, last);
            }
            map.remove(pos);
            map.push_back((lineage, seq));
            return (true, seq);
        }
        if map.len() >= 32 {
            map.pop_front();
        }
        map.push_back((lineage, seq));
        (true, seq)
    }

    pub(crate) fn info(&self) -> SessionInfo {
        let (cols, rows) = self.term.size();
        let tracked_cwd = self.cwd.current();
        let proc_cwd = self.proc_cwd();
        SessionInfo {
            id: self.id,
            pid: self.pid,
            title: self.term.title(),
            cwd: tracked_cwd.or_else(|| proc_cwd.map(|p| p.to_string_lossy().into_owned())),
            cols,
            rows,
            attached: self.subs.lock().len() as u32,
            created_unix: self.created_unix,
            process: self.process.lock().clone(),
        }
    }

    /// Connection `from` asks for size `ws`. It's recorded as what `from`
    /// wants; the session takes it when `from` controls the session (a
    /// client older than v14 takes control here). Rows reflow, so
    /// subscribers that number lines hear the new top line: all of them
    /// when the size changed, else just `from`. Lagging ones don't: they lack
    /// output the line counts, and their `Resync` brings the line.
    pub(crate) fn resize(&self, ws: WinSize, from: u64) {
        // The reflow and its top line are one point in the stream, like a
        // snapshot and its top line in `subscribe`/`resync`.
        let subs = self.subs.lock();
        let Some(sub) = subs.iter().find(|s| s.conn == from) else { return };
        *sub.wanted.lock() = ws;
        let mut controller = self.controller.lock();
        let took = *controller != Some(from) && !sub.size_ctl;
        if took {
            *controller = Some(from);
        }
        if *controller != Some(from) {
            return; // watching at someone else's size
        }
        drop(controller);
        let changed = self.apply_size(ws);
        if changed || took {
            self.push_size_control(&subs, None);
        }
        self.push_resized(&subs, changed, Some(from));
    }

    /// Connection `conn` takes control of the session's size (`TakeSize`):
    /// the session takes the size it last asked for.
    pub(crate) fn take_size(&self, conn: u64) {
        let subs = self.subs.lock();
        let Some(sub) = subs.iter().find(|s| s.conn == conn) else { return };
        if self.creator.lock().is_some_and(|c| c != conn) {
            return; // the creator gets it first (`subscribe`)
        }
        let ws = *sub.wanted.lock();
        let mut controller = self.controller.lock();
        if *controller == Some(conn) {
            return;
        }
        *controller = Some(conn);
        drop(controller);
        let changed = self.apply_size(ws);
        self.push_size_control(&subs, None);
        self.push_resized(&subs, changed, Some(conn));
    }

    /// Resize the PTY and the authoritative terminal to `ws`. Caller holds
    /// `subs`, so (when the ioctl succeeds) the PTY has the size before any
    /// client hears of it, and sizes apply in the order they were decided.
    /// True when the size changed.
    fn apply_size(&self, ws: WinSize) -> bool {
        let size = to_size(ws);
        #[cfg(unix)]
        {
            // SAFETY: `master_fd` is open as long as `pty`, which `self` owns.
            let master = unsafe { BorrowedFd::borrow_raw(self.master_fd) };
            if let Err(e) = goatty_term::pty::set_window_size(master, size) {
                log::warn!("session {}: resize failed: {e}", self.id);
            }
        }
        #[cfg(windows)]
        {
            if let Err(e) = self.resizer.resize(size) {
                log::warn!("session {}: resize failed: {e}", self.id);
            }
        }
        let changed = self.term.size() != (size.cols, size.rows);
        // The cell size alone can change too (a font change keeping the
        // grid): images are placed with it.
        if changed || self.term.cell_size() != (size.cell_width, size.cell_height) {
            self.term.resize(size);
        }
        if changed {
            if self.state_sync_subs.load(Ordering::Relaxed) > 0 {
                self.state_dirty.store(true, Ordering::Release);
                if let Some(d) = self.daemon.upgrade() {
                    d.wake_state_sync();
                }
            }
            if let Some(d) = self.daemon.upgrade() {
                d.mark_sessions_dirty();
            }
        }
        changed
    }

    /// Tell v14 subscribers (all, or just `only`) the session's size and
    /// whether they control it. Caller holds `subs`.
    fn push_size_control(&self, subs: &[Arc<Subscriber>], only: Option<u64>) {
        let controller = *self.controller.lock();
        let (cols, rows) = self.term.size();
        let size = WinSize { cols, rows, cell_width: 0, cell_height: 0 };
        let frame = |controlling| encode(&ServerMsg::SizeControl { session: self.id, size, controlling }).ok();
        let (mut yes, mut no) = (None, None);
        for sub in subs.iter().filter(|s| s.size_ctl && only.is_none_or(|c| c == s.conn)) {
            let controlling = controller == Some(sub.conn);
            let slot = if controlling { &mut yes } else { &mut no };
            if let Some(f) = slot.get_or_insert_with(|| frame(controlling)) {
                sub.push(f.clone(), 0);
            }
        }
    }

    /// The controller left: hand control to the newest remaining subscriber,
    /// which brings its size. Caller holds `subs`.
    fn hand_over(&self, subs: &[Arc<Subscriber>], gone: u64) {
        let mut controller = self.controller.lock();
        let reserved = *self.creator.lock();
        if controller.is_none_or(|c| c != gone && (subs.iter().any(|s| s.conn == c) || reserved == Some(c))) {
            return;
        }
        let next = subs.last();
        *controller = next.map(|s| s.conn);
        drop(controller);
        let Some(next) = next else { return };
        let ws = *next.wanted.lock();
        let changed = self.apply_size(ws);
        self.push_size_control(subs, None);
        self.push_resized(subs, changed, None);
    }

    /// Atomically transfer size control (and creator reservation) from an
    /// evicted connection `old_conn` to its replacement `new_conn` BEFORE
    /// `old_conn` unsubscribes, so a concurrent watcher never steals control
    /// or resizes the session while `new_conn` is sending `AttachResume` (M-a).
    pub(crate) fn transfer_control(&self, old_conn: u64, new_conn: u64) -> bool {
        let _subs = self.subs.lock();
        let mut transferred = false;
        let mut controller = self.controller.lock();
        let mut creator = self.creator.lock();
        if *controller == Some(old_conn) {
            *controller = Some(new_conn);
            *creator = Some(new_conn);
            transferred = true;
        } else if *creator == Some(old_conn) {
            *creator = Some(new_conn);
            transferred = true;
        }
        transferred
    }

    /// Release any transferred control reservation if `conn` disconnected
    /// without subscribing to this session.
    pub(crate) fn release_control(&self, conn: u64) {
        let subs = self.subs.lock();
        let mut creator = self.creator.lock();
        if *creator == Some(conn) {
            *creator = None;
        }
        drop(creator);
        self.hand_over(&subs, conn);
    }

    /// Caller holds `subs`.
    fn push_resized(&self, subs: &[Arc<Subscriber>], changed: bool, from: Option<u64>) {
        if let Some(line) = self.term.top_line() {
            let frame = encode(&ServerMsg::TopLine { session: self.id, line, cause: TopLineCause::Resize }).ok();
            let wants = |s: &Subscriber| s.lines && !s.lagging.load(Ordering::Acquire) && (changed || Some(s.conn) == from);
            for sub in subs.iter().filter(|s| wants(s)) {
                if let Some(f) = &frame {
                    sub.push(f.clone(), 0);
                }
            }
        }
    }

    /// The top line message after a snapshot, for clients that number lines.
    fn push_top_line(&self, sub: &Subscriber, cause: TopLineCause) {
        if !sub.lines {
            return;
        }
        if let Some(line) = self.term.top_line()
            && let Ok(f) = encode(&ServerMsg::TopLine { session: self.id, line, cause })
        {
            sub.push(f, 0);
        }
    }

    /// Snapshot + subscribe under one lock, asking for size `size`. The
    /// subscriber takes control of the session's size when nobody has it
    /// (or it had it already, or it predates v14); then the snapshot already
    /// has its geometry (reflowed by the VT core). Returns the subscriber.
    pub(crate) fn subscribe(&self, sub_conn: SubConn<'_>, req: ReqId, size: WinSize, opts: StreamOpts) -> Arc<Subscriber> {
        let SubConn { id: conn, features, flow: conn_flow, tx } = sub_conn;
        let mut subs = self.subs.lock();
        subs.retain(|s| {
            if s.conn == conn {
                s.release_flow();
                false
            } else {
                true
            }
        }); // re-attach on the same connection replaces
        {
            let mut controller = self.controller.lock();
            // The connection that created the session gets it, even if
            // someone else attached before its own subscription.
            let mut creator = self.creator.lock();
            let reserved = creator.is_some_and(|c| c != conn);
            if *creator == Some(conn) {
                *creator = None;
            }
            drop(creator);
            let free = controller.is_none_or(|c| c == conn || !subs.iter().any(|s| s.conn == c));
            if (free && !reserved) || !features.size_ctl {
                let took = *controller != Some(conn);
                *controller = Some(conn);
                drop(controller);
                let changed = self.apply_size(size);
                if took || changed {
                    // The others watch at the new size from here on.
                    self.push_size_control(&subs, None);
                }
                self.push_resized(&subs, changed, None);
            }
        }
        // Local links (`StreamOpts::LOCAL`, 8 MiB) stay fixed lossless with
        // zero per-chunk overhead. Smaller (remote) windows share the
        // connection's adaptive `FlowControl`.
        let (fixed_window, flow) = if opts.window >= StreamOpts::MAX_WINDOW {
            (u64::from(opts.window), None)
        } else {
            let initial = u64::from(opts.window.max(StreamOpts::MIN_WINDOW));
            let min_w = if features.flow_control {
                u64::from(StreamOpts::MIN_WINDOW)
            } else {
                // Pre-v15 peers never receive `FlowWindow` and ack every
                // `REMOTE.window / 4`, so never let their floor drop below 256 KiB.
                initial.max(u64::from(StreamOpts::REMOTE.window))
            };
            conn_flow.init_if_needed(initial, min_w, features.flow_control);
            (initial, Some(SubFlow::new(conn_flow.clone())))
        };
        let sub = Arc::new(Subscriber {
            conn,
            session: self.id,
            tx: tx.clone(),
            fixed_window,
            flow,
            sent: AtomicU64::new(0),
            acked: AtomicU64::new(0),
            lagging: AtomicBool::new(false),
            skipped: AtomicU64::new(0),
            lines: features.lines,
            cwd: features.cwd,
            size_ctl: features.size_ctl,
            wanted: Mutex::new(size),
            zstd: AtomicBool::new(features.zstd),
            stream_zstd: AtomicBool::new(features.stream_zstd),
            defer_images: AtomicBool::new(features.defer_images),
            mode: AtomicU8::new(MODE_RAW),
            state_epoch: AtomicU64::new(0),
            state_sent_gen: AtomicU64::new(0),
            state_acked_gen: AtomicU64::new(0),
            state_in_flight: AtomicU32::new(0),
            state_sent_at: Mutex::new(None),
            last_graphics_fp: AtomicU64::new(if features.defer_images { 0 } else { self.term.graphics_fingerprint() }),
            pending_input_acks: Mutex::new(VecDeque::new()),
        });
        // Before the snapshot: a watching client sizes its terminal first, so
        // the snapshot lands in a grid of the session's size.
        self.push_size_control(std::slice::from_ref(&sub), None);
        let snapshot = self.term.reattach_snapshot_opts(opts.history as usize, !features.defer_images);
        sub.push_snapshot(ServerMsg::Attached { req, session: self.id, snapshot });
        self.push_top_line(&sub, TopLineCause::Attach);
        let name = self.process.lock().clone();
        if name.is_some()
            && let Ok(f) = encode(&ServerMsg::Process { session: self.id, name })
        {
            sub.push(f, 0);
        }
        if sub.cwd {
            let cwd = self.cwd.current();
            if cwd.is_some()
                && let Ok(f) = encode(&ServerMsg::Cwd { session: self.id, cwd })
            {
                sub.push(f, 0);
            }
        }
        if let Some(code) = *self.exited.lock() {
            if let Ok(f) = encode(&ServerMsg::Exited { session: self.id, code }) {
                let _ = sub.tx.send(Outbound::session(f, self.id));
            }
            sub.release_flow();
        } else {
            subs.push(sub.clone());
            self.recount_event_subs(&subs);
        }
        if let Some(d) = self.daemon.upgrade() {
            d.mark_sessions_dirty();
        }
        sub
    }

    fn recount_event_subs(&self, subs: &[Arc<Subscriber>]) {
        let count = subs.iter().filter(|s| s.stream_mode() != StreamMode::Raw).count();
        self.event_subs.store(count, Ordering::Relaxed);
        let new_ss = subs.iter().filter(|s| s.stream_mode() == StreamMode::StateSync).count();
        let old_ss = self.state_sync_subs.swap(new_ss, Ordering::AcqRel);
        if let Some(d) = self.daemon.upgrade() {
            if new_ss > old_ss {
                for _ in 0..(new_ss - old_ss) {
                    d.add_state_sync_sub();
                }
            } else if old_ss > new_ss {
                for _ in 0..(old_ss - new_ss) {
                    d.remove_state_sync_sub();
                }
            }
        }
    }

    /// Change the stream delivery mode for subscriber `conn`.
    pub(crate) fn set_stream_mode(&self, conn: u64, mode: StreamMode) {
        let subs = self.subs.lock();
        let Some(sub) = subs.iter().find(|s| s.conn == conn) else { return };
        let prev = sub.stream_mode();
        if prev == mode {
            return;
        }
        sub.mode.store(mode_to_u8(mode), Ordering::Release);
        self.recount_event_subs(&subs);
        match (prev, mode) {
            (_, StreamMode::Raw) => {
                // Returning from StatusOnly/StateSync to Raw: reset StateSync
                // epoch so a later return to StateSync starts cleanly, flush
                // any deferred StateSync InputAcks, and send a catch-up Resync.
                sub.state_epoch.store(0, Ordering::Release);
                sub.state_sent_gen.store(0, Ordering::Release);
                sub.state_in_flight.store(0, Ordering::Release);
                Self::flush_all_pending_input_acks(self.id, sub);
                self.resync(sub);
            }
            (_, StreamMode::StatusOnly) => {
                Self::flush_all_pending_input_acks(self.id, sub);
                // Push current program status & title so a newly StatusOnly
                // subscriber has accurate tab badges immediately.
                let status_vt = self.term.status_vt_snapshot();
                if !status_vt.is_empty()
                    && let Ok(f) = encode(&ServerMsg::TermEvent { session: self.id, event: TermEventKind::StatusVt(status_vt) })
                {
                    sub.push(f, 0);
                }
            }
            (_, StreamMode::StateSync) => {
                // Sample current grid and immediately send an authoritative
                // ScreenPatch (or Resync when active inline images are present
                // and not deferred) so the client has an exact `(epoch, gen)`.
                let mut tracker_guard = self.state_tracker.lock();
                let tracker = tracker_guard.get_or_insert_with(StateTracker::new);
                tracker.sample(&self.term);
                let graphics_fp = if sub.defer_images.load(Ordering::Relaxed) { 0 } else { self.term.graphics_fingerprint() };
                if graphics_fp != 0 && sub.last_graphics_fp.load(Ordering::Acquire) != graphics_fp {
                    let latest_epoch = tracker.epoch();
                    let latest_gen = tracker.generation();
                    drop(tracker_guard);
                    self.resync(sub);
                    sub.last_graphics_fp.store(graphics_fp, Ordering::Release);
                    sub.state_epoch.store(latest_epoch, Ordering::Release);
                    sub.state_sent_gen.store(latest_gen, Ordering::Release);
                    *sub.state_sent_at.lock() = Some(Instant::now());
                    return;
                }
                let cur_epoch = sub.state_epoch.load(Ordering::Acquire);
                let cur_gen = sub.state_sent_gen.load(Ordering::Acquire);
                if let Some(patch) = tracker.build_patch(cur_epoch, cur_gen) {
                    let wire = to_wire_patch(patch);
                    sub.state_epoch.store(wire.epoch, Ordering::Release);
                    sub.state_sent_gen.store(wire.generation, Ordering::Release);
                    sub.state_in_flight.fetch_add(1, Ordering::AcqRel);
                    *sub.state_sent_at.lock() = Some(Instant::now());
                    if let Ok(f) = encode(&ServerMsg::ScreenPatch { session: self.id, patch: wire }) {
                        sub.push(f, 0);
                    }
                }
            }
        }
    }

    /// v21 stateless incremental resume (`ClientMsg::AttachResume`).
    ///
    /// When `mode != StreamMode::Raw`, `last_epoch != 0`, and the session's
    /// current `StateTracker` epoch matches `last_epoch` (no resize/screen
    /// switch/daemon restart happened while away), replies with a tiny
    /// `ServerMsg::Resumed` cumulative `ScreenPatch` instead of a full
    /// `ServerMsg::Attached` snapshot. Otherwise falls back seamlessly to
    /// `subscribe` + `set_stream_mode`.
    pub(crate) fn subscribe_resume(
        &self,
        sub_conn: SubConn<'_>,
        req: ReqId,
        size: WinSize,
        opts: StreamOpts,
        mode: StreamMode,
        resume: (u64, u64),
    ) -> Arc<Subscriber> {
        let (last_epoch, last_generation) = resume;
        if mode == StreamMode::Raw || last_epoch == 0 {
            let sub = self.subscribe(sub_conn, req, size, opts);
            if mode != StreamMode::Raw {
                self.set_stream_mode(sub_conn.id, mode);
            }
            return sub;
        }

        let SubConn { id: conn, features, flow: conn_flow, tx } = sub_conn;
        let mut subs = self.subs.lock();
        // Check whether our tracker's current epoch matches `last_epoch` and
        // whether taking size control would resize the session.
        let mut tracker_guard = self.state_tracker.lock();
        let tracker = tracker_guard.get_or_insert_with(StateTracker::new);
        tracker.sample(&self.term);
        let size_matches = self.term.size() == (size.cols.max(2), size.rows.max(1));
        if tracker.epoch() != last_epoch || !size_matches {
            drop(tracker_guard);
            drop(subs);
            let sub = self.subscribe(sub_conn, req, size, opts);
            self.set_stream_mode(conn, mode);
            return sub;
        }

        // Epoch matches! Build cumulative patch (or empty no-op patch if already up to date).
        let patch = tracker.build_patch(last_epoch, last_generation).unwrap_or_else(|| {
            // Client is already at `last_generation`: build an empty no-op patch.
            let mut empty = tracker.build_patch(0, 0).expect("sampled tracker has gen >= 1");
            empty.base_generation = last_generation;
            empty.dirty_rows.clear();
            empty.scroll_up = 0;
            empty.title = None;
            empty.extra_vt.clear();
            empty
        });
        let wire = to_wire_patch(patch);
        let (patch_epoch, patch_gen) = (wire.epoch, wire.generation);
        drop(tracker_guard);

        subs.retain(|s| {
            if s.conn == conn {
                s.release_flow();
                false
            } else {
                true
            }
        });
        {
            let mut controller = self.controller.lock();
            let mut creator = self.creator.lock();
            let reserved = creator.is_some_and(|c| c != conn);
            if *creator == Some(conn) {
                *creator = None;
            }
            drop(creator);
            let free = controller.is_none_or(|c| c == conn || !subs.iter().any(|s| s.conn == c));
            if (free && !reserved) || !features.size_ctl {
                let took = *controller != Some(conn);
                *controller = Some(conn);
                drop(controller);
                if took {
                    self.push_size_control(&subs, None);
                }
            }
        }

        let (fixed_window, flow) = if opts.window >= StreamOpts::MAX_WINDOW {
            (u64::from(opts.window), None)
        } else {
            let initial = u64::from(opts.window.max(StreamOpts::MIN_WINDOW));
            let min_w =
                if features.flow_control { u64::from(StreamOpts::MIN_WINDOW) } else { initial.max(u64::from(StreamOpts::REMOTE.window)) };
            conn_flow.init_if_needed(initial, min_w, features.flow_control);
            (initial, Some(SubFlow::new(conn_flow.clone())))
        };
        let sub = Arc::new(Subscriber {
            conn,
            session: self.id,
            tx: tx.clone(),
            fixed_window,
            flow,
            sent: AtomicU64::new(0),
            acked: AtomicU64::new(0),
            lagging: AtomicBool::new(false),
            skipped: AtomicU64::new(0),
            lines: features.lines,
            cwd: features.cwd,
            size_ctl: features.size_ctl,
            wanted: Mutex::new(size),
            zstd: AtomicBool::new(features.zstd),
            stream_zstd: AtomicBool::new(features.stream_zstd),
            defer_images: AtomicBool::new(features.defer_images),
            mode: AtomicU8::new(mode_to_u8(mode)),
            state_epoch: AtomicU64::new(patch_epoch),
            state_sent_gen: AtomicU64::new(patch_gen),
            state_acked_gen: AtomicU64::new(patch_gen),
            state_in_flight: AtomicU32::new(0),
            state_sent_at: Mutex::new(Some(Instant::now())),
            last_graphics_fp: AtomicU64::new(if features.defer_images { 0 } else { self.term.graphics_fingerprint() }),
            pending_input_acks: Mutex::new(VecDeque::new()),
        });
        self.push_size_control(std::slice::from_ref(&sub), None);
        if let Ok(f) = encode(&ServerMsg::Resumed { req, session: self.id, patch: wire }) {
            sub.push(f, 0);
        }
        let name = self.process.lock().clone();
        if name.is_some()
            && let Ok(f) = encode(&ServerMsg::Process { session: self.id, name })
        {
            sub.push(f, 0);
        }
        if sub.cwd {
            let cwd = self.cwd.current();
            if cwd.is_some()
                && let Ok(f) = encode(&ServerMsg::Cwd { session: self.id, cwd })
            {
                sub.push(f, 0);
            }
        }
        if let Some(code) = *self.exited.lock() {
            if let Ok(f) = encode(&ServerMsg::Exited { session: self.id, code }) {
                let _ = sub.tx.send(Outbound::session(f, self.id));
            }
            sub.release_flow();
        } else {
            subs.push(sub.clone());
            self.recount_event_subs(&subs);
        }
        if let Some(d) = self.daemon.upgrade() {
            d.mark_sessions_dirty();
        }
        sub
    }

    /// Queue an `InputAck` for a `StateSync` subscriber so it is emitted ONLY
    /// after a `ScreenPatch` sampled at least `delay` after `written_at` has
    /// been sent on this session's lane (preventing `InputAck` from arriving
    /// before the echo patch and tripping predictor glitches, H3).
    /// Returns `true` if deferred to `StateSync`, `false` if the subscriber is
    /// not in `StateSync` (caller should emit via `input_loop`).
    pub(crate) fn defer_state_sync_input_ack(&self, sub: &Subscriber, seq: u64, written_at: Instant) -> bool {
        if sub.stream_mode() != StreamMode::StateSync {
            return false;
        }
        sub.pending_input_acks.lock().push_back((seq, written_at));
        if !self.state_dirty.swap(true, Ordering::AcqRel)
            && let Some(d) = self.daemon.upgrade()
        {
            d.wake_state_sync();
        }
        true
    }

    fn flush_all_pending_input_acks(session_id: SessionId, sub: &Subscriber) {
        let mut q = sub.pending_input_acks.lock();
        if let Some((ack_seq, _)) = q.back().copied() {
            q.clear();
            drop(q);
            if let Ok(f) = encode(&ServerMsg::InputAck { session: session_id, ack_seq }) {
                sub.push(f, 0);
            }
        }
    }

    /// Client acknowledged applying `ScreenPatch` up to `(epoch, generation)`.
    pub(crate) fn on_state_ack(&self, sub: &Subscriber, epoch: u64, generation: u64) {
        if sub.state_epoch.load(Ordering::Acquire) != epoch {
            return;
        }
        sub.state_acked_gen.fetch_max(generation, Ordering::AcqRel);
        let sent = sub.state_sent_gen.load(Ordering::Acquire);
        if generation >= sent {
            sub.state_in_flight.store(0, Ordering::Release);
        } else {
            let _ = sub.state_in_flight.try_update(Ordering::AcqRel, Ordering::Acquire, |n| Some(n.saturating_sub(1)));
        }
        if self.state_dirty.load(Ordering::Acquire)
            && let Some(d) = self.daemon.upgrade()
        {
            d.wake_state_sync();
        }
    }

    /// Sample this session and fan out cumulative `ScreenPatch`es to paced
    /// `StateSync` subscribers. Returns `Some(delay)` if the scheduler should
    /// revisit after `delay` (e.g. coalescing or mode-2026 hold).
    ///
    /// Lock ordering: ALWAYS `subs` → `state_tracker` → `term` (matching
    /// `set_stream_mode` and `subscribe_resume`), and pacing eligibility is
    /// checked BEFORE locking `state_tracker` or `term` so a slow `StateSync`
    /// subscriber never contends with a local `Raw` flood.
    pub(crate) fn flush_state_sync(&self) -> Option<Duration> {
        if self.state_sync_subs.load(Ordering::Acquire) == 0 {
            return None;
        }
        if !self.state_dirty.load(Ordering::Acquire) {
            return None;
        }

        let subs = self.subs.lock();
        self.flush_state_sync_locked(&subs, false)
    }

    /// Caller holds `subs`. When `force` is true (e.g. on process exit),
    /// bypasses coalescing, `MAX_STATE_IN_FLIGHT`, and DEC mode 2026 holds so
    /// the final screen state is guaranteed to precede `ServerMsg::Exited`.
    fn flush_state_sync_locked(&self, subs: &[Arc<Subscriber>], force: bool) -> Option<Duration> {
        let now = Instant::now();
        let mut retry_after: Option<Duration> = None;
        let mut any_deferred = false;
        let mut eligible: Vec<usize> = Vec::new();
        const INPUT_ACK_ECHO_DELAY: Duration = Duration::from_millis(50);

        for (idx, sub) in subs.iter().enumerate() {
            if sub.stream_mode() != StreamMode::StateSync {
                continue;
            }
            // Check if this subscriber has pending InputAcks that aren't mature yet.
            let pending_ack_wait = sub.pending_input_acks.lock().front().map(|&(_, t)| {
                let elapsed = now.saturating_duration_since(t);
                if elapsed < INPUT_ACK_ECHO_DELAY { INPUT_ACK_ECHO_DELAY - elapsed } else { Duration::ZERO }
            });
            if !force {
                let last_sent = *sub.state_sent_at.lock();
                if let Some(t) = last_sent {
                    let since = now.saturating_duration_since(t);
                    if since < STATE_COALESCE_INTERVAL {
                        any_deferred = true;
                        let rem = STATE_COALESCE_INTERVAL - since;
                        retry_after = Some(retry_after.map_or(rem, |cur| cur.min(rem)));
                        continue;
                    }
                }
                let in_flight = sub.state_in_flight.load(Ordering::Acquire);
                let safety_expired = last_sent.is_none_or(|t| now.saturating_duration_since(t) >= STATE_ACK_SAFETY);
                if in_flight >= MAX_STATE_IN_FLIGHT && !safety_expired {
                    any_deferred = true;
                    continue;
                }
            }
            if let Some(rem) = pending_ack_wait
                && !rem.is_zero()
                && !force
            {
                any_deferred = true;
                retry_after = Some(retry_after.map_or(rem, |cur| cur.min(rem)));
            }
            eligible.push(idx);
        }

        if eligible.is_empty() {
            // Leave `state_dirty` armed when any subscriber was deferred so an
            // incoming `StateAck` or coalesce timer always sees it; clear only
            // if there are no `StateSync` subscribers left.
            if !any_deferred {
                self.state_dirty.store(false, Ordering::Release);
            }
            return retry_after;
        }

        // Honor DEC mode 2026 synchronized output up to SYNC_HOLD_DEADLINE.
        if !force {
            if self.term.synchronized_output() {
                let mut hold = self.sync_hold_since.lock();
                let since = *hold.get_or_insert_with(Instant::now);
                let elapsed = since.elapsed();
                if elapsed < SYNC_HOLD_DEADLINE {
                    let rem = SYNC_HOLD_DEADLINE - elapsed;
                    return Some(retry_after.map_or(rem, |cur| cur.min(rem)));
                }
                *hold = None;
            } else {
                *self.sync_hold_since.lock() = None;
            }
        }

        // Only clear `state_dirty` if no subscriber is deferred; keeping it
        // true throughout avoids a lost wakeup if `on_state_ack` races right here.
        if !any_deferred {
            self.state_dirty.store(false, Ordering::Release);
        }

        let graphics_fp = self.term.graphics_fingerprint();
        let mut tracker_guard = self.state_tracker.lock();
        let tracker = tracker_guard.get_or_insert_with(StateTracker::new);
        tracker.sample(&self.term);
        let latest_epoch = tracker.epoch();
        let latest_gen = tracker.generation();

        let mut resync_indices: Vec<usize> = Vec::new();
        let mut ack_indices: Vec<usize> = Vec::new();
        for idx in eligible {
            let sub = &subs[idx];
            ack_indices.push(idx);
            // If inline images were added, moved, or deleted and this client
            // did not ask to defer images, send a Resync (which replays/clears
            // images faithfully) and advance its `(epoch, generation)` cursor.
            if !sub.defer_images.load(Ordering::Relaxed) {
                let prev_fp = sub.last_graphics_fp.load(Ordering::Acquire);
                if prev_fp != graphics_fp {
                    sub.last_graphics_fp.store(graphics_fp, Ordering::Release);
                    sub.state_epoch.store(latest_epoch, Ordering::Release);
                    sub.state_sent_gen.store(latest_gen, Ordering::Release);
                    *sub.state_sent_at.lock() = Some(now);
                    resync_indices.push(idx);
                    continue;
                }
            }
            let cur_epoch = sub.state_epoch.load(Ordering::Acquire);
            let cur_gen = sub.state_sent_gen.load(Ordering::Acquire);
            if cur_epoch == latest_epoch && cur_gen >= latest_gen {
                continue;
            }
            let last_sent = *sub.state_sent_at.lock();
            let safety_expired = last_sent.is_none_or(|t| now.saturating_duration_since(t) >= STATE_ACK_SAFETY);
            if let Some(patch) = tracker.build_patch(cur_epoch, cur_gen) {
                let wire = to_wire_patch(patch);
                sub.state_epoch.store(wire.epoch, Ordering::Release);
                sub.state_sent_gen.store(wire.generation, Ordering::Release);
                if force || safety_expired {
                    sub.state_in_flight.store(1, Ordering::Release);
                } else {
                    sub.state_in_flight.fetch_add(1, Ordering::AcqRel);
                }
                *sub.state_sent_at.lock() = Some(now);
                if let Ok(f) = encode(&ServerMsg::ScreenPatch { session: self.id, patch: wire }) {
                    sub.push(f, 0);
                }
            }
        }
        drop(tracker_guard);

        for idx in resync_indices {
            self.resync(&subs[idx]);
        }

        // Emit mature `InputAck`s strictly AFTER the `ScreenPatch` / `Resync`
        // sampled at `now` so the client always applies the echo before the ack (H3).
        for idx in ack_indices {
            let sub = &subs[idx];
            let mut q = sub.pending_input_acks.lock();
            let mut ack_seq: Option<u64> = None;
            while let Some(&(seq, written_at)) = q.front() {
                if force || now.saturating_duration_since(written_at) >= INPUT_ACK_ECHO_DELAY {
                    q.pop_front();
                    ack_seq = Some(ack_seq.map_or(seq, |prev| prev.max(seq)));
                } else {
                    let rem = INPUT_ACK_ECHO_DELAY - now.saturating_duration_since(written_at);
                    retry_after = Some(retry_after.map_or(rem, |cur| cur.min(rem)));
                    self.state_dirty.store(true, Ordering::Release);
                    break;
                }
            }
            drop(q);
            if let Some(ack_seq) = ack_seq
                && let Ok(f) = encode(&ServerMsg::InputAck { session: self.id, ack_seq })
            {
                sub.push(f, 0);
            }
        }

        retry_after
    }

    pub(crate) fn unsubscribe(&self, conn: u64) {
        let mut subs = self.subs.lock();
        subs.retain(|s| {
            if s.conn == conn {
                s.release_flow();
                false
            } else {
                true
            }
        });
        self.recount_event_subs(&subs);
        let mut creator = self.creator.lock();
        if *creator == Some(conn) {
            *creator = None;
        }
        drop(creator);
        self.hand_over(&subs, conn);
        if let Some(d) = self.daemon.upgrade() {
            d.mark_sessions_dirty();
        }
    }

    /// Client acknowledged `consumed` bytes. If it was lagging and has now
    /// caught up completely, send the current screen and resume streaming.
    /// Returns a new flow-control window to advertise via `ServerMsg::FlowWindow`
    /// when the connection's adaptive window changed materially.
    pub(crate) fn ack(&self, sub: &Subscriber, consumed: u64) -> Option<u32> {
        let sent = sub.sent.load(Ordering::Acquire);
        let clamped = consumed.min(sent);
        let prev = sub.acked.fetch_max(clamped, Ordering::AcqRel);
        let delta = clamped.saturating_sub(prev);
        let mut lagged = sub.lagging.load(Ordering::Acquire);
        if sub.in_flight() == 0 {
            let subs = self.subs.lock(); // order against the output pump
            // Recheck under `subs`: the pump may have read pre-Ack `in_flight`
            // and set `lagging` right as this Ack emptied the pane.
            let should_resync = sub.lagging.load(Ordering::Acquire) && sub.in_flight() == 0;
            lagged |= should_resync;
            let notify = if delta > 0
                && let Some(flow) = &sub.flow
            {
                flow.on_ack(clamped, lagged)
            } else {
                None
            };
            if should_resync && subs.iter().any(|s| std::ptr::eq(Arc::as_ptr(s), sub)) {
                self.resync(sub);
            }
            return notify;
        }
        if delta > 0
            && let Some(flow) = &sub.flow
        {
            flow.on_ack(clamped, lagged)
        } else {
            None
        }
    }

    /// Caller holds `subs`.
    pub(crate) fn resync(&self, sub: &Subscriber) {
        let snapshot = self.term.resync_snapshot_opts(!sub.defer_images.load(Ordering::Relaxed));
        let skipped = sub.skipped.swap(0, Ordering::AcqRel);
        sub.push_snapshot(ServerMsg::Resync { session: self.id, skipped, snapshot });
        self.push_top_line(sub, TopLineCause::Resync);
        sub.lagging.store(false, Ordering::Release);
    }
    /// The shell exited: let every subscriber see the final screen, then
    /// `Exited`. Called once by the reader thread.
    pub(crate) fn finish(&self, code: Option<u32>) {
        let exited = encode(&ServerMsg::Exited { session: self.id, code }).ok();
        let mut subs = self.subs.lock();
        // Force-flush any pending StateSync diff under `subs` before sending
        // `Exited` so StateSync clients always see the final output lines.
        if self.state_sync_subs.load(Ordering::Acquire) > 0 {
            self.state_dirty.store(true, Ordering::Release);
            let _ = self.flush_state_sync_locked(&subs, true);
        }
        *self.exited.lock() = Some(code);
        for sub in subs.drain(..) {
            // Let lagging clients see the final screen before the end.
            if sub.stream_mode() == StreamMode::Raw && sub.lagging.load(Ordering::Acquire) {
                self.resync(&sub);
            }
            if let Some(f) = &exited {
                let _ = sub.tx.send(Outbound::session(f.clone(), self.id));
            }
            // Debit any unacknowledged bytes immediately; `client.rs` may keep
            // `Arc<Subscriber>` until `Detach` or disconnect, and `Drop` skips
            // already-released subscribers.
            sub.release_flow();
        }
        self.recount_event_subs(&subs);
    }
}

pub(crate) fn to_size(ws: WinSize) -> TermSize {
    TermSize { cols: ws.cols.max(2), rows: ws.rows.max(1), cell_width: ws.cell_width, cell_height: ws.cell_height }
}

/// Feed one read of PTY output to the authoritative terminal and the
/// subscribers. Kitty images sent through a file or shared memory are
/// rewritten first, so every terminal gets the image itself (see
/// `goatty_term::media`).
fn dispatch_output_chunk(s: &Session, media: &mut MediaRewriter, chunk: &[u8]) {
    let chunk = media.rewrite(chunk);
    if chunk.is_empty() {
        return; // all of it is the start of a sequence that continues
    }
    s.poke_foreground();
    // A rewritten image can be hundreds of MiB, past what one frame may
    // carry: it goes out in pieces, each through flow control on its own.
    for piece in chunk.chunks(MAX_OUTPUT_PIECE) {
        broadcast_output(s, piece);
    }
    let mut cwd_changed = false;
    let mut title_changed = false;
    let want_events = s.event_subs.load(Ordering::Relaxed) > 0;
    let mut out_events: Vec<TermEventKind> = Vec::new();
    let mut status_dirty = false;
    let mut status_news_seq: Option<u64> = None;
    for ev in s.ui_events.try_iter() {
        match ev {
            UiEvent::CwdChanged => cwd_changed = true,
            UiEvent::Title(t) => {
                title_changed = true;
                if want_events {
                    out_events.push(TermEventKind::Title(t));
                }
            }
            UiEvent::ResetTitle => {
                title_changed = true;
                if want_events {
                    out_events.push(TermEventKind::Title(String::new()));
                }
            }
            UiEvent::Bell if want_events => out_events.push(TermEventKind::Bell),
            UiEvent::Notification { title, body } if want_events => {
                out_events.push(TermEventKind::Notification { title, body });
            }
            UiEvent::CommandFinished { exit } if want_events => {
                out_events.push(TermEventKind::CommandFinished { exit_code: exit });
            }
            UiEvent::CommandLine(line) if want_events => {
                out_events.push(TermEventKind::CommandLine { line });
            }
            UiEvent::ClipboardStore { primary, text } if want_events => {
                out_events.push(TermEventKind::ClipboardStore { clipboard: if primary { b'p' } else { b'c' }, data: text.into_bytes() });
            }
            UiEvent::Status { news } if want_events => {
                status_dirty = true;
                if let Some(r) = news {
                    status_news_seq = Some(r.seq);
                }
            }
            _ => {}
        }
    }
    if status_dirty {
        let vt = s.term.status_vt_event(status_news_seq);
        if !vt.is_empty() {
            out_events.push(TermEventKind::StatusVt(vt));
        }
    }
    if !out_events.is_empty() {
        let subs = s.subs.lock();
        for event in out_events {
            if let Ok(frame) = encode(&ServerMsg::TermEvent { session: s.id, event }) {
                for sub in subs.iter() {
                    if sub.stream_mode() != StreamMode::Raw {
                        sub.push(frame.clone(), 0);
                    }
                }
            }
        }
    }
    if title_changed && let Some(d) = s.daemon.upgrade() {
        d.mark_sessions_dirty();
    }
    if cwd_changed && let Some(dir) = s.term.current_directory() {
        s.set_osc_cwd(dir.to_string_lossy().into_owned());
    }
}

/// Most output bytes in one `Output` frame (a PTY read is at most 64 KiB;
/// only a rewritten image is larger).
const MAX_OUTPUT_PIECE: usize = 1 << 20;

/// Feed `chunk` to the authoritative terminal and send it to every
/// subscriber that keeps up, under the subscriber lock (so the order is
/// the same for all).
fn broadcast_output(s: &Session, chunk: &[u8]) {
    let n = chunk.len();
    {
        let mut subs = s.subs.lock();
        s.term.feed(chunk);
        let has_state_sync = s.state_sync_subs.load(Ordering::Relaxed) > 0;
        // Encode once, lazily: nobody may be listening, or everyone
        // may be lagging.
        let mut frame: Option<Frame> = None;
        subs.retain(|sub| {
            if sub.stream_mode() != StreamMode::Raw {
                return true;
            }
            if sub.lagging.load(Ordering::Acquire) {
                sub.skipped.fetch_add(n as u64, Ordering::Relaxed);
                return true;
            }
            let in_flight = sub.in_flight();
            if in_flight > 0 && in_flight + n as u64 > sub.window() {
                sub.lagging.store(true, Ordering::Release);
                sub.skipped.fetch_add(n as u64, Ordering::Relaxed);
                return true;
            }
            let f =
                frame.get_or_insert_with(|| encode(&ServerMsg::Output { session: s.id, data: chunk.to_vec() }).expect("encode")).clone();
            sub.push(f, n)
        });
        drop(subs);
        if has_state_sync
            && !s.state_dirty.swap(true, Ordering::AcqRel)
            && let Some(d) = s.daemon.upgrade()
        {
            d.wake_state_sync();
        }
    }
}

/// Read PTY output until EOF, feeding the authoritative terminal and every
/// subscriber. Runs on the session's reader thread. On Unix, between two reads
/// it can be paused ([`Pause`]).
#[cfg(unix)]
pub(crate) fn pump_output(s: &Session, mut reader: PtyReader) {
    let mut buf = vec![0u8; 64 * 1024];
    let mut media = MediaRewriter::new();
    loop {
        let mut fds = [
            libc::pollfd { fd: reader.as_raw_fd(), events: libc::POLLIN, revents: 0 },
            libc::pollfd { fd: s.pause.wake_rx.as_raw_fd(), events: libc::POLLIN, revents: 0 },
        ];
        // SAFETY: `fds` is a valid array of two pollfds.
        if unsafe { libc::poll(fds.as_mut_ptr(), 2, -1) } < 0 {
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        if fds[1].revents != 0 || s.pause.requested.load(Ordering::SeqCst) {
            s.pause.park_if_requested();
            continue;
        }
        if fds[0].revents == 0 {
            continue;
        }
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => dispatch_output_chunk(s, &mut media, &buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break, // EIO when the child exits
        }
    }
    s.pause.finished();
}

/// Read ConPTY output until EOF on Windows (direct blocking `reader.read()`
/// loop; Windows has no in-place restart / `Pause`).
#[cfg(windows)]
pub(crate) fn pump_output(s: &Session, mut reader: PtyReader) {
    let mut buf = vec![0u8; 64 * 1024];
    let mut media = MediaRewriter::new();
    loop {
        match reader.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => dispatch_output_chunk(s, &mut media, &buf[..n]),
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(_) => break,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::Barrier;

    fn test_coord() -> (Arc<CwdCoordinator>, flume::Receiver<Outbound>) {
        let (tx, rx) = flume::unbounded();
        let sub = Arc::new(Subscriber {
            conn: 1,
            session: 1,
            tx,
            fixed_window: 64 << 10,
            flow: None,
            sent: AtomicU64::new(0),
            acked: AtomicU64::new(0),
            lagging: AtomicBool::new(false),
            skipped: AtomicU64::new(0),
            lines: false,
            cwd: true,
            size_ctl: false,
            wanted: Mutex::new(WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 }),
            zstd: AtomicBool::new(false),
            stream_zstd: AtomicBool::new(false),
            defer_images: AtomicBool::new(false),
            mode: AtomicU8::new(MODE_RAW),
            state_epoch: AtomicU64::new(0),
            state_sent_gen: AtomicU64::new(0),
            state_acked_gen: AtomicU64::new(0),
            state_in_flight: AtomicU32::new(0),
            state_sent_at: Mutex::new(None),
            last_graphics_fp: AtomicU64::new(0),
            pending_input_acks: Mutex::new(VecDeque::new()),
        });
        let subs = Arc::new(Mutex::new(vec![sub]));
        let coord = Arc::new(CwdCoordinator::new(1, subs, Weak::new(), None, None));
        (coord, rx)
    }

    fn drain_cwds(rx: &flume::Receiver<Outbound>) -> Vec<Option<String>> {
        let mut out = Vec::new();
        while let Ok(item) = rx.try_recv() {
            if let crate::client::Payload::Frame(frame) = item.payload {
                let msg: ServerMsg = goatty_proto::read_msg(&mut std::io::Cursor::new(&frame)).unwrap();
                if let ServerMsg::Cwd { cwd, .. } = msg {
                    out.push(cwd);
                }
            }
        }
        out
    }

    fn wait_workers_idle(coord: &CwdCoordinator) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while coord.workers.load(Ordering::Acquire) > 0 {
            assert!(std::time::Instant::now() < deadline, "cwd workers did not finish");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    #[test]
    fn cwd_state_preserves_symlinks_without_masking_later_proc_changes() {
        let mut state = CwdState::default();

        // Symlinked OSC 7 directory records its canonical target so a matching
        // `/proc/<pid>/cwd` probe does not clobber the logical symlink path.
        let (seq, proc_seq) = state.begin_osc();
        let update = state.apply_osc(seq, proc_seq, "/home/u/sym".into(), Some(PathBuf::from("/srv/real")));
        assert_eq!(update, Some(Some("/home/u/sym".into())));
        assert_eq!(state.apply_proc(PathBuf::from("/srv/real")), None);
        assert_eq!(state.current.as_deref(), Some("/home/u/sym"));

        // If the shell later changes to `/srv/other` before/after an earlier OSC 7
        // for `/srv/a` is processed, `/srv/other` is not masked as already reflected.
        let (seq, proc_seq) = state.begin_osc();
        let update = state.apply_osc(seq, proc_seq, "/srv/a".into(), Some(PathBuf::from("/srv/a")));
        assert_eq!(update, Some(Some("/srv/a".into())));
        assert_eq!(state.apply_proc(PathBuf::from("/srv/other")), Some(Some("/srv/other".into())));
        assert_eq!(state.current.as_deref(), Some("/srv/other"));

        // When canonicalization fails (`None`), subsequent `/proc` probes still apply.
        let (seq, proc_seq) = state.begin_osc();
        state.apply_osc(seq, proc_seq, "/missing/dir".into(), None);
        assert_eq!(state.apply_proc(PathBuf::from("/srv/other")), Some(Some("/srv/other".into())));
    }

    #[test]
    fn osc_cwd_worker_does_not_block_pump_and_rejects_stale_completions() {
        let (coord, rx) = test_coord();
        let started = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));

        // 1. Slow mount canonicalize blocks on `release`, but `apply_osc_with` returns immediately.
        let (s1, r1) = (started.clone(), release.clone());
        coord.apply_osc_with("/mnt/slow/sym".into(), move |_| {
            s1.wait();
            r1.wait();
            Some(PathBuf::from("/mnt/slow/real"))
        });
        started.wait();
        assert_eq!(coord.current(), None);

        // 2. Newer fast OSC 7 event arrives and completes immediately.
        coord.apply_osc_with("/tmp/fast".into(), |_| Some(PathBuf::from("/tmp/fast")));
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(5);
        while coord.current().as_deref() != Some("/tmp/fast") {
            assert!(std::time::Instant::now() < deadline, "fast cwd update did not apply");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }

        // 3. Release the slow worker: its stale completion must be discarded.
        release.wait();
        wait_workers_idle(&coord);
        assert_eq!(coord.current().as_deref(), Some("/tmp/fast"));
        assert_eq!(drain_cwds(&rx), vec![Some("/tmp/fast".into())]);
    }

    #[test]
    fn osc_cwd_worker_interaction_with_proc_probes() {
        let (coord, _rx) = test_coord();
        let started = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));

        // A blocked OSC 7 worker must not overwrite a subsequent non-OSC `/proc` change.
        let (s1, r1) = (started.clone(), release.clone());
        coord.apply_osc_with("/mnt/slow/sym".into(), move |_| {
            s1.wait();
            r1.wait();
            Some(PathBuf::from("/mnt/slow/real"))
        });
        started.wait();
        coord.apply_proc(Some(PathBuf::from("/srv/other")));
        assert_eq!(coord.current().as_deref(), Some("/srv/other"));
        release.wait();
        wait_workers_idle(&coord);
        assert_eq!(coord.current().as_deref(), Some("/srv/other"));

        // If `/proc` moved to the *canonical target* of the symlink while canonicalize
        // was in flight, the completing OSC 7 worker preserves the symlink path.
        let started = Arc::new(Barrier::new(2));
        let release = Arc::new(Barrier::new(2));
        let (s2, r2) = (started.clone(), release.clone());
        coord.apply_osc_with("/home/u/sym".into(), move |_| {
            s2.wait();
            r2.wait();
            Some(PathBuf::from("/srv/real"))
        });
        started.wait();
        coord.apply_proc(Some(PathBuf::from("/srv/real")));
        assert_eq!(coord.current().as_deref(), Some("/srv/real"));
        release.wait();
        wait_workers_idle(&coord);
        assert_eq!(coord.current().as_deref(), Some("/home/u/sym"));
    }

    #[test]
    fn osc_cwd_worker_limit_falls_back_without_blocking() {
        let (coord, _rx) = test_coord();
        let release = Arc::new(Barrier::new(MAX_OSC_CWD_WORKERS + 1));

        for i in 0..MAX_OSC_CWD_WORKERS {
            let started = Arc::new(Barrier::new(2));
            let (s, r) = (started.clone(), release.clone());
            coord.apply_osc_with(format!("/mnt/hung/{i}"), move |_| {
                s.wait();
                r.wait();
                Some(PathBuf::from(format!("/mnt/hung/real-{i}")))
            });
            started.wait();
        }
        assert_eq!(coord.workers.load(Ordering::Acquire), MAX_OSC_CWD_WORKERS);

        // Next OSC 7 event must fall back immediately without blocking or spawning a 5th worker,
        // and once hung workers unblock they must all be rejected as stale.
        coord.apply_osc_with("/tmp/fallback".into(), |_| unreachable!("must not spawn above limit"));
        assert_eq!(coord.current().as_deref(), Some("/tmp/fallback"));

        release.wait();
        wait_workers_idle(&coord);
        assert_eq!(coord.current().as_deref(), Some("/tmp/fallback"));
    }

    #[test]
    fn sub_flow_release_is_idempotent_and_tracks_compressed_ranges() {
        let fc = Arc::new(FlowControl::new());
        fc.init_if_needed(u64::from(StreamOpts::REMOTE.window), u64::from(StreamOpts::MIN_WINDOW), true);

        let sub_a = SubFlow::new(fc.clone());
        let sub_b = SubFlow::new(fc.clone());

        // Sub A sends 64 KiB plain + 128 KiB compressed + 64 KiB plain;
        // Sub B sends 32 KiB plain.
        sub_a.on_send(64 << 10, false);
        sub_a.on_send(128 << 10, true);
        sub_a.on_send(64 << 10, false);
        sub_b.on_send(32 << 10, false);
        assert_eq!(fc.in_flight(), 288 << 10);

        // Partial Ack on Sub A spans plain + half of compressed range.
        sub_a.on_ack(128 << 10, false);
        assert_eq!(fc.in_flight(), 160 << 10);

        // Session::finish releases Sub A's remaining 128 KiB immediately,
        // without touching Sub B's 32 KiB.
        sub_a.release();
        assert_eq!(fc.in_flight(), 32 << 10);

        // Subsequent Drop release and late Ack on Sub A are both no-ops.
        sub_a.release();
        assert_eq!(sub_a.on_ack(256 << 10, false), None);
        assert_eq!(fc.in_flight(), 32 << 10);

        // Releasing Sub B drains the rest cleanly.
        sub_b.release();
        assert_eq!(fc.in_flight(), 0);
    }
}
