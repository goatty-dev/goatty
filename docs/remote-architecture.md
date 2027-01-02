# Remote goattyd: architecture and plan

**Status:** R0–R3 + v21 low-network resilience implemented (SSH/stdio, tailnet, LAN, WSL `AF_HYPERV`/`AF_VSOCK`, adaptive flow control, reconnect, version negotiation and auto-install, askpass, lazy history, streaming zstd & `ScreenPatch` state sync, `StatusOnly` background panes, `InputV2` sticky-key guard & blackout replay, hedged reconnect, size policy, Mosh++ local echo prediction). Open work is in the [R1 milestone](https://github.com/goatty-dev/goatty/milestone/1).

**Goal:** the GUI connects to *any* goattyd: on this machine, on a home server over Tailscale, on a cloud box over SSH, or in a container. Rendering stays local on the GPU. Sessions live on the host and survive the client. Local performance must not regress, and remote must stay usable on poor links.

The decisions below are consistent with what Stage 0 measured ([`stage0-findings.md`](stage0-findings.md)).

---

## 1. Decisions

| # | Decision | Why |
|---|---|---|
| D1 | **The GUI is always a client.** Local mode uses the same protocol and code path as remote; `--local` (window-owned PTY) stays only as a debugging fallback. | One code path to keep correct and fast. "Local" is just the transport with the biggest window. |
| D2 | **The daemon's VT is authoritative; the client keeps a mirror VT fed from the byte stream.** No grid diffs on the wire. | See §2. Bytes are smaller than diffs for typical output. Scrollback, selection and search stay local with no round trips. A future web client can feed the same bytes straight into xterm.js. |
| D3 | **Flow control lives in the protocol (acks + window), and a client that falls behind is skipped forward with a `Resync` snapshot.** | Over SSH, the kernel, ssh and TCP buffers hide megabytes, so socket backpressure is meaningless. Skip-and-resync gives mosh's key property, bounded latency on slow links, without mosh's state-sync protocol. |
| D4 | **One connection per host, multiplexing every session** (Stage 0 used one connection per pane). | Each SSH connection costs a handshake (100 ms to 1 s) and a process. Per-pane flow control now comes from per-subscriber windows (D3), not from per-socket backpressure. |
| D5 | **Remote transport = a stdio command running `goattyd proxy` on the host.** `ssh host` is the default. | goatty contains no SSH code, yet gets `~/.ssh/config`, agent, keys, ProxyJump, ControlMaster, known_hosts and Tailscale SSH for free. The same mechanism works for `docker exec`, `kubectl exec` and `distrobox`. The daemon never listens on a network port. |
| D6 | **Wire types are goatty-owned** (`goatty-proto`). rio-vt types never cross the wire; snapshots are plain VT byte streams. | Swapping the VT core (rio → alacritty_terminal) doesn't break remote compatibility. |
| D8 | **Two ways to reach a host: goattyd (default) or plain SSH (fallback). No third mode.** | See §5a. goattyd gives persistence, reconnect, the managed shell, host settings and plugins; goatty installs it with one confirmation. Plain SSH is `ssh host` in a session of the *local* goattyd, for hosts goattyd can't or shouldn't run on. A raw "remote PTY over an ssh channel" mode would fork every feature into two code paths (against D1) for no gain over plain SSH. |
| D9 | **Peers negotiate a protocol version from a range; the wire grows append-only.** | §4. A GUI update no longer strands the sessions in a running daemon, as long as the ranges overlap. |
| D7 | **Threads, not async**, still. Per connection: reader + writer thread. Per session: PTY reader + reply thread. | Simple and fast at the scale of "tens of sessions". The tailnet transport (R2) kept it: no QUIC, so no tokio. |

## 2. Why bytes plus a mirror VT, not structured screen updates

The pasted plan proposed that the server send "structured terminal updates". We already have the important half of that, since the daemon owns the canonical state and reconnects from it. For the live stream, raw bytes are the better encoding:

| | Raw VT bytes + client mirror (chosen) | Grid diffs (tmux control mode / zellij style) |
|---|---|---|
| Typing, prompts, `ls` | A few bytes per change | A row diff per change: larger |
| `cat huge.log` on a fast link | Lossless, ~100 MB/s locally | Diffs per frame: fewer bytes, loses scrollback |
| `cat huge.log` on a slow link | Skip + resync (D3): bounded | Naturally bounded |
| Scrollback, search, selection | Local, instant | Needs a fetch protocol |
| Client CPU | Parses bytes twice in total (≥175 MB/s each, negligible) | Applies diffs |
| Web client later | xterm.js eats the bytes as-is | Needs a custom renderer |
| Protocol surface | Tiny | Large: cell attrs, images, hyperlinks, wide chars… |

The only case where diffs win is the slow-link flood, and D3 covers it. Grid diffs would still matter for a very thin client that can't run a VT (a watch face?). That isn't a goal.

## 3. Layers

```text
 goatty (GPUI)                                         host
┌──────────────────────────┐                ┌──────────────────────────────┐
│ TerminalView / Element   │                │ goattyd                      │
│   mirror Terminal (rio)  │                │   Session ─ PTY ─ zsh        │
│ goatty-client::Connection│                │     authoritative Terminal   │
│   reader ─ dispatch/ack  │                │     subscribers (window/ack) │
│   writer ─ never blocks UI                │   per-connection writer      │
│   heartbeat (remote)     │                │                              │
└───────────┬──────────────┘                └──────────────▲───────────────┘
            │ framed postcard (goatty-proto v2)            │ Unix socket 0600
            ▼                                              │
   Endpoint::Local ──── Unix socket ───────────────────────┘
   Endpoint::Command ── ssh host 'goattyd proxy' ── stdio ── goattyd proxy ─┘
                        docker exec -i box goattyd proxy …
```

Crates: `goatty-proto` (wire types, framing), `goatty-client` (transports, `Connection`, `PaneSink`; no UI dependencies, reusable by a future CLI or TUI), `goatty-daemon`, `goatty-app`, `goatty-term`.

## 4. Protocol v2 (implemented)

Framing: `u32` LE length + postcard. Byte payloads use `serde_bytes`, so a 64 KiB chunk carries a ~5-byte header.

- **Handshake and versions (v6):** `Hello{version, client}` → `Hello{version, daemon_pid, host: HostInfo}`. Each build speaks `MIN_PROTOCOL_VERSION..=PROTOCOL_VERSION` (now 5–6). The client announces its newest version; the daemon answers with `min(client, its newest)`, or with its own newest and hangs up when that's below its minimum, so the client can tell "daemon too old" from "daemon too new" (`VersionMismatch`). Afterwards neither side sends a message newer than the agreed version (e.g. `Connection::run` needs v6). This only works because the enums are **append-only**: new messages are new variants at the end, existing ones never change, each addition bumps `PROTOCOL_VERSION` and is marked `vN:` in `msg.rs`; anything else raises `MIN_PROTOCOL_VERSION`. Daemons up to v5 required an exact match and reply `Error("protocol mismatch: daemon vN, …")`; the client parses that once and reconnects announcing `vN`, so a new GUI keeps working with a running v5 daemon.
- **`Run` (v6):** like `Create`, but the session runs a given `argv` instead of the user's shell (plain SSH uses it).
- **Requests** carry a client-chosen `ReqId`: `ListSessions`, `Create`, `Attach`, `Kill`, `SendInput`, `Shutdown` → `Sessions | Attached | Ok | Error{req}`.
- **Streams are keyed by `SessionId`.** The daemon encodes each PTY chunk **once** and shares the same `Arc<[u8]>` frame with every subscriber on every connection.
- **Stream:** `Attached{snapshot}` (starts with RIS, replays ≤ `history` lines), then `Output{data}`, with optional `Resync{skipped, snapshot}` (does *not* reset, so client scrollback is kept), then `Exited`.
- **Client → daemon stream control:** `Input`, `Resize`, `Detach`, `Ack{consumed}` (cumulative stream bytes), `Ping{nonce}` → `Pong`.
- `StreamOpts{window, history}` per subscription: `LOCAL = 8 MiB / 5000 lines`, `REMOTE = 256 KiB / 2000 lines`.

### Flow control in detail (adaptive in v15, #9)

Per subscriber, the daemon tracks `sent` (stream bytes queued) and `acked`.

1. On each PTY chunk (holding the session's subscriber lock, which also orders snapshots): if `sent - acked + n > window`, mark the subscriber **lagging** and count `n` as skipped. Otherwise push the shared frame.
2. While lagging, no output goes to this subscriber, so its queue drains.
3. The client acks **whenever its transport read buffer is empty** and in between every `window/4`. The "buffer empty" rule guarantees the final partial window is acked, so a lagging subscriber can never deadlock waiting for an ack.
4. When `acked == sent` while lagging: send `Resync` (one screen + modes, about 2–20 KB) and resume streaming.

**Adaptive window (`goatty-daemon/src/flow.rs`, v15, #9):** remote connections start at `StreamOpts::REMOTE` (256 KiB) and adapt per connection across `StreamOpts::MIN_WINDOW..=StreamOpts::MAX_WINDOW` (64 KiB..=8 MiB):

- **Delivery rate** is measured on the daemon from `Ack` progress while bytes are in flight (`in_flight > 0`), plus a wall-clock accumulator spanning brief `in_flight == 0` drains so fast LAN/loopback links still observe sustained throughput.
- **Propagation delay (`min_rtt`)** comes from the client's `Ping`/`Pong` heartbeat (sent immediately on remote connect/reconnect and every 5 s thereafter) reported via `ClientMsg::Rtt { rtt_us }`. A 60 s rolling minimum keeps self-inflicted queuing delay (bufferbloat) from inflating the window.
- **Target window:** `clamp(rate × (50 ms + min(min_rtt, 200 ms)), 64 KiB, 8 MiB)`. Adding `min_rtt` keeps high-RTT fast WAN links above 1 BDP instead of stalling on a fixed 256 KiB cap.
- **Guards:** upward growth requires sustained delivery over ≥50 ms and slow-starts at ≤2× per 50 ms epoch (preventing token-bucket or kernel-buffer bursts from overshooting on throttled links). App-limited interactive periods never shrink the window (downward updates require backpressure: `lagged` or `peak_in_flight ≥ window/2`). Zstd-compressed snapshots do not inflate uncompressed live-stream bandwidth estimates.
- **Client cadence:** when the window changes materially (≥25% or hitting a bound), the daemon sends `ServerMsg::FlowWindow { window }` so the client updates its `window/4` ack interval. Pre-v15 remote clients receive no `FlowWindow` and never shrink below their initial 256 KiB floor (they can still grow up to 8 MiB).
- **Local bypass:** local Unix socket subscriptions (`StreamOpts::LOCAL`, 8 MiB) do not attach a `FlowControl` instance at all, keeping zero overhead on the local hot path.

Effects:
- **Local:** fixed 8 MiB window, zero adaptive overhead, lossless.
- **Fast LAN / loopback proxy:** ramps from 256 KiB up to 8 MiB within ~250 ms and streams at local speed.
- **High-RTT fast WAN** (e.g. 100 Mbps at 80 ms RTT): grows past the 1 MiB BDP (~1.6 MiB) instead of stalling at 256 KiB.
- **Slow remote flood** (`cat 1GB.log` over a 500 KB/s–2 MB/s link): shrinks quickly to 64–100 KiB so skip-and-resync triggers early and **Ctrl+C → prompt visible ≈ 50 ms + RTT** (64 KiB at 500 KB/s ≈ 130 ms vs >500 ms at fixed 256 KiB).
- **Many panes on one link:** the daemon's queue holds up to Σ windows, but its per-connection writer keeps one lane per session (plus one for replies to no session and one for file transfers) and shares the link between them by self-clocked fair queueing (`goatty-daemon/src/writer.rs`, #8). Echo and prompts from a quiet pane jump ahead of a flooding pane's backlog, floods share the link, and each lane stays in order. What it can't reorder is what already left the daemon: the kernel socket buffer, ssh, and the link.
- **Memory:** daemon queues are bounded by Σ windows. Stage 0 had unbounded per-client queues, which a stalled SSH client could grow to gigabytes.
- **Cost of skipping:** lines skipped during a flood are missing from the *client's* scrollback until the user scrolls up to the gap; then the client fetches them from the daemon (§4a).

Covered by `goatty-daemon`'s `flow::tests`, `crates/goatty-daemon/tests/flow_control.rs`, and `slow_client_is_skipped_forward_with_resync`.

## 4a. Scrollback on demand and compression (v11, #10, #11)

The attach snapshot replays only the newest lines (2000 remote, 5000 local; the daemon keeps 10 000), and a resync skips lines. Both are fetched when the user scrolls up to them, so attaching stays fast and nothing the daemon has is lost.

- **Host lines.** Every row of a session's primary screen has a number: rows count from the session's start (rio-vt's evicted-row count plus the position in the scrollback), so a number keeps meaning the same row while output scrolls and old rows drop off. Column reflow renumbers rows, on both sides alike.
- **`TopLine{session, line, cause}`** (in stream order, not stream data): "the top row of the screen is host line `line`". The daemon sends it after `Attached`, after `Resync` and after a resize (to every v11 subscriber when the size changed, else to the client that asked), while the primary screen is active. The client's screen matches the daemon's at that point, so it pins the mirror's rows to host lines (`goatty_term::history`): after an attach every row is the daemon's, after a resync the screen starts a new run, and rows that came in as live output continue the numbering. Missing lines are host lines older than the oldest mapped row, and jumps between two runs (what a resync skipped).
- **`FetchHistory{req, session, before, count}` → `History{req, session, before, first, oldest, data}`**: the rows `first..before` as VT text (styles, prompt marks, soft wraps and OSC 8 links, like a snapshot), at most 5000 per request; `oldest` stops the client asking for lines the daemon dropped. The GUI asks whenever a frame is drawn scrolled up and the viewport is within two screens of missing lines (`Session::fill_history`, 1000 lines a time, one request in flight per pane).
- **Inserting** rebuilds the mirror's primary grid from a snapshot of its own rows with the fetched ones spliced in (rio-vt can't insert rows into its scrollback), on a scratch terminal, then swaps the grid in under the lock. Modes, the cursor and its pen stay; the viewport keeps showing the same rows. The parser lock is held throughout, so no output gets in between.
- **Limits.** A reflow (column change) loses track of a resync gap: the client then keeps only the screen's run and fetches nothing above it. Nothing is fetched while the alternate screen is active, nor after a resize there until the next resync or reattach. The mirror keeps at most 10 000 lines, like the daemon.
- **Compression.** A v11 client on a remote link sends `Compress{zstd: true}` right after the handshake. From then on the daemon sends `Attached`, `Resync` and `History` of at least 1 KiB wrapped in `Zstd{data}` (zstd level 3 over the postcard message) when that's smaller. Live output stays uncompressed: chunks are small, and latency matters more. Flow control counts the inner message's stream bytes on both sides, so windows mean the same as before. The local socket doesn't compress (it would only cost time).

Covered by `goatty-term`'s `history` tests (trimmed attach, resync gap, resize, hyperlinks and the pen surviving an insert), `scrollback_is_fetched_from_the_daemon_on_demand` (4000 lines over `goattyd proxy`: the second client attaches with 2000, scrolls up and ends with all 4000 in order) and `snapshots_and_history_are_compressed_when_asked`.

## 4b. Remote working directory and file access (v13, #110)

When hovering or clicking a file path in a remote tab, the client checks whether the path exists on the remote host and either opens it in a remote editor or fetches a read-only local copy over the existing session link (D1, D4).

- **`Cwd { session, cwd }`** (v13): the daemon pushes the session's working directory on attach (gated per subscriber version) and whenever OSC 7 or the foreground `/proc` watcher updates it, so relative link paths resolve against the remote shell's directory instead of the local GUI process's.
- **`StatPath { req, session, cwd, candidates }` → `PathStat { req, info }`** (`crates/goatty-daemon/src/files.rs`): resolves up to 16 candidates against `cwd` when supplied by the client (binding async lookups to the directory in the client's cache key), or else the session's live cwd, `~/`, and `/`, returning `info: Option<RemotePathInfo>` (`{ path, is_dir, size }`) for the first existing regular file or directory. Candidates containing `..` are canonicalized through the kernel rather than collapsed lexically so symlinked working directories resolve like the shell's filesystem; FIFOs, sockets, and devices are ignored. Bounded to 4 concurrent stat workers per connection (`MAX_STAT_WORKERS = 4`) so hung network mounts cannot exhaust threads.
- **`ReadFile { req, path, max_bytes }` → `FileData { req, path, data }`** (`crates/goatty-daemon/src/files.rs`): opens regular files with `O_NONBLOCK | O_NOCTTY` after `stat`, re-checks `fstat` to defeat stat-to-open races, and caps reads at `min(max_bytes, HARD_MAX_FILE_BYTES)` (`MAX_FRAME - 64 KiB`), returning `Error` if the file exceeds the cap. Bounded to 2 concurrent read workers (`MAX_FILE_WORKERS = 2`) and bounded queued `FileData` bytes (`MAX_QUEUED_FILE_BYTES = MAX_FRAME`) per connection without blocking control or terminal stream frames.
- **Head-of-line trade-off and client cache:** `FileData` travels as one postcard frame (zstd-compressed when enabled) on the connection's single writer queue, so large transfers temporarily queue with live terminal `Output` on slow links. To keep transfers bounded, `max_bytes` defaults to `links.remote_max_size_mb` (10 MiB, prompting before larger fetches up to `HARD_MAX_FILE_BYTES`), and `Connection::read_file` scales its request timeout from `max_bytes`. Fetched files are cached under `<runtime_dir>/goatty/remote/p<pid>/<hash16>/<basename>` (`goatty_proto::runtime_dir()`) as read-only (`0444`) files written via temp-and-rename; `<hash16>` hashes `(Endpoint::cache_key, remote_path)` so distinct endpoints never overwrite one another's files, and process-scoped `p<pid>` directories let startup cleanup remove stale caches after 24 hours only when the owning PID is no longer alive.

## 4c. Size policy for several clients (v14, #12)

A session has one size, the PTY's, and one **controlling** client sets it (`Session::controller` in goattyd). The other clients watch at that size.

- **Who controls.** The client that creates a session (reserved for it until it subscribes, even if another client attaches in between). A client that attaches takes control only when nobody has it (no other subscriber, or the controller is gone), so reattaching from a new window still sizes the session to it, while a second window on a session someone is using doesn't shrink it under them. When the controller detaches or its connection ends, the newest remaining subscriber gets control and the session takes the size that client last asked for.
- **`Resize`** from any client records the size it wants. It is applied only while that client controls the session; a watcher's resize changes nothing yet.
- **`TakeSize{session}`** (v14): take control explicitly. The session takes the size this connection last sent.
- **`SizeControl{session, size, controlling}`** (v14, in stream order under the subscriber lock): the session's size and whether this client controls it. It comes right *before* `Attached`, so a watcher sizes its mirror before the snapshot lands (the client keeps it until the `Attached` that adds the pane; for `Create` it precedes the reply carrying the session id), and to every v14 subscriber whenever the controller or the size changes, before the reflowed output and the `TopLine`.
- **The GUI** (`goatty-app` `Session`): while controlling, the mirror follows the pane as before. While watching, the mirror stays at the session's size and the pane letterboxes it: the grid gets a rounded right and bottom edge in the pane border color (only where it is smaller than the pane; the pane around it keeps the terminal background), a grid larger than the pane is clipped and pans so the cursor's cell shows, clicks in the letterbox don't reach a cell (a right click there opens the pane's menu), and a chip says "Sized by another window · Take over" (neither shows while the session has the pane's size). Taking over (the chip, the pane's menu, the palette's "Size the session to this pane", bindable as `take_session_size`) sends `TakeSize`; on gaining control the mirror goes back to the pane's size and sends it as `Resize`.
- **The window in use takes the size** (#361). A GUI sends `TakeSize` on its own when the user uses a session there: input to it (keys, pastes, mouse reports), or its pane coming into view in the active window (its tab is shown, the window is activated, or a window opens on the workspace). This happens once per such event, after the pane's `Resize`, so the session takes the pane's size without an extra reflow. A pane that another window adds to a tab already on screen keeps that window's size. Switching to a tab another window controls takes its size, and the client that left the session behind, such as a desktop left running, gets the "Take over" chip.
- **Sizes are bounded** (`WinSize::is_sane`: at most 4096 columns, 2048 rows, 2²¹ cells). goattyd refuses a larger `Create`/`Run`/`Attach` with an `Error` and a larger `Resize` with `Error{req: None}`; a client ignores a larger `SizeControl`. They are refused, not clamped down: a snapshot made for one grid can't be fed into another. Small sizes are rounded up to a 2×1 grid (`to_size`), and `SizeControl` carries the grid the session really has.
- **The PTY has the size first.** goattyd sets it (`TIOCSWINSZ` on the master fd, without the PTY lock a blocked input write can hold) under the subscriber lock, before the reflow and before any client hears the size. When the ioctls succeed, concurrent resizes leave the PTY at the size decided last. A failed ioctl is logged (the PTY keeps its previous size), and the terminal still takes the new one.
- **Older clients** (before v14) can't watch at another size or take over, so for them nothing changed: each `Attach` and `Resize` takes control. A v14 daemon tells the v14 clients about it like any other change of control.
- **Limits.** A controller that went silent keeps control only until the daemon's liveness check drops its connection (R1.10). Control isn't part of the restore state: after a restart, the first client to reattach gets it.

Covered by `crates/goatty-daemon/tests/size_control.rs`.

## 4d. The shared shell config (v18, #313)

`ClientMsg::Shared` / `ServerMsg::Shared` carry `goatty_shell::shared::api` JSON (status, pull, push, trust, apply), so new operations need no version bump. A client exchanges when a tab connects to a goattyd, when a connection comes back after a drop, after an edit, and on "Sync now": it pulls from each daemon it reaches what it lacks (by version vector, in pages that fit a frame), then pushes to each what that daemon lacks. An exchange with nothing new transfers no entries: a `Trust`, a `Status` (version vector, membership, trust, last apply) and an empty `Pull` per daemon. Daemons still never talk to each other or open a network socket (D5). Entries are signed per device and verified by every receiver, so relaying through a host gives it no way to change another machine's settings. Clients don't send `Shared` to a daemon that agreed on v17 or older; those get the push sync (#159). Details: [`profiles.md`](profiles.md).

## 4e. Low-network & cellular resilience (v21)

Protocol v21 (`LOW_NET_SINCE = 21`, `MIN_PROTOCOL_VERSION = 20`, append-only) adds cellular/3G-grade wire reduction, sticky-key prevention, blackout recovery, and push-based background monitoring while keeping direct local/WSL sessions (`Endpoint::is_direct()`) on the zero-overhead `Raw` fast path:

- **Per-subscriber `StreamMode` (`Raw | StateSync | StatusOnly`):**
  - `Raw` (default on `Local`, `Wsl`, and fast LAN/proxy): unchanged encode-once byte stream, zero extra state or locks.
  - `StateSync` (auto-enabled on mobile and slow remote desktop links with RTT ≥ 60 ms or window ≤ 128 KiB): a single lazy daemon-wide `"state-sync"` scheduler samples dirty rows via `goatty_term::patch::StateTracker` (using `rio-vt`'s row dirty flags + resolved-style hashes), honors DEC mode 2026 synchronized output up to 32 ms, coalesces bursts at 32 ms, paces at `MAX_STATE_IN_FLIGHT = 2` via `ClientMsg::StateAck`, and sends cumulative `ServerMsg::ScreenPatch` frames. On the client, `Terminal::apply_screen_patch` updates rows without resetting scrollback or `LineMap`.
  - `StatusOnly` (used for hidden mobile tabs/panes): suppresses all PTY byte/patch output (`0 B/s`) while still pushing out-of-band `ServerMsg::TermEvent`s (bell, title, OSC notifications, command finish/line, OSC 52 clipboard, agent status VT). Switching back to `Raw` or `StateSync` catches up with one `Resync` or `ScreenPatch`.
- **Streaming zstd (`ClientMsg::SetStreamPolicy` / `ServerMsg::StreamPolicy`):** persistent `zstd` level 1 stream (`window_log` clamped `14..=17`, default 64 KiB) with immediate `flush()` per frame batch and exact in-band transition on `StreamPolicy`. Replaces one-shot zstd when active (no double compression) and skips adaptive `FlowControl` bandwidth inflation for compressed frames. Fast LAN/proxy links default to `CompressionMode::Snapshots` so lossless floods still ramp to 8 MiB uncompressed; mobile and slow remote desktop links upgrade to `Stream`.
- **Unified connection policy & push session list (`ClientMsg::WatchSessions` → `ServerMsg::SessionsChanged`):** mobile applies identical byte counting, adaptive heartbeats (5 s fg / 44 s bg), Data Saver history cap (300 lines), and streaming compression across SSH, Tailscale, and LAN via `goatty_client::Connection`, replacing 5 s/15 s `ListSessions` polling with debounced daemon pushes.
- **Sticky-key guard, `InputV2` / `InputAck`, and blackout replay:** remote v21 clients send `InputV2 { session, seq, flags, key_id, data }` (`REPEAT`, `RELEASE`, `URGENT`). An RTT-aware client gate caps in-flight key repeats (`ceil(srtt / interval).clamp(2, 16) + 2`) and freezes repeats when an ack is overdue; the daemon sheds queued `REPEAT`s on `URGENT` (Ctrl+C / Ctrl+Z) without dropping typed text, emits coalesced `InputAck` after 50 ms echo delay, and synthesizes fresh `Release` bytes against live `TermMode` (only when `KITTY_EVENT_TYPES | WIN32_INPUT_MODE` is active) on disconnect or focus loss. Non-repeat typed input (up to 64 KiB) buffers across blackouts and auto-replays exactly-once on reconnect via `EvictConnection` lineage transfer + per-session `seq` deduplication.
- **Stateless resume & hedged reconnect (`ClientMsg::AttachResume` → `ServerMsg::Resumed`, `EvictConnection`):** on foreground stalls (`silent ≥ clamp(4 × srtt, 2.5 s, 6 s)`) or mobile network switches, the client dials a parallel replacement connection without tearing down the active link first. If the hedge wins, it swaps in with 0 ms backoff, evicts the old link (inheriting its input-dedup lineage), and resumes each pane from `(last_epoch, last_generation)` with a minimal cumulative diff when the screen epoch and size still match.
- **Mosh++ predictive echo (`goatty-term/src/predict.rs`):** integrates `InputAck` so 3G jitter no longer trips premature wall-clock glitches, adds Backspace-into-confirmed-cell and Left/Right cursor prediction, and extends tentative prediction into TUIs (`ALT_SCREEN` / Kitty keyboard CSI-u) strictly when `TermMode::SHOW_CURSOR` is active while preserving `spoiled_prompt` password protection.

Covered by `crates/goatty-daemon/tests/low_net.rs`, `crates/goatty-term/src/{patch,predict,input}.rs`, and `crates/goatty-daemon/src/flow.rs`. Full design notes: [`low-network-performance-plan.md`](low-network-performance-plan.md).

## 5. Transports

### Local
`$XDG_RUNTIME_DIR/goatty/goattyd.sock` on Linux (or `~/Library/Caches/goatty/goattyd.sock` on macOS when `XDG_RUNTIME_DIR` is unset), dir 0700, socket 0600. The client starts the installed user service (systemd/launchd) if set up, otherwise auto-starts `goattyd serve` with `setsid`.

### SSH (implemented: `goatty --ssh <host> [--remote-daemon PATH] [--plain]`)
`Endpoint::Ssh` runs `ssh -T -e none -o ServerAliveInterval=10 -o ServerAliveCountMax=3 -o ConnectTimeout=10 -- <host> sh -c '…'` (`--` so a host can't be read as an option). The remote script prefers this build's installed goattyd (`~/.local/share/goatty/bin/goattyd-<version>-p<protocol>`), then `goattyd` in `PATH`, `~/.local/bin` or `~/.cargo/bin` (non-interactive SSH often lacks those in PATH), and execs `goattyd proxy`. Before that it prints one line to stderr, `goatty-remote: <uname -s> <uname -m> <path or ->`, which tells the client the host's platform and what it found without another round trip. It is POSIX sh because the login shell may be fish.

ssh's stderr is captured (logged, last 40 lines kept): a failed connect shows ssh's own message instead of "no greeting". Prompts are unaffected, since ssh asks on `/dev/tty` or through askpass, never on stderr.

`goattyd proxy` connects to the host's daemon socket, starting the daemon if needed, and relays bytes in both directions. It writes stdout through the raw fd, because std's `Stdout` is line-buffered and would hold binary frames back.

**Embedded SSH (`RemoteShell`).** Clients without a system `ssh` program (such as goatty's mobile apps, which embed their own SSH library) can pass a `RemoteShell` via `SshTarget::with_shell`. `goatty-client` stays free of SSH dependencies, while the proxy script, stderr capture, Windows detection and retry, install, stop, restart, `RemoteProblem` diagnosis, and non-interactive reconnects all run unchanged through `RemoteShell::exec`, skipping `ssh -G`, askpass, and OpenSSH connection sharing.

**SSH codes for phones.** `goattyd ssh-code` prints how to reach this computer over SSH as one `goatty-ssh:<base64url>` line, `--qr` draws it. It holds a format version, the addresses (LAN, `--public HOST`, tailnet), the port, the user, the computer's name and the SHA-256 fingerprints of its SSH host keys, so the phone can check the host on the first connection. It holds nothing secret. The command reads only public things: `sshd_config`'s `Port` and `HostKey`, the `.pub` files (else `ssh-keyscan` of the local server), the network interfaces and Tailscale's status. `--address`, `--port`, `--user` and `--host-key` override what it finds. The code goes to stdout and everything else to stderr, so it can be piped. On Windows it finds only the default route's address. Format, limits and decoder: `goatty_net::ssh_code`.

**Tailscale & LAN:** works out of the box with `--ssh <magicdns-name>`, using normal OpenSSH over the tailnet or Tailscale SSH. Without SSH, paired tailnet and LAN hosts connect through `Endpoint::Tailnet` ([`tailnet.md`](tailnet.md)): over Tailscale on Unix, tailscaled forwards into a Unix socket; on Windows, the Tailscale gateway listens on `127.0.0.1`. When the user explicitly enables local-network (LAN) sharing, the LAN gateway binds only active private LAN IPv4 interfaces and requires Ed25519 device-key authentication plus ephemeral X25519 + ChaCha20-Poly1305 end-to-end encryption before the protocol.

### WSL (implemented: `goatty --wsl <distro> [--remote-daemon PATH]`, #452)
On Windows each WSL distribution is a host (`Endpoint::Wsl`, `goatty_client::wsl`). It is an `SshTarget` with `Via::Wsl`: every command goatty runs there goes through `wsl.exe -d <distro> --cd ~ --exec sh -c <command>` instead of `ssh host <command>` (with `WSL_UTF8=1`, so wsl.exe's own errors are UTF-8), so the connect script, the `goatty-remote:` probe, install, update, restart and stop are the SSH ones, into the same `~/.local/share/goatty/bin`. The Windows packages carry the static Linux goattyds (`remote/goattyd-<arch>-linux`), so the install works offline. The distributions come from the registry (`HKCU\Software\Microsoft\Windows\CurrentVersion\Lxss`, as Windows Terminal reads them), without starting WSL; Docker Desktop's own are left out.

**Keeping the distribution running.** WSL stops a distribution, and every process in it, about 15 s after the last `wsl.exe` attached to it exits (measured with WSL 2.7, systemd on or off). A goattyd started by the connect script's `goattyd proxy` would therefore end shortly after the window closes. A `wsl.exe` started from inside (interop) doesn't help: Windows ends it with the `wsl.exe` session it came from. So `Endpoint::Wsl` first starts `goattyd wsl-keep` in a `wsl.exe` of its own, detached from goatty like the local goattyd (`DETACHED_PROCESS`, own process group, out of goatty's job where allowed). The keeper starts the daemon when none answers, prints `goatty-wsl: up` (goatty waits for it, at most 20 s, as a stopped distribution takes a few seconds to boot), and then holds one silent connection to the daemon (the daemon only reaps connections that pinged): it ends when the daemon exits or re-executes itself, and the keeper connects again for up to 15 s. So the distribution stays up exactly while goattyd does (and goattyd ends when it's empty, below): a `goattyd restart` keeps it (verified), `goattyd stop` lets it go about 30 s later, and `wsl --shutdown` ends everything as usual. One keeper per socket (`wsl-keep.lock` in the runtime dir): the one each later connect starts finds the lock taken, checks that the daemon is up, and leaves. A goattyd too old to know `wsl-keep` (or none at all) makes the keeper exit at once; connecting then goes on as for any host, and the install offer comes from the probe line as usual. When goatty updates goattyd there (§5a: install, then `restart`, sessions kept), the keeper's connection drops and comes back to the same pid running the new build: the keeper sees a newer `goattyd-<version>-p<protocol>` behind the socket (`SO_PEERCRED`, `/proc/<pid>/exe`) and `exec`s it as `wsl-keep`, so it never holds the old binary (which the next install can then delete) and its own fixes arrive with the update. Only a newer build: an older one might not know `wsl-keep`.

**Letting an idle distribution stop (#568).** An empty goattyd has nothing to keep, so it doesn't hold WSL's VM up either: in WSL (the kernel's `osrelease` says `microsoft`), goattyd exits once it has had no sessions and no client for the host's `wsl.idle_minutes` (default 5, `wsl.release_when_idle` on by default; Settings → Hosts → Idle distributions, which follows the "Applies to" picker). The keeper then finds nothing to reconnect to within its 15 s and leaves, and WSL stops the distribution as for any idle one, about 30 s later. The daemon decides, not the keeper, because only it knows its sessions and connections without a protocol change: a client is any connection that has sent something, or is younger than 15 s (one connecting now); the keeper's own connection never speaks, so it doesn't count. A session counts whatever runs in it, an idle shell too, so nothing is ever ended; a restart under way or a host available on the tailnet keeps the daemon too. The last check runs with new sessions held back (`admission`) and connections locked, so a window can't slip in between it and the exit. The daemon exits rather than only letting the keeper go, so the next connect's keeper and `goattyd proxy` start a fresh one instead of finding one that WSL is about to stop. Under socket activation (a systemd user service in the distribution) it never exits this way: systemd would start it again for the keeper. The resurrect record (§5c) is kept as on `goattyd stop`, and with no sessions it brings nothing back.

**Settings.** A distribution is a host with its own goattyd and `host.json`, like a server reached over SSH. Its first tab gets the shared-config exchange; once it syncs, it is one of the hosts in the settings' **Applies to** picker (named "Ubuntu (WSL)", since its hostname is this computer's), so its settings are changed from any window like another synced host's, as overrides that reach it when it connects. **Configure** in Settings → Hosts → WSL distributions picks it there. A distribution that doesn't sync is changed from a tab on it. The `wsl` host settings (above, #568) follow the picker too: they can be changed when it names a distribution, or All synced hosts while one syncs.

**Plain WSL** is the plain SSH of a distribution (§5a): `wsl.exe -d <distro> --cd ~` in a session of this computer's goattyd, which owns that `wsl.exe` and so also keeps the distribution running while the session lives. Nothing is installed in the distribution. It is an ordinary tab on this computer: new tabs and splits from it open goatty's shell on Windows.

**Direct `AF_HYPERV` ↔ `AF_VSOCK` transport & input latency (#574).** On WSL2, `goattyd` binds an ephemeral `AF_VSOCK` listener (`VMADDR_CID_ANY`, `VMADDR_PORT_ANY`) alongside its Unix socket, generates a per-daemon 32-byte random token, and publishes `<port> <hex-token>` in `<socket>.vsock` (`0600`, inside the `0700` socket directory). `goattyd wsl-keep` appends `vsock=<port> token=<hex>` to its `goatty-wsl: up` ready line (backward-compatible with older daemons and clients). On Windows, `Endpoint::Wsl` reads running WSL2 utility VM GUIDs (`ComputeSystemType == 2`) without administrator privileges from `HKLM\SOFTWARE\Microsoft\Windows NT\CurrentVersion\HostComputeService\VolatileStore\ComputeSystem`, connects directly via Winsock `AF_HYPERV` (`HV_GUID_VSOCK_TEMPLATE`), sends the 48-byte `GOATTY-VSOCK-V1\0` + token header (verified in constant time with a 2 s timeout before `Hello`), and caches `(port, token)` on `SshTarget` for fast reconnects. WSL 1, older `goattyd`, or any `AF_HYPERV` error transparently falls back to `wsl.exe` + `goattyd proxy`. `Endpoint::Wsl` uses `StreamOpts::LOCAL` (8 MiB flow window, no zstd compression on snapshots/history) while keeping heartbeats and reconnects enabled. Localhost TCP forwarding (`127.0.0.1`) was benchmarked and rejected: `wslrelay.exe` introduced 44–48 ms p90/max echo tail stalls (crossing the 30 ms `ssh.local_echo = auto` threshold).

Measured with `netbench wsl Ubuntu` on Windows 11 (WSL 2.7.8.0, Ubuntu WSL2):
- **Connect + handshake:** `246.27 ms` (`wsl.exe` + `goattyd proxy`) → **`1.64 ms`** (`AF_HYPERV` ↔ `AF_VSOCK`, 150× faster).
- **Heartbeat RTT:** `0.444 ms` → **`0.196 ms`** (2.3× faster).
- **Raw PTY keystroke echo:** `p50 0.557 ms / p90 0.729 ms / max 1.389 ms` → **`p50 0.523 ms / p90 0.584 ms / max 1.045 ms`** (vs Windows Terminal `ConPTY + wsl.exe` at `15.43 ms p50`).
- **Contended echo (2 flooding panes):** `p50 1.063 ms` → **`p50 0.697 ms`**; **workspace save (20 tabs):** `p50 0.378 ms` → **`0.232 ms`**; **100 MB flood:** `53–60 MB/s`, `0 resyncs`.

The >300 ms typing stall that triggered underlined local echo in interactive WSL zsh tabs came from `zsh-syntax-highlighting`'s `_zsh_highlight_main__type`: on every command-word keystroke that missed `$commands`, it forked a subshell to run `builtin type -w`, triggering an implicit `rehash` across all ~97 `/mnt/*` Windows `PATH` directories over 9p/drvfs (`246 ms p50 / 609 ms p90 / 816 ms max`, discarded on subshell exit). In `crates/goatty-shell/zsh/zshrc.zsh`, goatty overrides `_zsh_highlight_main__type` on WSL with a fork-free lookup over zsh's hashes, non-`/mnt/*` `PATH` entries, and an asynchronously populated `/mnt/*` executable cache (`$_goatty_cache/wsl-mnt-cmds` via `zle -F`), cutting interactive highlighting latency on `~` from `246 / 609 / 816 ms` to **`2.6 / 3.3 / 3.8 ms`** (p50/p90/max) so `ssh.local_echo = auto` stays off on an idle machine.

### Any stdio command (implemented: `goatty --via '<cmd>'`)
E.g. `--via 'docker exec -i devbox goattyd proxy'`. The command line runs under `sh -c`, so shell quoting works for arguments with spaces. Windows has no `sh`: there the line is split into words (`'…'` and `"…"` group, backslashes stay) and run directly, so pipes and variables don't work. The tests use this with the local `goattyd proxy` to exercise the full remote path, including reconnect, without ssh.

### Socket watchdog (implemented)
If another listener has taken over the path (a second daemon, or a systemd socket installed meanwhile), the watchdog leaves it alone and says so once.

On servers, logind deletes `/run/user/$UID` when the last login session ends, unless linger is enabled. The daemon survives, but its socket path disappears, and the next `ssh host goattyd proxy` would silently start a second, empty daemon. goattyd checks the socket's inode every 2 s and re-binds if it changed. (R1 also recommends `loginctl enable-linger` and ships a systemd user unit.)

## 5a. goattyd vs. plain SSH (decided 2026-11-09, #5)

Connecting to a host always means goattyd on that host, unless the user picks plain SSH.

`goatty --ssh host` opens the terminal window right away; its tab shows the connect screen (`goatty-app/src/connect.rs`, #37) until the session is there, and so does every tab opened on a host. Failures goatty can fix become questions in that tab (`RemoteProblem`):

| Situation | Offered |
|---|---|
| No goattyd on the host, platform supported | **Install goattyd** · Plain SSH · Cancel |
| Platform without a goattyd build (BSD, armv7, …) | Plain SSH · Cancel |
| Supported, but this goatty carries no binary for it | Retry (after installing by hand) · Plain SSH · Cancel |
| Running goattyd older than our range | **Update and restart** (from protocol v10 on it keeps the host's sessions: restart and stop still speak to daemons down to v10, `ADMIN_MIN_PROTOCOL_VERSION`; an older one's sessions end, and it says so) · Plain SSH · Cancel |
| This build's goattyd installed, but an older daemon still runs | **Restart goattyd** (same warning) · Plain SSH · Cancel |
| Running goattyd newer than our range | Plain SSH · Cancel ("update goatty on this computer"); goatty never downgrades a daemon |
| Anything else (auth, network) | Retry · Plain SSH · Close, with ssh's last words |

After an install, the first connection brings this computer's shell setup along (settings, plugins, tools; [`profiles.md`](profiles.md#the-same-shell-on-every-host-159)), unless Settings → Hosts says never.

**Install** (`remote::install`) streams the binary over the same ssh into `~/.local/share/goatty/bin/.goattyd-….$$`, checks the size, runs `--version` there (catches wrong CPU, too-old libc, `noexec` home), then renames it into place and points the symlink `goattyd` in that directory at it (unless a `goattyd` there isn't a symlink), so `goattyd` works in the host's managed zsh, which has that directory on `PATH`; the managed zsh also defines a `goattyd` function for the daemon running it when no `goattyd` is in `PATH` (custom `XDG_DATA_HOME`, `--remote-daemon`). Nothing else on the host changes: no sudo, no PATH or dotfile edits; `rm -r ~/.local/share/goatty` undoes it. Restarting runs that goattyd's `restart --force` (§5c): a daemon from protocol v10 on re-executes itself as the new build and keeps its sessions; an older one is stopped like `stop --force` does, which works on a daemon of *any* version through its socket (`SO_PEERCRED`, only if the process is a `goattyd`; through systemd when it's the service). The binaries come from the release archive: `remote/goattyd-{x86_64,aarch64}-linux`, static musl builds (`release.yml`, linked with `mimalloc`; §7, #132), and `remote/goattyd-{x86_64,aarch64}-macos`. Development builds upload their own `goattyd` when the host has the same CPU and OS, with a note that it may not run on an older libc (or macOS). After a successful install it deletes the other `goattyd-*` builds in that directory unless a running process uses one (`/proc/<pid>/exe`, else `lsof`; with neither it keeps them all), so updates don't pile up binaries.

**Updating an older goattyd on connect.** When the daemon is still in our protocol range but an older release (`remote::is_older_version`), from v10 on, goatty installs this build and restarts it right away, without asking, since the sessions carry over (`connect.rs`: `check_remote` over SSH or WSL). A tailnet host has no SSH to install with, so from protocol v19 the binary goes up through the connection itself (`Platform`, `InstallDaemon`) into the same install script, then `Restart` ([`tailnet.md`](tailnet.md), `check_tailnet`).

**macOS hosts (#227).** A Mac with Remote Login on (a Mac mini in a closet, a build machine) is a host like a Linux one: same connect script (`uname -s` says `Darwin`, so `Platform::target` picks `<arch>-macos`), same `~/.local/share/goatty/bin`, same install script. Differences:

- The goattyds for Macs are built on a Mac (`remote-goattyd-macos` in `release.yml`) and signed ad hoc, which Apple silicon requires and which is enough: a file that arrives over SSH has no quarantine attribute, so Gatekeeper never assesses it. `goatty.app` carries Developer ID signed copies (notarization checks every program in the bundle).
- Without `/proc`, the install finds old builds still running with `lsof` (always there on macOS: `/usr/sbin` is on the non-interactive SSH `PATH`).
- Non-interactive SSH on macOS has `PATH=/usr/bin:/bin:/usr/sbin:/sbin`, so the connect script also looks in Homebrew's `bin` directories, where the cask links `goattyd`, and in `/Applications/goatty.app` for an app dragged from the disk image (`remote::MACOS_CANDIDATES`).
- The daemon `goattyd proxy` starts calls `setsid` like everywhere, so it outlives the SSH session (`tests/remote.rs::a_daemon_started_over_ssh_outlives_the_session`). macOS has no logind and no lingering to set up. A reboot still ends the sessions, as on Linux. The launchd agent (§5b) lives in the `gui/$UID` domain, which exists only while the user is logged in at the Mac; without it, clients start the detached daemon even when the agent is installed.
- The socket is `~/Library/Caches/goatty/goattyd.sock` (no `XDG_RUNTIME_DIR` over SSH), the same one goatty.app's daemon uses, so SSH clients and a GUI on that Mac share sessions.

**Windows hosts (#280).** Win32-OpenSSH runs remote commands with cmd.exe (or PowerShell, if the admin made it the default shell), so the POSIX connect script fails there. cmd.exe fails over the script's redirections or doesn't find `sh`, PowerShell doesn't find `sh`, and their messages depend on the host's language. goatty therefore doesn't parse them. It relies on ssh's exit status instead (255 for ssh's own errors, otherwise the remote command's). A connect that fails with a remote status other than 0 and no `goatty-remote:` line, or whose line reports Git Bash/MSYS/Cygwin (`MINGW64_NT-…`), is asked once more with a PowerShell probe. A host that answers it is marked Windows (`SshTarget::windows`, shared by clones, so reconnects go straight there). A POSIX host whose command failed for another reason keeps its original error; it costs one more ssh run, and with password logins one more prompt. On a Windows host:

- goattyd lives in `AppData\Local\goatty\bin` under the directory sessions start in, which is the user's profile (`%USERPROFILE%`), as `goattyd-<version>-p<protocol>.exe` (`remote::WINDOWS_BIN_DIR`). That is `%LOCALAPPDATA%\goatty\bin` unless Local AppData was moved out of the profile. goatty doesn't follow such a move: the connect command must be a path without spaces or quotes that cmd.exe and PowerShell both run, and only a path relative to the start directory guarantees that.
- The connect command is that relative path plus `proxy`. It has no quotes or special characters, so cmd.exe and PowerShell both run it as is. Only this build's goattyd (or a `--remote-daemon` path without spaces) is used, with no `PATH` search.
- The probe, install and update are PowerShell scripts sent as `powershell -EncodedCommand <base64>`, so no quoting rule of either shell applies. Install streams the binary on stdin, checks the size and `--version`, moves it into place, and deletes older `goattyd-*.exe` there (Windows won't delete a running one). `rmdir /s /q "%USERPROFILE%\AppData\Local\goatty"` (cmd.exe) undoes it. Stop and restart run the installed goattyd's `stop --force` and `restart --force`.
- The daemon `goattyd proxy` starts leaves the SSH session's job object when the job allows it (`CREATE_BREAKAWAY_FROM_JOB`), so it survives the disconnect. Where it can't, `goattyd service install` (a Scheduled Task) keeps it running.
- Links: drive paths (`C:\…`) on such a host go to `StatPath` (`HostInfo::os == "windows"`).
- The installed goattyd is the standalone binary, without Microsoft's ConPTY beside it, so its sessions use the host's in-box ConPTY: no inline images, and TUIs may not restore the screen (#356, [`releasing.md`](releasing.md#windows-installer)).
- The Windows release (MSI and .zip) runs its own `goattyd.exe` and offers it for Windows hosts with the same CPU. The Linux packages don't carry a Windows goattyd: from Linux, install explains what to install by hand (the release has `goattyd-x86_64-windows.exe`).

**Plain SSH** (`--plain`, or the button) runs `ssh -- host` in a session of the local goattyd (`Run`, v6), falling back to a window-owned PTY if the local daemon is too old. You get exactly what `ssh` in any terminal gives: the user's ssh config, prompts in the terminal, the host's own shell. Nothing is installed, and nothing of goatty runs there (no managed shell, no host settings or plugins; the settings window configures the local host). The session survives closing the window (the ssh process lives in the local daemon), but not a network drop. Typing `ssh host` inside a goatty shell is the same thing and needs no feature at all.

Remembering the choice per host: the Hosts settings page sets `ssh.hosts[].plain`, and `goatty --ssh host` and the palette then go straight to plain SSH for that host.

**Host list (#115).** The command palette lists the hosts to connect to: the ones added in the settings (`ssh.hosts`) and, with `ssh.discover` (default on), every concrete `Host` in `~/.ssh/config` and the files it `Include`s (`goatty_client::ssh_config`, read off the UI thread into the app's `hosts::HostList`). On Windows also the WSL distributions (`wsl::WslList`, read at startup and with the hosts); the new-tab button's menu offers them, PowerShell 7 (when installed, without the managed config), Command Prompt and Windows PowerShell 5.1 directly (`wsl::SHELLS`), as Windows Terminal's does (`ConnectPlan::run`: a program in a session of this computer's goattyd). In the full palette (Ctrl+Shift+P) hosts appear once something is typed, or when recently used, and picking one connects.

**One computer, several routes.** A computer can be in the hosts several times: SSH to its address on the local network, SSH to its Tailscale name, an alias, and paired ([`tailnet.md`](tailnet.md)). goatty lists it once and treats the entries as its **routes** (`goatty-app/src/routes.rs`; `ssh.merge_routes`, on by default, turns this off).

- *What belongs together.* Every goattyd has a host key (the one pairing pins). goatty remembers the key each SSH host led to in `$XDG_STATE_HOME/goatty/host-ids.json` (`goatty_config::host_ids`), tied to the address the ssh configuration gave it then. A learned key always decides. Before the first connection the address does: the same address, port and user, or an address of a computer that pairing, Tailscale or LAN discovery knows, on port 22 and as the user goattyd there runs as. A public address says nothing about a tailnet one, so for addresses that match no computer goatty compares SSH host keys: the ones `known_hosts` has for the address with the ones the paired computers that are up show (`ssh-keyscan`, `goatty_client::ssh_keys`), again only when there is something new to compare; a match is remembered in `host-ids.json` too. Which user a paired goattyd runs as is known after the first connection. Until then, the only account the SSH hosts use on that computer (other than root) is taken for it; such a host opened by itself (`--ssh`, typed in) still connects as asked, which settles it. Hosts behind a `ProxyJump`/`ProxyCommand` wait for their key. Another user is another goattyd, so it stays a host of its own, and so do plain SSH hosts.
- *Which one first.* The route picked for that computer (`ssh.first_routes`), then the preferred kind (`ssh.prefer_route`: `paired` by default, `ssh_lan`, `ssh_tailscale`), then paired, SSH on the local network, other SSH hosts, SSH over Tailscale. A host typed in or given with `--ssh` that belongs to a known computer follows the same order.
- *Fallback.* `Connection::open_routes` holds the ordered routes and tries them one after the other, on the first connect and on every reconnect (§6). ssh gives a route 5 s to connect instead of 10 when there's another one after it. It stops early when goattyd on the host is the problem (missing, incompatible) or the user got a password wrong or cancelled it. After a change of route the handshake checks that the same goattyd answered (user and host name, or the process id), since panes attach to its sessions by number. A working link isn't moved back when a better route returns; the next connect tries the order again.
- *By hand.* The host group's menu (**Connection**), Settings → Hosts and "SSH: Pick a host's connection…" pick a route or go back to Automatic. That moves the open link too (`Connection::switch_route`); its tabs stay.
- *Names.* The connection's `endpoint()` is the first route in listing order (paired first), and names the tab group, its color and the saved windows, whichever `route()` the link takes. Hosts that turn out to be one computer are merged when windows reopen.

**Host switcher and hosts in tabs (#4, #37).** Ctrl+Shift+H (`connect_to_host`) lists this computer and the hosts, with `user@hostname · OS · RTT` (`Connection::host()`/`rtt()`) for the ones goatty is connected to, and offers to connect to any `user@host` typed there. Picking a host lists its sessions (`list_sessions`, connecting first when no tab is on it): a new session, or one to attach to. When there's nothing to choose it opens right away (#342): a new session when the host runs nothing (or can't be reached: the connect screen says why and offers the install), its only workspace when that holds every session, no window shows it and it has no detached tabs. Plain SSH hosts connect right away. While that first connection asks for a password or host key, the switcher waits behind the question and goes on with the answer; if it fails, the connect screen shows that error instead of connecting, and asking, again. A host opens where `ssh.open_in` says: a new tab of the active window (default) or a window of its own (Shift+Enter in the session list: the other way; Settings → Hosts). Either way its tab shows the connect screen above, so a missing or old goattyd is handled the same way as with `--ssh`.

A window can hold tabs on several hosts. Each tab keeps its host: new tabs and splits from it open there (plain SSH tabs run `ssh host` again). Tabs on the same host share one `Connection` (`hosts::pool`, weak: it closes with its last tab), so a second tab doesn't log in again. Each host shows one of its goattyd's workspaces in the window (#215, [`workspaces.md`](workspaces.md)), shared with every other window that shows it, so `goatty --ssh host` from another computer shows the same tabs and splits, live. The settings window and "reload shells" act on the host of the active tab.

## 5b. SSH prompts in the GUI (#6) and goattyd as a user service (#7, #224)

**Prompts.** For `Endpoint::Ssh` the GUI sets `SSH_ASKPASS` to its own binary, `SSH_ASKPASS_REQUIRE=force` (OpenSSH ≥ 8.4; also when started from a terminal) and `GOATTY_ASKPASS=<pid>` (internal marker naming the goatty that runs ssh, not a setting; `1` from older builds). ssh then runs `goatty "<prompt>"`; `main` sees the marker, and the askpass program hands the question to that goatty over its app socket (`app-<pid>.sock`, [`links.md`](links.md); the peer must be that pid). That goatty shows it as a dialog over its active terminal window (`goatty-app/src/askpass.rs`, `Workspace::ask_ssh`; one at a time, queued): a masked field for passphrases and passwords, "Trust and connect"/"Cancel" for unknown host keys (answers `yes`/`no`), Yes/No for `SSH_ASKPASS_PROMPT=confirm`. The dialog closes when ssh stops asking (it ends the askpass program, which closes the socket). Only when that goatty can't show it (gone, no terminal window within 5 s, an older build) does the askpass program open a small window of its own, as it always does for a notice (`none`, security key touch: ssh ends it when done). Answer on stdout, verdict in the exit status. The prompt kind is decoded in `goatty_client::askpass`.

**One login per host.** On Unix, goatty's own ssh runs to a host (the connection, the install, the restart, the reconnects after it) share one login through OpenSSH connection sharing (`SshTarget::shared_login`): `ControlMaster=auto`, `ControlPath=<runtime dir>/ssh-%C`, `ControlPersist=300`. So updating an older goattyd on connect asks for a password once instead of once per step, and automatic reconnects (`BatchMode`, #130) get through while the login lasts. The master stays 5 minutes after goatty's last ssh run to the host ended. When the user's ssh config sets its own `ControlPath` for the host (`ssh -G`), theirs applies unchanged; without a private runtime dir or with a path too long for a socket, each run logs in by itself. Win32-OpenSSH has no connection sharing.

**systemd user service (Linux)** (opt-in: `goattyd service install|uninstall|status`). `goattyd.socket` listens on `%t/goatty/goattyd.sock` (0600, dir 0700); `goattyd.service` runs `goattyd serve`, which takes fd 3 per `sd_listen_fds` and removes `LISTEN_*` so shells don't inherit them. Clients that find the socket missing start the socket unit (`systemctl --user start goattyd.socket`) when it's installed, otherwise a detached daemon as before. Decisions:

- **Opt-in, not the default.** Without lingering, systemd stops user services, and with them every session, when the last login session ends: on a server that is every SSH disconnect. The detached daemon survives that (unless logind's `KillUserProcesses=yes`). `install` reports the linger state and prints `loginctl enable-linger` instead of running it. On desktops, a systemd-started daemon gets the user manager's environment, not the GUI's (`SSH_AUTH_SOCK`, PATH additions), which shells notice.
- **No `Requires=goattyd.socket`** in the service: stopping or uninstalling the socket never takes sessions with it. `uninstall` leaves a running daemon alone.
- **Never hijack a running daemon:** `install` only starts the socket when no daemon started the old way is serving the path; otherwise systemd takes over after it stops.
- **Sessions outlive the daemon process** (#131, §5c): the unit has `NotifyAccess=main`, `FileDescriptorStoreMax=` and `KillMode=process`. Units from older goattyds lack them; `goattyd service status` says so and `goattyd service install` rewrites them.

**launchd user agent (macOS, #224)** (opt-in: `goattyd service install|uninstall|status`). Writes `~/Library/LaunchAgents/dev.goatty.goattyd.plist` (mode 0644) with `ProcessType = Interactive`, logs under `~/Library/Logs/goatty/goattyd.log`, and a `Sockets` (`Listeners`) entry on `~/Library/Caches/goatty/goattyd.sock` (`SockPathMode = 384`, decimal for `0600`), then loads it with `launchctl enable` + `launchctl bootstrap gui/$UID`. `goattyd serve` claims the pre-bound socket with `launch_activate_socket(3)`, marks it close-on-exec, and leaves the socket file in place on `Shutdown` so launchd resumes listening for the next connection. `goattyd service status` inspects `launchctl print gui/$UID/dev.goatty.goattyd`, `goattyd service uninstall` unloads (`launchctl bootout`) and removes the plist, and `goattyd stop --force` stops a launchd-managed daemon via `launchctl kill SIGTERM` (escalating to `SIGKILL` / `bootout` if needed) rather than signalling a respawnable daemon directly.

## 5c. Sessions across daemon restarts, upgrades and crashes (#131)

A shell lives as long as its PTY master is open, so goattyd hands the masters on instead of closing them (`goatty-daemon/src/restore.rs`):

- **`goattyd restart`** (protocol `Restart`, v10; the GUI's restart of an outdated local daemon, and "Update and restart" on a host). The daemon first runs the new build's `goattyd restore-version` and refuses unless it reads its state format, so an old or foreign program never gets the sessions. New sessions are refused from then on (one being started is waited for). Every session's output pump pauses between two reads (nothing read is lost; the rest waits in the PTY) and the query answers already produced reach the PTY; if either doesn't happen within a second the restart is called off and nothing changes. Then the screens go to `<socket>.restore/` (0600 in the socket's 0700 dir; both of them while a full-screen program shows the alternate screen) with ids, pids, creation times and the workspaces, the PTYs and the listening socket lose close-on-exec, and the process `execve`s `goattyd serve --restore FILE`. Same pid: the shells are still its children (exit codes keep working) and systemd/launchd notices nothing. The socket never stops listening, so clients reconnect and reattach as after any dropped link. Without systemd this is the whole story.
- **Under the systemd service (Linux)** each PTY also sits in the fd store from the moment its session starts until it ends. On SIGTERM (`systemctl --user restart`, or `stop`) goattyd saves the screens and exits without touching the shells (`KillMode=process`). The next start gets the PTYs back in `LISTEN_FDS` (named `goatty-s<id>-<created>-<m|p>`), finds each shell as the terminal's session leader (`TIOCGSID`) and rebuilds the sessions, with the saved screens when the pid matches. After a crash (`Restart=on-failure`) nothing was saved: the screens start empty and the foreground programs get SIGWINCH to draw theirs again. These shells aren't goattyd's children any more, so a session ends at PTY EOF without an exit code.
- **Under the launchd agent (macOS)** launchd has no fd store, so `goattyd restart` (in-place `execve`) keeps sessions across upgrades, whereas a daemon crash, `launchctl kickstart -k`, or `goattyd service uninstall` (`launchctl bootout`) closes the PTY masters and ends the sessions.
- **What `stop` means.** `goattyd stop` (and the GUI's restart of a daemon too old for the above) ends the sessions, as before. `systemctl --user stop goattyd` empties the fd store, which closes the terminals: the shells get SIGHUP like when a window closes, and a program that ignores SIGHUP keeps running (in the unit's cgroup, without a terminal), as it would after closing any terminal emulator. A logout without lingering is such a stop.
- **Ending sessions without opening them.** Since sessions now live until someone ends them, the session list ("Sessions on this host…", or picking a host in Ctrl+Shift+H) ends one with Shift+Delete or its trash button (twice: the first asks). `goattyd list` / `goattyd kill ID` do the same from a shell.
- **Limits.** A reboot still ends everything. Scrollback carries over up to 5000 lines (the attach snapshot's limit). The palette colors and other per-connection state come back when clients reattach.

## 6. Reconnect (implemented)

- The client's reader sees EOF/error, or the heartbeat sees 20 s of silence (Ping every 5 s on remote links). It closes the transport (kills the ssh child), marks panes `Disconnected`, and fails in-flight requests.
- The daemon side (#13): a client that vanished without closing its link (dead TCP behind ssh) leaves the proxy's socket open, so goattyd never sees EOF. So every 2 s it shuts down each connection that has pinged and then sent nothing for 60 s (`client::reap_silent`, on its own thread). That ends the connection's subscriptions and corrects the `attached` count and size control. The proxy exits once its relay sees the daemon's EOF or an I/O error (a write to a stdout nobody drains can still hold it up). Input goes to the PTY on a separate thread per connection (`client::input_loop`), so a program that stops reading and fills its PTY can't block the reader: it still sees pings and EOF. Connections that never ping (local clients) are left alone: an idle one is just idle, and a dead one closes its socket.
- Backoff: 0.2, 0.5, 1, 2, then every 5 s. Each attempt goes through the host's routes in order (§5a, "One computer, several routes"; covered by `a_host_is_reached_over_the_first_route_that_works`) and runs a new transport, handshake, and then `Attach` for every pane with its last size.
- The reattach snapshot starts with RIS, which also wipes the local "[goatty: connection lost; reconnecting…]" line the client printed into its mirror. The window title shows `— user@host (reconnecting…)`.
- `Attach` fails (e.g. the daemon restarted) → `Lost`.
- The UI never blocks: input/resize go through the writer thread. Input typed while disconnected is dropped, not replayed later (replaying stale keystrokes into a shell is dangerous).

Covered by `client_over_proxy_reconnects_and_reattaches`: kill the proxy mid-session → reconnect through a fresh proxy → same shell PID, shell variables intact, screen restored.

## 7. Performance

### Measured (`cargo run --release -p goatty-daemon --example netbench -- [proxy | delay RTT_MS | slow RATE | ssh HOST | tailnet DNS]`)

Headless client feeding a real mirror VT (the GUI's work minus rendering), 200×50, `/bin/sh`, same machine as Stage 0:

| Endpoint | Echo p50 / p90 | 200 MB flood | Delivered | Resyncs |
|---|---|---|---|---|
| Local Unix socket (fixed 8 MiB window) | 0.27 / 0.77 ms | 0.77 s (261 MB/s) | 200.0 MB, lossless | 0 |
| `goattyd proxy` over stdio (adaptive 256 KiB → 8 MiB) | 0.26 / 0.51 ms | 0.76–0.79 s (254–262 MB/s) | 199.7–200.0 MB | 0–1 |
| Same, throttled to **2 MB/s** with `pv -L` (256 → 64 KiB) | 0.26 / 0.74 ms | **0.65–0.74 s** | 2.9–3.2 MB | 14–21 (197 MB skipped) |
| Same, throttled to **500 KB/s** with `pv -L` (256 → 64 KiB) | 0.26 / 1.00 ms | **0.65–0.75 s** | 0.7–0.8 MB | 3–5 (199 MB skipped) |

Echo latency includes the PTY round trip and the benchmark's 0.2 ms polling. On the throttled links, naive forwarding would need ~100–400 s to drain the flood before the prompt (or a Ctrl+C) became visible. With adaptive flow control and skip-and-resync the prompt shows as soon as the command finishes (and ~25% faster at 500 KB/s than the old fixed 256 KiB window), while a fast proxy link ramps to 8 MiB and matches local throughput. Local throughput is lossless and well above what the GUI renders (~100 MB/s end to end in Stage 0), so the protocol is not the bottleneck.

### Static musl vs. glibc `goattyd` (#132)

The remote Linux binaries (`remote/goattyd-{x86_64,aarch64}-linux`) are built statically against musl (`cargo zigbuild --profile dist`). Under musl's default allocator (`mallocng`), cross-thread `ServerMsg::Output` frame allocation churn in `broadcast_output` slows lossless floods and restores and retains hundreds of MiB of dirty anonymous mmaps after a flood finishes. Linking `mimalloc` into the Linux musl build (`#[global_allocator]` in `crates/goatty-daemon/src/main.rs`) closes both gaps for +189 KB of binary size (`18.0 → 18.2 MB`, `x86_64-linux` `dist`).

Measured with `netbench` (`RESTORE_PANES=8 RESTORE_LINES=2000 CONTEND_PANES=2`, medians of 5 interleaved rounds; 3 for `slow 2m`), `x86_64-linux` `--profile dist` on an i7-14700HX:

| Build | Mode | Echo p50 / p90 | 200 MB flood | 8-pane 2000-line restore (seq → pipe) | RSS after 100 / 200 / 400 MB flood | RSS after 200 MB + 2 killed flooders |
|---|---|---|---|---|---|---|
| glibc | local | 0.26 / 0.77 ms | 0.82 s (245 MB/s) | 43.2 → 18.6 ms | 37 / 37 / 37 MiB | 70 MiB |
| static musl (`mallocng`) | local | 0.26 / 0.77 ms | 0.96 s (208 MB/s) | 48.6 → 23.7 ms | 108 / 74–190 / 349 MiB | 412 MiB (1 098 maps) |
| static musl + `mimalloc` | local | 0.26 / 1.00 ms | 0.82 s (244 MB/s) | 41.9 → 16.9 ms | 60 / 56 / 56 MiB | 92 MiB (42 maps) |
| glibc | `proxy` | 0.26 / 0.77 ms | 0.83 s (240 MB/s) | 42.6 → 18.8 ms | | |
| static musl (`mallocng`) | `proxy` | 0.49 / 1.02 ms | 0.94 s (212 MB/s) | 47.0 → 21.0 ms | | |
| static musl + `mimalloc` | `proxy` | 0.26 / 1.03 ms | 0.80 s (250 MB/s) | 42.8 → 19.4 ms | | |
| glibc / musl / musl + `mimalloc` | `slow 2m` | 0.25–0.51 / 0.76–1.05 ms | 0.74–0.75 s (266–271 MB/s) | — | 37 / 40 / — MiB (200 MB) | |

On `slow 2m` (skip-and-resync, 197 MB of `Output` frames skipped while `rio-vt` still parses all 200 MB), default musl stayed at 40 MiB RSS, confirming the retention came from per-chunk frame churn rather than terminal scrollback. With `mimalloc`, post-flood RSS stays flat at 56 MiB from 200 to 400 MB (and drops from 107 MiB peak to 92 MiB once contended flooders exit; ~20 MiB of the baseline on this host is `AnonHugePages` under `thp=always`).

**mimalloc 0.1.52 → 3.7.3 (#710).** Both crates contain mimalloc v3 (3.3.2 and 3.7.3). Same `netbench` settings, medians, old and new in turn; `x86_64-linux` `--profile dist` with Zig 0.17.1 on an i3-7100T with other programs running, so compare the columns with each other and not with the table above:

| | Rounds | 0.1.52 | 3.7.3 |
|---|---|---|---|
| Echo p50 / p90 after a restore, `local` | 14 | 0.27 / 0.55 ms | 0.27 / 0.54 ms |
| Echo p50 / p90, `proxy` | 5 | 0.27 / 0.29 ms | 0.27 / 0.28 ms |
| 200 MB flood, `local` / `proxy` / `slow 2m` | 5 / 5 / 3 | 2.48 / 2.34 / 1.68 s | 2.21 / 2.39 / 1.69 s |
| 8-pane 2000-line restore (seq → pipe), `local` | 14 | 62.4 → 36.7 ms | 61.2 → 31.3 ms |
| RSS after that restore | 14 | 108 MiB | 84 MiB |
| RSS after 100 / 200 / 400 MB flood | 3 | 49 / 48 / 47 MiB | 48 / 50 / 52 MiB |
| RSS after restore, flood and 2 killed flooders, `local` / `proxy` | 5 | 92 / 94 MiB | 96 / 102 MiB |
| `goattyd` size | | 21.39 MB | 21.54 MB |

Speed is the same within the noise. A restore leaves 24 MiB less behind, the heaviest mixed run 4–8 MiB more, and memory still stays flat as floods grow.

### Workspace live sync and background workspaces (#215)

Measured with netbench's sync phase (two windows on two connections show one workspace; one saves a layout with a renamed tab 50 times, the other hears each save) and its background phase (`BG_PANES` sessions on the connection, each printing a log line every 100 ms, the client feeding their mirror terminals for 5 s without rendering, as for a parked workspace), on an i7-14700HX:

| Endpoint | Save, 20 tabs (1.1 KB): round trip p50 / p90 | Other window has it p50 / p90 | 8 background panes | 32 background panes |
|---|---|---|---|---|
| Local Unix socket | 0.050 / 0.231 ms | 0.043 / 0.112 ms | 4.7 KB/s, 0.3 % of a core | 18.8 KB/s, 1.2 % |
| `goattyd proxy` (0 ms RTT) | 0.040 / 0.051 ms | 0.037 / 0.048 ms | 4.7 KB/s, 0.3 % | |
| `delay 50` (50 ms RTT) | 51.0 / 51.3 ms | 50.9 / 51.2 ms | 4.7 KB/s, 0.2 % | |

A 200-tab layout (10.9 KB) saves in 0.082 ms locally. A save costs one round trip, and the other windows hear it within the same round trip (the broadcast leaves before the reply). Background subscriptions cost what parsing their output costs; a flooding one is bounded by flow control like any other (the contended-echo numbers above are the worst case). See [`workspaces.md`](workspaces.md).

### Restoring a multi-pane window (`Connection::attach_many`, #127)

Restoring a workspace's tabs (`workspace::saved::startup`, formerly a saved window layout) pipelines every pane's `ClientMsg::Attach` in one burst through `Connection::attach_many` instead of waiting for each `Attached` reply in turn (join + N × `attach` = 1 + N RTTs → join + `attach_many` = 2 RTTs; measured below with v16's `claim_layout`, which costs the same one round trip as `JoinWorkspace`, with no protocol change because `Attach` already carries a `ReqId` and works across SSH, tailnet, `--via` commands, and local sockets).

Measured with `FLOOD_MB=0 RESTORE_PANES=8` (with `RESTORE_LINES=0` and `RESTORE_LINES=2000`, zstd-compressed snapshots on remote links) via `netbench`:

| Endpoint | 8 panes, empty (`claim`+attach) | 8 panes, empty (attach only) | 8 panes, 2000 lines/pane (`claim`+attach) | 8 panes, 2000 lines/pane (attach only) |
|---|---|---|---|---|
| Local Unix socket | 1.29 → 0.49 ms (2.66×) | 1.24 → 0.31 ms (3.98×) | 39.78 → 15.22 ms (2.61×) | 39.73 → 14.59 ms (2.72×) |
| `goattyd proxy` (0 ms RTT) | 1.58 → 0.67 ms (2.37×) | 1.52 → 0.35 ms (4.37×) | 39.91 → 15.76 ms (2.53×) | 39.69 → 15.01 ms (2.65×) |
| `delay 20` (20 ms RTT) | 189.28 → 42.38 ms (4.47×) | 168.62 → 21.16 ms (7.97×) | 216.60 → 59.65 ms (3.63×) | 195.56 → 38.34 ms (5.10×) |
| `delay 50` (50 ms RTT) | 459.76 → 101.67 ms (4.52×) | 408.56 → 50.73 ms (8.05×) | 492.46 → 116.73 ms (4.22×) | 441.59 → 65.39 ms (6.75×) |
| `delay 100` (100 ms RTT) | 908.90 → 202.32 ms (4.49×) | 808.00 → 101.20 ms (7.98×) | 937.90 → 216.44 ms (4.33×) | 836.80 → 114.98 ms (7.28×) |
| `slow 2m` (2 MB/s) | — | — | 34.22 → 15.70 ms (2.18×) | 34.15 → 14.89 ms (2.29×) |
| `slow 500k` (500 KB/s) | — | — | 38.08 → 16.90 ms (2.25×) | 38.00 → 16.47 ms (2.31×) |

Over simulated WAN links, the attach phase scales with 1 RTT instead of N (~8× faster for 8 panes, ~4.5× including `claim_layout`). Even at 0 ms RTT with 2000 lines per pane, pipelining is ~2.6× faster because the client parses snapshot *i* on the reader thread while the daemon serializes and compresses snapshot *i + 1*.

### Snapshots and history (`cargo run --release -p goatty-daemon --example snapbench [FILE]`)

120×40 terminal fed with this repository's Rust sources (lightly colored), 10 000 lines of history:

| | Time | Size |
|---|---|---|
| Attach snapshot, 2000 lines: zstd level 3 | 0.23 ms (decompress 0.06 ms) | 95 KB → 25 KB (3.7×) |
| `History`, 1000 lines: serialize / zstd | 0.39 / 0.11 ms | 44 KB → 13 KB (3.4×) |
| Insert 1000 fetched lines above 2000 / 8000 (client) | 1.9 / 4.4 ms | |

Compression costs far less than sending the bytes over any remote link (25 KB less is 12 ms at 2 MB/s). Inserting rebuilds the whole grid, so it grows with the mirror's scrollback; at the 10 000-line cap it stays a few milliseconds per 1000 fetched lines, on the reader thread.

### v21 low-network & zero-regression verification (`netbench [local | proxy | mixed | train]`)

Measured with `target/release/examples/netbench` (200×50, `/bin/sh`; `local` vs `mixed` medians of 3 interleaved 200 MB rounds):

| Scenario | Result | Notes |
|---|---|---|
| `local` (Unix socket, fixed 8 MiB, `Raw`) | **`215–221 MB/s`** (200 MB in `0.90–0.93 s`, 0 resyncs), echo p50 `0.256 ms` | Zero local regression; lock-free fast path |
| `proxy` (`goattyd proxy`, `256 → 8192 KiB`, `Snapshots`) | `174–235 MB/s` (200 MB), echo p50 `0.260 ms` | Fast links still ramp to 8 MiB uncompressed |
| `mixed` (local 200 MB flood + concurrent 3G `StateSync`+zstd client on same session) | **`215–228 MB/s` local (100% of solo local)**, remote `5–6 patches`, `0 resyncs` | Pacing checked before sampling; local client is completely isolated from slow `StateSync` subscriber |
| `train` (350 ms RTT, 250 kbps 3G, 100f@20fps styled TUI redraw) — `raw (legacy)` | `9.43 s`, **`265.5 KB`** (`28.17 KB/s`), `1 resync`, window `64 KiB`, RTT `3.80 s` | Saturates 3G link, triggers bufferbloat and resync |
| `train` (same 3G TUI) — `StateSync + streaming zstd` | `5.74 s`, **`1.3 KB`** (`0.22 KB/s`), `33 patches`, **`0 resyncs`**, RTT `351.4 ms` | **`207.2×` smaller wire traffic**, flat RTT |

### Budget

| Path | Budget | Notes |
|---|---|---|
| Local flood throughput | ≥ Stage 0 | One encode per chunk shared by all subscribers, batched writes with flush-on-idle, acks only every ≥2 MiB or per drained read. Still to do: re-run the GUI `scripts/bench.sh` |
| Local keystroke → PTY | < 0.2 ms added | Writer thread flushes as soon as its queue is empty |
| Remote keystroke echo | RTT + ~1 ms; shown at once with prediction | R3 local echo prediction above 30 ms RTT |
| Remote attach | 1 RTT for N panes (`attach_many`, #127); ≤ 2000 lines/pane | ~100 KB of source code, 25 KB with zstd (§7 snapbench); older lines on scroll-up |
| Remote flood: Ctrl+C visible | ≈ window/bandwidth + RTT | Adaptive 64 KiB–8 MiB window (≈ 50 ms + RTT) |
| Daemon memory per subscriber | ≤ window | Was unbounded |
| Idle | 0 wakeups locally, 1 ping per 5 s remote | |

### Pitfalls found while building R0
- **`std::io::copy` from a pipe into a Unix socket uses `splice()` on Linux, and the data can stay stuck in the kernel.** In `goattyd proxy`, the client's Hello never reached the daemon, so the handshake deadlocked. The proxy now uses a plain read/write loop. This would have broken every SSH connection.
- std's `Stdout` is line-buffered, so the proxy writes through the raw fd.
- Over SSH, socket backpressure says nothing about client progress (ssh's channel window plus TCP buffers are megabytes). That is why flow control uses application-level acks.

## 8. Roadmap

### R0: protocol and transports ✅
Protocol v2, `goatty-client` crate, multiplexed connections, ack/window flow control with resync, encode-once broadcast, `goattyd proxy`, `--ssh` / `--via`, reconnect with reattach, heartbeat/RTT, socket watchdog, tests for all of it.

### R1: remote MVP polish ✅
1. **Host list and switcher UI**: ✅ `~/.ssh/config` `Host` entries plus hosts added in the settings, in the command palette (#115, §5a); the host switcher with OS and RTT, a per-host session picker, and hosts as tabs of one window (#4, #37).
2. ✅ **Remote goattyd install and version negotiation**, plus the plain SSH fallback (§4, §5a).
3. ✅ **SSH prompts in the GUI** through goatty as `SSH_ASKPASS` (§5b).
4. ✅ **Daemon as systemd user service** (opt-in, socket-activated) with linger guidance (§5b). FDSTORE: #131.
5. ✅ **Interactive priority in the daemon writer** (#8, §4): per-session lanes with fair queueing, so echo and prompts jump ahead of flooding panes. Keystroke echo in one pane while 4 others flood through a 20 MB/s proxy (`CONTEND_PANES=4 FLOOD_MB=0 RESTORE_PANES=0 netbench slow 20m`): p50 91 → 1.5 ms, p90 109 → 92–101 ms, max 194 → 102 ms; with 1 flooder, p90 21 → 1 ms. At 2 MB/s, p50 stays ≈ 100 ms: that delay sits in `pv`'s 100 ms rate quantum and the kernel buffers after the daemon. Local and loopback-proxy flood throughput didn't change (≈ 270 / 255 MB/s).
6. ✅ **Adaptive window** (#9, protocol v15, §4): measure delivery rate from acks and propagation `min_rtt` from pings (`ClientMsg::Rtt`), set `window = clamp(rate × (50 ms + min(min_rtt, 200 ms)), 64 KiB, 8 MiB)`, and notify the client via `ServerMsg::FlowWindow`. Fast LANs ramp to 8 MiB, high-RTT WANs exceed 1 BDP, slow links shrink to 64 KiB and skip early.
7. ✅ **Lazy history**: `FetchHistory` fills the client's scrollback on demand, for the trimmed attach snapshot and for lines skipped by resync, with stable host line numbers (§4a).
8. ✅ **Compression** for snapshots and history (zstd, negotiated per connection; §4a). Live output stays uncompressed (it's small, and latency matters more).
9. ✅ **Size policy for multiple clients**: one *controlling* client per session sets the PTY size. Others watch (letterboxed) or take over explicitly (§4c, protocol v14).
10. ✅ **Daemon-side liveness** (#13): `reap_silent` drops connections that stopped pinging, so the attached count and size control are right after a client vanished without FIN.
11. ✅ **Client vs host settings split** in the profile model (font/keys/theme are client; shell/plugins/env are host), see [`profiles.md`](profiles.md).

### R2: hosts on the tailnet & LAN ✅ (#15, protocol v12)
Paired in the app, no SSH setup: see [`tailnet.md`](tailnet.md). Over Tailscale, goatty uses the user's installed Tailscale (`tailscale serve --tcp` into goattyd's Unix socket on Unix, or loopback on Windows). For local-network (LAN) discovery without SSH or Tailscale, opt-in mDNS (`_goatty._tcp.local.`) and an encrypted TCP gateway bound to active private LAN interfaces pair via CPace short codes, 6-digit comparison, or one-time tokens, with mandatory ChaCha20-Poly1305 E2E encryption. Each connection authenticates with a device key pinned by pairing. Outbound, the client uses plain TCP (LAN or Tailscale TUN), or `tailscale nc` in userspace mode. QUIC was dropped: per-pane streams without head-of-line blocking would be the only gain, and skip-and-resync bounds that (D7 stays).

### R3: latency hiding
✅ Mosh-style **local echo prediction** (#16), an overlay on the client's mirror VT with no protocol change (`goatty-term/src/predict.rs`). Typed printable, single-width characters are drawn where they will land, with the cursor after them, and checked against the grid when the daemon's output arrives: once the real cursor has passed a guessed cell, a matching character confirms it (the overlay drops it; the real cell shows it), a different one drops every guess. The cursor leaving the line drops them too, and so does a guess that isn't echoed within 3 × RTT + 400 ms. Backspace takes back a guess that hasn't been echoed; prediction stops before the last column (wrapping is the application's business).

Guesses belong to *epochs*. Input we can't predict (Enter, arrows, control keys, escape sequences, pastes) starts a new one, and a new epoch is **tentative**: nothing in it is shown until the host echoes one of its guesses. That is what keeps password prompts (echo off) from ever showing what is typed. An epoch is shown right away only when the shell reports a prompt with its line editor running (the managed zsh's `OSC 7337;zle=1`, cleared by `OSC 133;C`), that prompt is newer than the last unpredictable input (each `zle=1` counts a prompt; a key bound to a widget could read a secret with `read -s` while zle stays on), the reaction to the last unpredictable input has arrived (the guesses before it resolved, then a further output chunk), and no shown guess was wrong since the host last confirmed one. Guesses typed after unpredictable input can't be confirmed before that reaction: their cursor is stale, and the echo of an earlier guess (the `s` of `sudo`) could seem to confirm them (the `s` of a password typed ahead). Turning drawing on or off, a resize or a reconnect forgets the guesses but keeps waiting for that reaction. So at a fresh managed zsh prompt typing shows at once from the first key; after an arrow, Tab or a Backspace with nothing to take back, and in other shells, from the second key on.

`ssh.local_echo` (Settings → Hosts → Connecting): **Auto** draws guesses when the host is slower than 30 ms: the link's RTT (`Connection::rtt`) or the measured **echo delay**, whichever is longer. They're **underlined** when the echo delay (until one is measured, the RTT) is above 80 ms, or a guess has stood for 250 ms: below that the underline would only flicker behind every key, which a 30–50 ms Wi-Fi hiccup was enough for (#721). Guesses are always made and checked, just not drawn while the host is fast, and each confirmed one gives an echo delay sample (the median of the last 7, so one stall doesn't count). That covers what the link RTT can't see: plain SSH tabs (`ssh host` inside a local session), a loaded host, `ssh` run by hand inside a session. **Always** draws them however fast the host is (useful to try it locally), **Never** turns prediction off. Never in the alt screen or while reconnecting; a resize or reconnect forgets all guesses.

## 9. Risks and open questions

| Risk | Mitigation |
|---|---|
| Version skew between GUI and remote daemon | Version range negotiation; install/restart from the connect screen (§5a) |
| Head-of-line blocking across panes on one SSH stream | Bounded by Σ windows; interactive priority (done); several connections per host if measurements show a need |
| Scrollback gaps after resync | Fetched from the daemon's scrollback on scroll-up (§4a); lost after a column resize |
| Security: proxy access = full control of the daemon | Same trust as an SSH shell on that host; the daemon socket stays 0600 and is never exposed |
| `$XDG_RUNTIME_DIR` removed on logout | Watchdog re-bind (done); systemd user unit + linger (done, opt-in) |
| `goattyd` not in PATH for non-interactive SSH | Script searches common dirs; `--remote-daemon`; auto-install (done) |
| Windows client | Named pipes and a detached goattyd locally; Windows's own `ssh.exe` (`ssh_program`: `PATH`, else `%SystemRoot%\System32\OpenSSH`) with askpass (`DISPLAY` for Win32-OpenSSH < 8.4, 8.3 path for a goatty under `Program Files`); `--via` split into words and run without `sh`; helper programs never open a console window (`goatty_proto::process::hide_console`). Windows *as* an SSH host: §5a |
| Session size conflicts with two clients | Controlling-client policy (§4c) |

## 10. How to try it

```sh
cargo build --release --workspace
# goatty offers to install goattyd on the server if it's missing or too old
# (or install it yourself: cargo install --path crates/goatty-daemon → ~/.cargo/bin/goattyd)

./target/release/goatty --ssh myserver          # ~/.ssh/config alias, user@host, or a Tailscale name
./target/release/goatty --ssh myserver --plain  # just `ssh myserver` in a local session
goattyd service install                         # on a server: systemd user service (+ loginctl enable-linger)
./target/release/goatty --ssh myserver --new    # another session on that host
./target/release/goatty --via 'docker exec -i devbox goattyd proxy'

# Reconnect: start `htop` remotely, then toggle Wi‑Fi or `pkill -f 'goattyd proxy'` on the server.
# Persistence: close the window, then run `goatty --ssh myserver` again → same session.
```
