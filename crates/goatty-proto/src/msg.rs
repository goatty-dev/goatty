//! Message types. Any change here is a wire change: bump [`PROTOCOL_VERSION`].
//!
//! # Compatibility
//!
//! Peers support a *range* of protocol versions, [`MIN_PROTOCOL_VERSION`]
//! ..= [`PROTOCOL_VERSION`], and agree on one in the handshake:
//!
//! 1. The client sends `Hello { version: its newest }`.
//! 2. The daemon answers `Hello { version: v }` with
//!    `v = min(client, daemon newest)` ([`negotiate`]). If `v` is older than
//!    the daemon supports, it answers with its own newest version instead and
//!    closes the connection, so the client can tell "daemon too new" from
//!    "daemon too old".
//! 3. Both sides then use `v`: neither sends a message newer than `v`.
//!
//! That only works if the wire format grows **append-only**: new messages
//! are new variants at the *end* of [`ClientMsg`]/[`ServerMsg`] (postcard
//! encodes variants by index), existing variants never change their fields,
//! and each addition bumps [`PROTOCOL_VERSION`] and notes `vN:` in its doc.
//! A change that can't be made that way raises [`MIN_PROTOCOL_VERSION`].
//!
//! Daemons up to v5 required an exact match and answer any other version
//! with `Error { message: "protocol mismatch: daemon vN, client vM" }`. The
//! client recognizes that and reconnects announcing `vN` when it supports it.

use serde::{Deserialize, Serialize};

/// The newest protocol version this build speaks.
pub const PROTOCOL_VERSION: u32 = 22;

/// The oldest protocol version this build still speaks. v20 makes workspaces
/// multi-host (`WorkspaceUid`, LWW rename timestamps, wall-clock activity,
/// and cross-host `peers` metadata on `WorkspaceInfo`). Keeping v20 here lets
/// v21 clients still connect to v20 Tailscale/LAN hosts and upgrade them in
/// place via `InstallDaemon`.
pub const MIN_PROTOCOL_VERSION: u32 = 20;

/// The oldest daemon a client may still ask to restart or stop
/// (`goatty_client::local`): `Hello`, `ListSessions`, `Restart`, `Shutdown`
/// and their replies keep their variant index and fields in every version
/// since, so a new client can still replace an older daemon without ending
/// its sessions.
pub const ADMIN_MIN_PROTOCOL_VERSION: u32 = RESTART_SINCE;

/// v6: `ClientMsg::Run` (a session running a given command).
pub const RUN_SINCE: u32 = 6;

/// v7: `ServerMsg::Process` and `SessionInfo::process`.
pub const PROCESS_SINCE: u32 = 7;

/// v9: `Shell` (setup and diagnostics of the managed shell).
pub const SHELL_SINCE: u32 = 9;

/// v10: `Restart` (the daemon re-executes itself and keeps its sessions).
/// Daemons from v10 on also keep their sessions across a crash or
/// `systemctl --user restart` under the systemd service.
pub const RESTART_SINCE: u32 = 10;

/// v11: line numbers (`ServerMsg::TopLine`), scrollback on demand
/// (`FetchHistory` / `History`) and zstd-compressed snapshots
/// (`Compress` / `ServerMsg::Zstd`).
pub const HISTORY_SINCE: u32 = 11;

/// v12: `Net` (the host's availability on the user's tailnet).
pub const NET_SINCE: u32 = 12;

/// v13: remote working directory updates (`ServerMsg::Cwd`), path resolution
/// and stat (`StatPath` / `PathStat`), and reading remote files
/// (`ReadFile` / `FileData`).
pub const REMOTE_FILES_SINCE: u32 = 13;

/// v14: one controlling client per session sets its size (`TakeSize` /
/// `ServerMsg::SizeControl`). Other v14 clients watch at the session's size;
/// clients older than v14 take control with every `Attach` and `Resize`.
pub const SIZE_CONTROL_SINCE: u32 = 14;

/// v15: adaptive flow-control window on remote links (`ClientMsg::Rtt` /
/// `ServerMsg::FlowWindow`, #9).
pub const FLOW_CONTROL_SINCE: u32 = 15;

/// v17: workspaces (#215): a daemon's tabs and splits, shared by every
/// client window that shows them (`ListWorkspaces`, `JoinWorkspace`,
/// `SaveWorkspace` with revisions, `ServerMsg::LayoutChanged`, …). They
/// replaced v8's and v16's exclusive window layouts.
pub const WORKSPACES_SINCE: u32 = 17;

/// v18: the shared shell config (#313): `Shared` exchanges a host's copy
/// of the signed shared document, its trust roots and membership
/// (`goatty_shell::shared::api` JSON). Older daemons keep the push sync
/// (#159).
pub const SHARED_SINCE: u32 = 18;

/// v19: updating goattyd through the connection itself (`Platform`,
/// `InstallDaemon`), for hosts reached without SSH (the tailnet). The
/// client uploads its build and then sends `Restart`.
pub const INSTALL_SINCE: u32 = 19;

/// v20: multi-host workspaces: stable cross-host [`WorkspaceUid`],
/// LWW rename timestamps, comparable wall-clock activity timestamps, and
/// [`WorkspacePeer`] hints (`SetWorkspacePeers`).
pub const MULTI_HOST_WORKSPACES_SINCE: u32 = 20;

/// v21: low-network and cellular resilience: per-session stream modes
/// (`StreamMode::StateSync`, `StreamMode::StatusOnly`), connection-level
/// streaming zstd (`SetStreamPolicy` / `ServerMsg::StreamPolicy`),
/// sequenced input with echo-aligned acks and sticky-key release (`InputV2`,
/// `InputAck`), stateless `(epoch, gen)` resume (`AttachResume` / `Resumed`),
/// hedged reconnect eviction (`ConnectionToken` / `EvictConnection`),
/// out-of-band terminal events (`TermEvent`), and push session lists
/// (`WatchSessions` / `SessionsChanged`).
pub const LOW_NET_SINCE: u32 = 21;

/// v22: the host's icon and color (`ClientMsg::WatchLook` /
/// `ServerMsg::HostLook`).
pub const HOST_LOOK_SINCE: u32 = 22;

/// The size of each `InstallDaemon` part a client sends: small enough that
/// the upload doesn't hold up a session's input on the same link.
pub const INSTALL_CHUNK: usize = 1 << 20;

/// Maximum single-frame remote file transfer size (`MAX_FRAME` minus headroom
/// for postcard headers and path metadata).
pub const HARD_MAX_FILE_BYTES: u64 = (crate::MAX_FRAME - 65_536) as u64;

/// The version to use with a peer whose newest version is `peer`, or
/// `None` when the ranges don't overlap.
pub fn negotiate(peer: u32) -> Option<u32> {
    let v = peer.min(PROTOCOL_VERSION);
    (v >= MIN_PROTOCOL_VERSION).then_some(v)
}

pub type SessionId = u64;
/// Client-chosen correlation id for request/response pairs.
pub type ReqId = u32;
/// v17: a workspace's id (random, chosen by the daemon).
pub type WorkspaceId = u64;
/// v20: stable cross-host identity for a multi-host workspace.
///
/// A fresh daemon's default "Main" workspace uses [`WorkspaceUid::MAIN`], so
/// connecting to a new host naturally joins its default workspace into Main
/// (when the window is on Main). Every user-created workspace gets a fresh
/// random 128-bit id, so two hosts' "Workspace 2" never collide and offline
/// renames converge cleanly instead of splitting.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default)]
pub struct WorkspaceUid(pub u128);

