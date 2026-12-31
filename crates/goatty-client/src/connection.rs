//! [`Connection`]: a reconnecting, multiplexed link to one goattyd.

use std::collections::{HashMap, HashSet, VecDeque};
use std::fmt;
use std::io::{BufRead, BufWriter, Read, Write};
use std::sync::atomic::{AtomicBool, AtomicU8, AtomicU32, AtomicU64, Ordering};
use std::sync::{Arc, Weak};
use std::time::{Duration, Instant};

use anyhow::{Result, anyhow, bail};
use goatty_proto::{
    ClientMsg, CompressionMode, FLOW_CONTROL_SINCE, FileDiff, Frame, GenerationInfo, HISTORY_SINCE, HostInfo, INSTALL_CHUNK, INSTALL_SINCE,
    InputFlags, LOW_NET_SINCE, NET_SINCE, PROTOCOL_VERSION, REMOTE_FILES_SINCE, RUN_SINCE, RemotePathInfo, ReqId, SHARED_SINCE,
    SHELL_SINCE, SIZE_CONTROL_SINCE, SaveOutcome, ServerMsg, SessionId, SessionInfo, StreamDecoder, StreamMode, StreamOpts, ViewId,
    WinSize, WorkspaceId, WorkspaceInfo, WorkspaceLayout, WorkspacePeer, WorkspaceUid, clamp_window_log, encode, read_msg,
};
use parking_lot::Mutex;

use crate::handshake::Outcome;
use crate::transport::{Closer, Endpoint, Transport};
use crate::{History, PaneEvent, PaneSink, handshake, remote};

/// How long to wait for a failed transport command's last words on stderr.
const STDERR_GRACE: Duration = Duration::from_secs(2);
/// How long a transport command that failed the handshake gets to exit by
/// itself, so its exit code is its own.
const EXIT_GRACE: Duration = Duration::from_millis(300);

const REQUEST_TIMEOUT: Duration = Duration::from_secs(15);
/// Plugin operations download releases and registries.
pub const PLUGIN_TIMEOUT: Duration = Duration::from_secs(600);
const HEARTBEAT: Duration = Duration::from_secs(5);
const DEAD_AFTER: Duration = Duration::from_secs(20);
/// Per-chunk timeout for `InstallDaemon` uploads (covers 3G links at ~31 KB/s).
const INSTALL_PART_TIMEOUT: Duration = Duration::from_secs(60);
/// How long [`Connection::drop`] waits for the writer thread to flush queued
/// frames before tearing down the transport.
const WRITER_CLOSE_TIMEOUT: Duration = Duration::from_millis(250);
/// Max unacknowledged non-repeat typed input buffered per session across a
/// cellular blackout for automatic exactly-once replay on reconnect.
const MAX_BUFFERED_INPUT_BYTES: usize = 64 << 10;
/// Minimum stall threshold before freezing held-key repeats when an earlier
/// input hasn't been acknowledged yet.
const REPEAT_OVERDUE_FLOOR: Duration = Duration::from_millis(250);
/// Default assumed key-repeat interval (~30 Hz) before repeats are observed.
const DEFAULT_REPEAT_INTERVAL_MS: f64 = 33.0;
/// Foreground silence threshold floor before launching a hedged reconnect probe.
const HEDGE_MIN_SILENCE: Duration = Duration::from_millis(2500);
/// Foreground silence threshold ceiling before launching a hedged reconnect probe.
const HEDGE_MAX_SILENCE: Duration = Duration::from_secs(6);

#[derive(Clone)]
struct BufferedInput {
    seq: u64,
    sent_at: Instant,
    flags: InputFlags,
    key_id: Option<u32>,
    data: Vec<u8>,
}

/// Outcome of admitting a v21 input chunk through [`InputState`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum AdmitResult {
    /// Admitted and link is online+linked: send immediately with `seq`.
    Send(u64),
    /// Admitted while offline/reattaching: kept in replay queue until linked.
    Buffer(u64),
    /// `REPEAT` dropped by the sticky-key / stall gate.
    Shed,
    /// Offline buffer at 64 KiB cap: refused so earlier typed text is never truncated (H6).
    BufferFull,
}

struct InputState {
    unacked: VecDeque<BufferedInput>,
    unacked_bytes: usize,
    last_repeat_at: Option<Instant>,
    repeat_interval_ms: f64,
}

impl Default for InputState {
    fn default() -> Self {
        Self { unacked: VecDeque::new(), unacked_bytes: 0, last_repeat_at: None, repeat_interval_ms: DEFAULT_REPEAT_INTERVAL_MS }
    }
}

/// Daemon delays `InputAck` by 50 ms so it lands behind echo (`ECHO_ACK_DELAY`);
/// include this in the client's repeat budget so fast LAN links never drop
/// healthy repeats (M-g).
const DAEMON_ECHO_ACK_DELAY_MS: f64 = 50.0;
const DAEMON_ECHO_ACK_DELAY: Duration = Duration::from_millis(50);

impl InputState {
    /// Decide whether to admit `flags` input at `now` given `online`
    /// (`connected && pane.linked`) and `srtt`. Allocates `seq` from the
    /// connection-wide monotonic `next_seq` so re-attaching a session on the
    /// same connection never resets `seq` (C3).
    #[allow(clippy::too_many_arguments)]
    fn admit(
        &mut self,
        next_seq: &AtomicU64,
        data: &[u8],
        flags: InputFlags,
        key_id: Option<u32>,
        online: bool,
        srtt: Duration,
        now: Instant,
    ) -> AdmitResult {
        let is_repeat = flags.contains(InputFlags::REPEAT);
        if is_repeat {
            if !online {
                return AdmitResult::Shed;
            }
            if let Some(prev) = self.last_repeat_at {
                let dt_ms = now.saturating_duration_since(prev).as_secs_f64() * 1000.0;
                if (5.0..=500.0).contains(&dt_ms) {
                    self.repeat_interval_ms = self.repeat_interval_ms * 0.75 + dt_ms * 0.25;
                }
            }
            self.last_repeat_at = Some(now);
            // Freeze repeats immediately if the oldest unacked input is overdue.
            let overdue_limit = (srtt + DAEMON_ECHO_ACK_DELAY).saturating_mul(2).max(REPEAT_OVERDUE_FLOOR);
            if let Some(oldest) = self.unacked.front()
                && now.saturating_duration_since(oldest.sent_at) > overdue_limit
            {
                return AdmitResult::Shed;
            }
            // RTT-aware cap accounting for daemon's 50 ms echo-ack delay (M-g).
            let effective_rtt_ms = (srtt.as_secs_f64() * 1000.0).max(1.0) + DAEMON_ECHO_ACK_DELAY_MS;
            let cap = ((effective_rtt_ms / self.repeat_interval_ms.max(5.0)).ceil() as usize).clamp(4, 24) + 2;
            let in_flight_repeats = self.unacked.iter().filter(|e| e.flags.contains(InputFlags::REPEAT)).count();
            if in_flight_repeats >= cap {
                return AdmitResult::Shed;
            }
        } else {
            self.last_repeat_at = None;
            if flags.contains(InputFlags::URGENT) {
                // Urgent interrupt sheds only queued repeats, never typed text.
                self.unacked.retain(|e| !e.flags.contains(InputFlags::REPEAT));
                self.recompute_bytes();
            }
        }

        // Enforce 64 KiB cap without EVER dropping earlier typed text from the
        // front (H6): when offline, refuse new input once full so an in-flight
        // command prefix is never truncated; when online, send oversized pastes
        // directly without evicting earlier unacked entries.
        let fits_replay = self.unacked_bytes.saturating_add(data.len()) <= MAX_BUFFERED_INPUT_BYTES;
        if !is_repeat && !online && !fits_replay {
            return AdmitResult::BufferFull;
        }

        let seq = next_seq.fetch_add(1, Ordering::Relaxed) + 1;
        if is_repeat || fits_replay {
            self.unacked_bytes = self.unacked_bytes.saturating_add(data.len());
            self.unacked.push_back(BufferedInput { seq, sent_at: now, flags, key_id, data: data.to_vec() });
        }
        if online { AdmitResult::Send(seq) } else { AdmitResult::Buffer(seq) }
    }

    fn on_ack(&mut self, ack_seq: u64) {
        while self.unacked.front().is_some_and(|e| e.seq <= ack_seq) {
            if let Some(e) = self.unacked.pop_front() {
                self.unacked_bytes = self.unacked_bytes.saturating_sub(e.data.len());
            }
        }
    }

    /// Return all unacknowledged non-repeat entries for automatic exactly-once
    /// replay after a reconnect (dropping any stale repeats from before the drop).
    fn take_replay(&mut self, now: Instant) -> Vec<BufferedInput> {
        self.unacked.retain(|e| !e.flags.contains(InputFlags::REPEAT));
        self.recompute_bytes();
        for e in &mut self.unacked {
            e.sent_at = now;
        }
        self.unacked.iter().cloned().collect()
    }

    fn recompute_bytes(&mut self) {
        self.unacked_bytes = self.unacked.iter().map(|e| e.data.len()).sum();
    }
}

/// Callback invoked with `(received_bytes, sent_bytes)` on wire I/O.
pub type ByteCounter = Arc<dyn Fn(usize, usize) + Send + Sync>;

/// Callback invoked when the daemon pushes `ServerMsg::SessionsChanged`.
pub type SessionsCallback = Arc<dyn Fn(u64, Vec<SessionInfo>) + Send + Sync>;

/// Callback invoked when the daemon pushes `ServerMsg::WorkspacesChanged`
/// (even when this connection currently has no joined workspace views).
pub type WorkspacesCallback = Arc<dyn Fn(u64, Vec<WorkspaceInfo>) + Send + Sync>;

/// Callback invoked with the host's icon and color
/// (`goatty_net::look::LookMsg`): after every handshake and when they change.
pub type LookCallback = Arc<dyn Fn(&goatty_net::look::LookMsg) + Send + Sync>;

/// A request was sent to `goattyd`, but the link dropped or timed out before a
/// reply arrived. For state-changing requests, the daemon may still have applied
/// the change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ReplyLost;

impl fmt::Display for ReplyLost {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("goattyd did not answer (connection lost?)")
    }
}

impl std::error::Error for ReplyLost {}

enum WriterCmd {
    Frame(Frame),
    Replace(Box<dyn Write + Send>),
    Close(flume::Sender<()>),
}

struct Pane {
    sink: Arc<dyn PaneSink>,
    size: WinSize,
    consumed: u64,
    acked: u64,
    /// Last `SetPalette` colors, re-sent after a reattach.
    palette: Option<Vec<u32>>,
    /// Active stream delivery mode (v21), re-sent after a reattach when not `Raw`.
    mode: StreamMode,
    /// v21 `StateSync` / stateless `AttachResume`: last applied `(epoch, generation)`.
    last_epoch: u64,
    last_generation: u64,
    /// v21 sequenced input, repeat-gating, and blackout replay buffer.
    input: InputState,
    /// Subscribed on the current link: false from a dropped link until the
    /// reattach's `Attached`.
    linked: bool,
}

/// The host's settings, as the daemon reports them.
#[derive(Debug, Clone)]
pub struct HostSettingsReply {
    /// The settings document (`goatty_config::store::parse` reads it).
    pub json: String,
    pub issues: Vec<String>,
    pub env_overrides: Vec<String>,
    pub generation: Option<u32>,
}

/// Result of [`Connection::set_host_settings`].
#[derive(Debug, Clone)]
pub struct HostSettingsApplied {
    pub issues: Vec<String>,
    pub diff: Vec<FileDiff>,
    pub applied: bool,
    pub generation: Option<u32>,
}

/// One session to attach in [`Connection::attach_many`].
#[derive(Clone)]
pub struct AttachRequest {
    pub session: SessionId,
    pub size: WinSize,
    pub sink: Arc<dyn PaneSink>,
}

const ATTACH_ACTIVE: u8 = 0;
const ATTACH_CANCELLED: u8 = 1;
const ATTACH_FINISHING: u8 = 2;

enum Pending {
    Reply(flume::Sender<ServerMsg>),
    Attach {
        tx: flume::Sender<ServerMsg>,
        sink: Arc<dyn PaneSink>,
        size: WinSize,
        /// `(link_gen, session)` for `Attach` (`Create` and `Run` learn it from the reply).
        session: Option<(u64, SessionId)>,
        /// Coordinates `attach_many_within` timeout cancellation with `dispatch`.
        state: Option<Arc<AtomicU8>>,
    },
    Reattach(SessionId),
    /// `fetch_history`: the answer goes to the pane's sink.
    History(SessionId),
    /// `JoinWorkspace` / `CreateWorkspace`: the view is registered when the
    /// reply is read, so no `LayoutChanged` after it is missed; unless the
    /// window left meanwhile (`left` moved past `left_gen`).
    Join {
        tx: flume::Sender<ServerMsg>,
        view: ViewId,
        sink: Arc<dyn WorkspaceSink>,
        left_gen: u64,
    },
    /// A view joining its workspace again after a reconnect.
    Rejoin {
        view: ViewId,
        left_gen: u64,
    },
}

/// What a connection tells a window about the workspace it shows there
/// (`WorkspaceSink`).
#[derive(Debug, Clone)]
pub enum WorkspaceEvent {
    /// Another window saved the workspace this one shows.
    Changed(WorkspaceLayout),
    /// The host's workspaces changed (made, renamed, closed, ended, or
    /// shown by another window). `seq`: larger is newer (events and list
    /// replies can arrive in either order).
    List { seq: u64, list: Vec<WorkspaceInfo> },
    /// The link came back and the window joined again: the workspace it
    /// showed, or the most recently active one when that's gone.
    Rejoined { info: WorkspaceInfo, layout: WorkspaceLayout },
}

/// Where a window hears about its workspaces. Called on the connection's
/// reader thread: queue it, don't block. `conn` is [`Connection::key`].
pub trait WorkspaceSink: Send + Sync {
    fn workspace(&self, conn: usize, event: WorkspaceEvent);
}

/// A window showing a workspace on this connection.
struct View {
    workspace: WorkspaceId,
    sink: Arc<dyn WorkspaceSink>,
}

type Reader = std::io::BufReader<Box<dyn Read + Send>>;

/// Wraps the connection's buffered reader to record liveness on every chunk of
/// bytes read (fixing M2: a slow multi-hundred-KB frame on 3G no longer trips
/// `DEAD_AFTER` while actively arriving) and optionally report wire byte counts.
struct TrackedReader {
    inner: Reader,
    shared: Arc<Shared>,
}

impl TrackedReader {
    fn buffer_empty(&self) -> bool {
        self.inner.buffer().is_empty()
    }
}

impl Read for TrackedReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        if n > 0 {
            self.shared.on_rx_bytes(n);
        }
        Ok(n)
    }
}

impl BufRead for TrackedReader {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        let before = self.inner.buffer().len();
        let buf = self.inner.fill_buf()?;
        if before == 0 && !buf.is_empty() {
            self.shared.on_rx_bytes(buf.len());
        }
        Ok(buf)
    }

    fn consume(&mut self, amt: usize) {
        self.inner.consume(amt);
    }
}

/// Reader supporting seamless in-band transitions between uncompressed and
/// continuous streaming zstd at exact `ServerMsg::StreamPolicy` boundaries.
enum StreamReader {
    Plain(TrackedReader),
    Zstd(StreamDecoder<TrackedReader>),
}

impl StreamReader {
    fn buffer_empty(&self) -> bool {
        match self {
            Self::Plain(r) => r.buffer_empty(),
            Self::Zstd(d) => d.get_ref().buffer_empty(),
        }
    }

    fn switch(self, mode: CompressionMode) -> std::io::Result<Self> {
        let raw = match self {
            Self::Plain(r) => r,
            Self::Zstd(d) => d.finish(),
        };
        match mode {
            CompressionMode::Stream { .. } => Ok(Self::Zstd(StreamDecoder::with_buffer(raw)?)),
            CompressionMode::None | CompressionMode::Snapshots => Ok(Self::Plain(raw)),
        }
    }
}

impl Read for StreamReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        match self {
            Self::Plain(r) => r.read(buf),
            Self::Zstd(d) => d.read(buf),
        }
    }
}

/// A pre-connected hedged replacement transport ready to take over immediately
/// without reconnect backoff when the primary link stalls or switches networks.
struct HedgedLink {
    route: Endpoint,
    reader: Reader,
    writer: Box<dyn Write + Send>,
    closer: Closer,
    host: HostInfo,
    pid: u32,
    version: u32,
}

struct Shared {
    /// The host as it was opened: its name and identity for as long as the
    /// connection lives, whichever route the link takes.
    endpoint: Endpoint,
    /// The ways to reach that host's goattyd, tried in this order on every
    /// connect. Never empty.
    routes: Mutex<Vec<Endpoint>>,
    /// The route the current (or last) link took.
    route: Mutex<Endpoint>,
    opts: StreamOpts,
    /// Runtime-overridable scrollback history line limit for `Create`/`Attach`/`Run`
    /// (U2: allows metered/cellular data-saver mode on all transports, not just SSH).
    history_limit: AtomicU32,
    /// Active flow-control window in bytes (starts at `opts.window` and
    /// tracks `ServerMsg::FlowWindow` on remote v15+ links).
    flow_window: AtomicU32,
    client_name: String,
    auto_reconnect: bool,
    out: flume::Sender<WriterCmd>,
    panes: Mutex<HashMap<SessionId, Pane>>,
    /// Number of in-flight `ClientMsg::Attach` requests per `(link_gen, session)`,
    /// used to serialize `detach_sink` against replacement attaches on a pooled link.
    attaching: Mutex<HashMap<(u64, SessionId), usize>>,
    /// The windows that show a workspace on this (pooled) connection: they
    /// join it again after a reconnect and hear its changes.
    views: Mutex<HashMap<ViewId, View>>,
    /// How often each window left ([`Connection::leave_workspace`]): a join
    /// answered after its window left doesn't register it.
    left: Mutex<HashMap<ViewId, u64>>,
    pending: Mutex<HashMap<ReqId, Pending>>,
    /// Waiters for explicit [`Connection::ping`] probes, keyed by nonce.
    ping_waiters: Mutex<Vec<(u64, Instant, flume::Sender<Duration>)>>,
    /// Monotonic counter to guarantee unique probe nonces even within the same microsecond.
    next_ping_nonce: AtomicU64,
    /// `SizeControl` that came before the `Attached` of a session we don't
    /// have a pane for yet (v14 sends it first); delivered before its snapshot.
    early_size: Mutex<HashMap<SessionId, PaneEvent>>,
    next_req: AtomicU32,
    host: Mutex<HostInfo>,
    remote_probe: Mutex<Option<remote::Probe>>,
    /// The protocol version we announce: ours, or lower after an old
    /// exact-match daemon told us its version.
    announce: AtomicU32,
    /// The version agreed on the current link.
    version: AtomicU32,
    /// The daemon's pid on the current link.
    daemon_pid: AtomicU32,
    /// Incremented on every disconnect so state bound to one daemon connection
    /// (such as in-flight attaches) cannot bleed across a reconnect.
    link_gen: AtomicU64,
    connected: AtomicBool,
    closed: AtomicBool,
    closer: Mutex<Option<Closer>>,
    epoch: Instant,
    last_rx_us: AtomicU64,
    rtt_us: AtomicU64,
    /// Runtime-adjustable heartbeat interval in milliseconds (5 s foreground,
    /// ~44 s background on mobile so the cellular radio can sleep).
    heartbeat_ms: AtomicU64,
    /// Wakes the heartbeat thread immediately when `heartbeat_ms` changes.
    heartbeat_wake_tx: flume::Sender<()>,
    heartbeat_wake_rx: flume::Receiver<()>,
    /// Fast guard avoiding mutex locks on `byte_counter` when unused (local desktop).
    has_byte_counter: AtomicBool,
    /// Optional wire byte counter `(rx, tx)` across all transports (U2).
    byte_counter: Mutex<Option<ByteCounter>>,
    /// v21: stable client-generated 128-bit input-dedup lineage ID sent on
    /// every link via `SetStreamPolicy` so reconnects preserve exact-once
    /// dedup even if an earlier link died before its token arrived (C5).
    lineage: [u8; 16],
    /// v21: connection-wide monotonic `InputV2` sequence counter so detaching
    /// and re-attaching a session on the same connection never resets `seq` (C3).
    next_input_seq: AtomicU64,
    /// v21: random 128-bit token identifying the current daemon connection,
    /// sent in `ClientMsg::EvictConnection` when reconnecting.
    conn_token: Mutex<Option<[u8; 16]>>,
    /// v21: whether this connection subscribed to `WatchSessions`.
    watching_sessions: AtomicBool,
    /// v21: callbacks notified on `ServerMsg::SessionsChanged`.
    sessions_watchers: Mutex<Vec<SessionsCallback>>,
    /// Callbacks notified on `ServerMsg::WorkspacesChanged` (even without a joined view).
    workspaces_watchers: Mutex<Vec<WorkspacesCallback>>,
    /// v22: the last `ServerMsg::HostLook`, and who hears about the next.
    look: Mutex<(Option<goatty_net::look::LookMsg>, Vec<LookCallback>)>,
    /// v21: explicit stream policy override `(compression, defer_images)`; when
    /// `None`, non-direct v21 links default to `Snapshots, false`.
    stream_policy: Mutex<Option<(CompressionMode, bool)>>,
    /// Prevents overlapping concurrent hedged-reconnect dial probes.
    hedge_in_flight: AtomicBool,
    /// Active hedged dial's closer, torn down on `Connection::drop` (M-e).
    hedge_closer: Mutex<Option<Closer>>,
    /// Pre-connected hedged transport waiting for `reader_main` to adopt.
    hedged_link: Mutex<Option<HedgedLink>>,
    /// Timestamp (`us` since `epoch`) of the last `Ping` sent (H5: ensures
    /// quiet / `StatusOnly` links keep pinging and refreshing RTT).
    last_ping_tx_us: AtomicU64,
    /// Timestamp (`us` since `epoch`) when a reply FIRST became expected after
    /// an unanswered Ping or InputV2, cleared to `0` on any received byte (M-d).
    expect_since_us: AtomicU64,
    /// [`Connection::reconnect`]: try now, and let ssh prompt.
    reconnect_tx: flume::Sender<()>,
    reconnect_rx: flume::Receiver<()>,
}