impl WorkspaceUid {
    /// Canonical UID for a fresh daemon's untouched default "Main" workspace.
    pub const MAIN: Self = Self(1);

    /// Whether this is the canonical default Main workspace UID.
    pub const fn is_main(self) -> bool {
        self.0 == Self::MAIN.0
    }

    /// Whether this UID is unset (`0`, e.g. deserialized from a pre-v20 state).
    pub const fn is_unset(self) -> bool {
        self.0 == 0
    }

    /// Generate a fresh random non-reserved UID (never `0` or [`Self::MAIN`]).
    pub fn random() -> Self {
        use std::collections::hash_map::RandomState;
        use std::hash::{BuildHasher, Hasher};
        use std::sync::atomic::{AtomicU64, Ordering};

        static SEQ: AtomicU64 = AtomicU64::new(1);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
        let pid = std::process::id();
        loop {
            let mut h1 = RandomState::new().build_hasher();
            h1.write_u128(nanos);
            h1.write_u32(pid);
            h1.write_u64(seq);
            let hi = h1.finish();

            let mut h2 = RandomState::new().build_hasher();
            h2.write_u64(seq.wrapping_mul(0x9e37_79b9_7f4a_7c15));
            h2.write_u128(nanos.rotate_left(17));
            h2.write_u32(pid);
            let lo = h2.finish();

            let v = (u128::from(hi) << 64) | u128::from(lo);
            if v > Self::MAIN.0 {
                return Self(v);
            }
        }
    }

    /// Short human-readable identifier for logs and CLI output.
    pub fn short(self) -> String {
        if self.is_main() {
            "main".into()
        } else if self.is_unset() {
            "unset".into()
        } else {
            format!("{:08x}", (self.0 >> 96) as u32)
        }
    }
}

impl std::fmt::Display for WorkspaceUid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        if self.is_main() {
            f.write_str("main")
        } else if self.is_unset() {
            f.write_str("")
        } else {
            write!(f, "{:032x}", self.0)
        }
    }
}

impl std::fmt::Debug for WorkspaceUid {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "WorkspaceUid({})", self.short())
    }
}

impl std::str::FromStr for WorkspaceUid {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        let s = s.trim();
        if s.is_empty() {
            return Ok(Self(0));
        }
        if s.eq_ignore_ascii_case("main") {
            return Ok(Self::MAIN);
        }
        u128::from_str_radix(s, 16).map(Self).map_err(|e| format!("invalid workspace uid {s:?}: {e}"))
    }
}

impl Serialize for WorkspaceUid {
    fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        if serializer.is_human_readable() { serializer.serialize_str(&self.to_string()) } else { serializer.serialize_u128(self.0) }
    }
}

impl<'de> Deserialize<'de> for WorkspaceUid {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        if deserializer.is_human_readable() {
            let s = String::deserialize(deserializer)?;
            s.parse().map_err(serde::de::Error::custom)
        } else {
            u128::deserialize(deserializer).map(Self)
        }
    }
}

/// v20: another host that participates in the same multi-host workspace.
///
/// Stored on each participating daemon so another goatty instance connecting
/// to one host discovers the workspace's other hosts.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspacePeer {
    /// Stable host identity (the daemon's shared-config / tailnet device key
    /// hex when known, else empty).
    #[serde(default)]
    pub host_id: String,
    /// Human label as the client knew this host ("prod", "devbox", "laptop").
    pub label: String,
    /// Tailnet MagicDNS name without trailing dot, when reachable on Tailscale.
    #[serde(default)]
    pub tailnet_dns: Option<String>,
    /// SSH host alias hint (never auto-connected blindly; shown as click-to-connect).
    #[serde(default)]
    pub ssh_host: Option<String>,
    /// Last known tab count on this peer (best-effort UI hint).
    #[serde(default)]
    pub tabs: u32,
}

impl WorkspacePeer {
    /// Whether `self` and `other` identify the same host.
    pub fn same_host(&self, other: &Self) -> bool {
        if !self.host_id.is_empty() && !other.host_id.is_empty() {
            return self.host_id == other.host_id;
        }
        if let (Some(a), Some(b)) = (&self.tailnet_dns, &other.tailnet_dns) {
            return a == b;
        }
        if let (Some(a), Some(b)) = (&self.ssh_host, &other.ssh_host) {
            return a == b;
        }
        self.label == other.label && self.tailnet_dns == other.tailnet_dns && self.ssh_host == other.ssh_host
    }
}
/// v17: a client window, as a connection's workspace requests name it: the
/// windows of one client process share one connection per host, and each
/// shows its own workspace there.
pub type ViewId = u64;

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct WinSize {
    pub cols: u16,
    pub rows: u16,
    pub cell_width: u16,
    pub cell_height: u16,
}

impl WinSize {
    /// The most columns a session may have.
    pub const MAX_COLS: u16 = 4096;
    /// The most rows a session may have.
    pub const MAX_ROWS: u16 = 2048;
    /// The most cells a session may have (a grid is allocated per size).
    pub const MAX_CELLS: u32 = 1 << 21;

    /// Within the limits above. A peer refuses (never clamps) a size outside
    /// them: a snapshot made for one grid size can't be fed into another.
    pub fn is_sane(&self) -> bool {
        self.cols <= Self::MAX_COLS && self.rows <= Self::MAX_ROWS && u32::from(self.cols) * u32::from(self.rows) <= Self::MAX_CELLS
    }
}

/// Per-subscription stream parameters, chosen by the client per connection
/// type.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub struct StreamOpts {
    /// Max unacknowledged stream bytes before the daemon switches this
    /// subscriber to skip-and-resync. For remote links this is the starting
    /// window; the daemon adapts it from delivery rate and RTT (#9).
    pub window: u32,
    /// Max scrollback lines replayed in the attach snapshot.
    pub history: u32,
}

impl StreamOpts {
    /// Minimum flow-control window (64 KiB).
    pub const MIN_WINDOW: u32 = 64 << 10;
    /// Maximum adaptive flow-control window (8 MiB, matching `LOCAL`).
    pub const MAX_WINDOW: u32 = 8 << 20;
    /// Unix socket: effectively lossless and full history.
    pub const LOCAL: Self = Self { window: Self::MAX_WINDOW, history: 5_000 };
    /// SSH/network: bounded initial in-flight data; adapted across
    /// `MIN_WINDOW..=MAX_WINDOW` from measured delivery rate and RTT (#9).
    pub const REMOTE: Self = Self { window: 256 << 10, history: 2_000 };
}

/// Compatibility rule: `Hello` stays variant 0 with `version` as its first
/// field in both enums forever, so peers of any version can detect a
/// mismatch and report it instead of misparsing. Everything else is
/// append-only (see the module docs).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ClientMsg {
    Hello {
        version: u32,
        client: String,
    },
    ListSessions {
        req: ReqId,
    },
    /// Spawn a new shell session and subscribe this connection to it.
    /// `cwd` is a path *on the daemon's host*.
    Create {
        req: ReqId,
        size: WinSize,
        cwd: Option<String>,
        opts: StreamOpts,
    },
    /// Subscribe this connection to an existing session.
    Attach {
        req: ReqId,
        session: SessionId,
        size: WinSize,
        opts: StreamOpts,
    },
    Detach {
        session: SessionId,
    },
    Input {
        session: SessionId,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    Resize {
        session: SessionId,
        size: WinSize,
    },
    /// Cumulative stream bytes (snapshot + output) consumed for `session`
    /// since this connection subscribed.
    Ack {
        session: SessionId,
        consumed: u64,
    },
    Kill {
        req: ReqId,
        session: SessionId,
    },
    /// Write input to a session without subscribing (scripting/tests).
    SendInput {
        req: ReqId,
        session: SessionId,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    Ping {
        nonce: u64,
    },
    /// Stop the daemon (kills all sessions).
    Shutdown {
        req: ReqId,
    },
    /// The host's settings document (`host.json`). Reply: `HostSettings`.
    GetHostSettings {
        req: ReqId,
    },
    /// Replace the host settings with `json` (a settings document). The
    /// daemon validates it and builds the shell configuration first; with
    /// `apply` it then saves the file and activates the new generation,
    /// without it only reports issues and the diff. Reply: `HostSettingsApplied`.
    SetHostSettings {
        req: ReqId,
        json: String,
        apply: bool,
    },
    /// Reply: `Generations`.
    ListGenerations {
        req: ReqId,
    },
    /// Activate generation `generation` (default: the previous one) and
    /// restore its settings. Reply: `HostSettings`.
    Rollback {
        req: ReqId,
        generation: Option<u32>,
    },
    /// The client's colors for this session, so the daemon answers color
    /// queries (OSC 4/10/11) with what the user actually sees: 16 ANSI
    /// colors, then fg, bg, cursor, selection fg, selection bg (`0xRRGGBB`).
    SetPalette {
        session: SessionId,
        colors: Vec<u32>,
    },
    /// Ask the running managed shells to restart with the active
    /// generation (each at its next idle prompt). Reply: `ShellsReloaded`.
    ReloadShells {
        req: ReqId,
    },
    /// v5: a plugin operation (`goatty_plugin::api::Request` as JSON:
    /// catalog, plan, install, uninstall). Answered off the connection's
    /// reader thread, since installs download. Reply: `Plugin`.
    Plugin {
        req: ReqId,
        request: String,
    },
    /// v6: like `Create`, but the session runs `argv` (looked up in the
    /// daemon's `PATH`) instead of the user's shell, e.g. `ssh host` for a
    /// plain SSH session. The session ends when the program exits.
    Run {
        req: ReqId,
        size: WinSize,
        cwd: Option<String>,
        argv: Vec<String>,
        opts: StreamOpts,
    },
    /// v8–v16 `SaveLayout`, retired in v17 (workspaces). Kept so the
    /// variants after it keep their index.
    #[doc(hidden)]
    RetiredSaveLayout,
    /// v8–v16 `ClaimLayout`, retired in v17.
    #[doc(hidden)]
    RetiredClaimLayout,
    /// v9: a shell setup or diagnostics operation (`goatty_shell::setup::Request`
    /// as JSON: status, install the built-in tools, offered, dismiss).
    /// Answered off the connection's reader thread, since the status starts a
    /// shell and installs download. Reply: `Shell`.
    Shell {
        req: ReqId,
        request: String,
    },
    /// v10: replace the daemon with `exe` (default: the goattyd it was
    /// started as, which after an update is the new build) without ending
    /// any session: the PTYs, the screens and the saved layouts carry over.
    /// The reply `Ok` comes before the switch; every connection closes with
    /// it and clients reconnect to the same socket. `Error` when it can't
    /// (e.g. `exe` isn't a goattyd).
    Restart {
        req: ReqId,
        exe: Option<String>,
    },
    /// v11: up to `count` rows of the session's primary screen just before
    /// host line `before` (see `ServerMsg::TopLine`), to fill the client's
    /// scrollback. Answered with `History` even when the daemon has none
    /// of them any more.
    FetchHistory {
        req: ReqId,
        session: SessionId,
        before: u64,
        count: u32,
    },
    /// v11: from now on, send snapshots and history on this connection
    /// zstd-compressed (`ServerMsg::Zstd`) when that makes them smaller.
    /// Live output is never compressed. Remote clients ask for it; on the
    /// local socket it would only cost time. No reply.
    Compress {
        zstd: bool,
    },
    /// v12: a tailnet operation (`goatty_net::api::Request` as JSON:
    /// status, make this host available or not, the pairing window, paired
    /// devices). Answered off the reader thread, since it runs `tailscale`.
    /// Reply: `Net`.
    Net {
        req: ReqId,
        request: String,
    },
    /// v13: resolve and stat the first existing path among `candidates` on
    /// the daemon's host (`cwd` pins relative resolution to the caller's
    /// working directory; when `None`, falls back to `session`'s current cwd;
    /// `~/` resolves against `$HOME`). Reply: `PathStat`.
    StatPath {
        req: ReqId,
        session: Option<SessionId>,
        cwd: Option<String>,
        candidates: Vec<String>,
    },
    /// v13: read up to `max_bytes` from regular file `path` on the daemon's
    /// host. Reply: `FileData` (or `Error` if missing, non-regular, or over
    /// the limit).
    ReadFile {
        req: ReqId,
        path: String,
        max_bytes: u64,
    },
    /// v14: make this connection the controlling client of `session` (it
    /// must be subscribed). The session takes the size this connection last
    /// asked for (`Attach`/`Resize`), and every v14 subscriber hears
    /// `SizeControl`.
    TakeSize {
        session: SessionId,
    },
    /// v15: latest round-trip time measured by the client from `Ping`/`Pong`,
    /// in microseconds. The daemon combines this with delivery rate from
    /// `Ack`s to size the adaptive flow-control window on remote links (#9).
    /// No reply.
    Rtt {
        rtt_us: u64,
    },
    /// v16 `ListLayouts`, retired in v17.
    #[doc(hidden)]
    RetiredListLayouts,
    /// v16 `ClaimLayoutId`, retired in v17.
    #[doc(hidden)]
    RetiredClaimLayoutId,
    /// v16 `ReleaseLayout`, retired in v17.
    #[doc(hidden)]
    RetiredReleaseLayout,
    /// v17: every workspace on the daemon, in the order they were made
    /// (dropping the ones whose sessions all ended and that no window shows,
    /// unless it's the only one). Reply: `Workspaces`.
    ListWorkspaces {
        req: ReqId,
    },
    /// v17: window `view` shows workspace `id` from now on: the one it
    /// showed before on this connection is left, and it hears
    /// `LayoutChanged` for this one. `None`, or a workspace that's gone: the
    /// most recently active one (a fresh daemon makes "Main"). Joining
    /// makes it the most recently active. Reply: `Joined`.
    JoinWorkspace {
        req: ReqId,
        view: ViewId,
        id: Option<WorkspaceId>,
    },
    /// v17: window `view` doesn't show a workspace on this connection any
    /// more (it closed, or detached from the host). No reply.
    LeaveWorkspace {
        view: ViewId,
    },
    /// v20: create (or join if `uid` already exists on this daemon) a workspace,
    /// joined by `view` (as `JoinWorkspace`).
    /// `uid`: `None` generates a fresh random UID. `name`: else "Workspace N".
    /// `name_updated_at`: unix ms when `name` was last set (used for LWW when
    /// joining an existing workspace with `uid`). Reply: `Joined`.
    CreateWorkspace {
        req: ReqId,
        view: ViewId,
        uid: Option<WorkspaceUid>,
        name: Option<String>,
        name_updated_at: u64,
    },
    /// v17: replace workspace `id`'s layout with `json` (the client's own
    /// format, opaque to the daemon), edited from revision `base`.
    /// `sessions`: every session it shows, `tabs`: how many tabs (for
    /// lists). Accepted only when `base` is still the newest revision, else
    /// the reply carries the newest layout to rebase on. No `sessions`: the
    /// workspace ends (unless it's the daemon's only one). Every other window
    /// showing it hears `LayoutChanged`. Reply: `WorkspaceSaved`.
    SaveWorkspace {
        req: ReqId,
        view: ViewId,
        id: WorkspaceId,
        base: u64,
        tabs: u32,
        sessions: Vec<SessionId>,
        json: String,
    },
    /// v20: rename workspace `id`. `updated_at` (unix ms) provides LWW ordering
    /// across hosts (`0` always applies, using the daemon's clock).
    /// Reply: `Ok`, or `Error` for an unknown workspace or a bad name.
    RenameWorkspace {
        req: ReqId,
        id: WorkspaceId,
        name: String,
        updated_at: u64,
    },
    /// v17: forget workspace `id` (its sessions keep running, detached; the
    /// client moves or ends them first). Reply: `Ok`, or `Error` for the
    /// daemon's only workspace or an unknown one.
    CloseWorkspace {
        req: ReqId,
        id: WorkspaceId,
    },
    /// v17: workspace `id`'s layout without joining it (moving its tabs
    /// elsewhere). Reply: `WorkspaceLayout`.
    GetWorkspace {
        req: ReqId,
        id: WorkspaceId,
    },
    /// v18: an operation on the host's copy of the shared shell config
    /// (`goatty_shell::shared::api::Request` as JSON: status, pull what the
    /// client lacks, push signed entries, trust the client's device).
    /// Answered off the reader thread, since applying a change builds a
    /// generation and may install plugins. Reply: `Shared`.
    Shared {
        req: ReqId,
        request: String,
    },
    /// v19: which goattyd build runs on this host. Reply: `Platform`.
    Platform {
        req: ReqId,
    },
    /// v19: part of a goattyd `name` (`goattyd-<version>-p<protocol>`, the
    /// build `goattyd --version` must report as `version`) for this host,
    /// `total` bytes in all, sent in order from `offset` 0. Every part but
    /// the last is answered `Ok`. After the last the daemon checks the
    /// size and that it runs, installs it where an SSH install puts it
    /// (`goatty_client::remote::BIN_DIR`), and answers `Installed`. It then
    /// still runs the old build: the client sends `Restart` with that path.
    /// A part out of order, or a new upload, drops the one under way.
    /// `Error` on Windows, where goattyd doesn't restart in place.
    InstallDaemon {
        req: ReqId,
        name: String,
        version: String,
        offset: u64,
        total: u64,
        data: Vec<u8>,
    },
    /// v20: publish the other hosts participating in workspace `id`, so another
    /// goatty instance connecting to this daemon discovers the full multi-host
    /// workspace. Reply: `Ok`, or `Error` for an unknown workspace.
    SetWorkspacePeers {
        req: ReqId,
        id: WorkspaceId,
        peers: Vec<WorkspacePeer>,
    },
    /// v21: change how the daemon streams updates for an already-subscribed
    /// `session` (`Raw`, `StateSync`, or `StatusOnly`). No reply.
    SetStreamMode {
        session: SessionId,
        mode: StreamMode,
    },
    /// v21: configure connection-level wire compression, snapshot image
    /// deferral, and stable client-generated input-dedup lineage ID. When
    /// `compression` changes, the daemon acknowledges the transition in-band
    /// with `ServerMsg::StreamPolicy` at the exact stream boundary where the
    /// new compression takes effect.
    SetStreamPolicy {
        compression: CompressionMode,
        defer_images: bool,
        lineage: [u8; 16],
    },
    /// v21: sequenced input with repeat/release/urgent metadata so the daemon
    /// can deduplicate replayed keystrokes, send `ServerMsg::InputAck` after
    /// echo settles, prioritize urgent interrupts over queued repeats, and
    /// release held Kitty keys on disconnect or eviction.
    InputV2 {
        session: SessionId,
        seq: u64,
        flags: InputFlags,
        key_id: Option<u32>,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// v21: subscribe to `session` in `mode`, resuming incrementally from
    /// `(last_epoch, last_generation)` when the session's current epoch matches.
    /// Replies with `ServerMsg::Resumed` (minimal cumulative `ScreenPatch`)
    /// when `last_epoch` matches and `mode != StreamMode::Raw`, or falls back
    /// to `ServerMsg::Attached`.
    AttachResume {
        req: ReqId,
        session: SessionId,
        size: WinSize,
        opts: StreamOpts,
        mode: StreamMode,
        last_epoch: u64,
        last_generation: u64,
    },
    /// v21: acknowledge that the client has applied `ScreenPatch` up to
    /// `(epoch, generation)` for `session`. Drives StateSync pacing and allows
    /// the daemon to trim older dirty-row history.
    StateAck {
        session: SessionId,
        epoch: u64,
        generation: u64,
    },
    /// v21: immediately evict an earlier connection identified by `token`
    /// (from `ServerMsg::ConnectionToken`), dropping its subscriptions, size
    /// control, and releasing any held Kitty keys without waiting for
    /// `SILENT_AFTER`. No reply.
    EvictConnection {
        token: [u8; 16],
    },
    /// v21: subscribe to push `ServerMsg::SessionsChanged` updates covering
    /// all sessions on the host (including unattached ones), replacing
    /// periodic `ListSessions` polling. No reply.
    WatchSessions {
        enabled: bool,
    },
    /// v22: send `ServerMsg::HostLook` now and whenever it changes. No reply.
    WatchLook,
}

/// v21: how the daemon delivers updates for a subscribed session.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum StreamMode {
    /// Raw PTY byte stream (`Output` + `Resync`). Default for local/direct
    /// connections and v20 peers.
    #[default]
    Raw,
    /// Periodic cumulative semantic screen diffs (`ScreenPatch`) plus
    /// out-of-band `TermEvent`s.
    StateSync,
    /// Zero screen bytes: only lightweight metadata (`Process`, `Cwd`,
    /// `Exited`, `SizeControl`, `TermEvent`) for hidden/background tabs.
    StatusOnly,
}

/// v21: connection-level wire compression policy.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum CompressionMode {
    /// Uncompressed frames (default for local/WSL direct links).
    #[default]
    None,
    /// One-shot zstd on snapshots, history, and file transfers (v11 behavior).
    Snapshots,
    /// Continuous streaming zstd across outbound frames after lane scheduling
    /// with a sliding dictionary of `1 << window_log` bytes (clamped to
    /// `14..=17` by the daemon, default `16` = 64 KiB).
    Stream { window_log: u8 },
}