fn generate_lineage() -> [u8; 16] {
    use std::hash::{BuildHasher, Hasher};
    static COUNTER: AtomicU64 = AtomicU64::new(1);
    let n = COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let ns = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
    let mut h1 = std::collections::hash_map::RandomState::new().build_hasher();
    h1.write_u64(n);
    h1.write_u32(pid);
    h1.write_u64(ns);
    let mut h2 = std::collections::hash_map::RandomState::new().build_hasher();
    h2.write_u64(n ^ 0x9e37_79b9_7f4a_7c15);
    h2.write_u64(ns.rotate_left(17));
    let mut out = [0u8; 16];
    out[..8].copy_from_slice(&h1.finish().to_le_bytes());
    out[8..].copy_from_slice(&h2.finish().to_le_bytes());
    if out == [0u8; 16] {
        out[0] = 1;
    }
    out
}

/// Hard cap on a hedged dial's `read_greeting` so a blackholed socket can
/// never leave `hedge_in_flight` stuck true forever (M-e).
const HEDGE_GREETING_TIMEOUT: Duration = Duration::from_secs(10);

impl Shared {
    fn send(&self, msg: &ClientMsg) {
        match encode(msg) {
            Ok(f) => {
                let _ = self.out.send(WriterCmd::Frame(f));
            }
            Err(e) => log::error!("encode: {e}"),
        }
    }

    fn effective_opts(&self) -> StreamOpts {
        let history = self.history_limit.load(Ordering::Relaxed);
        StreamOpts { window: self.opts.window, history }
    }

    fn effective_stream_policy(&self) -> (CompressionMode, bool) {
        if let Some(p) = *self.stream_policy.lock() {
            return p;
        }
        if self.endpoint.is_direct() {
            (CompressionMode::None, false)
        } else {
            // Start fast remote/LAN links in `Snapshots` mode so fast floods
            // ramp to 8 MiB uncompressed; mobile (`HostConn::apply_policy`) and
            // slow remote desktop links upgrade to `CompressionMode::Stream`.
            (CompressionMode::Snapshots, false)
        }
    }

    /// Install an already-handshaken hedged transport as the live link.
    fn adopt_hedged(&self, h: HedgedLink) -> (Reader, HostInfo, u32) {
        // Drain any stale wake signal that `start_hedge` queued on
        // `reconnect_tx` so a later drop won't falsely reconnect with
        // `interactive = true` (M-c).
        while self.reconnect_rx.try_recv().is_ok() {}
        *self.route.lock() = h.route;
        *self.closer.lock() = Some(h.closer);
        let _ = self.out.send(WriterCmd::Replace(h.writer));
        self.version.store(h.version, Ordering::Relaxed);
        self.daemon_pid.store(h.pid, Ordering::Relaxed);
        self.flow_window.store(self.opts.window, Ordering::Relaxed);
        self.rtt_us.store(0, Ordering::Relaxed);
        let now = self.now_us();
        self.last_rx_us.store(now, Ordering::Relaxed);
        self.last_ping_tx_us.store(now, Ordering::Relaxed);
        self.expect_since_us.store(0, Ordering::Relaxed);
        self.connected.store(true, Ordering::Release);
        if h.version >= LOW_NET_SINCE && !self.endpoint.is_direct() {
            let (compression, defer_images) = self.effective_stream_policy();
            self.send(&ClientMsg::SetStreamPolicy { compression, defer_images, lineage: self.lineage });
        } else if h.version >= HISTORY_SINCE && !self.endpoint.is_direct() {
            self.send(&ClientMsg::Compress { zstd: true });
        }
        (h.reader, h.host, h.pid)
    }

    /// Record that a reply is now expected from the daemon (for stall hedging,
    /// M-d). Preserves the timestamp of the *first* unanswered expectation.
    fn mark_expecting(&self, now_us: u64) {
        let ts = now_us.max(1);
        let _ = self.expect_since_us.compare_exchange(0, ts, Ordering::AcqRel, Ordering::Relaxed);
    }

    /// Dial a parallel replacement connection without closing the current link.
    /// If the current link recovers before the dial completes, the hedged
    /// connection is discarded cleanly; otherwise it takes over immediately.
    fn start_hedge(self: &Arc<Self>, force_on_success: bool) {
        if self.endpoint.is_direct() || self.closed.load(Ordering::Acquire) || !self.auto_reconnect {
            return;
        }
        if self.hedge_in_flight.swap(true, Ordering::AcqRel) {
            return;
        }
        let s = self.clone();
        let rx_before = s.last_rx_us.load(Ordering::Relaxed);
        let link_gen_before = s.link_gen.load(Ordering::Acquire);
        let _ = std::thread::Builder::new().name("goatty-hedge".into()).spawn(move || {
            let _guard = HedgeGuard(&s.hedge_in_flight, &s.hedge_closer);
            let routes = s.routes.lock().clone();
            let announced = s.announce.load(Ordering::Relaxed);
            for route in routes {
                if s.closed.load(Ordering::Acquire) || s.link_gen.load(Ordering::Acquire) != link_gen_before {
                    return;
                }
                if !force_on_success && s.last_rx_us.load(Ordering::Relaxed) != rx_before {
                    // The existing link came back to life: keep it untouched.
                    return;
                }
                let Ok(mut t) = route.clone().with_quick_timeout().connect(false) else { continue };
                // Register the dial closer so `Connection::drop` and the
                // greeting deadline timer can abort a hung `read_greeting` (M-e).
                *s.hedge_closer.lock() = Some(t.closer.clone());
                let done = Arc::new(AtomicBool::new(false));
                let timer_done = done.clone();
                let timer_closer = t.closer.clone();
                let _ = std::thread::Builder::new().name("goatty-hedge-deadline".into()).spawn(move || {
                    let deadline = Instant::now() + HEDGE_GREETING_TIMEOUT;
                    while !timer_done.load(Ordering::Acquire) && Instant::now() < deadline {
                        std::thread::sleep(Duration::from_millis(100));
                    }
                    if !timer_done.load(Ordering::Acquire) {
                        timer_closer.close();
                    }
                });
                let greeting = t
                    .writer
                    .write_all(&handshake::hello(&s.client_name, announced).unwrap_or_default())
                    .and_then(|()| t.writer.flush())
                    .map_err(anyhow::Error::from)
                    .and_then(|()| handshake::read_greeting(&mut t.reader, route.label(), announced));
                done.store(true, Ordering::Release);
                *s.hedge_closer.lock() = None;
                match greeting {
                    Ok(Outcome::Ok(g)) => {
                        if !s.same_daemon(&g.host, g.pid) {
                            t.closer.close();
                            continue;
                        }
                        if s.closed.load(Ordering::Acquire)
                            || s.link_gen.load(Ordering::Acquire) != link_gen_before
                            || (!force_on_success && s.last_rx_us.load(Ordering::Relaxed) != rx_before)
                        {
                            t.closer.close();
                            return;
                        }
                        log::info!("hedged reconnect won via {} (pid {})", route.label(), g.pid);
                        *s.hedged_link.lock() = Some(HedgedLink {
                            route,
                            reader: t.reader,
                            writer: t.writer,
                            closer: t.closer,
                            host: g.host,
                            pid: g.pid,
                            version: g.version,
                        });
                        // Wake `reader_main` by closing the stalled old link.
                        s.close_transport();
                        let _ = s.reconnect_tx.try_send(());
                        return;
                    }
                    _ => {
                        t.closer.close();
                    }
                }
            }
        });
    }

    fn on_rx_bytes(&self, n: usize) {
        if !self.endpoint.is_local() {
            self.last_rx_us.store(self.now_us(), Ordering::Relaxed);
            self.expect_since_us.store(0, Ordering::Relaxed);
        }
        if self.has_byte_counter.load(Ordering::Relaxed)
            && let Some(cb) = self.byte_counter.lock().as_ref()
        {
            cb(n, 0);
        }
    }

    fn on_tx_bytes(&self, n: usize) {
        if self.has_byte_counter.load(Ordering::Relaxed)
            && let Some(cb) = self.byte_counter.lock().as_ref()
        {
            cb(0, n);
        }
    }

    fn req_id(&self) -> ReqId {
        self.next_req.fetch_add(1, Ordering::Relaxed)
    }

    fn now_us(&self) -> u64 {
        self.epoch.elapsed().as_micros() as u64
    }

    fn close_transport(&self) {
        if let Some(c) = self.closer.lock().take() {
            c.close();
        }
    }

    /// Connect over the first route that gets there. A route that can't be
    /// reached makes way for the next one, unless that's no help
    /// ([`is_final`]).
    fn connect(&self, interactive: bool) -> Result<(Reader, HostInfo, u32)> {
        let routes = self.routes.lock().clone();
        let last = routes.len() - 1;
        let mut failed: Vec<anyhow::Error> = Vec::new();
        for (i, route) in routes.into_iter().enumerate() {
            let route = if i < last { route.with_quick_timeout() } else { route };
            match self.connect_route(&route, interactive) {
                Ok(link) => {
                    if last > 0 {
                        log::info!("reached goattyd on {} over {}", self.endpoint.label(), route.cache_key());
                    }
                    return Ok(link);
                }
                Err(e) => {
                    self.close_transport();
                    if self.closed.load(Ordering::Acquire) || is_final(&e, interactive) {
                        return Err(e);
                    }
                    if last > 0 {
                        log::info!("no way to {} over {}: {e:#}", self.endpoint.label(), route.cache_key());
                    }
                    failed.push(e);
                }
            }
        }
        // An automatic retry gives up (until the user steps in) only when
        // every route needs them: a route that's merely down may come back.
        // The user hears first of what they can do something about.
        let shown = failed.iter().position(|e| needs_user_input(e) == interactive).unwrap_or(0);
        let e = failed.swap_remove(shown);
        Err(if last > 0 { e.context(format!("none of the {} connections to {} work", last + 1, self.endpoint.label())) } else { e })
    }

    /// Open a transport over `route` and shake hands, announcing a lower
    /// version once if an old daemon asks for it.
    /// `interactive: false` for automatic reconnects (ssh must not prompt).
    /// A host that turns out to run Windows is asked again, the Windows way
    /// (`remote::RetryAsWindows`).
    fn connect_route(&self, route: &Endpoint, interactive: bool) -> Result<(Reader, HostInfo, u32)> {
        for _ in 0..3 {
            if self.closed.load(Ordering::Acquire) {
                bail!("connection closed");
            }
            match self.handshake(route, route.connect(interactive)?, interactive) {
                Ok(Some(ok)) => return Ok(ok),
                Ok(None) => {}
                Err(e) if e.downcast_ref::<remote::RetryAsWindows>().is_some() => log::info!("{e}"),
                Err(e) => {
                    if let Endpoint::Wsl(t) = route
                        && t.wsl_vsock.lock().take().is_some()
                    {
                        log::debug!("WSL handshake failed with cached AF_VSOCK endpoint ({e:#}); retrying");
                        continue;
                    }
                    return Err(e);
                }
            }
        }
        bail!("goattyd via {} keeps rejecting the handshake", route.label())
    }

    /// `None`: try again with the (now lowered) announced version.
    fn handshake(&self, route: &Endpoint, mut t: Transport, interactive: bool) -> Result<Option<(Reader, HostInfo, u32)>> {
        let announced = self.announce.load(Ordering::Relaxed);
        let stderr = t.stderr.clone();
        // A transport that never answers (hung ssh) is torn down by the caller
        // via the stored closer, which unblocks the read.
        {
            let mut closer = self.closer.lock();
            if self.closed.load(Ordering::Acquire) {
                drop(closer);
                t.closer.close();
                bail!("connection closed");
            }
            *closer = Some(t.closer.clone());
        }
        let greeting = t
            .writer
            .write_all(&handshake::hello(&self.client_name, announced)?)
            .and_then(|()| t.writer.flush())
            .map_err(anyhow::Error::from)
            .and_then(|()| handshake::read_greeting(&mut t.reader, route.label(), announced));
        match greeting {
            Ok(Outcome::Ok(g)) => {
                // Another route than last time must lead to the same goattyd:
                // the panes attach to its sessions by number.
                if !route.same(&self.route.lock()) && !self.same_daemon(&g.host, g.pid) {
                    let known = self.host.lock().clone();
                    self.close_transport();
                    bail!("{} leads to {}@{}, not to {}@{}", route.label(), g.host.user, g.host.hostname, known.user, known.hostname);
                }
                *self.route.lock() = route.clone();
                let _ = self.out.send(WriterCmd::Replace(t.writer));
                self.version.store(g.version, Ordering::Relaxed);
                self.daemon_pid.store(g.pid, Ordering::Relaxed);
                self.flow_window.store(self.opts.window, Ordering::Relaxed);
                self.rtt_us.store(0, Ordering::Relaxed);
                let now = self.now_us();
                self.last_rx_us.store(now, Ordering::Relaxed);
                self.last_ping_tx_us.store(now, Ordering::Relaxed);
                self.expect_since_us.store(0, Ordering::Relaxed);
                self.connected.store(true, Ordering::Release);
                // Streaming zstd (v21) or one-shot snapshot zstd (v11–v20) on
                // remote links; direct local/WSL links stay uncompressed.
                if g.version >= LOW_NET_SINCE && !self.endpoint.is_direct() {
                    let (compression, defer_images) = self.effective_stream_policy();
                    self.send(&ClientMsg::SetStreamPolicy { compression, defer_images, lineage: self.lineage });
                } else if g.version >= HISTORY_SINCE && !self.endpoint.is_direct() {
                    self.send(&ClientMsg::Compress { zstd: true });
                }
                *self.remote_probe.lock() = route.remote_target().and_then(|_| remote::parse_probe(&stderr.snapshot()));
                Ok(Some((t.reader, g.host, g.pid)))
            }
            Ok(Outcome::RetryWith(v)) => {
                log::info!("goattyd via {} only speaks protocol v{v}; reconnecting with that", route.label());
                self.close_transport();
                self.announce.store(v, Ordering::Relaxed);
                Ok(None)
            }
            Err(e) => {
                // Let the command exit on its own first: its exit code tells
                // a Windows shell apart (`remote::diagnose`).
                let closer = self.closer.lock().take();
                if let Some(c) = closer {
                    c.reap(EXIT_GRACE);
                }
                let lines = stderr.wait(STDERR_GRACE);
                Err(match route {
                    Endpoint::Ssh(target) | Endpoint::Wsl(target) => remote::diagnose(target, e, &lines, stderr.exit(), interactive),
                    Endpoint::Local => crate::local::diagnose(e),
                    _ => remote::with_stderr(e, &lines),
                })
            }
        }
    }

    /// Whether the goattyd that answered as `host` (process `pid`) is the one
    /// this connection was on: the same process, or after a restart the same
    /// user on the same computer (macOS changes the domain of its host name
    /// with the network). Anything goes for the first link.
    fn same_daemon(&self, host: &HostInfo, pid: u32) -> bool {
        let known = self.host.lock();
        let name = |h: &HostInfo| h.hostname.split('.').next().unwrap_or_default().to_ascii_lowercase();
        known.hostname.is_empty()
            || (known.user == host.user && (name(&known) == name(host) || pid == self.daemon_pid.load(Ordering::Relaxed)))
    }
}

/// One link to one goattyd. Cheap to share (`Arc`); dropping the last handle
/// closes the link (sessions keep running on the host).
pub struct Connection {
    shared: Arc<Shared>,
}

impl Connection {
    pub fn open(endpoint: Endpoint, client_name: &str) -> Result<Arc<Self>> {
        Self::open_inner(endpoint, Vec::new(), client_name, true, true, None)
    }

    /// Connect to `endpoint`'s goattyd over the first of `routes` that gets
    /// there, now and after every lost link. `endpoint` names the host
    /// ([`Self::endpoint`]) and is the only route when `routes` is empty.
    pub fn open_routes(endpoint: Endpoint, routes: Vec<Endpoint>, client_name: &str) -> Result<Arc<Self>> {
        Self::open_inner(endpoint, routes, client_name, true, true, None)
    }

    /// One-shot link that does not automatically reconnect if it drops, and
    /// optionally bounds the initial `Hello` handshake with `handshake_timeout`.
    pub fn open_once(endpoint: Endpoint, client_name: &str, handshake_timeout: Option<Duration>) -> Result<Arc<Self>> {
        Self::open_inner(endpoint, Vec::new(), client_name, true, false, handshake_timeout)
    }

    /// A short visit to `endpoint`'s goattyd over the first of `routes` that
    /// gets there, without reconnecting. Not `interactive`: nobody asked for
    /// it, so ssh never prompts, no goattyd is started
    /// ([`Endpoint::only_running`]) and it gives up after `timeout`.
    pub fn visit(endpoint: Endpoint, routes: Vec<Endpoint>, client_name: &str, interactive: bool, timeout: Duration) -> Result<Arc<Self>> {
        if interactive {
            return Self::open_inner(endpoint, routes, client_name, true, false, None);
        }
        let routes = routes.into_iter().map(Endpoint::only_running).collect();
        Self::open_inner(endpoint.only_running(), routes, client_name, false, false, Some(timeout))
    }

    fn open_inner(
        endpoint: Endpoint,
        mut routes: Vec<Endpoint>,
        client_name: &str,
        interactive: bool,
        auto_reconnect: bool,
        handshake_timeout: Option<Duration>,
    ) -> Result<Arc<Self>> {
        if routes.is_empty() {
            routes.push(endpoint.clone());
        }
        let opts = endpoint.default_opts();
        let (out, out_rx) = flume::unbounded();
        let (reconnect_tx, reconnect_rx) = flume::bounded(1);
        let (heartbeat_wake_tx, heartbeat_wake_rx) = flume::bounded(1);
        let shared = Arc::new(Shared {
            route: Mutex::new(routes[0].clone()),
            routes: Mutex::new(routes),
            endpoint,
            opts,
            history_limit: AtomicU32::new(opts.history),
            flow_window: AtomicU32::new(opts.window),
            client_name: client_name.into(),
            auto_reconnect,
            out,
            panes: Mutex::new(HashMap::new()),
            attaching: Mutex::new(HashMap::new()),
            views: Mutex::new(HashMap::new()),
            left: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            ping_waiters: Mutex::new(Vec::new()),
            next_ping_nonce: AtomicU64::new(1),
            early_size: Mutex::new(HashMap::new()),
            next_req: AtomicU32::new(1),
            host: Mutex::new(HostInfo::default()),
            remote_probe: Mutex::new(None),
            announce: AtomicU32::new(PROTOCOL_VERSION),
            version: AtomicU32::new(0),
            daemon_pid: AtomicU32::new(0),
            link_gen: AtomicU64::new(1),
            connected: AtomicBool::new(false),
            closed: AtomicBool::new(false),
            closer: Mutex::new(None),
            epoch: Instant::now(),
            last_rx_us: AtomicU64::new(0),
            rtt_us: AtomicU64::new(0),
            heartbeat_ms: AtomicU64::new(HEARTBEAT.as_millis() as u64),
            heartbeat_wake_tx,
            heartbeat_wake_rx,
            has_byte_counter: AtomicBool::new(false),
            byte_counter: Mutex::new(None),
            lineage: generate_lineage(),
            next_input_seq: AtomicU64::new(0),
            conn_token: Mutex::new(None),
            watching_sessions: AtomicBool::new(false),
            sessions_watchers: Mutex::default(),
            workspaces_watchers: Mutex::default(),
            look: Mutex::default(),
            stream_policy: Mutex::new(None),
            hedge_in_flight: AtomicBool::new(false),
            hedge_closer: Mutex::new(None),
            hedged_link: Mutex::new(None),
            last_ping_tx_us: AtomicU64::new(0),
            expect_since_us: AtomicU64::new(0),
            reconnect_tx,
            reconnect_rx,
        });

        let writer_shared = Arc::downgrade(&shared);
        std::thread::Builder::new().name("goatty-writer".into()).spawn(move || writer_loop(out_rx, writer_shared))?;

        let (reader, host, pid) = if let Some(limit) = handshake_timeout {
            let (tx, rx) = flume::bounded(1);
            let shared_bg = shared.clone();
            std::thread::Builder::new().name("goatty-handshake".into()).spawn(move || {
                let _ = tx.send(shared_bg.connect(interactive));
            })?;
            match rx.recv_timeout(limit) {
                Ok(res) => res?,
                Err(_) => {
                    shared.closed.store(true, Ordering::Release);
                    let cleanup = shared.clone();
                    if std::thread::Builder::new().name("goatty-handshake-cleanup".into()).spawn(move || cleanup.close_transport()).is_err()
                    {
                        shared.close_transport();
                    }
                    bail!("timed out waiting for goattyd greeting via {}", shared.endpoint.label());
                }
            }
        } else {
            shared.connect(interactive)?
        };
        log::info!(
            "connected to goattyd {} on {}@{} (pid {pid}, via {}, protocol v{})",
            host.daemon_version,
            host.user,
            host.hostname,
            shared.endpoint.label(),
            shared.version.load(Ordering::Relaxed)
        );
        *shared.host.lock() = host;

        let s = shared.clone();
        std::thread::Builder::new().name("goatty-reader".into()).spawn(move || reader_main(s, reader))?;
        if auto_reconnect && !shared.endpoint.is_local() {
            // Measure RTT right away (for adaptive flow control, echo
            // prediction and the host switcher) instead of waiting 5 s.
            shared.send(&ClientMsg::Ping { nonce: shared.now_us() });
            let weak = Arc::downgrade(&shared);
            std::thread::Builder::new().name("goatty-heartbeat".into()).spawn(move || heartbeat(weak))?;
        }
        Ok(Arc::new(Self { shared }))
    }