/// v21: per-input metadata flags for `ClientMsg::InputV2`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct InputFlags(pub u8);

impl InputFlags {
    pub const NONE: Self = Self(0);
    /// Key-repeat event (may be shed when the link is congested or an urgent
    /// interrupt arrives).
    pub const REPEAT: Self = Self(1 << 0);
    /// Key-release event (never shed; clears held-key tracking on the daemon).
    pub const RELEASE: Self = Self(1 << 1);
    /// Urgent control input (e.g. Ctrl+C / Ctrl+Z): flushes queued repeats
    /// ahead of it without discarding intentional typed input.
    pub const URGENT: Self = Self(1 << 2);

    pub const fn contains(self, other: Self) -> bool {
        (self.0 & other.0) == other.0
    }

    pub const fn union(self, other: Self) -> Self {
        Self(self.0 | other.0)
    }
}

/// v21: OSC 133 semantic prompt classification on a terminal row.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub enum SemanticPromptKind {
    #[default]
    None,
    Prompt,
    Input,
    Output,
}

/// v21: authoritative cursor position and appearance carried by `ScreenPatchData`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct CursorSnapshot {
    pub row: u16,
    pub col: u16,
    pub visible: bool,
    /// Encoded cursor shape (0=Block, 1=Underline, 2=Beam, 3=HollowBlock, 4=Hidden,
    /// 5=the client's default, as no program chose one; an unknown one is a block).
    pub shape: u8,
    pub blinking: bool,
}

/// v21: one changed viewport row inside a `ScreenPatchData`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RowPatch {
    /// 0-indexed viewport row.
    pub row: u16,
    /// Whether this row soft-wraps into the next row (`WRAPLINE`).
    pub wrap: bool,
    /// OSC 133 semantic prompt mark on this row.
    pub mark: SemanticPromptKind,
    /// Canonical VT bytes rendering this row's cells from column 0 (SGR +
    /// text + OSC 8 hyperlinks). The receiver clears trailing cells and sets
    /// `wrap`/`mark` directly on the grid row.
    #[serde(with = "serde_bytes")]
    pub vt: Vec<u8>,
}

/// v21: cumulative semantic screen state diff from `base_generation` to `generation`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct ScreenPatchData {
    /// Monotonic state epoch (bumped on resize, reflow, screen switch, or daemon restart).
    pub epoch: u64,
    /// Generation this patch applies on top of (`0` means full viewport replacement).
    pub base_generation: u64,
    /// Resulting generation after applying this patch.
    pub generation: u64,
    /// Grid dimensions for which this patch was generated.
    pub cols: u16,
    pub rows: u16,
    /// Whether the alternate screen is active.
    pub alt_screen: bool,
    /// Host top-line number on the primary screen (for scrollback/LineMap).
    pub top_line: u64,
    /// Primary-screen lines scrolled up since `base_gen` (if `< rows`, the
    /// client shifts its viewport up and pushes scrolled lines into scrollback
    /// before applying `dirty_rows`).
    pub scroll_up: u16,
    /// Viewport rows that changed since `base_gen`.
    pub dirty_rows: Vec<RowPatch>,
    pub cursor: CursorSnapshot,
    /// Active `TermMode` bitmask.
    pub mode_bits: u32,
    /// Active screen's kitty keyboard protocol flags.
    pub kitty_flags: u8,
    /// Primary screen's kitty keyboard flags (relevant while `alt_screen` is true).
    pub primary_kitty_flags: u8,
    /// Updated window title, if changed since `base_gen` (or on full patch).
    pub title: Option<String>,
    /// Optional supplemental VT (e.g. shell/status/git/image state updates).
    #[serde(with = "serde_bytes")]
    pub extra_vt: Vec<u8>,
}

/// v21: reliable out-of-band terminal event delivered in `StateSync` and
/// `StatusOnly` modes where raw PTY bytes are not forwarded.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum TermEventKind {
    Bell,
    Title(String),
    Notification {
        title: String,
        body: String,
    },
    CommandFinished {
        exit_code: Option<i32>,
    },
    CommandLine {
        line: String,
    },
    ClipboardStore {
        clipboard: u8,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// Encoded OSC 7501 / OSC 9;4 status or OSC 7337 git branch VT sequence.
    StatusVt(String),
}

/// Why the daemon sent `ServerMsg::TopLine`.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
pub enum TopLineCause {
    /// Right after `Attached`: every row of the client's terminal came from
    /// the snapshot.
    Attach,
    /// Right after `Resync`: the screen is current, the history above it
    /// misses what was skipped.
    Resync,
    /// The session was resized: rows reflowed on both sides.
    Resize,
}

/// v20: a workspace as lists show it (without its layout).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceInfo {
    pub id: WorkspaceId,
    /// Stable cross-host workspace identity (`WorkspaceUid::MAIN` for default Main).
    pub uid: WorkspaceUid,
    pub name: String,
    /// Unix timestamp in ms when `name` was last changed (LWW across hosts).
    pub name_updated_at: u64,
    /// Bumped by every accepted save.
    pub revision: u64,
    /// Tabs in its layout, as its last save counted them.
    pub tabs: u32,
    /// Its sessions that are still running.
    pub sessions: Vec<SessionId>,
    /// How many client windows show it now.
    pub views: u32,
    /// Unix timestamp in ms when last active (comparable across hosts).
    pub active: u64,
    /// Other hosts known to participate in this workspace.
    pub peers: Vec<WorkspacePeer>,
}

/// v17: a workspace's layout (see `ClientMsg::SaveWorkspace`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct WorkspaceLayout {
    pub id: WorkspaceId,
    pub revision: u64,
    /// The client's JSON; empty for a workspace never saved.
    pub json: String,
    /// The sessions it shows that are still running.
    pub sessions: Vec<SessionId>,
}

/// v17: what became of a `SaveWorkspace`.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub enum SaveOutcome {
    /// Stored as this revision.
    Saved { revision: u64 },
    /// Someone saved since `base`: this is the newest layout. Re-apply the
    /// edit on it and save again.
    Conflict(WorkspaceLayout),
    /// The workspace doesn't exist (any more).
    Gone,
}

/// One changed file of the generated shell configuration.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct FileDiff {
    pub name: String,
    pub unified: String,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct GenerationInfo {
    pub number: u32,
    pub created_unix: u64,
    pub active: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct SessionInfo {
    pub id: SessionId,
    pub pid: Option<u32>,
    pub title: String,
    pub cwd: Option<String>,
    pub cols: u16,
    pub rows: u16,
    pub attached: u32,
    pub created_unix: u64,
    /// v7: the foreground program (`zsh` at the prompt, `nvim` while that
    /// runs), if the host can tell.
    pub process: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq, Default)]
pub struct HostInfo {
    pub hostname: String,
    pub user: String,
    pub os: String,
    pub daemon_version: String,
}