    pub fn endpoint(&self) -> &Endpoint {
        &self.shared.endpoint
    }

    /// The route the current (or last) link took: one of [`Self::routes`].
    pub fn route(&self) -> Endpoint {
        self.shared.route.lock().clone()
    }

    /// The ways to reach the host, in the order they are tried.
    pub fn routes(&self) -> Vec<Endpoint> {
        self.shared.routes.lock().clone()
    }

    /// Use `routes` from the next connect on (ignored when empty). The
    /// current link stays.
    pub fn set_routes(&self, routes: Vec<Endpoint>) {
        if !routes.is_empty() {
            *self.shared.routes.lock() = routes;
        }
    }

    /// Move the link to `route`, trying it before the others; its sessions
    /// attach again by themselves. Waits up to `timeout` for the new link and
    /// returns whether it took `route` (else another route, or none yet).
    /// ssh may prompt. Blocks.
    pub fn switch_route(&self, route: &Endpoint, timeout: Duration) -> bool {
        let s = &self.shared;
        {
            let mut routes = s.routes.lock();
            routes.retain(|r| !r.same(route));
            routes.insert(0, route.clone());
        }
        if self.is_connected() && s.route.lock().same(route) {
            return true;
        }
        let before = s.link_gen.load(Ordering::Acquire);
        if self.is_connected() {
            s.close_transport();
        }
        self.reconnect();
        let deadline = Instant::now() + timeout;
        // The generation changes when the old link is gone, before the next one.
        let was_down = !self.is_connected();
        while Instant::now() < deadline {
            if self.is_connected() && (was_down || s.link_gen.load(Ordering::Acquire) != before) {
                return s.route.lock().same(route);
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        false
    }

    pub fn host(&self) -> HostInfo {
        self.shared.host.lock().clone()
    }

    /// What the SSH connect script reported (platform and goattyd path), if
    /// this is an SSH connection.
    pub fn remote_probe(&self) -> Option<remote::Probe> {
        self.shared.remote_probe.lock().clone()
    }

    /// The protocol version agreed with the daemon on the current link.
    pub fn protocol_version(&self) -> u32 {
        self.shared.version.load(Ordering::Relaxed)
    }

    /// The daemon's pid (on its host) on the current link.
    pub fn daemon_pid(&self) -> u32 {
        self.shared.daemon_pid.load(Ordering::Relaxed)
    }

    pub fn is_connected(&self) -> bool {
        self.shared.connected.load(Ordering::Acquire)
    }

    /// Last measured round-trip time (remote links only).
    pub fn rtt(&self) -> Option<Duration> {
        match self.shared.rtt_us.load(Ordering::Relaxed) {
            0 => None,
            us => Some(Duration::from_micros(us)),
        }
    }

    /// Active flow-control window in bytes (starts at `opts.window` and adapts
    /// on remote v15+ links).
    pub fn flow_window(&self) -> u32 {
        self.shared.flow_window.load(Ordering::Relaxed)
    }

    /// Change the remote heartbeat interval at runtime (U2: e.g., 5 s in the
    /// foreground, 44 s in the background so cellular radios can sleep).
    /// Wakes the heartbeat thread immediately when shortened.
    pub fn set_heartbeat_interval(&self, interval: Duration) {
        let ms = (interval.as_millis() as u64).clamp(1_000, 55_000);
        let prev = self.shared.heartbeat_ms.swap(ms, Ordering::Relaxed);
        if ms < prev {
            let _ = self.shared.heartbeat_wake_tx.try_send(());
        }
    }

    /// Override how many scrollback history lines subsequent `Create`/`Attach`/`Run`
    /// requests ask for (U2: e.g., 200–500 on metered cellular, `None` restores
    /// the endpoint default).
    pub fn set_history_limit(&self, lines: Option<u32>) {
        let limit = lines.unwrap_or(self.shared.opts.history);
        self.shared.history_limit.store(limit, Ordering::Relaxed);
    }

    /// Register a wire byte counter `(received, sent)` across all transports (U2).
    pub fn set_byte_counter(&self, counter: Option<ByteCounter>) {
        self.shared.has_byte_counter.store(counter.is_some(), Ordering::Release);
        *self.shared.byte_counter.lock() = counter;
    }

    /// Whether any wire bytes arrived from the daemon within `within`.
    pub fn recently_received(&self, within: Duration) -> bool {
        if !self.is_connected() {
            return false;
        }
        let silent_us = self.shared.now_us().saturating_sub(self.shared.last_rx_us.load(Ordering::Relaxed));
        Duration::from_micros(silent_us) <= within
    }

    /// Lightweight `Ping`/`Pong` liveness probe returning the measured round-trip
    /// time (replaces heavy `list_sessions()` probes on slow 3G links, M3).
    pub fn ping(&self, timeout: Duration) -> Result<Duration> {
        let (tx, rx) = flume::bounded(1);
        let nonce = {
            let mut waiters = self.shared.ping_waiters.lock();
            if !self.is_connected() {
                bail!("not connected to goattyd");
            }
            // High bit distinguishes explicit probes from periodic heartbeat
            // timestamps while still keeping them unique.
            let nonce = (1u64 << 63) | self.shared.next_ping_nonce.fetch_add(1, Ordering::Relaxed);
            waiters.push((nonce, Instant::now(), tx));
            nonce
        };
        self.shared.send(&ClientMsg::Ping { nonce });
        match rx.recv_timeout(timeout) {
            Ok(rtt) => Ok(rtt),
            Err(_) => {
                self.shared.ping_waiters.lock().retain(|(n, _, _)| *n != nonce);
                Err(ReplyLost.into())
            }
        }
    }

    fn request(
        &self,
        pending: impl FnOnce(flume::Sender<ServerMsg>) -> Pending,
        msg: impl FnOnce(ReqId) -> ClientMsg,
    ) -> Result<ServerMsg> {
        self.request_within(REQUEST_TIMEOUT, pending, msg)
    }

    fn request_within(
        &self,
        timeout: Duration,
        pending: impl FnOnce(flume::Sender<ServerMsg>) -> Pending,
        msg: impl FnOnce(ReqId) -> ClientMsg,
    ) -> Result<ServerMsg> {
        self.request_with_gen(timeout, pending, msg).map(|(_, m)| m)
    }

    fn request_with_gen(
        &self,
        timeout: Duration,
        pending: impl FnOnce(flume::Sender<ServerMsg>) -> Pending,
        msg: impl FnOnce(ReqId) -> ClientMsg,
    ) -> Result<(u64, ServerMsg)> {
        let req = self.shared.req_id();
        let (tx, rx) = flume::bounded(1);
        let link_gen = {
            // Checked under the lock the disconnect drain takes: a request
            // registered here is either drained (waking `rx`) or goes out on a
            // live link with this exact `link_gen`.
            let mut map = self.shared.pending.lock();
            if !self.is_connected() {
                bail!("not connected to goattyd");
            }
            let link_gen = self.shared.link_gen.load(Ordering::Acquire);
            map.insert(req, pending(tx));
            link_gen
        };
        self.shared.send(&msg(req));
        let reply = rx.recv_timeout(timeout);
        self.shared.pending.lock().remove(&req);
        match reply {
            Ok(ServerMsg::Error { message, .. }) => Err(anyhow!("goattyd: {message}")),
            Ok(m) => Ok((link_gen, m)),
            Err(_) => Err(ReplyLost.into()),
        }
    }

    pub fn list_sessions(&self) -> Result<Vec<SessionInfo>> {
        match self.request(Pending::Reply, |req| ClientMsg::ListSessions { req })? {
            ServerMsg::Sessions { list, .. } => Ok(list),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Spawn a shell on the host and attach `sink` to it. `cwd` is a path on
    /// the host; pass `None` for remote endpoints.
    pub fn create(&self, size: WinSize, cwd: Option<String>, sink: Arc<dyn PaneSink>) -> Result<SessionId> {
        ensure_sane(size)?;
        let opts = self.shared.effective_opts();
        match self.request(
            |tx| Pending::Attach { tx, sink, size, session: None, state: None },
            |req| ClientMsg::Create { req, size, cwd, opts },
        )? {
            ServerMsg::Attached { session, .. } => Ok(session),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Start `argv` in a new session on the host (not the user's shell) and
    /// attach `sink` to it. Needs a daemon with protocol v6.
    pub fn run(&self, size: WinSize, cwd: Option<String>, argv: Vec<String>, sink: Arc<dyn PaneSink>) -> Result<SessionId> {
        ensure_sane(size)?;
        let version = self.protocol_version();
        if version < RUN_SINCE {
            bail!("goattyd via {} is too old to run commands in sessions (protocol v{version}); restart it", self.endpoint().label());
        }
        let opts = self.shared.effective_opts();
        match self.request(
            |tx| Pending::Attach { tx, sink, size, session: None, state: None },
            |req| ClientMsg::Run { req, size, cwd, argv, opts },
        )? {
            ServerMsg::Attached { session, .. } => Ok(session),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    pub fn attach(&self, session: SessionId, size: WinSize, sink: Arc<dyn PaneSink>) -> Result<()> {
        // Refused here, not by goattyd: a refused replacement attach would
        // leave the pane that stays with output decoded at the old size.
        self.attach_many(vec![AttachRequest { session, size, sink }]).pop().expect("one attach request yields one result")
    }

    /// Attach to every session in `requests` in one pipelined burst: all
    /// `Attach` messages go out before waiting for any `Attached` reply, so
    /// restoring a window with N panes costs one round trip instead of N over
    /// any remote transport (SSH, Tailnet, or `--via`).
    ///
    /// Returns one result per request, in input order. An invalid size,
    /// duplicate session in the same batch, or missing session fails only its
    /// own entry; a dropped link or idle timeout fails every entry whose reply
    /// has not arrived yet with [`ReplyLost`].
    pub fn attach_many(&self, requests: Vec<AttachRequest>) -> Vec<Result<()>> {
        self.attach_many_within(requests, REQUEST_TIMEOUT)
    }

    /// Like [`Self::attach_many`], failing remaining entries if no reply
    /// arrives for `timeout`.
    pub fn attach_many_within(&self, requests: Vec<AttachRequest>, timeout: Duration) -> Vec<Result<()>> {
        if requests.is_empty() {
            return Vec::new();
        }
        let n = requests.len();
        let mut results: Vec<Option<Result<()>>> = (0..n).map(|_| None).collect();
        let mut seen = HashSet::with_capacity(n);
        let mut to_send: Vec<(usize, AttachRequest)> = Vec::with_capacity(n);

        for (i, req) in requests.into_iter().enumerate() {
            // Refused here, not by goattyd: a refused replacement attach would
            // leave the pane that stays with output decoded at the old size.
            if let Err(e) = ensure_sane(req.size) {
                results[i] = Some(Err(e));
                continue;
            }
            if !seen.insert(req.session) {
                results[i] = Some(Err(anyhow!("duplicate attach for session {}", req.session)));
                continue;
            }
            to_send.push((i, req));
        }

        if to_send.is_empty() {
            return results.into_iter().map(|r| r.expect("every attach entry resolved")).collect();
        }

        let opts = self.shared.effective_opts();
        let (tx, rx) = flume::bounded(to_send.len());
        let mut in_flight: HashMap<ReqId, (usize, SessionId, Arc<AtomicU8>)> = HashMap::with_capacity(to_send.len());
        let mut msgs: Vec<ClientMsg> = Vec::with_capacity(to_send.len());

        let link_gen = {
            // Checked under the lock the disconnect drain takes: every request
            // registered here is either drained (closing `rx`) or sent on a
            // live link with this exact `link_gen`.
            let mut map = self.shared.pending.lock();
            if !self.is_connected() {
                for (i, _) in to_send {
                    results[i] = Some(Err(ReplyLost.into()));
                }
                return results.into_iter().map(|r| r.expect("every attach entry resolved")).collect();
            }
            let link_gen = self.shared.link_gen.load(Ordering::Acquire);
            let mut attaching = self.shared.attaching.lock();
            for (i, r) in to_send {
                let req = self.shared.req_id();
                let state = Arc::new(AtomicU8::new(ATTACH_ACTIVE));
                map.insert(
                    req,
                    Pending::Attach {
                        tx: tx.clone(),
                        sink: r.sink,
                        size: r.size,
                        session: Some((link_gen, r.session)),
                        state: Some(state.clone()),
                    },
                );
                in_flight.insert(req, (i, r.session, state));
                *attaching.entry((link_gen, r.session)).or_insert(0) += 1;
                msgs.push(ClientMsg::Attach { req, session: r.session, size: r.size, opts });
            }
            // Queue every frame back-to-back while holding `attaching` so they
            // batch together and serialize against `detach_sink`.
            for msg in &msgs {
                self.shared.send(msg);
            }
            link_gen
        };
        // Drop the local sender so `rx` closes as soon as every pending entry
        // is answered or drained on disconnect.
        drop(tx);

        let apply_reply =
            |msg: ServerMsg, in_flight: &mut HashMap<ReqId, (usize, SessionId, Arc<AtomicU8>)>, results: &mut [Option<Result<()>>]| {
                let Some(req) = msg.reply_to() else {
                    log::warn!("attach_many received message without req id: {msg:?}");
                    return;
                };
                let Some((i, _, _)) = in_flight.remove(&req) else {
                    return;
                };
                results[i] = Some(match msg {
                    ServerMsg::Attached { .. } => Ok(()),
                    ServerMsg::Error { message, .. } => Err(anyhow!("goattyd: {message}")),
                    other => Err(anyhow!("unexpected reply {other:?}")),
                });
            };

        while !in_flight.is_empty() {
            match rx.recv_timeout(timeout) {
                Ok(msg) => apply_reply(msg, &mut in_flight, &mut results),
                Err(_) => break,
            }
        }

        if !in_flight.is_empty() {
            while let Ok(msg) = rx.try_recv() {
                apply_reply(msg, &mut in_flight, &mut results);
            }
        }

        if !in_flight.is_empty() {
            let mut timed_out_sessions = Vec::new();
            {
                let mut map = self.shared.pending.lock();
                in_flight.retain(|&req, &mut (i, session, ref state)| {
                    let removed = map.remove(&req).is_some();
                    let cancelled = state.compare_exchange(ATTACH_ACTIVE, ATTACH_CANCELLED, Ordering::AcqRel, Ordering::Acquire).is_ok();
                    if removed || cancelled {
                        // Cancelled before `dispatch` committed to installing
                        // the pane (or already drained on disconnect).
                        results[i] = Some(Err(ReplyLost.into()));
                        if cancelled {
                            timed_out_sessions.push(session);
                        }
                        false
                    } else {
                        // `dispatch` already transitioned to `ATTACH_FINISHING`
                        // and is installing the pane / sending the reply.
                        true
                    }
                });
            }
            // Wait for any reply that `dispatch` already committed to
            // installing before we locked `pending`, so an installed pane is
            // never reported as failed (and leaked).
            while !in_flight.is_empty() {
                match rx.recv() {
                    Ok(msg) => apply_reply(msg, &mut in_flight, &mut results),
                    Err(_) => break,
                }
            }
            for (_, (i, session, state)) in in_flight {
                results[i] = Some(Err(ReplyLost.into()));
                if state.compare_exchange(ATTACH_ACTIVE, ATTACH_CANCELLED, Ordering::AcqRel, Ordering::Acquire).is_ok() {
                    timed_out_sessions.push(session);
                }
            }
            if !timed_out_sessions.is_empty() {
                let panes = self.shared.panes.lock();
                let mut attaching = self.shared.attaching.lock();
                let live_link = self.shared.link_gen.load(Ordering::Acquire) == link_gen && self.is_connected();
                let mut early = self.shared.early_size.lock();
                for id in timed_out_sessions {
                    // Hold `attaching` and `early_size` through the `Detach`
                    // enqueue so a replacement cannot register or stash its
                    // `SizeControl` in between.
                    if finish_attaching(&mut attaching, link_gen, id) && live_link && !panes.contains_key(&id) {
                        early.remove(&id);
                        self.shared.send(&ClientMsg::Detach { session: id });
                    }
                }
            }
        }

        results.into_iter().map(|r| r.expect("every attach entry resolved")).collect()
    }

    /// Ask for up to `count` rows of `session`'s history before host line
    /// `before` (what `goatty_term::Terminal::wanted_history` says). Never
    /// blocks: the answer goes to the pane's [`PaneSink::history`]. False
    /// when it wasn't sent (no link, or a daemon older than protocol v11).
    pub fn fetch_history(&self, session: SessionId, before: u64, count: u32) -> bool {
        let req = self.shared.req_id();
        {
            // Checked under the lock the disconnect drain takes: a request
            // registered here is either drained (and answered with `None`) or
            // goes out on a live link.
            let mut pending = self.shared.pending.lock();
            if !self.is_connected() || self.protocol_version() < HISTORY_SINCE {
                return false;
            }
            pending.insert(req, Pending::History(session));
        }
        self.shared.send(&ClientMsg::FetchHistory { req, session, before, count });
        true
    }

    pub fn detach(&self, session: SessionId) {
        self.shared.panes.lock().remove(&session);
        self.shared.early_size.lock().remove(&session);
        self.shared.send(&ClientMsg::Detach { session });
    }

    /// Unsubscribe `sink` from `session` only if `sink` still owns the active
    /// subscription for `session` on this connection. If another window on the
    /// same pooled connection reattached `session` (or has an `Attach` for it
    /// in flight), its sink and daemon subscription are left intact.
    pub fn detach_sink(&self, session: SessionId, sink: &Arc<dyn PaneSink>) -> bool {
        let mut panes = self.shared.panes.lock();
        let Some(current) = panes.get(&session) else {
            return false;
        };
        if !Arc::ptr_eq(&current.sink, sink) {
            return false;
        }
        panes.remove(&session);
        let attaching = self.shared.attaching.lock();
        let cur = self.shared.link_gen.load(Ordering::Acquire);
        if attaching.get(&(cur, session)).copied().unwrap_or(0) == 0 {
            self.shared.early_size.lock().remove(&session);
            self.shared.send(&ClientMsg::Detach { session });
        }
        true
    }

    pub fn kill(&self, session: SessionId) -> Result<()> {
        self.request(Pending::Reply, |req| ClientMsg::Kill { req, session }).map(drop)
    }

    /// Never blocks: queued for the writer thread. Input typed while the link
    /// is down is dropped (the UI shows the disconnected state).
    pub fn input(&self, session: SessionId, data: &[u8]) {
        if self.is_connected() {
            self.shared.send(&ClientMsg::Input { session, data: data.to_vec() });
        }
    }

    /// v21 sequenced input with sticky-key repeat gating and blackout replay.
    ///
    /// On direct links (`Endpoint::Local` / `Endpoint::Wsl`) or v20 daemons,
    /// bypasses all gating/buffering and sends raw `ClientMsg::Input` directly
    /// with zero overhead.
    ///
    /// On remote v21 links:
    /// * `InputFlags::REPEAT` is gated by RTT and stalls (dropped when offline,
    ///   when oldest unacked input is overdue, or when in-flight repeats reach
    ///   `ceil(srtt / repeat_interval) + 2`).
    /// * Non-repeat input (`Press`, `Release`, `URGENT`, typed text) is
    ///   never dropped: if the link is in a blackout, it stays buffered (up to
    ///   64 KiB) and replays automatically in exact `seq` order on reconnect
    ///   (deduplicated exactly-once on the daemon).
    ///
    /// Returns `Some(seq)` when admitted on v21 remote, or `None` when shed or
    /// sent via the direct/legacy fast path.
    pub fn input_v2(&self, session: SessionId, data: &[u8], flags: InputFlags, key_id: Option<u32>) -> Option<u64> {
        if data.is_empty() {
            return None;
        }
        if self.endpoint().is_direct() || !self.supports_low_net() {
            self.input(session, data);
            return None;
        }
        let connected = self.is_connected();
        let srtt = self.rtt().unwrap_or(Duration::from_millis(50));
        let now = Instant::now();
        let mut notify_full: Option<Arc<dyn PaneSink>> = None;
        let out_seq = {
            let mut panes = self.shared.panes.lock();
            let Some(pane) = panes.get_mut(&session) else {
                // Fallback if called before pane registration settles.
                drop(panes);
                self.input(session, data);
                return None;
            };
            // Only send on the wire when BOTH connected AND linked; while
            // re-attaching (`!pane.linked`), buffer so new input cannot
            // overtake offline replay and trigger duplicate suppression (C4).
            let online = connected && pane.linked;
            match pane.input.admit(&self.shared.next_input_seq, data, flags, key_id, online, srtt, now) {
                AdmitResult::Send(seq) => {
                    // Send under `panes` lock so `seq` ordering on the wire
                    // strictly matches replay ordering (C4).
                    self.shared.mark_expecting(self.shared.now_us());
                    self.shared.send(&ClientMsg::InputV2 { session, seq, flags, key_id, data: data.to_vec() });
                    Some(seq)
                }
                AdmitResult::Buffer(seq) => Some(seq),
                AdmitResult::Shed => None,
                AdmitResult::BufferFull => {
                    log::warn!("session {session}: offline input buffer full ({MAX_BUFFERED_INPUT_BYTES} B); refusing new input");
                    notify_full = Some(pane.sink.clone());
                    None
                }
            }
        };
        if let Some(sink) = notify_full {
            sink.term_event(goatty_proto::TermEventKind::Bell);
            sink.term_event(goatty_proto::TermEventKind::Notification {
                title: "Offline input buffer full".into(),
                body: "Wait for reconnect before typing more so earlier commands are not lost.".into(),
            });
        }
        out_seq
    }

    pub fn resize(&self, session: SessionId, size: WinSize) {
        if !size.is_sane() {
            // goattyd would refuse it, and a reattach with it would fail.
            log::warn!("session {session}: not sending a {}×{} size", size.cols, size.rows);
            return;
        }
        // Sent under the lock the reattach takes: either the reattach's
        // `Attach` already has this size, or the `Resize` follows it.
        let mut panes = self.shared.panes.lock();
        if let Some(p) = panes.get_mut(&session) {
            p.size = size;
        }
        self.shared.send(&ClientMsg::Resize { session, size });
    }

    /// Take control of `session`'s size from the client that has it (v14):
    /// the session takes the size this connection last sent. Never blocks.
    /// False when nothing was sent: the link is down, or the daemon is older.
    pub fn take_size(&self, session: SessionId) -> bool {
        // Checked and sent under the lock a dropped link takes to unlink the
        // panes, before a new link (maybe to an older daemon) gets the writer.
        let panes = self.shared.panes.lock();
        let linked = panes.get(&session).is_some_and(|p| p.linked);
        let send = linked && self.is_connected() && self.supports_size_control();
        if send {
            self.shared.send(&ClientMsg::TakeSize { session });
        }
        send
    }

    /// Whether the daemon on this link speaks protocol v14 (one controlling
    /// client per session sets its size; `take_size`).
    pub fn supports_size_control(&self) -> bool {
        self.protocol_version() >= SIZE_CONTROL_SINCE
    }

    /// Whether the daemon on this link speaks protocol v21 (stream modes,
    /// `InputV2`, `WatchSessions`, `EvictConnection`, `ScreenPatch`).
    pub fn supports_low_net(&self) -> bool {
        self.protocol_version() >= LOW_NET_SINCE
    }

    /// Switch `session`'s stream delivery mode (`Raw`, `StateSync`, or
    /// `StatusOnly`). Remembered and re-applied across reconnects. Returns
    /// `false` if the daemon is older than v21 or not currently connected.
    pub fn set_stream_mode(&self, session: SessionId, mode: StreamMode) -> bool {
        let mut panes = self.shared.panes.lock();
        let Some(p) = panes.get_mut(&session) else {
            return false;
        };
        let changed = p.mode != mode;
        p.mode = mode;
        let send = p.linked && self.is_connected() && self.supports_low_net();
        if send && changed {
            self.shared.send(&ClientMsg::SetStreamMode { session, mode });
        }
        send
    }

    /// Subscribe to push `ServerMsg::SessionsChanged` updates covering all
    /// sessions on this host (v21), replacing periodic `list_sessions()` polls.
    /// Returns `true` if the daemon supports v21 push updates right now.
    pub fn watch_sessions(&self, cb: SessionsCallback) -> bool {
        self.shared.sessions_watchers.lock().push(cb);
        let first = !self.shared.watching_sessions.swap(true, Ordering::AcqRel);
        let supported = self.is_connected() && self.supports_low_net();
        if supported && first {
            self.shared.send(&ClientMsg::WatchSessions { enabled: true });
        }
        supported
    }

    /// Subscribe to push `ServerMsg::WorkspacesChanged` updates on this
    /// connection (fired whenever any peer creates, renames, saves, or closes
    /// a workspace, even when no workspace view is currently joined).
    pub fn watch_workspaces(&self, cb: WorkspacesCallback) {
        self.shared.workspaces_watchers.lock().push(cb);
    }

    /// Hear the host's icon and color: what it said so far right away, then
    /// every change (v22; an older goattyd says nothing).
    pub fn watch_look(&self, cb: LookCallback) {
        let (now, first) = {
            let mut look = self.shared.look.lock();
            look.1.push(cb.clone());
            (look.0.clone(), look.1.len() == 1)
        };
        // A later link asks by itself, once it's up.
        if first && self.is_connected() && self.protocol_version() >= goatty_proto::HOST_LOOK_SINCE {
            self.shared.send(&ClientMsg::WatchLook);
        }
        if let Some(now) = now {
            cb(&now);
        }
    }

    /// Give the host a new icon and color, for every goatty. Returns what it
    /// has now (someone may have chosen later). Blocks: call off the UI
    /// thread.
    pub fn set_look(&self, look: goatty_net::look::HostLook) -> Result<goatty_net::look::LookMsg> {
        let version = self.protocol_version();
        if version < goatty_proto::HOST_LOOK_SINCE {
            bail!("goattyd via {} is too old to keep an icon (protocol v{version})", self.endpoint().label());
        }
        let reply = self.net(serde_json::to_string(&goatty_net::api::Request::SetLook { look })?)?;
        serde_json::from_str::<goatty_net::api::Reply>(&reply)?.into_look()
    }

    /// Configure connection-level wire compression and snapshot image deferral
    /// (v21). Stored and re-applied across reconnects. No-op on v20 daemons.
    pub fn set_stream_policy(&self, compression: CompressionMode, defer_images: bool) -> bool {
        let clamped = match compression {
            CompressionMode::Stream { window_log } => CompressionMode::Stream { window_log: clamp_window_log(window_log) },
            other => other,
        };
        *self.shared.stream_policy.lock() = Some((clamped, defer_images));
        let send = self.is_connected() && self.supports_low_net();
        if send {
            self.shared.send(&ClientMsg::SetStreamPolicy { compression: clamped, defer_images, lineage: self.shared.lineage });
        }
        send
    }

    /// Launch a non-blocking hedged reconnect probe while keeping the existing
    /// link alive. If the new link completes its handshake while the old link
    /// remains silent (or `force_takeover` is true, e.g. on OS network change),
    /// it seamlessly replaces the old transport with `EvictConnection` and
    /// stateless `AttachResume`.
    pub fn hedge_reconnect(&self, force_takeover: bool) {
        self.shared.start_hedge(force_takeover);
    }

    /// Tell the daemon which colors this session is shown with, so color
    /// queries get matching answers. Remembered and re-sent on reconnect.
    pub fn set_palette(&self, session: SessionId, colors: Vec<u32>) {
        if let Some(p) = self.shared.panes.lock().get_mut(&session) {
            p.palette = Some(colors.clone());
        }
        if self.is_connected() {
            self.shared.send(&ClientMsg::SetPalette { session, colors });
        }
    }

    /// The host's settings document. Blocks: call off the UI thread.
    pub fn host_settings(&self) -> Result<HostSettingsReply> {
        match self.request(Pending::Reply, |req| ClientMsg::GetHostSettings { req })? {
            ServerMsg::HostSettings { json, issues, env_overrides, generation, .. } => {
                Ok(HostSettingsReply { json, issues, env_overrides, generation })
            }
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Validate `json` and preview the generated-file changes; with `apply`,
    /// also activate and save. Blocks: call off the UI thread.
    pub fn set_host_settings(&self, json: String, apply: bool) -> Result<HostSettingsApplied> {
        self.set_host_settings_within(json, apply, REQUEST_TIMEOUT)
    }

    /// Like [`Self::set_host_settings`], waiting up to `timeout` for the reply.
    pub fn set_host_settings_within(&self, json: String, apply: bool, timeout: Duration) -> Result<HostSettingsApplied> {
        match self.request_within(timeout, Pending::Reply, |req| ClientMsg::SetHostSettings { req, json, apply })? {
            ServerMsg::HostSettingsApplied { issues, diff, applied, generation, .. } => {
                Ok(HostSettingsApplied { issues, diff, applied, generation })
            }
            other => bail!("unexpected reply {other:?}"),
        }
    }

    pub fn generations(&self) -> Result<Vec<GenerationInfo>> {
        match self.request(Pending::Reply, |req| ClientMsg::ListGenerations { req })? {
            ServerMsg::Generations { list, .. } => Ok(list),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Roll the host back to `generation` (default: the previous one).
    pub fn rollback(&self, generation: Option<u32>) -> Result<HostSettingsReply> {
        match self.request(Pending::Reply, |req| ClientMsg::Rollback { req, generation })? {
            ServerMsg::HostSettings { json, issues, env_overrides, generation, .. } => {
                Ok(HostSettingsReply { json, issues, env_overrides, generation })
            }
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Ask the host's running managed shells to reload their configuration.
    /// Returns how many were asked. Blocks: call off the UI thread.
    pub fn reload_shells(&self) -> Result<u32> {
        match self.request(Pending::Reply, |req| ClientMsg::ReloadShells { req })? {
            ServerMsg::ShellsReloaded { count, .. } => Ok(count),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// A plugin operation (`goatty_plugin::api::Request` as JSON); returns
    /// the reply JSON. Installs download, so this waits up to
    /// [`PLUGIN_TIMEOUT`]. Blocks: call off the UI thread.
    pub fn plugin(&self, request: String) -> Result<String> {
        match self.request_within(PLUGIN_TIMEOUT, Pending::Reply, |req| ClientMsg::Plugin { req, request })? {
            ServerMsg::Plugin { reply, .. } => Ok(reply),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// A shell setup or diagnostics operation (`goatty_shell::setup::Request`
    /// as JSON); returns the reply JSON. Installs download, so this waits up
    /// to [`PLUGIN_TIMEOUT`]. Needs a daemon with protocol v9. Blocks: call
    /// off the UI thread.
    pub fn shell(&self, request: String) -> Result<String> {
        let version = self.protocol_version();
        if version < SHELL_SINCE {
            bail!(
                "goattyd via {} is too old for shell setup and diagnostics (protocol v{version}); restart it to use the new version",
                self.endpoint().label()
            );
        }
        match self.request_within(PLUGIN_TIMEOUT, Pending::Reply, |req| ClientMsg::Shell { req, request })? {
            ServerMsg::Shell { reply, .. } => Ok(reply),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// A tailnet operation on this host (`goatty_net::api::Request` as
    /// JSON); returns the reply JSON. Changing availability runs
    /// `tailscale`. Needs a daemon with protocol v12. Blocks: call off the
    /// UI thread.
    pub fn net(&self, request: String) -> Result<String> {
        let version = self.protocol_version();
        if version < NET_SINCE {
            bail!(
                "goattyd via {} is too old for the tailnet (protocol v{version}); restart it to use the new version",
                self.endpoint().label()
            );
        }
        match self.request_within(REQUEST_TIMEOUT * 4, Pending::Reply, |req| ClientMsg::Net { req, request })? {
            ServerMsg::Net { reply, .. } => Ok(reply),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// [`Self::net`] for the operations that answer with a status.
    pub fn net_status(&self, request: &goatty_net::api::Request) -> Result<goatty_net::api::NetStatus> {
        let reply = self.net(serde_json::to_string(request)?)?;
        serde_json::from_str::<goatty_net::api::Reply>(&reply)?.into_result()
    }

    /// An operation on the host's shared shell config
    /// (`goatty_shell::shared::api::Request` as JSON, #313); returns the
    /// reply JSON. Applying a change builds a generation and may install
    /// plugins, so this waits up to [`PLUGIN_TIMEOUT`]. Needs a daemon with
    /// protocol v18 ([`Connection::shares_config`]). Blocks: call off the UI
    /// thread.
    pub fn shared(&self, request: String) -> Result<String> {
        let version = self.protocol_version();
        if version < SHARED_SINCE {
            bail!("goattyd via {} is too old for the shared shell config (protocol v{version})", self.endpoint().label());
        }
        match self.request_within(PLUGIN_TIMEOUT, Pending::Reply, |req| ClientMsg::Shared { req, request })? {
            ServerMsg::Shared { reply, .. } => Ok(reply),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// The daemon takes part in the shared shell config (protocol v18).
    pub fn shares_config(&self) -> bool {
        self.protocol_version() >= SHARED_SINCE
    }

    /// This connection's identity, as [`WorkspaceSink`]s hear it.
    pub fn key(&self) -> usize {
        Arc::as_ptr(&self.shared) as usize
    }

    /// The host's workspaces, in the order they were made. From then on,
    /// this connection hears when they change (`WorkspaceEvent::List`, to
    /// the windows that show one).
    pub fn list_workspaces(&self) -> Result<Vec<WorkspaceInfo>> {
        self.list_workspaces_seq().map(|(_, list)| list)
    }

    /// [`Self::list_workspaces`] with the list's version (`WorkspaceEvent::List`).
    pub fn list_workspaces_seq(&self) -> Result<(u64, Vec<WorkspaceInfo>)> {
        match self.request(Pending::Reply, |req| ClientMsg::ListWorkspaces { req })? {
            ServerMsg::Workspaces { seq, list, .. } => Ok((seq, list)),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Current membership generation for `view`, bumped by every explicit
    /// `join_workspace`, `create_workspace`, and `leave_workspace`.
    pub fn view_gen(&self, view: ViewId) -> u64 {
        self.shared.left.lock().get(&view).copied().unwrap_or(0)
    }

    fn request_join_at(
        &self,
        view: ViewId,
        sink: Arc<dyn WorkspaceSink>,
        expected_gen: Option<u64>,
        msg: impl FnOnce(ReqId) -> ClientMsg,
    ) -> (u64, Result<Option<(WorkspaceInfo, WorkspaceLayout)>>) {
        let req = self.shared.req_id();
        let (tx, rx) = flume::bounded(1);
        let left_gen = {
            // Hold `left` across the generation check/bump, pending registration,
            // and frame enqueue so explicit joins, leaves, and reconnect replays
            // are strictly ordered on both `left` and the wire.
            // Lock order: `left` > `views` > `pending`.
            let mut left = self.shared.left.lock();
            let current = left.get(&view).copied().unwrap_or(0);
            if expected_gen.is_some_and(|g| current != g) {
                return (current, Ok(None));
            }
            let left_gen = {
                let mut map = self.shared.pending.lock();
                if !self.is_connected() {
                    return (current, Err(anyhow!("not connected to goattyd")));
                }
                let entry = left.entry(view).or_insert(0);
                *entry += 1;
                let left_gen = *entry;
                map.insert(req, Pending::Join { tx, view, sink, left_gen });
                left_gen
            };
            self.shared.send(&msg(req));
            left_gen
        };
        let reply = rx.recv_timeout(REQUEST_TIMEOUT);
        self.shared.pending.lock().remove(&req);
        let result = match reply {
            Ok(ServerMsg::Error { message, .. }) => Err(anyhow!("goattyd: {message}")),
            Ok(ServerMsg::Joined { info, layout, .. }) => Ok(Some((info, layout))),
            Ok(other) => Err(anyhow!("unexpected reply {other:?}")),
            Err(_) => Err(ReplyLost.into()),
        };
        (left_gen, result)
    }

    fn request_join(
        &self,
        view: ViewId,
        sink: Arc<dyn WorkspaceSink>,
        msg: impl FnOnce(ReqId) -> ClientMsg,
    ) -> Result<(WorkspaceInfo, WorkspaceLayout)> {
        self.request_join_at(view, sink, None, msg).1.map(|pair| pair.expect("unconditional join yields a reply"))
    }

    /// Window `view` shows workspace `id` on this host from now on (`None`
    /// or gone: the most recently active one); `sink` hears about it, and
    /// the window joins it again after a reconnect. Blocks.
    pub fn join_workspace(
        &self,
        view: ViewId,
        id: Option<WorkspaceId>,
        sink: Arc<dyn WorkspaceSink>,
    ) -> Result<(WorkspaceInfo, WorkspaceLayout)> {
        self.request_join(view, sink, |req| ClientMsg::JoinWorkspace { req, view, id })
    }

    /// Create a workspace with `uid` (or a fresh random UID when `None`), or
    /// join the existing workspace on this host that already has `uid`, which
    /// window `view` shows from now on (as [`Self::join_workspace`]). Blocks.
    pub fn create_workspace(
        &self,
        view: ViewId,
        uid: Option<WorkspaceUid>,
        name: Option<String>,
        name_updated_at: u64,
        sink: Arc<dyn WorkspaceSink>,
    ) -> Result<(WorkspaceInfo, WorkspaceLayout)> {
        self.request_join(view, sink, |req| ClientMsg::CreateWorkspace { req, view, uid, name, name_updated_at })
    }

    /// Like [`Self::create_workspace`], but only proceeds if `view`'s
    /// membership generation is still `expected_gen`. Returns the generation
    /// after the attempt (`Ok(None)` if superseded before sending). Blocks.
    pub fn create_workspace_if_unchanged(
        &self,
        view: ViewId,
        expected_gen: u64,
        uid: Option<WorkspaceUid>,
        name: Option<String>,
        name_updated_at: u64,
        sink: Arc<dyn WorkspaceSink>,
    ) -> (u64, Result<Option<(WorkspaceInfo, WorkspaceLayout)>>) {
        self.request_join_at(view, sink, Some(expected_gen), |req| ClientMsg::CreateWorkspace { req, view, uid, name, name_updated_at })
    }

    /// Restore `view`'s membership to `id` (`None` leaves) only if no newer
    /// join, create, or leave has changed `view`'s generation since
    /// `expected_gen`. Returns `Ok(None)` when superseded or when leaving.
    pub fn restore_workspace_if_unchanged(
        &self,
        view: ViewId,
        expected_gen: u64,
        id: Option<WorkspaceId>,
        sink: Arc<dyn WorkspaceSink>,
    ) -> Result<Option<(WorkspaceInfo, WorkspaceLayout)>> {
        match id {
            Some(ws) => {
                let (_, res) = self.request_join_at(view, sink.clone(), Some(expected_gen), |req| ClientMsg::JoinWorkspace {
                    req,
                    view,
                    id: Some(ws),
                });
                if res.is_err() && !self.is_connected() {
                    // Link dropped before restore could be sent: keep the
                    // target workspace recorded for reconnect replay unless a
                    // newer join/leave already superseded `expected_gen`.
                    let mut left = self.shared.left.lock();
                    if left.get(&view).copied().unwrap_or(0) == expected_gen {
                        *left.entry(view).or_insert(0) += 1;
                        self.shared.views.lock().insert(view, View { workspace: ws, sink });
                    }
                }
                res
            }
            None => {
                // Lock order: `left`, then `views`.
                let mut left = self.shared.left.lock();
                if left.get(&view).copied().unwrap_or(0) != expected_gen {
                    return Ok(None);
                }
                *left.entry(view).or_insert(0) += 1;
                self.shared.views.lock().remove(&view);
                if self.is_connected() {
                    self.shared.send(&ClientMsg::LeaveWorkspace { view });
                }
                Ok(None)
            }
        }
    }

    /// Window `view` stops showing a workspace on this host (it closed or
    /// detached from the host). Doesn't block.
    pub fn leave_workspace(&self, view: ViewId) {
        // A join on its way when the window leaves doesn't register it, and
        // `LeaveWorkspace` is queued before any later join can read the new
        // generation and send its request.
        // Lock order: `left`, then `views` (same as `Pending::Join`).
        let mut left = self.shared.left.lock();
        *left.entry(view).or_insert(0) += 1;
        self.shared.views.lock().remove(&view);
        if self.is_connected() {
            self.shared.send(&ClientMsg::LeaveWorkspace { view });
        }
    }

    /// The workspace window `view` shows here, if any.
    pub fn shown_workspace(&self, view: ViewId) -> Option<WorkspaceId> {
        self.shared.views.lock().get(&view).map(|v| v.workspace)
    }

    /// Save workspace `id`'s layout as window `view` edited it from
    /// revision `base` (see `ClientMsg::SaveWorkspace`). Blocks.
    pub fn save_workspace(
        &self,
        view: ViewId,
        id: WorkspaceId,
        base: u64,
        tabs: u32,
        sessions: Vec<SessionId>,
        json: String,
    ) -> Result<SaveOutcome> {
        match self.request(Pending::Reply, |req| ClientMsg::SaveWorkspace { req, view, id, base, tabs, sessions, json })? {
            ServerMsg::WorkspaceSaved { outcome, .. } => Ok(outcome),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Workspace `id`'s layout without showing it. Blocks.
    pub fn get_workspace(&self, id: WorkspaceId) -> Result<Option<WorkspaceLayout>> {
        match self.request(Pending::Reply, |req| ClientMsg::GetWorkspace { req, id })? {
            ServerMsg::WorkspaceLayout { layout, .. } => Ok(layout),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    pub fn rename_workspace(&self, id: WorkspaceId, name: String, updated_at: u64) -> Result<()> {
        self.request(Pending::Reply, |req| ClientMsg::RenameWorkspace { req, id, name, updated_at }).map(drop)
    }

    /// Publish the other hosts participating in workspace `id` on this daemon.
    pub fn set_workspace_peers(&self, id: WorkspaceId, peers: Vec<WorkspacePeer>) -> Result<()> {
        self.request(Pending::Reply, |req| ClientMsg::SetWorkspacePeers { req, id, peers }).map(drop)
    }

    /// Forget workspace `id` on the host; its sessions keep running (move
    /// or end them first). Blocks.
    pub fn close_workspace(&self, id: WorkspaceId) -> Result<()> {
        self.request(Pending::Reply, |req| ClientMsg::CloseWorkspace { req, id }).map(drop)
    }

    /// Whether a pane on this connection shows `session`.
    pub fn shows(&self, session: SessionId) -> bool {
        self.shared.panes.lock().contains_key(&session)
    }

    /// Reconnect now, with prompts (password, passphrase) if ssh needs them.
    /// Automatic retries never prompt; this is the explicit way to.
    pub fn reconnect(&self) {
        let _ = self.shared.reconnect_tx.try_send(());
    }

    /// Drop the current link as if the network failed (debugging/tests).
    pub fn force_disconnect(&self) {
        if let Some(c) = self.shared.hedge_closer.lock().take() {
            c.close();
        }
        self.shared.close_transport();
    }

    /// Connectable SSH host destination for this host (`SshTarget::host` of
    /// the route in use, else of another SSH route, else the Tailnet MagicDNS
    /// name without a trailing dot), or `None` for local and custom `--via`
    /// command endpoints.
    pub fn ssh_host(&self) -> Option<String> {
        let ssh = std::iter::once(self.route()).chain(self.routes()).find(|r| matches!(r, Endpoint::Ssh(_)));
        match ssh.as_ref().unwrap_or(self.endpoint()) {
            Endpoint::Ssh(t) => Some(t.host.clone()),
            Endpoint::Tailnet(t) => {
                let dns = t.dns.trim_end_matches('.');
                if dns.is_empty() { Some(t.name.clone()) } else { Some(dns.to_string()) }
            }
            Endpoint::Local | Endpoint::Command { .. } | Endpoint::Wsl(_) => None,
        }
    }

    /// Whether the daemon on this link speaks protocol v13 (`Cwd`, `StatPath`,
    /// `ReadFile`).
    pub fn supports_remote_files(&self) -> bool {
        self.protocol_version() >= REMOTE_FILES_SINCE
    }

    /// Resolve and stat the first existing regular file or directory among
    /// `candidates` on the daemon's host. When `cwd` is `Some`, relative
    /// candidates resolve against that directory rather than the session's
    /// latest working directory. Blocks: call off the UI thread.
    pub fn stat_path(&self, session: Option<SessionId>, cwd: Option<String>, candidates: Vec<String>) -> Result<Option<RemotePathInfo>> {
        let version = self.protocol_version();
        if version < REMOTE_FILES_SINCE {
            bail!(
                "goattyd via {} is too old for remote file resolution (protocol v{version}); restart it to use the new version",
                self.endpoint().label()
            );
        }
        match self.request(Pending::Reply, |req| ClientMsg::StatPath { req, session, cwd, candidates })? {
            ServerMsg::PathStat { info, .. } => Ok(info),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Fetch up to `max_bytes` from regular file `path` on the daemon's host.
    /// Blocks: call off the UI thread.
    pub fn read_file(&self, path: &str, max_bytes: u64) -> Result<(String, Vec<u8>)> {
        let version = self.protocol_version();
        if version < REMOTE_FILES_SINCE {
            bail!(
                "goattyd via {} is too old to read remote files (protocol v{version}); restart it to use the new version",
                self.endpoint().label()
            );
        }
        let timeout = Duration::from_secs(60 + (max_bytes / (256 * 1024)));
        match self.request_within(timeout, Pending::Reply, |req| ClientMsg::ReadFile { req, path: path.to_string(), max_bytes })? {
            ServerMsg::FileData { path, data, .. } => Ok((path, data)),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Whether the daemon can be updated through this connection (protocol
    /// v19: `Platform`, `InstallDaemon`).
    pub fn supports_install(&self) -> bool {
        self.protocol_version() >= INSTALL_SINCE
    }

    /// The goattyd build the daemon's host takes (`x86_64-linux`, …; see
    /// [`remote::find_bundled`]). Blocks: call off the UI thread.
    pub fn platform(&self) -> Result<String> {
        if !self.supports_install() {
            bail!("goattyd via {} is too old to report its platform", self.endpoint().label());
        }
        match self.request(Pending::Reply, |req| ClientMsg::Platform { req })? {
            ServerMsg::Platform { target, .. } => Ok(target),
            other => bail!("unexpected reply {other:?}"),
        }
    }

    /// Upload `binary` (this build's goattyd for the host) through the
    /// connection and have the daemon install it as [`remote::binary_name`],
    /// as an SSH install would. Returns where it went on the host; the
    /// daemon still runs its old build until [`Connection::restart_daemon`].
    /// Blocks: call off the UI thread.
    pub fn install_daemon(&self, binary: &std::path::Path) -> Result<String> {
        if !self.supports_install() {
            bail!("goattyd via {} is too old to be updated over this connection", self.endpoint().label());
        }
        let data = std::fs::read(binary).map_err(|e| anyhow!("read {}: {e}", binary.display()))?;
        let total = data.len() as u64;
        let (name, version) = (remote::binary_name(), env!("CARGO_PKG_VERSION").to_string());
        log::info!("installing {name} on {} over the connection ({total} bytes)", self.endpoint().label());
        // Size upload chunks to the link: 1 MiB on direct links, 256 KiB on
        // normal remote links, 64 KiB on slow/high-RTT links so parts never
        // stall interactive input or time out over 3G (M2).
        let chunk_size = if self.endpoint().is_direct() {
            INSTALL_CHUNK
        } else if self.rtt().is_some_and(|r| r >= Duration::from_millis(100)) || self.flow_window() <= (128 << 10) {
            64 << 10
        } else {
            256 << 10
        };
        let mut offset = 0usize;
        loop {
            let end = (offset + chunk_size).min(data.len());
            let part = data[offset..end].to_vec();
            let last = end == data.len();
            // The last part waits for the install (`--version`, cleanup);
            // intermediate parts get generous headroom for 3G uploads.
            let timeout = if last { Duration::from_secs(120) } else { INSTALL_PART_TIMEOUT };
            let msg = |req| ClientMsg::InstallDaemon {
                req,
                name: name.clone(),
                version: version.clone(),
                offset: offset as u64,
                total,
                data: part,
            };
            match (self.request_within(timeout, Pending::Reply, msg)?, last) {
                (ServerMsg::Installed { path, .. }, true) => return Ok(path),
                (ServerMsg::Ok { .. }, false) => offset = end,
                (other, _) => bail!("unexpected reply {other:?}"),
            }
        }
    }

    /// Have the daemon re-execute itself as `exe` (an absolute path on its
    /// host), keeping its sessions (protocol `Restart`, v10). The link
    /// drops and comes back to the new build.
    pub fn restart_daemon(&self, exe: &str) -> Result<()> {
        match self.request(Pending::Reply, |req| ClientMsg::Restart { req, exe: Some(exe.to_string()) })? {
            ServerMsg::Ok { .. } => Ok(()),
            other => bail!("unexpected reply {other:?}"),
        }
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.shared.closed.store(true, Ordering::Release);
        let (done_tx, done_rx) = flume::bounded(1);
        if self.shared.out.send(WriterCmd::Close(done_tx)).is_ok() {
            let _ = done_rx.recv_timeout(WRITER_CLOSE_TIMEOUT);
        }
        if let Some(c) = self.shared.hedge_closer.lock().take() {
            c.close();
        }
        self.shared.close_transport();
    }
}

/// goattyd refuses sizes no screen has (`WinSize::is_sane`).
fn ensure_sane(size: WinSize) -> Result<()> {
    if !size.is_sane() {
        bail!("the pane is too large ({}×{} cells)", size.cols, size.rows);
    }
    Ok(())
}

/// Decrement the in-flight attach count for `(link_gen, session)` while the
/// caller holds `attaching`; returns `true` when no in-flight `Attach` remains
/// for `(link_gen, session)`.
fn finish_attaching(attaching: &mut HashMap<(u64, SessionId), usize>, link_gen: u64, session: SessionId) -> bool {
    let key = (link_gen, session);
    let Some(count) = attaching.get_mut(&key) else {
        return true;
    };
    *count = count.saturating_sub(1);
    if *count == 0 {
        attaching.remove(&key);
        true
    } else {
        false
    }
}

fn writer_loop(rx: flume::Receiver<WriterCmd>, shared: Weak<Shared>) {
    let mut w: Option<BufWriter<Box<dyn Write + Send>>> = None;
    while let Ok(cmd) = rx.recv() {
        match cmd {
            WriterCmd::Replace(nw) => w = Some(BufWriter::with_capacity(64 << 10, nw)),
            WriterCmd::Frame(f) => {
                if let Some(ww) = &mut w {
                    if ww.write_all(&f).is_err() {
                        w = None; // the reader notices too and reconnects
                    } else if let Some(s) = shared.upgrade() {
                        s.on_tx_bytes(f.len());
                    }
                }
            }
            WriterCmd::Close(done) => {
                if let Some(ww) = &mut w {
                    let _ = ww.flush();
                }
                let _ = done.send(());
                break;
            }
        }
        // Batch under load, flush as soon as the queue is idle (keystrokes
        // go out immediately).
        if rx.is_empty()
            && let Some(ww) = &mut w
            && ww.flush().is_err()
        {
            w = None;
        }
    }
}

fn heartbeat(weak: Weak<Shared>) {
    loop {
        let Some(s) = weak.upgrade() else { return };
        if s.closed.load(Ordering::Acquire) {
            return;
        }
        let interval = Duration::from_millis(s.heartbeat_ms.load(Ordering::Relaxed));
        let wake_rx = s.heartbeat_wake_rx.clone();
        // In foreground remote mode, wake slightly sooner (every 1.5 s) so we
        // can detect a stalled link and launch a hedged reconnect within ~2.5 s
        // without waiting the full 20 s DEAD_AFTER timeout.
        let fg_hedge = !s.endpoint.is_direct() && interval <= HEARTBEAT;
        let sleep_for = if fg_hedge { Duration::from_millis(1500) } else { interval };
        drop(s);
        let _ = wake_rx.recv_timeout(sleep_for);
        let Some(s) = weak.upgrade() else { return };
        if s.closed.load(Ordering::Acquire) {
            return;
        }
        if !s.connected.load(Ordering::Acquire) {
            continue;
        }
        let cur_interval = Duration::from_millis(s.heartbeat_ms.load(Ordering::Relaxed));
        let dead_after = DEAD_AFTER.max(cur_interval + Duration::from_secs(15));
        let now = s.now_us();
        let last_rx = s.last_rx_us.load(Ordering::Relaxed);
        let silent = Duration::from_micros(now.saturating_sub(last_rx));
        if silent > dead_after {
            log::warn!("no data from goattyd for {silent:?}; dropping link");
            s.close_transport();
            continue;
        }
        // Only hedge when an unanswered expectation (Ping or InputV2) has gone
        // unanswered for `hedge_after`, measured from when the reply became
        // expected — NOT from `last_rx` after an idle period (M-d).
        let exp = s.expect_since_us.load(Ordering::Relaxed);
        if !s.endpoint.is_direct() && cur_interval <= HEARTBEAT && exp > 0 {
            let srtt = Duration::from_micros(s.rtt_us.load(Ordering::Relaxed));
            let hedge_after = srtt.saturating_mul(4).clamp(HEDGE_MIN_SILENCE, HEDGE_MAX_SILENCE);
            let waited = Duration::from_micros(now.saturating_sub(exp));
            if waited >= hedge_after {
                s.start_hedge(false);
            }
        }
        // Ping based on time since last *sent* ping (not last received byte) so
        // quiet / `StatusOnly` links receiving unacked events are never reaped
        // after 60 s and RTT refreshes continuously while data flows (H5).
        let last_ping_tx = s.last_ping_tx_us.load(Ordering::Relaxed);
        let since_ping = Duration::from_micros(now.saturating_sub(last_ping_tx));
        if since_ping >= cur_interval || !fg_hedge {
            s.last_ping_tx_us.store(now, Ordering::Relaxed);
            s.mark_expecting(now);
            s.send(&ClientMsg::Ping { nonce: now });
        }
    }
}

struct HedgeGuard<'a>(&'a AtomicBool, &'a Mutex<Option<Closer>>);

impl Drop for HedgeGuard<'_> {
    fn drop(&mut self) {
        if let Some(c) = self.1.lock().take() {
            c.close();
        }
        self.0.store(false, Ordering::Release);
    }
}

fn reader_main(s: Arc<Shared>, mut reader: Reader) {
    let mut backoff = [200u64, 500, 1000, 2000, 5000].iter().copied().chain(std::iter::repeat(5000));
    loop {
        let stream = StreamReader::Plain(TrackedReader { inner: reader, shared: s.clone() });
        let err = read_loop(&s, stream);
        s.connected.store(false, Ordering::Release);
        s.link_gen.fetch_add(1, Ordering::AcqRel);
        s.rtt_us.store(0, Ordering::Relaxed);
        s.ping_waiters.lock().clear();
        s.close_transport();
        if s.closed.load(Ordering::Acquire) {
            return;
        }
        let had_hedge = s.hedged_link.lock().is_some();
        if !had_hedge {
            log::warn!("link to goattyd lost: {err}");
        }
        // Fail in-flight requests; keep panes for reattach.
        let failed: Vec<Pending> = s.pending.lock().drain().map(|(_, p)| p).collect();
        // Geometry from the old link is released on disconnect.
        s.attaching.lock().clear();
        s.early_size.lock().clear();
        for p in failed {
            if let Pending::History(session) = p
                && let Some(sink) = s.panes.lock().get(&session).map(|p| p.sink.clone())
            {
                sink.history(None);
            }
        }
        let sinks: Vec<_> = s
            .panes
            .lock()
            .values_mut()
            .map(|p| {
                p.linked = false;
                p.sink.clone()
            })
            .collect();
        if !had_hedge {
            for sink in &sinks {
                sink.event(PaneEvent::Disconnected(err.to_string()));
            }
        }
        if !s.auto_reconnect {
            return;
        }
        let mut needs_user = false;
        loop {
            if s.closed.load(Ordering::Acquire) {
                return;
            }
            // If a hedged reconnect already won the race, adopt it with 0 ms backoff!
            let next_conn = if let Some(hedged) = s.hedged_link.lock().take() {
                Ok(s.adopt_hedged(hedged))
            } else {
                // Waiting for the backoff; an explicit request cuts it short and
                // allows prompts. After an auth failure, wait for one instead of
                // retrying (every retry would fail the same way).
                let interactive = if needs_user {
                    loop {
                        if s.closed.load(Ordering::Acquire) {
                            return;
                        }
                        if s.reconnect_rx.recv_timeout(Duration::from_secs(1)).is_ok() {
                            break true;
                        }
                    }
                } else {
                    s.reconnect_rx.recv_timeout(Duration::from_millis(backoff.next().unwrap_or(5000))).is_ok()
                };
                if s.closed.load(Ordering::Acquire) {
                    return;
                }
                if let Some(hedged) = s.hedged_link.lock().take() { Ok(s.adopt_hedged(hedged)) } else { s.connect(interactive) }
            };
            match next_conn {
                Ok((r, host, pid)) => {
                    log::info!("reconnected to goattyd (pid {pid})");
                    *s.host.lock() = host;
                    reader = r;
                    backoff = [200u64, 500, 1000, 2000, 5000].iter().copied().chain(std::iter::repeat(5000));
                    if !s.endpoint.is_local() {
                        let now = s.now_us();
                        s.last_ping_tx_us.store(now, Ordering::Relaxed);
                        s.mark_expecting(now);
                        s.send(&ClientMsg::Ping { nonce: now });
                    }
                    let v21 = s.version.load(Ordering::Relaxed) >= LOW_NET_SINCE;
                    if v21 {
                        // Keep `conn_token` until replaced by the new link's
                        // `ConnectionToken` (never `.take()` early in case
                        // this link drops before handshake completes, C5).
                        if let Some(old_token) = *s.conn_token.lock() {
                            s.send(&ClientMsg::EvictConnection { token: old_token });
                        }
                        if s.watching_sessions.load(Ordering::Acquire) {
                            s.send(&ClientMsg::WatchSessions { enabled: true });
                        }
                    }
                    if s.version.load(Ordering::Relaxed) >= goatty_proto::HOST_LOOK_SINCE && !s.look.lock().1.is_empty() {
                        s.send(&ClientMsg::WatchLook);
                    }
                    // Under the panes lock, so a resize meanwhile is either in
                    // the `Attach`/`AttachResume` or sent after it.
                    let opts = s.effective_opts();
                    let panes = s.panes.lock();
                    for (&session, p) in panes.iter() {
                        let req = s.req_id();
                        s.pending.lock().insert(req, Pending::Reattach(session));
                        if v21 && p.mode != StreamMode::Raw && p.last_epoch != 0 {
                            s.send(&ClientMsg::AttachResume {
                                req,
                                session,
                                size: p.size,
                                opts,
                                mode: p.mode,
                                last_epoch: p.last_epoch,
                                last_generation: p.last_generation,
                            });
                        } else {
                            s.send(&ClientMsg::Attach { req, session, size: p.size, opts });
                            if v21 && p.mode != StreamMode::Raw {
                                s.send(&ClientMsg::SetStreamMode { session, mode: p.mode });
                            }
                        }
                    }
                    drop(panes);
                    // Every window joins its workspace again (the daemon
                    // forgot this connection's windows when the link dropped).
                    // Hold `left` > `views` > `pending` so an explicit join or
                    // leave after reconnect supersedes any replayed rejoin.
                    let left = s.left.lock();
                    let views = s.views.lock();
                    let mut pending = s.pending.lock();
                    for (&view, v) in views.iter() {
                        if pending.values().any(|p| matches!(p, Pending::Join { view: pv, .. } if *pv == view)) {
                            continue;
                        }
                        let req = s.req_id();
                        let left_gen = left.get(&view).copied().unwrap_or(0);
                        pending.insert(req, Pending::Rejoin { view, left_gen });
                        s.send(&ClientMsg::JoinWorkspace { req, view, id: Some(v.workspace) });
                    }
                    drop(pending);
                    drop(views);
                    drop(left);
                    break;
                }
                Err(e) => {
                    s.close_transport();
                    log::info!("reconnect failed: {e:#}");
                    if needs_user_input(&e) {
                        needs_user = true;
                        for sink in &sinks {
                            sink.event(PaneEvent::NeedsReconnect(format!("{e:#}")));
                        }
                    }
                }
            }
        }
    }
}

/// Whether to stop at `e` instead of trying the next route: the host was
/// reached and goattyd there is the problem (missing, incompatible), or ssh
/// asked the user (`interactive`) for a password and they got it wrong or
/// cancelled; the next route would only ask again. A login that failed
/// without asking goes on: Tailscale SSH needs no key where the local
/// network does. So does another host key: on somebody else's network,
/// another computer has the home network's address, and every route checks
/// for itself who answers.
fn is_final(e: &anyhow::Error, interactive: bool) -> bool {
    let text = format!("{e:#}");
    let asked = || text.contains("Permission denied (") && (text.contains("password") || text.contains("keyboard-interactive"));
    e.downcast_ref::<remote::RemoteProblem>().is_some() || interactive && asked()
}

/// Did ssh fail where only the user can help (no key/agent worked, or the
/// host key is unknown or changed)? Or a tailnet host that refused this
/// device (revoked) or shows another key: retrying won't change that.
pub fn needs_user_input(e: &anyhow::Error) -> bool {
    use goatty_net::gateway::{GatewayError, Refusal};
    let text = format!("{e:#}");
    let gateway = e.chain().any(|c| {
        matches!(
            c.downcast_ref::<GatewayError>(),
            Some(GatewayError::HostKeyChanged { .. } | GatewayError::Refused { code: Refusal::NotPaired, .. })
        )
    });
    gateway || text.contains("Permission denied") || text.contains("Host key verification failed")
}

fn read_loop(s: &Shared, mut reader: StreamReader) -> anyhow::Error {
    loop {
        let msg: ServerMsg = match read_msg(&mut reader).and_then(ServerMsg::unpack) {
            Ok(m) => m,
            Err(e) => return e.into(),
        };
        s.last_rx_us.store(s.now_us(), Ordering::Relaxed);
        if let ServerMsg::StreamPolicy { compression } = msg {
            match reader.switch(compression) {
                Ok(next) => {
                    reader = next;
                    continue;
                }
                Err(e) => return e.into(),
            }
        }
        dispatch(s, msg);
        // Ack policy: always once the transport buffer is drained (so a
        // lagging subscriber is never left waiting on a partial ack), and in
        // between every quarter of the active window so the stream keeps flowing.
        let drained = reader.buffer_empty();
        let quarter = u64::from((s.flow_window.load(Ordering::Relaxed) / 4).max(StreamOpts::MIN_WINDOW / 4));
        let mut acks = Vec::new();
        for (id, p) in s.panes.lock().iter_mut() {
            if !p.linked || p.mode != StreamMode::Raw {
                continue;
            }
            let unacked = p.consumed - p.acked;
            if unacked > 0 && (drained || unacked >= quarter) {
                p.acked = p.consumed;
                acks.push((*id, p.consumed));
            }
        }
        for (session, consumed) in acks {
            s.send(&ClientMsg::Ack { session, consumed });
        }
    }
}

/// The request `req`'s waiter, taken out of the map (not held across the
/// handling: it locks the views and panes too).
fn take_pending(s: &Shared, req: ReqId) -> Option<Pending> {
    s.pending.lock().remove(&req)
}

/// Feed `bytes` to the pane's sink outside the lock, then count them.
fn feed_pane(s: &Shared, session: SessionId, bytes: &[u8]) -> Option<Arc<dyn PaneSink>> {
    let sink = s.panes.lock().get(&session).map(|p| p.sink.clone())?;
    sink.feed(bytes);
    if let Some(p) = s.panes.lock().get_mut(&session) {
        p.consumed += bytes.len() as u64;
    }
    Some(sink)
}

fn dispatch(s: &Shared, msg: ServerMsg) {
    match msg {
        ServerMsg::Output { session, data } => {
            feed_pane(s, session, &data);
        }
        ServerMsg::Resync { session, skipped, snapshot } => {
            log::debug!("session {session}: resync after skipping {skipped} bytes ({} byte snapshot)", snapshot.len());
            if let Some(sink) = feed_pane(s, session, &snapshot) {
                sink.event(PaneEvent::Resynced { skipped });
            }
        }
        ServerMsg::Attached { req, session, snapshot } => {
            let pending = s.pending.lock().remove(&req);
            match pending {
                Some(Pending::Attach { tx, sink, size, session: target, state }) => {
                    if state.as_ref().is_some_and(|st| st.load(Ordering::Acquire) == ATTACH_CANCELLED) {
                        return;
                    }
                    if let Some(ev) = s.early_size.lock().remove(&session) {
                        sink.event(ev);
                    }
                    sink.feed(&snapshot);
                    let n = snapshot.len() as u64;
                    {
                        let mut panes = s.panes.lock();
                        let mut attaching = s.attaching.lock();
                        let committed = state.as_ref().is_none_or(|st| {
                            st.compare_exchange(ATTACH_ACTIVE, ATTACH_FINISHING, Ordering::AcqRel, Ordering::Acquire).is_ok()
                        });
                        if !committed {
                            return;
                        }
                        if let Some((link_gen, id)) = target {
                            finish_attaching(&mut attaching, link_gen, id);
                        }
                        panes.insert(
                            session,
                            Pane {
                                sink,
                                size,
                                consumed: n,
                                acked: 0,
                                palette: None,
                                mode: StreamMode::Raw,
                                last_epoch: 0,
                                last_generation: 0,
                                input: InputState::default(),
                                linked: true,
                            },
                        );
                    }
                    let _ = tx.send(ServerMsg::Attached { req, session, snapshot: Vec::new() });
                }
                Some(Pending::Reattach(_)) => {
                    let v21 = s.version.load(Ordering::Relaxed) >= LOW_NET_SINCE;
                    let pane = {
                        let mut panes = s.panes.lock();
                        panes.get_mut(&session).map(|p| {
                            // New subscription: stream offsets restart at zero.
                            p.consumed = snapshot.len() as u64;
                            p.acked = 0;
                            p.linked = true;
                            if let Some(colors) = &p.palette {
                                s.send(&ClientMsg::SetPalette { session, colors: colors.clone() });
                            }
                            // Send buffered offline replay UNDER `panes` lock so
                            // no concurrent `input_v2` can overtake it (C4).
                            if v21 {
                                let replay = p.input.take_replay(Instant::now());
                                for item in replay {
                                    s.send(&ClientMsg::InputV2 {
                                        session,
                                        seq: item.seq,
                                        flags: item.flags,
                                        key_id: item.key_id,
                                        data: item.data,
                                    });
                                }
                            }
                            p.sink.clone()
                        })
                    };
                    if let Some(sink) = pane {
                        sink.feed(&snapshot);
                        sink.event(PaneEvent::Reconnected);
                    }
                }
                _ => log::warn!("unsolicited Attached for session {session}"),
            }
        }
        ServerMsg::Exited { session, code } => {
            if let Some(p) = s.panes.lock().remove(&session) {
                p.sink.event(PaneEvent::Exited(code));
            }
        }
        ServerMsg::Process { session, name } => {
            let sink = s.panes.lock().get(&session).map(|p| p.sink.clone());
            if let Some(sink) = sink {
                sink.event(PaneEvent::Process(name));
            }
        }
        ServerMsg::Cwd { session, cwd } => {
            let sink = s.panes.lock().get(&session).map(|p| p.sink.clone());
            if let Some(sink) = sink {
                sink.event(PaneEvent::Cwd(cwd));
            }
        }
        ServerMsg::SizeControl { session, size, controlling } => {
            if !size.is_sane() {
                log::warn!("session {session}: ignoring a {}×{} size from the daemon", size.cols, size.rows);
                return;
            }
            let ev = PaneEvent::SizeControl { cols: size.cols, rows: size.rows, controlling };
            // Before an `Attached` we're waiting for, it's for the sink that
            // attach installs, not a pane the session may still have here.
            let attaching =
                s.pending.lock().values().any(|p| matches!(p, Pending::Attach { session: Some((_, id)), .. } if *id == session));
            let sink = if attaching { None } else { s.panes.lock().get(&session).map(|p| p.sink.clone()) };
            match sink {
                Some(sink) => sink.event(ev),
                // Comes before the `Attached` that adds the pane.
                // Or after we detached: keep such leftovers bounded.
                None => {
                    let overflow = {
                        let mut early = s.early_size.lock();
                        early.insert(session, ev);
                        early.len() > 64
                    };
                    if overflow {
                        let pending_sessions: HashSet<SessionId> = s
                            .pending
                            .lock()
                            .values()
                            .filter_map(|p| match p {
                                Pending::Attach { session: Some((_, id)), .. } => Some(*id),
                                _ => None,
                            })
                            .collect();
                        s.early_size.lock().retain(|id, _| *id == session || pending_sessions.contains(id));
                    }
                }
            }
        }
        ServerMsg::FlowWindow { window } => {
            if !s.endpoint.is_direct() {
                let clamped = window.clamp(StreamOpts::MIN_WINDOW, StreamOpts::MAX_WINDOW);
                s.flow_window.store(clamped, Ordering::Relaxed);
            }
        }
        ServerMsg::TopLine { session, line, cause } => {
            let sink = s.panes.lock().get(&session).map(|p| p.sink.clone());
            if let Some(sink) = sink {
                sink.top_line(line, cause);
            }
        }
        ServerMsg::History { req, session, before, first, oldest, data } => {
            let pending = s.pending.lock().remove(&req);
            let sink = s.panes.lock().get(&session).map(|p| p.sink.clone());
            if let (Some(Pending::History(_)), Some(sink)) = (pending, sink) {
                sink.history(Some(History { before, first, oldest, data }));
            }
        }
        ServerMsg::Zstd { .. } => log::warn!("nested compressed frame"),
        ServerMsg::Pong { nonce } => {
            let mut probe_rtt = None;
            if nonce & (1u64 << 63) != 0 {
                let mut waiters = s.ping_waiters.lock();
                if let Some(pos) = waiters.iter().position(|(n, _, _)| *n == nonce) {
                    let (_, sent, tx) = waiters.swap_remove(pos);
                    let rtt = sent.elapsed();
                    probe_rtt = Some(rtt);
                    let _ = tx.send(rtt);
                }
            }
            let rtt_us = if let Some(rtt) = probe_rtt {
                Some((rtt.as_micros() as u64).max(1))
            } else {
                let now = s.now_us();
                (nonce <= now).then(|| now.saturating_sub(nonce).max(1))
            };
            if let Some(rtt_us) = rtt_us {
                s.rtt_us.store(rtt_us, Ordering::Relaxed);
                if s.version.load(Ordering::Relaxed) >= FLOW_CONTROL_SINCE && !s.endpoint.is_direct() {
                    s.send(&ClientMsg::Rtt { rtt_us });
                }
            }
        }
        ServerMsg::Sessions { req, .. }
        | ServerMsg::Ok { req }
        | ServerMsg::HostSettings { req, .. }
        | ServerMsg::HostSettingsApplied { req, .. }
        | ServerMsg::Generations { req, .. }
        | ServerMsg::ShellsReloaded { req, .. }
        | ServerMsg::Plugin { req, .. }
        | ServerMsg::Workspaces { req, .. }
        | ServerMsg::Joined { req, .. }
        | ServerMsg::WorkspaceSaved { req, .. }
        | ServerMsg::WorkspaceLayout { req, .. }
        | ServerMsg::Shell { req, .. }
        | ServerMsg::Net { req, .. }
        | ServerMsg::Shared { req, .. }
        | ServerMsg::Platform { req, .. }
        | ServerMsg::Installed { req, .. }
        | ServerMsg::PathStat { req, .. }
        | ServerMsg::FileData { req, .. } => match take_pending(s, req) {
            Some(Pending::Reply(tx)) => {
                let _ = tx.send(msg);
            }
            Some(Pending::Join { tx, view, sink, left_gen }) => {
                // The window left while it was joining: not registered. (Its
                // `LeaveWorkspace` went out after the join, and the daemon
                // handles a connection's messages in order, so it left there
                // too; a later join of the same window isn't touched.)
                // Lock order: `left`, then `views` (same as `leave_workspace`).
                if let ServerMsg::Joined { info, .. } = &msg {
                    let left = s.left.lock();
                    if left.get(&view).copied().unwrap_or(0) == left_gen {
                        s.views.lock().insert(view, View { workspace: info.id, sink });
                    }
                }
                let _ = tx.send(msg);
            }
            Some(Pending::Rejoin { view, left_gen }) => {
                if let ServerMsg::Joined { info, layout, .. } = msg {
                    let sink = {
                        let left = s.left.lock();
                        if left.get(&view).copied().unwrap_or(0) != left_gen {
                            None
                        } else {
                            let mut views = s.views.lock();
                            views.get_mut(&view).map(|v| {
                                v.workspace = info.id;
                                v.sink.clone()
                            })
                        }
                    };
                    if let Some(sink) = sink {
                        sink.workspace(s as *const Shared as usize, WorkspaceEvent::Rejoined { info, layout });
                    }
                }
            }
            Some(Pending::Attach { tx, session, state, .. }) => {
                let committed = state
                    .as_ref()
                    .is_none_or(|st| st.compare_exchange(ATTACH_ACTIVE, ATTACH_FINISHING, Ordering::AcqRel, Ordering::Acquire).is_ok());
                if committed {
                    if let Some((link_gen, session)) = session {
                        let panes = s.panes.lock();
                        let mut attaching = s.attaching.lock();
                        let live_link = s.link_gen.load(Ordering::Acquire) == link_gen && s.connected.load(Ordering::Acquire);
                        if finish_attaching(&mut attaching, link_gen, session) && live_link && !panes.contains_key(&session) {
                            s.early_size.lock().remove(&session);
                            s.send(&ClientMsg::Detach { session });
                        }
                    }
                    let _ = tx.send(msg);
                }
            }
            _ => {}
        },
        ServerMsg::Error { req: Some(req), ref message } => {
            let pending = s.pending.lock().remove(&req);
            match pending {
                Some(Pending::Attach { tx, session, state, .. }) => {
                    let committed = state
                        .as_ref()
                        .is_none_or(|st| st.compare_exchange(ATTACH_ACTIVE, ATTACH_FINISHING, Ordering::AcqRel, Ordering::Acquire).is_ok());
                    // A refused replacement attach: a live size change held
                    // for it belongs to the pane that stays.
                    if let Some((link_gen, session)) = session {
                        let deliver = {
                            let panes = s.panes.lock();
                            let mut attaching = s.attaching.lock();
                            let live_link = s.link_gen.load(Ordering::Acquire) == link_gen && s.connected.load(Ordering::Acquire);
                            let still_attaching = if committed {
                                !finish_attaching(&mut attaching, link_gen, session)
                            } else {
                                attaching.get(&(link_gen, session)).copied().unwrap_or(0) > 0
                            };
                            if let Some(sink) = panes.get(&session).map(|p| p.sink.clone()) {
                                s.early_size.lock().remove(&session).map(|ev| (sink, ev))
                            } else {
                                if !still_attaching && live_link {
                                    s.early_size.lock().remove(&session);
                                    s.send(&ClientMsg::Detach { session });
                                }
                                None
                            }
                        };
                        if let Some((sink, ev)) = deliver {
                            sink.event(ev);
                        }
                    }
                    if committed {
                        let _ = tx.send(msg);
                    }
                }
                Some(Pending::Reply(tx) | Pending::Join { tx, .. }) => {
                    let _ = tx.send(msg);
                }
                Some(Pending::Rejoin { view, .. }) => log::warn!("window {view:x} couldn't join its workspace again: {message}"),
                Some(Pending::Reattach(session)) => {
                    if let Some(p) = s.panes.lock().remove(&session) {
                        p.sink.event(PaneEvent::Lost(message.clone()));
                    }
                }
                Some(Pending::History(session)) => {
                    log::debug!("session {session}: no history: {message}");
                    let sink = s.panes.lock().get(&session).map(|p| p.sink.clone());
                    if let Some(sink) = sink {
                        sink.history(None);
                    }
                }
                None => {}
            }
        }
        ServerMsg::LayoutChanged { by, layout } => {
            let sinks: Vec<Arc<dyn WorkspaceSink>> =
                s.views.lock().iter().filter(|(view, v)| **view != by && v.workspace == layout.id).map(|(_, v)| v.sink.clone()).collect();
            for sink in sinks {
                sink.workspace(s as *const Shared as usize, WorkspaceEvent::Changed(layout.clone()));
            }
        }
        ServerMsg::WorkspacesChanged { seq, list } => {
            let mut sinks: Vec<Arc<dyn WorkspaceSink>> = Vec::new();
            for v in s.views.lock().values() {
                if !sinks.iter().any(|x| Arc::ptr_eq(x, &v.sink)) {
                    sinks.push(v.sink.clone());
                }
            }
            for sink in sinks {
                sink.workspace(s as *const Shared as usize, WorkspaceEvent::List { seq, list: list.clone() });
            }
            let watchers = s.workspaces_watchers.lock().clone();
            for cb in watchers {
                cb(seq, list.clone());
            }
        }
        ServerMsg::RetiredLayout | ServerMsg::RetiredLayouts => log::warn!("goattyd sent a retired layout message"),
        ServerMsg::Error { req: None, message } => log::error!("goattyd: {message}"),
        ServerMsg::Hello { .. } => log::warn!("unexpected second Hello"),
        ServerMsg::ConnectionToken { token } => {
            *s.conn_token.lock() = Some(token);
        }
        ServerMsg::StreamPolicy { .. } => {}
        ServerMsg::InputAck { session, ack_seq } => {
            let sink = {
                let mut panes = s.panes.lock();
                panes.get_mut(&session).map(|p| {
                    p.input.on_ack(ack_seq);
                    p.sink.clone()
                })
            };
            if let Some(sink) = sink {
                sink.input_ack(ack_seq);
            }
        }
        ServerMsg::ScreenPatch { session, patch } => {
            let (epoch, generation) = (patch.epoch, patch.generation);
            let sink = {
                let mut panes = s.panes.lock();
                panes.get_mut(&session).map(|p| {
                    p.last_epoch = epoch;
                    p.last_generation = generation;
                    p.sink.clone()
                })
            };
            if let Some(sink) = sink {
                sink.screen_patch(patch);
                s.send(&ClientMsg::StateAck { session, epoch, generation });
            }
        }
        ServerMsg::Resumed { req, session, patch } => {
            let (epoch, generation) = (patch.epoch, patch.generation);
            let pending = s.pending.lock().remove(&req);
            match pending {
                Some(Pending::Attach { tx, sink, size, session: target, state }) => {
                    if state.as_ref().is_some_and(|st| st.load(Ordering::Acquire) == ATTACH_CANCELLED) {
                        return;
                    }
                    if let Some(ev) = s.early_size.lock().remove(&session) {
                        sink.event(ev);
                    }
                    sink.screen_patch(patch);
                    {
                        let mut panes = s.panes.lock();
                        let mut attaching = s.attaching.lock();
                        let committed = state.as_ref().is_none_or(|st| {
                            st.compare_exchange(ATTACH_ACTIVE, ATTACH_FINISHING, Ordering::AcqRel, Ordering::Acquire).is_ok()
                        });
                        if !committed {
                            return;
                        }
                        if let Some((link_gen, id)) = target {
                            finish_attaching(&mut attaching, link_gen, id);
                        }
                        panes.insert(
                            session,
                            Pane {
                                sink,
                                size,
                                consumed: 0,
                                acked: 0,
                                palette: None,
                                mode: StreamMode::StateSync,
                                last_epoch: epoch,
                                last_generation: generation,
                                input: InputState::default(),
                                linked: true,
                            },
                        );
                    }
                    s.send(&ClientMsg::StateAck { session, epoch, generation });
                    let _ = tx.send(ServerMsg::Attached { req, session, snapshot: Vec::new() });
                }
                Some(Pending::Reattach(_)) => {
                    let v21 = s.version.load(Ordering::Relaxed) >= LOW_NET_SINCE;
                    let pane = {
                        let mut panes = s.panes.lock();
                        panes.get_mut(&session).map(|p| {
                            p.consumed = 0;
                            p.acked = 0;
                            p.last_epoch = epoch;
                            p.last_generation = generation;
                            p.linked = true;
                            if let Some(colors) = &p.palette {
                                s.send(&ClientMsg::SetPalette { session, colors: colors.clone() });
                            }
                            // Send buffered offline replay UNDER `panes` lock so
                            // no concurrent `input_v2` can overtake it (C4).
                            if v21 {
                                let replay = p.input.take_replay(Instant::now());
                                for item in replay {
                                    s.send(&ClientMsg::InputV2 {
                                        session,
                                        seq: item.seq,
                                        flags: item.flags,
                                        key_id: item.key_id,
                                        data: item.data,
                                    });
                                }
                            }
                            p.sink.clone()
                        })
                    };
                    if let Some(sink) = pane {
                        sink.screen_patch(patch);
                        sink.event(PaneEvent::Reconnected);
                        s.send(&ClientMsg::StateAck { session, epoch, generation });
                    }
                }
                _ => log::warn!("unsolicited Resumed for session {session}"),
            }
        }
        ServerMsg::TermEvent { session, event } => {
            let sink = s.panes.lock().get(&session).map(|p| p.sink.clone());
            if let Some(sink) = sink {
                sink.term_event(event);
            }
        }
        ServerMsg::SessionsChanged { seq, list } => {
            let watchers = s.sessions_watchers.lock().clone();
            for cb in watchers {
                cb(seq, list.clone());
            }
        }
        ServerMsg::HostLook { json } => match serde_json::from_str::<goatty_net::look::LookMsg>(&json) {
            Ok(msg) => {
                let watchers = {
                    let mut look = s.look.lock();
                    look.0 = Some(msg.clone());
                    look.1.clone()
                };
                for cb in watchers {
                    cb(&msg);
                }
            }
            Err(e) => log::warn!("unreadable host look: {e}"),
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_auth_failures_wait_for_the_user() {
        let denied = anyhow::anyhow!("no valid greeting").context("user@box: Permission denied (publickey,password).");
        assert!(needs_user_input(&denied));
        assert!(needs_user_input(&anyhow::anyhow!("Host key verification failed.")));
        assert!(!needs_user_input(&anyhow::anyhow!("ssh: connect to host box port 22: Network is unreachable")));
        use goatty_net::gateway::{GatewayError, Refusal};
        let revoked = anyhow::Error::new(GatewayError::Refused { code: Refusal::NotPaired, reason: "not paired".into() });
        assert!(needs_user_input(&revoked));
        assert!(needs_user_input(&anyhow::Error::new(GatewayError::HostKeyChanged { name: "box".into() }).context("connecting")));
        let busy = anyhow::Error::new(GatewayError::Refused { code: Refusal::TooMany, reason: "later".into() });
        assert!(!needs_user_input(&busy));
    }

    #[cfg(unix)]
    #[test]
    fn open_once_times_out_silent_handshake() {
        let ep = Endpoint::command_line("exec sleep 5").unwrap();
        let start = Instant::now();
        let err = match Connection::open_once(ep, "test", Some(Duration::from_millis(50))) {
            Ok(_) => panic!("silent endpoint should time out"),
            Err(e) => e,
        };
        assert!(start.elapsed() < Duration::from_secs(3), "took {:?}", start.elapsed());
        assert!(err.to_string().contains("timed out waiting for goattyd greeting"), "{err:#}");
    }

    #[cfg(unix)]
    #[test]
    fn open_once_times_out_when_descendant_keeps_pipe_open() {
        // `; true` prevents shells from exec-replacing sh, so a child keeps stdout open if only sh is killed.
        let ep = Endpoint::command_line("sleep 2; true").unwrap();
        let start = Instant::now();
        let err = match Connection::open_once(ep, "test", Some(Duration::from_millis(50))) {
            Ok(_) => panic!("descendant keeping pipe open should still time out"),
            Err(e) => e,
        };
        assert!(start.elapsed() < Duration::from_secs(1), "took {:?}", start.elapsed());
        assert!(err.to_string().contains("timed out waiting for goattyd greeting"), "{err:#}");
    }

    #[test]
    fn what_ends_the_search_for_a_route() {
        let not_installed = anyhow::Error::new(remote::RemoteProblem::NotInstalled {
            host: "box".into(),
            platform: remote::Platform { os: "linux".into(), arch: "x86_64".into() },
        });
        assert!(is_final(&not_installed, true) && is_final(&not_installed, false));
        let password = anyhow::anyhow!("me@box: Permission denied (publickey,password).");
        assert!(is_final(&password, true) && !is_final(&password, false));
        for next in
            ["me@box: Permission denied (publickey).", "Host key verification failed.", "ssh: connect to host box port 22: timed out"]
        {
            assert!(!is_final(&anyhow::anyhow!(next), true), "{next}");
        }
    }

    #[test]
    fn another_route_must_lead_to_the_same_goattyd() {
        let (conn, _reader, _server) = mock_connection(|mut r, _w| while read_msg::<_, ClientMsg>(&mut r).is_ok() {});
        let host = |user: &str, hostname: &str| HostInfo { user: user.into(), hostname: hostname.into(), ..Default::default() };
        // The first link decides who it is.
        assert!(conn.shared.same_daemon(&host("me", "box"), 7));
        *conn.shared.host.lock() = host("me", "box.fritz.box");
        assert!(conn.shared.same_daemon(&host("me", "Box.local"), 7), "restarted, on another network");
        assert!(conn.shared.same_daemon(&host("me", "renamed"), 1), "the same process");
        assert!(!conn.shared.same_daemon(&host("me", "other"), 7));
        assert!(!conn.shared.same_daemon(&host("root", "box"), 7));
    }

    #[test]
    fn open_once_does_not_reconnect_and_reports_reply_lost() {
        let (tx_req, rx_req) = flume::unbounded::<ClientMsg>();
        let (client_w, server_r) = crate::ipc::LocalStream::pair().unwrap();
        let (mut server_w, client_r) = crate::ipc::LocalStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let mut r = std::io::BufReader::new(server_r);
            let hello = ServerMsg::Hello {
                version: PROTOCOL_VERSION,
                daemon_pid: 1,
                host: HostInfo { hostname: "h".into(), user: "u".into(), os: "linux".into(), daemon_version: "0".into() },
            };
            server_w.write_all(&encode(&hello).unwrap()).unwrap();
            // Read one request, record it, and drop the link without answering.
            if let Ok(msg) = read_msg::<_, ClientMsg>(&mut r) {
                let _ = tx_req.send(msg);
            }
            drop(server_w);
            drop(r);
        });

        let (out, out_rx) = flume::unbounded();
        let _ = out.send(WriterCmd::Replace(Box::new(client_w.try_clone().unwrap())));
        let (reconnect_tx, reconnect_rx) = flume::bounded(1);
        let (heartbeat_wake_tx, heartbeat_wake_rx) = flume::bounded(1);
        let shared = Arc::new(Shared {
            endpoint: Endpoint::command_line("false").unwrap(),
            routes: Mutex::new(vec![Endpoint::command_line("false").unwrap()]),
            route: Mutex::new(Endpoint::command_line("false").unwrap()),
            opts: StreamOpts::LOCAL,
            history_limit: AtomicU32::new(StreamOpts::LOCAL.history),
            flow_window: AtomicU32::new(StreamOpts::LOCAL.window),
            client_name: "test".into(),
            auto_reconnect: false,
            out,
            panes: Mutex::new(HashMap::new()),
            attaching: Mutex::new(HashMap::new()),
            views: Mutex::new(HashMap::new()),
            left: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            ping_waiters: Mutex::new(Vec::new()),
            next_ping_nonce: AtomicU64::new(1),
            early_size: Mutex::new(HashMap::new()),
            next_req: AtomicU32::new(1),
            host: Mutex::new(HostInfo::default()),
            remote_probe: Mutex::new(None),
            announce: AtomicU32::new(PROTOCOL_VERSION),
            version: AtomicU32::new(PROTOCOL_VERSION),
            daemon_pid: AtomicU32::new(1),
            link_gen: AtomicU64::new(1),
            connected: AtomicBool::new(true),
            closed: AtomicBool::new(false),
            closer: Mutex::new(None),
            epoch: Instant::now(),
            last_rx_us: AtomicU64::new(0),
            rtt_us: AtomicU64::new(42_000),
            heartbeat_ms: AtomicU64::new(HEARTBEAT.as_millis() as u64),
            heartbeat_wake_tx,
            heartbeat_wake_rx,
            has_byte_counter: AtomicBool::new(false),
            byte_counter: Mutex::new(None),
            lineage: generate_lineage(),
            next_input_seq: AtomicU64::new(0),
            conn_token: Mutex::new(None),
            watching_sessions: AtomicBool::new(false),
            sessions_watchers: Mutex::default(),
            workspaces_watchers: Mutex::default(),
            look: Mutex::default(),
            stream_policy: Mutex::new(None),
            hedge_in_flight: AtomicBool::new(false),
            hedge_closer: Mutex::new(None),
            hedged_link: Mutex::new(None),
            last_ping_tx_us: AtomicU64::new(0),
            expect_since_us: AtomicU64::new(0),
            reconnect_tx,
            reconnect_rx,
        });
        let w_shared = Arc::downgrade(&shared);
        std::thread::spawn(move || writer_loop(out_rx, w_shared));
        let mut reader = std::io::BufReader::new(Box::new(client_r) as Box<dyn Read + Send>);
        // Consume the server's Hello as handshake() would.
        assert!(matches!(read_msg::<_, ServerMsg>(&mut reader).unwrap(), ServerMsg::Hello { .. }));
        let s = shared.clone();
        let (done_tx, done_rx) = flume::bounded(1);
        let reader_handle = std::thread::spawn(move || {
            reader_main(s, reader);
            let _ = done_tx.send(());
        });
        let conn = Connection { shared };
        assert_eq!(conn.rtt(), Some(Duration::from_millis(42)));

        let err = conn.set_host_settings_within("{}".into(), true, Duration::from_secs(5)).unwrap_err();
        assert!(err.downcast_ref::<ReplyLost>().is_some(), "expected ReplyLost, got: {err:#}");
        assert!(rx_req.recv_timeout(Duration::from_secs(1)).is_ok());
        // `reader_main` must exit immediately rather than attempting to reconnect.
        assert!(done_rx.recv_timeout(Duration::from_secs(1)).is_ok(), "reader did not exit after one-shot disconnect");
        reader_handle.join().unwrap();
        assert!(!conn.is_connected());
        assert_eq!(conn.rtt(), None, "disconnect must clear stale RTT");
        drop(client_w);
        server.join().unwrap();
    }

    #[derive(Default)]
    struct RecSink {
        fed: Mutex<Vec<u8>>,
        events: Mutex<Vec<String>>,
        top_lines: Mutex<Vec<(u64, goatty_proto::TopLineCause)>>,
    }

    impl PaneSink for RecSink {
        fn feed(&self, bytes: &[u8]) {
            self.fed.lock().extend_from_slice(bytes);
        }
        fn event(&self, ev: PaneEvent) {
            self.events.lock().push(format!("{ev:?}"));
        }
        fn top_line(&self, line: u64, cause: goatty_proto::TopLineCause) {
            self.top_lines.lock().push((line, cause));
        }
    }

    fn mock_connection(
        server_fn: impl FnOnce(std::io::BufReader<crate::ipc::LocalStream>, crate::ipc::LocalStream) + Send + 'static,
    ) -> (Connection, std::thread::JoinHandle<()>, std::thread::JoinHandle<()>) {
        mock_connection_v(PROTOCOL_VERSION, server_fn)
    }

    /// [`mock_connection`] with a daemon that speaks `version`.
    fn mock_connection_v(
        version: u32,
        server_fn: impl FnOnce(std::io::BufReader<crate::ipc::LocalStream>, crate::ipc::LocalStream) + Send + 'static,
    ) -> (Connection, std::thread::JoinHandle<()>, std::thread::JoinHandle<()>) {
        let (client_w, server_r) = crate::ipc::LocalStream::pair().unwrap();
        let (mut server_w, client_r) = crate::ipc::LocalStream::pair().unwrap();
        let server = std::thread::spawn(move || {
            let hello = ServerMsg::Hello {
                version,
                daemon_pid: 1,
                host: HostInfo { hostname: "h".into(), user: "u".into(), os: "linux".into(), daemon_version: "0".into() },
            };
            server_w.write_all(&encode(&hello).unwrap()).unwrap();
            server_fn(std::io::BufReader::new(server_r), server_w);
        });
        let (out, out_rx) = flume::unbounded();
        let _ = out.send(WriterCmd::Replace(Box::new(client_w.try_clone().unwrap())));
        let (reconnect_tx, reconnect_rx) = flume::bounded(1);
        let (heartbeat_wake_tx, heartbeat_wake_rx) = flume::bounded(1);
        let shared = Arc::new(Shared {
            endpoint: Endpoint::command_line("false").unwrap(),
            routes: Mutex::new(vec![Endpoint::command_line("false").unwrap()]),
            route: Mutex::new(Endpoint::command_line("false").unwrap()),
            opts: StreamOpts::REMOTE,
            history_limit: AtomicU32::new(StreamOpts::REMOTE.history),
            flow_window: AtomicU32::new(StreamOpts::REMOTE.window),
            client_name: "test".into(),
            auto_reconnect: false,
            out,
            panes: Mutex::new(HashMap::new()),
            attaching: Mutex::new(HashMap::new()),
            views: Mutex::new(HashMap::new()),
            left: Mutex::new(HashMap::new()),
            pending: Mutex::new(HashMap::new()),
            ping_waiters: Mutex::new(Vec::new()),
            next_ping_nonce: AtomicU64::new(1),
            early_size: Mutex::new(HashMap::new()),
            next_req: AtomicU32::new(1),
            host: Mutex::new(HostInfo::default()),
            remote_probe: Mutex::new(None),
            announce: AtomicU32::new(PROTOCOL_VERSION),
            version: AtomicU32::new(version),
            daemon_pid: AtomicU32::new(1),
            link_gen: AtomicU64::new(1),
            connected: AtomicBool::new(true),
            closed: AtomicBool::new(false),
            closer: Mutex::new(Some(Closer(Arc::new(Mutex::new(Some(crate::transport::CloseHandle::Socket(client_w))))))),
            epoch: Instant::now(),
            last_rx_us: AtomicU64::new(0),
            rtt_us: AtomicU64::new(0),
            heartbeat_ms: AtomicU64::new(HEARTBEAT.as_millis() as u64),
            heartbeat_wake_tx,
            heartbeat_wake_rx,
            has_byte_counter: AtomicBool::new(false),
            byte_counter: Mutex::new(None),
            lineage: generate_lineage(),
            next_input_seq: AtomicU64::new(0),
            conn_token: Mutex::new(None),
            watching_sessions: AtomicBool::new(false),
            sessions_watchers: Mutex::default(),
            workspaces_watchers: Mutex::default(),
            look: Mutex::default(),
            stream_policy: Mutex::new(None),
            hedge_in_flight: AtomicBool::new(false),
            hedge_closer: Mutex::new(None),
            hedged_link: Mutex::new(None),
            last_ping_tx_us: AtomicU64::new(0),
            expect_since_us: AtomicU64::new(0),
            reconnect_tx,
            reconnect_rx,
        });
        let w_shared = Arc::downgrade(&shared);
        std::thread::spawn(move || writer_loop(out_rx, w_shared));
        let mut reader = std::io::BufReader::new(Box::new(client_r) as Box<dyn Read + Send>);
        assert!(matches!(read_msg::<_, ServerMsg>(&mut reader).unwrap(), ServerMsg::Hello { .. }));
        let s = shared.clone();
        let reader_handle = std::thread::spawn(move || reader_main(s, reader));
        (Connection { shared }, reader_handle, server)
    }

    #[test]
    fn attach_many_pipelines_all_requests_before_any_reply() {
        let size = WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 };
        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            // Read all 8 Attach requests BEFORE answering a single one: a
            // sequential implementation would deadlock here.
            let mut reqs = Vec::new();
            for _ in 0..8 {
                match read_msg::<_, ClientMsg>(&mut r).unwrap() {
                    ClientMsg::Attach { req, session, .. } => reqs.push((req, session)),
                    other => panic!("unexpected client msg: {other:?}"),
                }
            }
            // Answer in reverse order to prove replies are matched by `req`.
            for (req, session) in reqs.into_iter().rev() {
                let sz = ServerMsg::SizeControl { session, size, controlling: session.is_multiple_of(2) };
                let att = ServerMsg::Attached { req, session, snapshot: format!("snap-{session}").into_bytes() };
                let top = ServerMsg::TopLine { session, line: session * 10, cause: goatty_proto::TopLineCause::Attach };
                let cwd = ServerMsg::Cwd { session, cwd: Some(format!("/dir/{session}")) };
                for m in [sz, att, top, cwd] {
                    w.write_all(&encode(&m).unwrap()).unwrap();
                }
            }
            w.flush().unwrap();
            // Keep stream open until client finishes reading follow-up frames.
            let _ = read_msg::<_, ClientMsg>(&mut r);
        });

        let sinks: Vec<Arc<RecSink>> = (0..8).map(|_| Arc::new(RecSink::default())).collect();
        let requests: Vec<AttachRequest> =
            (10u64..18).zip(sinks.iter().cloned()).map(|(session, sink)| AttachRequest { session, size, sink }).collect();
        let results = conn.attach_many_within(requests, Duration::from_secs(5));
        assert_eq!(results.len(), 8);
        for (i, res) in results.into_iter().enumerate() {
            res.unwrap_or_else(|e| panic!("entry {i} failed: {e:#}"));
            let session = 10 + i as u64;
            assert_eq!(String::from_utf8_lossy(&sinks[i].fed.lock()), format!("snap-{session}"));
            assert!(
                sinks[i]
                    .events
                    .lock()
                    .iter()
                    .any(|e| e.contains("SizeControl") && e.contains(&format!("controlling: {}", session.is_multiple_of(2)))),
                "missing SizeControl for {session}: {:?}",
                sinks[i].events.lock()
            );
        }
        // Wait briefly for follow-up TopLine/Cwd frames pushed right after Attached.
        let deadline = Instant::now() + Duration::from_secs(2);
        while sinks.iter().any(|s| s.top_lines.lock().is_empty() || !s.events.lock().iter().any(|e| e.contains("Cwd"))) {
            assert!(Instant::now() < deadline, "follow-up frames did not arrive");
            std::thread::sleep(Duration::from_millis(5));
        }
        drop(conn);
        reader_h.join().unwrap();
        server_h.join().unwrap();
    }

    #[test]
    fn attach_many_handles_partial_errors_invalid_sizes_and_duplicates() {
        let ok_size = WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 };
        let bad_size = WinSize { cols: 9999, rows: 9999, cell_width: 0, cell_height: 0 };
        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            // Only 3 valid unique requests (sessions 1, 3, 4) should hit the wire.
            let mut reqs = Vec::new();
            for _ in 0..3 {
                match read_msg::<_, ClientMsg>(&mut r).unwrap() {
                    ClientMsg::Attach { req, session, .. } => reqs.push((req, session)),
                    other => panic!("unexpected client msg: {other:?}"),
                }
            }
            for (req, session) in reqs {
                let msg = if session == 3 {
                    ServerMsg::Error { req: Some(req), message: "no session 3".into() }
                } else {
                    ServerMsg::Attached { req, session, snapshot: format!("ok-{session}").into_bytes() }
                };
                w.write_all(&encode(&msg).unwrap()).unwrap();
            }
            w.flush().unwrap();
            let _ = read_msg::<_, ClientMsg>(&mut r);
        });

        let sinks: Vec<Arc<RecSink>> = (0..5).map(|_| Arc::new(RecSink::default())).collect();
        let requests = vec![
            AttachRequest { session: 1, size: ok_size, sink: sinks[0].clone() },
            AttachRequest { session: 2, size: bad_size, sink: sinks[1].clone() },
            AttachRequest { session: 1, size: ok_size, sink: sinks[2].clone() },
            AttachRequest { session: 3, size: ok_size, sink: sinks[3].clone() },
            AttachRequest { session: 4, size: ok_size, sink: sinks[4].clone() },
        ];
        let results = conn.attach_many_within(requests, Duration::from_secs(5));
        assert!(results[0].is_ok());
        assert!(results[1].as_ref().unwrap_err().to_string().contains("too large"));
        assert!(results[2].as_ref().unwrap_err().to_string().contains("duplicate"));
        assert!(results[3].as_ref().unwrap_err().to_string().contains("no session 3"));
        assert!(results[4].is_ok());
        assert_eq!(String::from_utf8_lossy(&sinks[0].fed.lock()), "ok-1");
        assert_eq!(String::from_utf8_lossy(&sinks[4].fed.lock()), "ok-4");
        drop(conn);
        reader_h.join().unwrap();
        server_h.join().unwrap();
    }

    #[test]
    fn attach_many_disconnect_mid_batch_fails_remaining_immediately() {
        let size = WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 };
        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            let mut reqs = Vec::new();
            for _ in 0..4 {
                match read_msg::<_, ClientMsg>(&mut r).unwrap() {
                    ClientMsg::Attach { req, session, .. } => reqs.push((req, session)),
                    other => panic!("unexpected client msg: {other:?}"),
                }
            }
            // Answer only the first two, then drop the link.
            for (req, session) in &reqs[..2] {
                let msg = ServerMsg::Attached { req: *req, session: *session, snapshot: b"hi".to_vec() };
                w.write_all(&encode(&msg).unwrap()).unwrap();
            }
            w.flush().unwrap();
            drop(w);
        });

        let start = Instant::now();
        let requests: Vec<AttachRequest> =
            (1u64..=4).map(|session| AttachRequest { session, size, sink: Arc::new(RecSink::default()) }).collect();
        let results = conn.attach_many_within(requests, Duration::from_secs(5));
        assert!(start.elapsed() < Duration::from_secs(1), "took {:?}", start.elapsed());
        assert!(results[0].is_ok());
        assert!(results[1].is_ok());
        assert!(results[2].as_ref().unwrap_err().downcast_ref::<ReplyLost>().is_some());
        assert!(results[3].as_ref().unwrap_err().downcast_ref::<ReplyLost>().is_some());
        drop(conn);
        reader_h.join().unwrap();
        server_h.join().unwrap();
    }

    #[test]
    fn attach_many_timeout_cleans_pending_and_early_size() {
        let size = WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 };
        let (tx_done, rx_done) = flume::bounded::<()>(1);
        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            for _ in 0..2 {
                let _ = read_msg::<_, ClientMsg>(&mut r).unwrap();
            }
            // Send SizeControl for session 1, then stall without sending Attached.
            let sz = ServerMsg::SizeControl { session: 1, size, controlling: true };
            w.write_all(&encode(&sz).unwrap()).unwrap();
            w.flush().unwrap();
            let _ = rx_done.recv_timeout(Duration::from_secs(2));
        });

        let requests = vec![
            AttachRequest { session: 1, size, sink: Arc::new(RecSink::default()) },
            AttachRequest { session: 2, size, sink: Arc::new(RecSink::default()) },
        ];
        let results = conn.attach_many_within(requests, Duration::from_millis(80));
        assert!(results[0].as_ref().unwrap_err().downcast_ref::<ReplyLost>().is_some());
        assert!(results[1].as_ref().unwrap_err().downcast_ref::<ReplyLost>().is_some());
        assert!(conn.shared.pending.lock().is_empty(), "timed-out pending entries must be removed");
        assert!(conn.shared.early_size.lock().is_empty(), "stale early_size entries must be removed");
        let _ = tx_done.send(());
        drop(conn);
        reader_h.join().unwrap();
        server_h.join().unwrap();
    }

    #[test]
    fn attach_many_when_disconnected_returns_reply_lost() {
        let size = WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 };
        let (conn, reader_h, server_h) = mock_connection(move |_r, w| {
            drop(w);
        });
        reader_h.join().unwrap();
        assert!(!conn.is_connected());

        let results = conn.attach_many_within(
            vec![
                AttachRequest { session: 1, size, sink: Arc::new(RecSink::default()) },
                AttachRequest { session: 2, size, sink: Arc::new(RecSink::default()) },
            ],
            Duration::from_secs(1),
        );
        assert_eq!(results.len(), 2);
        assert!(results[0].as_ref().unwrap_err().downcast_ref::<ReplyLost>().is_some());
        assert!(results[1].as_ref().unwrap_err().downcast_ref::<ReplyLost>().is_some());
        drop(conn);
        server_h.join().unwrap();
    }

    #[test]
    fn attach_many_timeout_during_slow_sink_feed_does_not_leak_pane() {
        struct SlowSink {
            entered: flume::Sender<()>,
            release: flume::Receiver<()>,
        }
        impl PaneSink for SlowSink {
            fn feed(&self, _bytes: &[u8]) {
                let _ = self.entered.send(());
                let _ = self.release.recv_timeout(Duration::from_secs(5));
            }
            fn event(&self, _ev: PaneEvent) {}
        }

        let size = WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 };
        let (entered_tx, entered_rx) = flume::bounded::<()>(1);
        let (release_tx, release_rx) = flume::bounded::<()>(1);
        let (detach_tx, detach_rx) = flume::bounded::<SessionId>(1);
        let (tx_done, rx_done) = flume::bounded::<()>(1);

        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            let req = match read_msg::<_, ClientMsg>(&mut r).unwrap() {
                ClientMsg::Attach { req, session: 1, .. } => req,
                other => panic!("unexpected client msg: {other:?}"),
            };
            let att = ServerMsg::Attached { req, session: 1, snapshot: b"slow-snapshot".to_vec() };
            w.write_all(&encode(&att).unwrap()).unwrap();
            w.flush().unwrap();

            if let Ok(ClientMsg::Detach { session }) = read_msg::<_, ClientMsg>(&mut r) {
                let _ = detach_tx.send(session);
            }
            let _ = rx_done.recv_timeout(Duration::from_secs(5));
            drop(w);
        });

        let sink = Arc::new(SlowSink { entered: entered_tx, release: release_rx });
        let start = Instant::now();
        let results = conn.attach_many_within(vec![AttachRequest { session: 1, size, sink }], Duration::from_millis(120));
        assert!(start.elapsed() < Duration::from_secs(1), "took {:?}", start.elapsed());
        assert!(entered_rx.recv_timeout(Duration::from_secs(1)).is_ok(), "sink.feed should have started before timeout");
        assert!(results[0].as_ref().unwrap_err().downcast_ref::<ReplyLost>().is_some());
        assert_eq!(detach_rx.recv_timeout(Duration::from_secs(1)).unwrap(), 1);

        // Allow `sink.feed` to finish; the cancelled attach must not install a pane.
        let shared = conn.shared.clone();
        let _ = release_tx.send(());
        let _ = tx_done.send(());
        drop(conn);
        reader_h.join().unwrap();
        assert!(shared.panes.lock().is_empty(), "cancelled attach must not leak pane");
        server_h.join().unwrap();
    }

    #[test]
    fn workspace_views_hear_changes_from_others_and_lists() {
        #[derive(Default)]
        struct Heard(Mutex<Vec<(usize, String)>>);
        impl WorkspaceSink for Heard {
            fn workspace(&self, conn: usize, ev: WorkspaceEvent) {
                let what = match ev {
                    WorkspaceEvent::Changed(l) => format!("changed {} r{}", l.json, l.revision),
                    WorkspaceEvent::List { list, .. } => format!("list {}", list.len()),
                    WorkspaceEvent::Rejoined { info, .. } => format!("rejoined {}", info.id),
                };
                self.0.lock().push((conn, what));
            }
        }
        let info = |id| WorkspaceInfo {
            id,
            uid: WorkspaceUid::MAIN,
            name: "Main".into(),
            name_updated_at: 0,
            revision: 1,
            tabs: 1,
            sessions: vec![1],
            views: 2,
            active: 1,
            peers: vec![],
        };
        let layout = |id, json: &str| WorkspaceLayout { id, revision: 2, json: json.into(), sessions: vec![1] };
        let (tx_drop, rx_drop) = flume::bounded::<()>(1);
        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            let mut send = |m: ServerMsg| {
                w.write_all(&encode(&m).unwrap()).unwrap();
                w.flush().unwrap();
            };
            for _ in 0..2 {
                match read_msg::<_, ClientMsg>(&mut r).unwrap() {
                    ClientMsg::JoinWorkspace { req, id, .. } => {
                        let id = id.unwrap_or(7);
                        send(ServerMsg::Joined { req, info: info(id), layout: layout(id, "") });
                    }
                    other => panic!("unexpected {other:?}"),
                }
            }
            // Window 1 saved: window 2 hears it, window 1 doesn't.
            send(ServerMsg::LayoutChanged { by: 1, layout: layout(7, "a") });
            // Another workspace's change: nobody here shows it.
            send(ServerMsg::LayoutChanged { by: 9, layout: layout(8, "b") });
            send(ServerMsg::WorkspacesChanged { seq: 3, list: vec![info(7), info(8)] });
            match read_msg::<_, ClientMsg>(&mut r).unwrap() {
                ClientMsg::LeaveWorkspace { view: 2 } => {}
                other => panic!("unexpected {other:?}"),
            }
            let _ = rx_drop.recv_timeout(Duration::from_secs(5));
            drop(w);
        });
        let (one, two) = (Arc::new(Heard::default()), Arc::new(Heard::default()));
        assert_eq!(conn.join_workspace(1, None, one.clone()).unwrap().0.id, 7);
        assert_eq!(conn.join_workspace(2, Some(7), two.clone()).unwrap().1.revision, 2);
        assert_eq!(conn.shown_workspace(2), Some(7));
        // Both windows have the list (the last event each one gets).
        let has_list = |h: &Heard| h.0.lock().iter().any(|(_, e)| e.starts_with("list"));
        let deadline = Instant::now() + Duration::from_secs(2);
        while !(has_list(&one) && has_list(&two)) && Instant::now() < deadline {
            std::thread::sleep(Duration::from_millis(5));
        }
        let key = conn.key();
        assert_eq!(*one.0.lock(), [(key, "list 2".to_string())]);
        assert_eq!(*two.0.lock(), [(key, "changed a r2".to_string()), (key, "list 2".to_string())]);
        conn.leave_workspace(2);
        assert_eq!(conn.shown_workspace(2), None);
        conn.leave_workspace(2);

        let _ = tx_drop.send(());
        reader_h.join().unwrap();
        drop(conn);
        server_h.join().unwrap();
    }

    #[test]
    fn a_window_that_leaves_while_joining_isnt_registered() {
        struct Quiet;
        impl WorkspaceSink for Quiet {
            fn workspace(&self, _: usize, _: WorkspaceEvent) {}
        }
        let (seen_tx, seen_rx) = flume::unbounded::<String>();
        let (go_tx, go_rx) = flume::bounded::<()>(1);
        let (tx_drop, rx_drop) = flume::bounded::<()>(1);
        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            let req = match read_msg::<_, ClientMsg>(&mut r).unwrap() {
                ClientMsg::JoinWorkspace { req, .. } => req,
                other => panic!("unexpected {other:?}"),
            };
            let _ = seen_tx.send("join".into());
            // The window leaves before the answer comes.
            assert!(matches!(read_msg::<_, ClientMsg>(&mut r).unwrap(), ClientMsg::LeaveWorkspace { view: 4 }));
            let _ = go_rx.recv_timeout(Duration::from_secs(5));
            let info = WorkspaceInfo {
                id: 7,
                uid: WorkspaceUid::MAIN,
                name: "Main".into(),
                name_updated_at: 0,
                revision: 0,
                tabs: 0,
                sessions: vec![],
                views: 1,
                active: 1,
                peers: vec![],
            };
            let layout = WorkspaceLayout { id: 7, revision: 0, json: String::new(), sessions: vec![] };
            w.write_all(&encode(&ServerMsg::Joined { req, info, layout }).unwrap()).unwrap();
            w.flush().unwrap();
            // Nothing more: the leave came after the join already.
            r.get_ref().set_read_timeout(Some(Duration::from_millis(200))).unwrap();
            if read_msg::<_, ClientMsg>(&mut r).is_err() {
                let _ = seen_tx.send("nothing more".into());
            }
            let _ = rx_drop.recv_timeout(Duration::from_secs(5));
            drop(w);
        });
        let conn = Arc::new(conn);
        let joining = {
            let conn = conn.clone();
            std::thread::spawn(move || conn.join_workspace(4, None, Arc::new(Quiet)))
        };
        assert_eq!(seen_rx.recv_timeout(Duration::from_secs(5)).unwrap(), "join");
        conn.leave_workspace(4);
        let _ = go_tx.send(());
        assert_eq!(joining.join().unwrap().unwrap().0.id, 7);
        assert_eq!(conn.shown_workspace(4), None, "not registered: it left");
        assert_eq!(seen_rx.recv_timeout(Duration::from_secs(5)).unwrap(), "nothing more");

        let _ = tx_drop.send(());
        reader_h.join().unwrap();
        drop(conn);
        server_h.join().unwrap();
    }

    #[test]
    fn detach_sink_only_unsubscribes_matching_owner() {
        let size = WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 };
        let (detach_tx, detach_rx) = flume::bounded::<SessionId>(2);
        let (tx_drop, rx_drop) = flume::bounded::<()>(1);

        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            while let Ok(msg) = read_msg::<_, ClientMsg>(&mut r) {
                match msg {
                    ClientMsg::Attach { req, session, .. } => {
                        let reply = ServerMsg::Attached { req, session, snapshot: b"hi".to_vec() };
                        w.write_all(&encode(&reply).unwrap()).unwrap();
                        w.flush().unwrap();
                    }
                    ClientMsg::Detach { session } => {
                        let _ = detach_tx.send(session);
                        break;
                    }
                    _ => {}
                }
            }
            let _ = rx_drop.recv_timeout(Duration::from_secs(5));
            drop(w);
        });

        let sink_a: Arc<dyn PaneSink> = Arc::new(RecSink::default());
        let sink_b: Arc<dyn PaneSink> = Arc::new(RecSink::default());
        conn.attach(5, size, sink_a.clone()).unwrap();
        // Second window attaches to the same session on the pooled connection.
        conn.attach(5, size, sink_b.clone()).unwrap();

        // Detaching the old pane must not remove `sink_b` or send `Detach`.
        assert!(!conn.detach_sink(5, &sink_a));
        assert!(conn.shared.panes.lock().contains_key(&5));
        assert!(detach_rx.try_recv().is_err());

        // Detaching the current owner unsubscribes normally.
        assert!(conn.detach_sink(5, &sink_b));
        assert!(!conn.shared.panes.lock().contains_key(&5));
        assert_eq!(detach_rx.recv_timeout(Duration::from_secs(1)).unwrap(), 5);

        let _ = tx_drop.send(());
        reader_h.join().unwrap();
        drop(conn);
        server_h.join().unwrap();
    }

    #[test]
    fn detach_sink_during_pending_replacement_attach_keeps_replacement_subscribed() {
        let size = WinSize { cols: 80, rows: 24, cell_width: 0, cell_height: 0 };
        let (second_attach_seen_tx, second_attach_seen_rx) = flume::bounded::<()>(1);
        let (allow_second_reply_tx, allow_second_reply_rx) = flume::bounded::<()>(1);
        let (marker_seen_tx, marker_seen_rx) = flume::bounded::<()>(1);
        let (detach_tx, detach_rx) = flume::bounded::<SessionId>(2);
        let (tx_drop, rx_drop) = flume::bounded::<()>(1);

        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            let mut attaches = 0;
            let mut marker_seen = false;
            while let Ok(msg) = read_msg::<_, ClientMsg>(&mut r) {
                match msg {
                    ClientMsg::Attach { req, session, .. } => {
                        attaches += 1;
                        if attaches == 2 {
                            let _ = second_attach_seen_tx.send(());
                            let _ = allow_second_reply_rx.recv_timeout(Duration::from_secs(5));
                        }
                        let reply = ServerMsg::Attached { req, session, snapshot: b"hi".to_vec() };
                        w.write_all(&encode(&reply).unwrap()).unwrap();
                        w.flush().unwrap();
                    }
                    ClientMsg::Input { session: 5, ref data } if data == b"marker" => {
                        marker_seen = true;
                        let _ = marker_seen_tx.send(());
                    }
                    ClientMsg::Detach { session } => {
                        assert!(marker_seen, "premature Detach frame arrived before post-attach marker");
                        let _ = detach_tx.send(session);
                        break;
                    }
                    _ => {}
                }
            }
            let _ = rx_drop.recv_timeout(Duration::from_secs(5));
            drop(w);
        });

        let conn = Arc::new(conn);
        let sink_a: Arc<dyn PaneSink> = Arc::new(RecSink::default());
        let sink_b: Arc<dyn PaneSink> = Arc::new(RecSink::default());
        conn.attach(5, size, sink_a.clone()).unwrap();

        let conn_b = conn.clone();
        let sink_b_thread = sink_b.clone();
        let attach_b = std::thread::spawn(move || conn_b.attach(5, size, sink_b_thread));

        second_attach_seen_rx.recv_timeout(Duration::from_secs(2)).unwrap();
        // `sink_a` detaches while `sink_b`'s replacement `Attach` is in flight:
        // `sink_a` is removed locally, but `Detach` is suppressed so it cannot
        // unsubscribe `sink_b` after its `Attach`.
        assert!(conn.detach_sink(5, &sink_a));
        assert!(detach_rx.try_recv().is_err());

        let _ = allow_second_reply_tx.send(());
        attach_b.join().unwrap().unwrap();
        assert!(Arc::ptr_eq(&conn.shared.panes.lock().get(&5).unwrap().sink, &sink_b));

        // Send an ordered marker on the same writer stream and wait for the
        // server to observe it before detaching `sink_b`, proving no premature
        // `Detach` was queued ahead of the marker.
        conn.input(5, b"marker");
        marker_seen_rx.recv_timeout(Duration::from_secs(1)).unwrap();
        assert!(detach_rx.try_recv().is_err());

        // Detaching `sink_b` now sends `Detach`.
        assert!(conn.detach_sink(5, &sink_b));
        assert_eq!(detach_rx.recv_timeout(Duration::from_secs(1)).unwrap(), 5);

        let _ = tx_drop.send(());
        reader_h.join().unwrap();
        drop(conn);
        server_h.join().unwrap();
    }

    #[test]
    fn restore_workspace_if_unchanged_respects_newer_join_and_leave() {
        struct Quiet;
        impl WorkspaceSink for Quiet {
            fn workspace(&self, _: usize, _: WorkspaceEvent) {}
        }

        let (seen_tx, seen_rx) = flume::unbounded::<String>();
        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            while let Ok(msg) = read_msg::<_, ClientMsg>(&mut r) {
                match msg {
                    ClientMsg::JoinWorkspace { req, id, .. } => {
                        let ws = id.unwrap_or(1);
                        let _ = seen_tx.send(format!("join:{ws}"));
                        let info = WorkspaceInfo {
                            id: ws,
                            uid: WorkspaceUid(ws as u128),
                            name: format!("W{ws}"),
                            name_updated_at: 0,
                            revision: 0,
                            tabs: 0,
                            sessions: vec![],
                            views: 1,
                            active: 1,
                            peers: vec![],
                        };
                        let layout = WorkspaceLayout { id: ws, revision: 0, json: String::new(), sessions: vec![] };
                        w.write_all(&encode(&ServerMsg::Joined { req, info, layout }).unwrap()).unwrap();
                        w.flush().unwrap();
                    }
                    ClientMsg::CreateWorkspace { req, .. } => {
                        let _ = seen_tx.send("create".into());
                        let info = WorkspaceInfo {
                            id: 9,
                            uid: WorkspaceUid(9),
                            name: "New".into(),
                            name_updated_at: 0,
                            revision: 0,
                            tabs: 0,
                            sessions: vec![],
                            views: 1,
                            active: 1,
                            peers: vec![],
                        };
                        let layout = WorkspaceLayout { id: 9, revision: 0, json: String::new(), sessions: vec![] };
                        w.write_all(&encode(&ServerMsg::Joined { req, info, layout }).unwrap()).unwrap();
                        w.flush().unwrap();
                    }
                    ClientMsg::LeaveWorkspace { view } => {
                        let _ = seen_tx.send(format!("leave:{view}"));
                    }
                    _ => {}
                }
            }
            drop(w);
        });

        let sink: Arc<dyn WorkspaceSink> = Arc::new(Quiet);
        conn.join_workspace(4, Some(1), sink.clone()).unwrap();
        assert_eq!(seen_rx.recv_timeout(Duration::from_secs(2)).unwrap(), "join:1");
        let gen1 = conn.view_gen(4);

        // Create succeeds and bumps generation to gen2.
        let (gen2, created) = conn.create_workspace_if_unchanged(4, gen1, None, None, 0, sink.clone());
        assert_eq!(created.unwrap().unwrap().0.id, 9);
        assert_eq!(seen_rx.recv_timeout(Duration::from_secs(2)).unwrap(), "create");
        assert!(gen2 > gen1);

        // Stale create with old `gen1` is skipped without hitting the wire.
        let (_, skipped) = conn.create_workspace_if_unchanged(4, gen1, None, None, 0, sink.clone());
        assert!(skipped.unwrap().is_none());
        assert!(seen_rx.try_recv().is_err());

        // Restore with matching `gen2` re-joins workspace 1.
        let restored = conn.restore_workspace_if_unchanged(4, gen2, Some(1), sink.clone()).unwrap();
        assert_eq!(restored.unwrap().0.id, 1);
        assert_eq!(seen_rx.recv_timeout(Duration::from_secs(2)).unwrap(), "join:1");
        assert_eq!(conn.shown_workspace(4), Some(1));

        // A newer join to workspace 2 supersedes `gen2`; restoring with `gen2`
        // (for either Some(1) or None) must be a no-op.
        conn.join_workspace(4, Some(2), sink.clone()).unwrap();
        assert_eq!(seen_rx.recv_timeout(Duration::from_secs(2)).unwrap(), "join:2");
        assert!(conn.restore_workspace_if_unchanged(4, gen2, Some(1), sink.clone()).unwrap().is_none());
        assert!(conn.restore_workspace_if_unchanged(4, gen2, None, sink.clone()).unwrap().is_none());
        assert_eq!(conn.shown_workspace(4), Some(2));
        assert!(seen_rx.try_recv().is_err());

        drop(conn);
        server_h.join().unwrap();
        reader_h.join().unwrap();
    }

    #[test]
    fn ping_probe_measures_rtt_and_tracks_partial_frame_liveness() {
        let rx_bytes = Arc::new(AtomicU64::new(0));
        let tx_bytes = Arc::new(AtomicU64::new(0));
        let (rx_c, tx_c) = (rx_bytes.clone(), tx_bytes.clone());

        let (conn, reader_h, server_h) = mock_connection(move |mut r, mut w| {
            while let Ok(msg) = read_msg::<_, ClientMsg>(&mut r) {
                match msg {
                    ClientMsg::Ping { nonce } => {
                        w.write_all(&encode(&ServerMsg::Pong { nonce }).unwrap()).unwrap();
                        w.flush().unwrap();
                    }
                    ClientMsg::ListSessions { req } => {
                        // Stream a large reply in slow chunks so we can verify
                        // `last_rx_us` updates before the full frame finishes (M2).
                        let big = ServerMsg::Sessions {
                            req,
                            list: (0..200)
                                .map(|id| SessionInfo {
                                    id,
                                    pid: Some(1),
                                    title: "x".repeat(256),
                                    cwd: None,
                                    cols: 80,
                                    rows: 24,
                                    attached: 0,
                                    created_unix: 0,
                                    process: None,
                                })
                                .collect(),
                        };
                        let frame = encode(&big).unwrap();
                        for part in frame.chunks(4096) {
                            w.write_all(part).unwrap();
                            w.flush().unwrap();
                            std::thread::sleep(Duration::from_millis(5));
                        }
                    }
                    _ => {}
                }
            }
        });

        conn.set_byte_counter(Some(Arc::new(move |rx, tx| {
            rx_c.fetch_add(rx as u64, Ordering::Relaxed);
            tx_c.fetch_add(tx as u64, Ordering::Relaxed);
        })));

        let rtt = conn.ping(Duration::from_secs(2)).unwrap();
        assert!(rtt < Duration::from_secs(1));
        assert!(conn.recently_received(Duration::from_secs(1)));

        // Set last_rx_us back into the past and ensure partial frame reads refresh it.
        conn.shared.last_rx_us.store(0, Ordering::Relaxed);
        let sessions = conn.list_sessions().unwrap();
        assert_eq!(sessions.len(), 200);
        assert!(conn.shared.last_rx_us.load(Ordering::Relaxed) > 0, "bytes read must refresh last_rx_us");
        assert!(rx_bytes.load(Ordering::Relaxed) > 50_000, "rx bytes should be counted");
        assert!(tx_bytes.load(Ordering::Relaxed) > 0, "tx bytes should be counted");

        drop(conn);
        server_h.join().unwrap();
        reader_h.join().unwrap();
    }

    #[test]
    fn input_state_gates_repeats_under_congestion_and_replays_typed_text_after_blackout() {
        let mut st = InputState::default();
        let next_seq = AtomicU64::new(0);
        let t0 = Instant::now();
        let srtt = Duration::from_millis(400);

        // Press is never gated.
        assert_eq!(st.admit(&next_seq, b"a", InputFlags::NONE, None, true, srtt, t0), AdmitResult::Send(1));

        // Repeats at 33 ms cadence on 400 ms RTT (+ 50 ms ack delay): cap = ceil(450/33)+2 = 16.
        let mut t = t0;
        let mut admitted = 0;
        for _ in 0..30 {
            t += Duration::from_millis(33);
            if matches!(st.admit(&next_seq, b"j", InputFlags::REPEAT, None, true, srtt, t), AdmitResult::Send(_)) {
                admitted += 1;
            }
        }
        assert!(admitted <= 17, "repeats must be bounded by RTT cap, got {admitted}");

        // Overdue stall (> 2 * (srtt + 50 ms) = 900 ms): repeats freeze immediately,
        // but Press, Release, and URGENT are never dropped.
        let stalled = t0 + Duration::from_millis(950);
        assert_eq!(st.admit(&next_seq, b"j", InputFlags::REPEAT, None, true, srtt, stalled), AdmitResult::Shed);
        assert!(matches!(st.admit(&next_seq, b"b", InputFlags::NONE, None, true, srtt, stalled), AdmitResult::Send(_)));
        assert!(matches!(st.admit(&next_seq, b"\x1b[106;1:3u", InputFlags::RELEASE, Some(106), true, srtt, stalled), AdmitResult::Send(_)));

        // Urgent Ctrl+C sheds queued REPEATs while preserving intentional typed text ("a", "b").
        let AdmitResult::Send(u_seq) = st.admit(&next_seq, b"\x03", InputFlags::URGENT, None, true, srtt, stalled) else {
            panic!("URGENT must be admitted");
        };
        assert!(!st.unacked.iter().any(|e| e.flags.contains(InputFlags::REPEAT)), "URGENT must drop queued repeats");
        assert!(st.unacked.iter().any(|e| e.data == b"a"), "URGENT must preserve typed text");
        assert!(st.unacked.iter().any(|e| e.data == b"b"), "URGENT must preserve typed text");

        // Ack up to u_seq clears everything.
        st.on_ack(u_seq);
        assert!(st.unacked.is_empty());

        // Blackout (online=false): repeats are dropped, typed text buffers
        // and replays in exact order on reconnect.
        assert_eq!(st.admit(&next_seq, b"j", InputFlags::REPEAT, None, false, srtt, stalled), AdmitResult::Shed);
        let AdmitResult::Buffer(b1) = st.admit(&next_seq, b"l", InputFlags::NONE, None, false, srtt, stalled) else { panic!() };
        let AdmitResult::Buffer(b2) = st.admit(&next_seq, b"s", InputFlags::NONE, None, false, srtt, stalled) else { panic!() };
        let AdmitResult::Buffer(b3) = st.admit(&next_seq, b"\r", InputFlags::NONE, None, false, srtt, stalled) else { panic!() };
        // H6: 64 KiB cap refuses new input offline instead of dropping earlier text.
        let huge = vec![b'x'; MAX_BUFFERED_INPUT_BYTES];
        assert_eq!(st.admit(&next_seq, &huge, InputFlags::NONE, None, false, srtt, stalled), AdmitResult::BufferFull);
        let replay = st.take_replay(stalled + Duration::from_secs(3));
        assert_eq!(replay.iter().map(|r| r.seq).collect::<Vec<_>>(), vec![b1, b2, b3]);
        assert_eq!(replay.iter().map(|r| r.data.as_slice()).collect::<Vec<_>>(), vec![b"l".as_slice(), b"s", b"\r"]);
    }
}