/// v13: metadata for a resolved path on the daemon's host (`ServerMsg::PathStat`).
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct RemotePathInfo {
    pub path: String,
    pub is_dir: bool,
    pub size: u64,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum ServerMsg {
    Hello {
        version: u32,
        daemon_pid: u32,
        host: HostInfo,
    },
    Sessions {
        req: ReqId,
        list: Vec<SessionInfo>,
    },
    /// Reply to Create/Attach. `snapshot` is a VT byte stream that rebuilds
    /// the current state in a *fresh* terminal (it starts with RIS). Live
    /// `Output` follows with no gap and no overlap.
    Attached {
        req: ReqId,
        session: SessionId,
        #[serde(with = "serde_bytes")]
        snapshot: Vec<u8>,
    },
    Output {
        session: SessionId,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// The subscriber fell behind and `skipped` bytes of output were not
    /// sent. `snapshot` brings an existing client terminal to the current
    /// state without resetting its scrollback.
    Resync {
        session: SessionId,
        skipped: u64,
        #[serde(with = "serde_bytes")]
        snapshot: Vec<u8>,
    },
    Exited {
        session: SessionId,
        code: Option<u32>,
    },
    Pong {
        nonce: u64,
    },
    Ok {
        req: ReqId,
    },
    Error {
        req: Option<ReqId>,
        message: String,
    },
    HostSettings {
        req: ReqId,
        /// The settings file as stored (non-default values only).
        json: String,
        /// Problems found loading it (goatty used fallbacks).
        issues: Vec<String>,
        /// `GOATTY_*` variables overriding settings in the daemon's environment.
        env_overrides: Vec<String>,
        /// The active generation.
        generation: Option<u32>,
    },
    HostSettingsApplied {
        req: ReqId,
        issues: Vec<String>,
        /// Changes to the generated files relative to the active generation
        /// (computed before applying).
        diff: Vec<FileDiff>,
        applied: bool,
        generation: Option<u32>,
    },
    Generations {
        req: ReqId,
        list: Vec<GenerationInfo>,
    },
    ShellsReloaded {
        req: ReqId,
        /// How many shells were asked.
        count: u32,
    },
    /// v5: `goatty_plugin::api::Reply` as JSON.
    Plugin {
        req: ReqId,
        reply: String,
    },
    /// v7: the session's foreground program changed (also sent right after
    /// `Attached`). Tabs show it as an icon and title fallback.
    Process {
        session: SessionId,
        name: Option<String>,
    },
    /// v8–v16 `Layout`, retired in v17.
    #[doc(hidden)]
    RetiredLayout,
    /// v9: `goatty_shell::setup::Reply` as JSON.
    Shell {
        req: ReqId,
        reply: String,
    },
    /// v11: the top row of the session's primary screen is host line
    /// `line`, as of this point in the stream. Rows count from the
    /// session's start, so a number keeps meaning the same row while output
    /// scrolls; the client pins its terminal's rows to them and asks for
    /// what it misses with `FetchHistory`. Sent after `Attached`, `Resync`
    /// and a resize, while the primary screen is active. Not stream data.
    TopLine {
        session: SessionId,
        line: u64,
        cause: TopLineCause,
    },
    /// v11: reply to `FetchHistory`: the rows from host line `first` up to
    /// `before` as VT text (each row ends with a newline; a soft-wrapped
    /// row doesn't, so it wraps again), for the client to insert into its
    /// scrollback. `oldest` is the oldest line the daemon still has; empty
    /// `data` means it has none of them.
    History {
        req: ReqId,
        session: SessionId,
        before: u64,
        first: u64,
        oldest: u64,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// v11: another `ServerMsg` (postcard), zstd-compressed. Only after the
    /// client sent `Compress`, and only for `Attached`, `Resync`, `History`,
    /// and `FileData`. Flow control counts the inner message's stream bytes.
    Zstd {
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// v12: `goatty_net::api::Reply` as JSON.
    Net {
        req: ReqId,
        reply: String,
    },
    /// v13: the session's working directory changed (also sent right after
    /// `Attached`).
    Cwd {
        session: SessionId,
        cwd: Option<String>,
    },
    /// v13: reply to `StatPath`.
    PathStat {
        req: ReqId,
        info: Option<RemotePathInfo>,
    },
    /// v13: reply to `ReadFile`.
    FileData {
        req: ReqId,
        path: String,
        #[serde(with = "serde_bytes")]
        data: Vec<u8>,
    },
    /// v14: the session's size and whether this connection controls it. In
    /// stream order (sent under the subscriber lock): right *before*
    /// `Attached` (so a watching client sizes its terminal before the
    /// snapshot; it may precede the reply that tells a `Create` its session
    /// id), and whenever the controller or the size changes, before the reflowed
    /// output and its `TopLine`. A client that doesn't control the session
    /// keeps its mirror at `size` (letterboxed in its pane); the controlling
    /// client's mirror follows its own pane, whose sizes it sends as `Resize`.
    SizeControl {
        session: SessionId,
        /// Only `cols` and `rows` are meaningful; the cell size is 0.
        size: WinSize,
        controlling: bool,
    },
    /// v15: active adaptive flow-control window for this connection, in bytes.
    /// Sent when the window changes materially so the client matches its `Ack`
    /// cadence (`window / 4`) to the daemon's active window. Not stream data.
    FlowWindow {
        window: u32,
    },
    /// v16 `Layouts`, retired in v17.
    #[doc(hidden)]
    RetiredLayouts,
    /// v17: reply to `ListWorkspaces`. `seq` grows with every change to the
    /// list, so a client can tell an older list from a newer one.
    Workspaces {
        req: ReqId,
        seq: u64,
        list: Vec<WorkspaceInfo>,
    },
    /// v17: reply to `JoinWorkspace` and `CreateWorkspace`: the workspace
    /// the window shows now.
    Joined {
        req: ReqId,
        info: WorkspaceInfo,
        layout: WorkspaceLayout,
    },
    /// v17: reply to `SaveWorkspace`.
    WorkspaceSaved {
        req: ReqId,
        outcome: SaveOutcome,
    },
    /// v17: reply to `GetWorkspace` (`None`: no such workspace).
    WorkspaceLayout {
        req: ReqId,
        layout: Option<WorkspaceLayout>,
    },
    /// v17: window `by` saved a workspace that a window of this connection
    /// shows (sent once per connection; not to `by` itself). Not a reply.
    LayoutChanged {
        by: ViewId,
        layout: WorkspaceLayout,
    },
    /// v17: the daemon's workspaces changed (one was made, renamed, closed
    /// or ended, or a window started or stopped showing one), to every
    /// connection that listed or joined workspaces. Not a reply. `seq` as in
    /// `Workspaces`.
    WorkspacesChanged {
        seq: u64,
        list: Vec<WorkspaceInfo>,
    },
    /// v18: `goatty_shell::shared::api::Reply` as JSON.
    Shared {
        req: ReqId,
        reply: String,
    },
    /// v19: reply to `Platform`. `target` names the goattyd build for this
    /// host as release archives do (`x86_64-linux`, `aarch64-macos`, …).
    Platform {
        req: ReqId,
        target: String,
    },
    /// v19: reply to the last part of `InstallDaemon`: where the new build
    /// is now.
    Installed {
        req: ReqId,
        path: String,
    },
    /// v21: random 128-bit identity for this connection, sent immediately
    /// after `Hello`. A reconnecting or hedged connection sends it back in
    /// `ClientMsg::EvictConnection` to cleanly evict the old connection.
    ConnectionToken {
        token: [u8; 16],
    },
    /// v21: confirms a `ClientMsg::SetStreamPolicy` compression transition at
    /// the exact wire boundary where the new mode begins.
    StreamPolicy {
        compression: CompressionMode,
    },
    /// v21: acknowledges input processed by `session`'s PTY up to `ack_seq`,
    /// sent on `Lane::Session` after a short echo-coalescing window so
    /// predictive echo and repeat gating know the daemon has handled the keys.
    InputAck {
        session: SessionId,
        ack_seq: u64,
    },
    /// v21: incremental semantic screen diff for a `StateSync` subscriber.
    ScreenPatch {
        session: SessionId,
        patch: ScreenPatchData,
    },
    /// v21: reply to `AttachResume` when the client's `(last_epoch, last_gen)`
    /// matched the session's current epoch, carrying only the cumulative delta.
    Resumed {
        req: ReqId,
        session: SessionId,
        patch: ScreenPatchData,
    },
    /// v21: reliable out-of-band terminal event (bell, title, notification,
    /// command finished, clipboard, agent status) delivered in `StateSync` and
    /// `StatusOnly` modes.
    TermEvent {
        session: SessionId,
        event: TermEventKind,
    },
    /// v21: pushed to connections that enabled `WatchSessions` whenever any
    /// session on the host is created, exits, or changes title/cwd/process/size.
    SessionsChanged {
        seq: u64,
        list: Vec<SessionInfo>,
    },
    /// v22: this host's icon and color, `goatty_net::look::LookMsg` as JSON.
    /// For connections that sent `WatchLook`, and again when it changes. Clients
    /// change it with a `Net` request (`set_look`). Not a reply.
    HostLook {
        json: String,
    },
}

impl ServerMsg {
    /// The request this message answers, if it's a reply.
    pub fn reply_to(&self) -> Option<ReqId> {
        match self {
            ServerMsg::Sessions { req, .. }
            | ServerMsg::Attached { req, .. }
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
            | ServerMsg::Resumed { req, .. }
            | ServerMsg::History { req, .. }
            | ServerMsg::PathStat { req, .. }
            | ServerMsg::FileData { req, .. } => Some(*req),
            ServerMsg::Error { req, .. } => *req,
            _ => None,
        }
    }
}

impl ServerMsg {
    /// Stream payload size counted against the flow-control window.
    pub fn stream_len(&self) -> usize {
        match self {
            ServerMsg::Attached { snapshot, .. } | ServerMsg::Resync { snapshot, .. } => snapshot.len(),
            ServerMsg::Output { data, .. } => data.len(),
            _ => 0,
        }
    }

    /// Bytes of snapshot, history, or file data it carries (what compression is for).
    pub fn payload_len(&self) -> usize {
        match self {
            ServerMsg::History { data, .. } | ServerMsg::FileData { data, .. } => data.len(),
            m => m.stream_len(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn negotiation_picks_the_newest_common_version() {
        assert_eq!(negotiate(PROTOCOL_VERSION), Some(PROTOCOL_VERSION));
        assert_eq!(negotiate(PROTOCOL_VERSION + 3), Some(PROTOCOL_VERSION));
        assert_eq!(negotiate(MIN_PROTOCOL_VERSION), Some(MIN_PROTOCOL_VERSION));
        assert_eq!(negotiate(MIN_PROTOCOL_VERSION - 1), None);
        const { assert!(ADMIN_MIN_PROTOCOL_VERSION <= MIN_PROTOCOL_VERSION) };
    }

    #[test]
    fn window_sizes_are_bounded() {
        let ws = |cols, rows| WinSize { cols, rows, cell_width: 8, cell_height: 16 };
        assert!(ws(80, 24).is_sane());
        assert!(ws(1536, 600).is_sane());
        assert!(!ws(WinSize::MAX_COLS + 1, 1).is_sane());
        assert!(!ws(1, WinSize::MAX_ROWS + 1).is_sane());
        assert!(!ws(4096, 2048).is_sane());
        assert!(!ws(u16::MAX, u16::MAX).is_sane());
    }

    #[test]
    fn hello_layout_is_frozen() {
        // Variant 0, version first: what a peer of any version decodes.
        let bytes = postcard::to_allocvec(&ClientMsg::Hello { version: 9, client: "x".into() }).unwrap();
        assert_eq!(&bytes[..2], &[0, 9]);
        let bytes = postcard::to_allocvec(&ServerMsg::Hello { version: 9, daemon_pid: 1, host: HostInfo::default() }).unwrap();
        assert_eq!(&bytes[..2], &[0, 9]);
    }

    #[test]
    fn v5_messages_keep_their_variant_index() {
        // A v5 peer must still decode everything it knows.
        let bytes = postcard::to_allocvec(&ClientMsg::Plugin { req: 1, request: String::new() }).unwrap();
        assert_eq!(bytes[0], 18);
        let bytes = postcard::to_allocvec(&ServerMsg::Plugin { req: 1, reply: String::new() }).unwrap();
        assert_eq!(bytes[0], 13);
        // v6 additions come after them.
        let size = WinSize { cols: 1, rows: 1, cell_width: 1, cell_height: 1 };
        let run = ClientMsg::Run { req: 1, size, cwd: None, argv: vec![], opts: StreamOpts::LOCAL };
        assert_eq!(postcard::to_allocvec(&run).unwrap()[0], 19);
        // v9 additions come after v8's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::Shell { req: 1, request: String::new() }).unwrap()[0], 22);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Shell { req: 1, reply: String::new() }).unwrap()[0], 16);
        // v11 additions come after v10's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::Restart { req: 1, exe: None }).unwrap()[0], 23);
        let fetch = ClientMsg::FetchHistory { req: 1, session: 1, before: 9, count: 1 };
        assert_eq!(postcard::to_allocvec(&fetch).unwrap()[0], 24);
        assert_eq!(postcard::to_allocvec(&ClientMsg::Compress { zstd: true }).unwrap()[0], 25);
        let top = ServerMsg::TopLine { session: 1, line: 9, cause: TopLineCause::Attach };
        assert_eq!(postcard::to_allocvec(&top).unwrap()[0], 17);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Zstd { data: vec![] }).unwrap()[0], 19);
        // v12 additions come after v11's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::Net { req: 1, request: String::new() }).unwrap()[0], 26);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Net { req: 1, reply: String::new() }).unwrap()[0], 20);
        // v13 additions come after v12's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::StatPath { req: 1, session: None, cwd: None, candidates: vec![] }).unwrap()[0], 27);
        assert_eq!(postcard::to_allocvec(&ClientMsg::ReadFile { req: 1, path: String::new(), max_bytes: 1 }).unwrap()[0], 28);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Cwd { session: 1, cwd: None }).unwrap()[0], 21);
        assert_eq!(postcard::to_allocvec(&ServerMsg::PathStat { req: 1, info: None }).unwrap()[0], 22);
        assert_eq!(postcard::to_allocvec(&ServerMsg::FileData { req: 1, path: String::new(), data: vec![] }).unwrap()[0], 23);
        // v14 additions come after v13's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::TakeSize { session: 1 }).unwrap()[0], 29);
        assert_eq!(postcard::to_allocvec(&ServerMsg::SizeControl { session: 1, size, controlling: true }).unwrap()[0], 24);
        // v15 additions come after v14's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::Rtt { rtt_us: 1000 }).unwrap()[0], 30);
        assert_eq!(postcard::to_allocvec(&ServerMsg::FlowWindow { window: StreamOpts::REMOTE.window }).unwrap()[0], 25);
        // v16's slots stay, retired; v17 additions come after them.
        assert_eq!(postcard::to_allocvec(&ClientMsg::RetiredReleaseLayout).unwrap()[0], 33);
        assert_eq!(postcard::to_allocvec(&ClientMsg::ListWorkspaces { req: 1 }).unwrap()[0], 34);
        assert_eq!(postcard::to_allocvec(&ClientMsg::GetWorkspace { req: 1, id: 2 }).unwrap()[0], 41);
        assert_eq!(postcard::to_allocvec(&ServerMsg::RetiredLayouts).unwrap()[0], 26);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Workspaces { req: 1, seq: 0, list: Vec::new() }).unwrap()[0], 27);
        assert_eq!(postcard::to_allocvec(&ServerMsg::WorkspacesChanged { seq: 0, list: Vec::new() }).unwrap()[0], 32);
        // v18 additions come after v17's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::Shared { req: 1, request: String::new() }).unwrap()[0], 42);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Shared { req: 1, reply: String::new() }).unwrap()[0], 33);
        // v19 additions come after v18's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::Platform { req: 1 }).unwrap()[0], 43);
        let part = ClientMsg::InstallDaemon { req: 1, name: String::new(), version: String::new(), offset: 0, total: 0, data: vec![] };
        assert_eq!(postcard::to_allocvec(&part).unwrap()[0], 44);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Platform { req: 1, target: String::new() }).unwrap()[0], 34);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Installed { req: 1, path: String::new() }).unwrap()[0], 35);
        // v20 additions come after v19's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::SetWorkspacePeers { req: 1, id: 1, peers: vec![] }).unwrap()[0], 45);
        // v21 additions come after v20's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::SetStreamMode { session: 1, mode: StreamMode::StateSync }).unwrap()[0], 46);
        assert_eq!(
            postcard::to_allocvec(&ClientMsg::SetStreamPolicy {
                compression: CompressionMode::Stream { window_log: 16 },
                defer_images: true,
                lineage: [0; 16],
            })
            .unwrap()[0],
            47
        );
        assert_eq!(
            postcard::to_allocvec(&ClientMsg::InputV2 { session: 1, seq: 1, flags: InputFlags::NONE, key_id: None, data: vec![] }).unwrap()
                [0],
            48
        );
        assert_eq!(
            postcard::to_allocvec(&ClientMsg::AttachResume {
                req: 1,
                session: 1,
                size,
                opts: StreamOpts::REMOTE,
                mode: StreamMode::StateSync,
                last_epoch: 1,
                last_generation: 0,
            })
            .unwrap()[0],
            49
        );
        assert_eq!(postcard::to_allocvec(&ClientMsg::StateAck { session: 1, epoch: 1, generation: 1 }).unwrap()[0], 50);
        assert_eq!(postcard::to_allocvec(&ClientMsg::EvictConnection { token: [0; 16] }).unwrap()[0], 51);
        assert_eq!(postcard::to_allocvec(&ClientMsg::WatchSessions { enabled: true }).unwrap()[0], 52);
        assert_eq!(postcard::to_allocvec(&ServerMsg::ConnectionToken { token: [0; 16] }).unwrap()[0], 36);
        assert_eq!(postcard::to_allocvec(&ServerMsg::StreamPolicy { compression: CompressionMode::None }).unwrap()[0], 37);
        assert_eq!(postcard::to_allocvec(&ServerMsg::InputAck { session: 1, ack_seq: 1 }).unwrap()[0], 38);
        let empty_patch = ScreenPatchData {
            epoch: 1,
            base_generation: 0,
            generation: 1,
            cols: 80,
            rows: 24,
            alt_screen: false,
            top_line: 0,
            scroll_up: 0,
            dirty_rows: vec![],
            cursor: CursorSnapshot::default(),
            mode_bits: 0,
            kitty_flags: 0,
            primary_kitty_flags: 0,
            title: None,
            extra_vt: vec![],
        };
        assert_eq!(postcard::to_allocvec(&ServerMsg::ScreenPatch { session: 1, patch: empty_patch.clone() }).unwrap()[0], 39);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Resumed { req: 1, session: 1, patch: empty_patch }).unwrap()[0], 40);
        assert_eq!(postcard::to_allocvec(&ServerMsg::TermEvent { session: 1, event: TermEventKind::Bell }).unwrap()[0], 41);
        assert_eq!(postcard::to_allocvec(&ServerMsg::SessionsChanged { seq: 1, list: vec![] }).unwrap()[0], 42);
        // v22 additions come after v21's.
        assert_eq!(postcard::to_allocvec(&ClientMsg::WatchLook).unwrap()[0], 53);
        assert_eq!(postcard::to_allocvec(&ServerMsg::HostLook { json: String::new() }).unwrap()[0], 43);
    }

    #[test]
    fn workspace_uid_round_trips_string_and_binary() {
        let uids = [WorkspaceUid(0), WorkspaceUid::MAIN, WorkspaceUid::random(), WorkspaceUid::random()];
        assert_ne!(uids[2], uids[3]);
        assert!(!uids[2].is_main() && !uids[2].is_unset());
        for uid in uids {
            let text = uid.to_string();
            assert_eq!(text.parse::<WorkspaceUid>().unwrap(), uid);
            let bin = postcard::to_allocvec(&uid).unwrap();
            assert_eq!(postcard::from_bytes::<WorkspaceUid>(&bin).unwrap(), uid);
        }
        assert_eq!(WorkspaceUid::MAIN.to_string(), "main");
        // Wire round-trip for WorkspacePeer with empty/None fields (postcard is positional).
        let msg = ClientMsg::SetWorkspacePeers {
            req: 7,
            id: 42,
            peers: vec![WorkspacePeer {
                host_id: String::new(),
                label: "devbox".into(),
                tailnet_dns: None,
                ssh_host: Some("devbox".into()),
                tabs: 2,
            }],
        };
        let bytes = postcard::to_allocvec(&msg).unwrap();
        let decoded: ClientMsg = postcard::from_bytes(&bytes).unwrap();
        assert!(
            matches!(decoded, ClientMsg::SetWorkspacePeers { req: 7, id: 42, peers } if peers.len() == 1 && peers[0].label == "devbox")
        );
    }

    #[test]
    fn admin_messages_keep_their_shape() {
        // What a new client sends an older daemon to restart or stop it
        // (`ADMIN_MIN_PROTOCOL_VERSION`), and what it reads back.
        assert_eq!(postcard::to_allocvec(&ClientMsg::ListSessions { req: 5 }).unwrap(), [1, 5]);
        assert_eq!(postcard::to_allocvec(&ClientMsg::Shutdown { req: 5 }).unwrap(), [11, 5]);
        assert_eq!(postcard::to_allocvec(&ClientMsg::Restart { req: 5, exe: None }).unwrap(), [23, 5, 0]);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Ok { req: 5 }).unwrap(), [7, 5]);
        assert_eq!(postcard::to_allocvec(&ServerMsg::Sessions { req: 5, list: Vec::new() }).unwrap(), [1, 5, 0]);
    }
}
