# Low-Network, Cellular & 3G Train Performance Plan (v2 — Post-Review)

**Goal:** Make Goatty (mobile apps and desktop client) dramatically better in usability, responsiveness, and connectivity on poor/lossy cellular links (a train on 3G: 350–400 ms RTT ± 100 ms jitter, 250 kbps = 31 KB/s, 3–5% packet loss, 5 s blackouts, cell-tower roaming) over Tailscale, LAN, and SSH — **with zero regression** to direct desktop performance (`Endpoint::Local` and `Endpoint::Wsl`), including when a local desktop window and a slow 3G mobile client view the same session simultaneously.

---

## 0. Concrete Measurable Targets ("20× Better" + Zero Local Regression)

### Local / Direct Desktop Regression Gates (A/B against `main` on the same host)
- `Endpoint::Local` flood throughput & echo p50/p90: **≥ 98% of `main` throughput, ≤ +0.05 ms echo delta**, 0 idle wakeups.
- `Endpoint::Wsl` (`AF_VSOCK`) flood throughput & echo p50/p90: **≥ 98% of `main`**.
- **Mixed local + slow-remote gate (new in `netbench`):** Local client flooding 200 MB while a throttled 3G remote client attaches, resyncs, and resizes the same session — local throughput and p99 echo must stay **≥ 95% of uncontended local `main`** (today's `main` fails this because `subscribe`/`resync` compress under the `subs` lock — see M4).

### 3G Train Targets (Simulated `netem`: 350 ms ± 100 ms RTT, 250 kbps, 5% loss, 5 s blackout)
| Metric | Current Baseline (Estimated/Simulated) | Target |
|---|---|---|
| Streaming TUI (`claude-code` / `htop` 20 fps spinner + 2 changing lines) | ~150–400 KB/s raw → saturates 31 KB/s link, 4–8 s lag (M1) | **≤ 4 KB/s** (~50–100× reduction), smooth 10–15 fps |
| Keystroke visible on screen (shell & verified TUIs with `SHOW_CURSOR`) | 400–2,000+ ms (no TUI echo, TCP stalls) | **p95 ≤ 25 ms** (local prediction + `InputAck`) |
| Extra deletes / steps after held Backspace during 2 s packet loss | 20–40 runaway repeats | **≤ 2 extra steps**; 0 stuck Kitty keys |
| Time to live after a 5 s blackout / tower switch | 4–25 s + 50–200 KB full `Attached` replay (M2/M3) | **≤ 1.5 s** (hedged reconnect + stateless resume, ≤ 4 KB) |
| Large snapshot/file over 3G (e.g. 2 MB file or image-heavy session) | Link dies every 20 s in a loop (M2) | **0 disconnects**, live typing stays responsive |
| Idle foreground + 6 background tabs on cellular | 5 s polling + full output or lost agent notices | **≤ 1 KB/min**, live agent notices & bells intact |

---

## 1. Root-Cause Audit (Verified Against Codebase)

### High-Priority Existing Bugs Found During Review (Fix in Phase 0)
| ID | Bug | Location | Impact on 3G |
|---|---|---|---|
| **M1** | **Adaptive window never shrinks on TUI traffic** | `crates/goatty-daemon/src/flow.rs:45,388-410`, `crates/goatty-client/src/connection.rs` (`read_loop`) | `MIN_SAMPLE_BYTES = 32 KiB` and `Streaming` epochs reset every 50 ms. Because clients ack on every drained read, 4–16 KB TUI frames at 20 fps never reach 32 KiB in one 50 ms epoch — window stays **stuck at 256 KiB forever**, causing **4–8 s queue delay** at 31 KB/s (verified by compiling `flow.rs` against a 31 KB/s / 400 ms RTT simulation). |
| **M2** | **Any frame > ~620 KB kills the link in an infinite reconnect loop** | `crates/goatty-client/src/connection.rs:1522,1684`, `crates/goatty-term/src/graphics.rs:288` | `last_rx_us` only updates after `read_msg` finishes a *whole* frame while `DEAD_AFTER = 20 s`. At 31 KB/s, any frame > ~620 KB (e.g. snapshots carrying up to 40 MiB of images, or single-frame `FileData`) times out, drops the link, reconnects, and requests it again. Similarly, `InstallDaemon` sends 1 MiB parts with a 15 s timeout (`:1416`), requiring >70 KB/s. |
| **M3** | **Mobile `check_alive` kills healthy 3G links** | `crates/goatty-mobile-core/src/app.rs:875`, `crates/goatty-mobile-core/src/conn.rs:1111` | `check_alive` gives only 2 s on foreground resume and 4 s on network change, using a heavy `list_sessions()` RPC. A single lost packet on 3G exceeds that and tears down a healthy Tailscale/SSH connection, triggering a full reconnect + reattach. |
| **M4** | **Slow remote clients already stall the local desktop** | `crates/goatty-daemon/src/session.rs:808,892,961` (`subscribe`, `resync`, `push_snapshot`) | `subscribe` and `resync` serialize snapshots **and run zstd level 3 while holding `subs`**, blocking `broadcast_output` for local desktop panes watching the same session. |

### Structural Bottlenecks
| # | Bottleneck | Location | Impact on 3G |
|---|---|---|---|
| **S1** | **Raw VT byte streaming of TUI redraws** | `crates/goatty-daemon/src/session.rs:958` (`broadcast_output`), `crates/goatty-term/src/snapshot.rs:80` (`resync_snapshot`) | `goattyd` already parses every byte into its authoritative `rio-vt` `Terminal`, then forwards raw uncompressed PTY bytes verbatim instead of coalesced dirty-row patches. `resync_snapshot` re-serializes the entire screen + images instead of diffing. |
| **S2** | **Uncompressed live stream** | `crates/goatty-proto/src/codec.rs:28` | `ServerMsg::Output` is never compressed; snapshots use stateless zstd (≥1 KiB only), missing cross-frame ANSI/code/prompt redundancy. |
| **S3** | **TCP RTO stalls & slow recovery after blackouts** | `crates/goatty-client/src/connection.rs:33,1605` | Single-packet loss causes 0.8–6 s TCP RTO stalls. Over SSH and LAN, IP changes kill TCP; over Tailscale, inner TCP keeps stable tailnet IPs (WireGuard roams underneath), but TCP's backed-off RTO after a 5 s train tunnel still stalls for seconds unless bypassed by hedged reconnect, and DERP relays run over TCP/443 anyway. Reconnects replay full `Attached` snapshots (RIS + 500–2000 lines). |
| **S4** | **Sticky keys & weak TUI local echo** | `crates/goatty-client/src/connection.rs:908`, `crates/goatty-app/src/terminal/view.rs:388,455`, `crates/goatty-term/src/predict.rs:249`, `crates/goatty-mobile-core/src/pane.rs:795,953-964`, `crates/goatty-app/src/session.rs:867` | **(a) Runaway repeats:** Unpaced held-key repeats (plus Android soft-keyboard deletes, wheel-to-arrow steps, mouse motion) pile into send buffers during stalls and burst all at once on recovery. **(b) Stuck Kitty keys:** Focus-out doesn't release `keys_down` (`view.rs:455`), and dead connections aren't reaped for 60 s (`SILENT_AFTER`, `client.rs:40`), leaving remote TUIs with held keys (and stale size control, `pane.rs:713`). **(c) Weak prediction:** Disabled in `ALT_SCREEN | KITTY_KEYBOARD`, no daemon echo-ack correlation, no Backspace-into-confirmed / Left / Right prediction, and jitter expires guesses into `glitch = true`. |
| **S5** | **Mobile cellular chatter & Tailscale/LAN policy bypass** | `crates/goatty-mobile-core/src/conn.rs:1432` (`watch_link`), `crates/goatty-mobile-core/src/wire.rs` | `watch_link` polls `list_sessions()` + `list_workspaces()` every 5 s (15 s data saver) in foreground. `wire.rs` only wraps SSH, so Tailscale and LAN pull 2,000 lines/pane, keep pinging every 5 s in background, and report zero data use. Hidden tabs either stream full output or detach and lose agent notifications (U3 unimplemented). |

---

## 2. Hard Invariant: Zero Regression on Direct Desktop (`Endpoint::Local` & `Endpoint::Wsl`)

1. **Introduce `Endpoint::is_direct()`** covering both `Endpoint::Local` and `Endpoint::Wsl` (note: `Endpoint::is_local()` is `false` for WSL at `transport.rs:523`; gating only on `is_local()` would regress WSL `AF_VSOCK`).
2. **Two explicit delivery paths (`StreamMode::Raw` vs `StreamMode::StateSync` vs `StreamMode::StatusOnly`):**
   - `Endpoint::is_direct()` always uses `StreamMode::Raw`: **zero** state-sync sampling, **zero** row hashing, **zero** streaming zstd, **zero** repeat throttling, **zero** `InputAck` frames, **zero** tokio/QUIC initialization.
3. **Fix M4 immediately (move compression out of `subs` lock):**
   - Snapshot serialization stays short under lock; zstd compression happens *after* releasing `subs`, so a connecting or resyncing remote client never stalls `broadcast_output` for local panes.
4. **Keep `pump_output` + encode-once `Arc<[u8]>` untouched for `Raw` subscribers:**
   - Do **not** embed per-client fields (like `ack_input_seq`) inside `ServerMsg::Output`. `Output` stays shared `Arc<[u8]>` across `Raw` subscribers; remote `InputAck` is its own tiny message sent only to remote subscribers on `Lane::Session`.
   - On `term.feed(chunk)`, `pump_output` only bumps a relaxed `dirty_gen: AtomicU64` and signals a session-level coalesced wake if `state_sync_subs.load(Relaxed) > 0` (~1 ns when zero).
5. **Sample once per session, not once per subscriber — and never on the blocking writer thread:**
   - A dedicated lightweight daemon-wide `StateSync` scheduler thread (spawned lazily only when the first `StateSync` subscriber attaches!) wakes on dirty sessions at each session's paced interval, snapshots dirty rows **once per session**, and fans out per-subscriber cumulative patches to each connection's writer queue.
   - Under `term` lock, resolve styles **only for rows marked `Row::dirty` by `rio-vt`** (avoiding raw `Square` hashing bugs where freed `style_id`s are reused in `style.rs:162`), hash the resolved row to drop identical TUI rewrites, and release `term` before encoding/sending.
6. **Lazy runtime/binary hygiene:**
   - If/when QUIC (`quinn`) is added in Phase 4, its small tokio runtime starts lazily only when QUIC networking is actually used, never on `Endpoint::Local`. Explicitly update `docs/remote-architecture.md` (D7) and `docs/tailnet.md` at that point. (Current packaged `goattyd` baseline is ~30.1 MB; track exact binary-size delta in CI.)

---

## 3. Architecture & Protocol Design

### Unified Naming & Backward-Compatible Protocol Evolution
- **Keep `MIN_PROTOCOL_VERSION = 20`** and bump `PROTOCOL_VERSION` append-only (`v21`). Do **not** raise `MIN_PROTOCOL_VERSION` to 21 — raising it would break in-place `InstallDaemon` upgrades of v20 Tailscale and LAN hosts.
- **One consistent mode enum:** `StreamMode = Raw | StateSync | StatusOnly`, changed via `ClientMsg::SetStreamMode { session, mode }`.
- **No flapping auto-switch:** Use `StateSync` for all non-direct links (`!endpoint.is_direct()`), with `Raw` only as an explicit or hysteresis-guarded upgrade on fast LAN (e.g., `min_rtt < 5 ms` and sustained `rate > 20 MB/s`).

---

### Pillar 0 (Phase 0): Measure & Fix Existing Bugs (M1–M4)
1. **Benchmarks & gates first:**
   - Extend `mobile/testhost/run.sh` (which already uses `tc netem`) with a `train-3g` profile: `delay 350ms 100ms loss 5%`, `tbf rate 250kbit`, periodic 5 s `outage`, and IP roam test.
   - Add a TUI redraw workload (20 fps spinner + 2 streaming lines + typing + held Backspace) and a **mixed local-flood + slow-remote** test to `crates/goatty-daemon/examples/netbench.rs`.
   - Record exact `main` baselines on this machine (local, WSL, slow, `train-3g`, mixed).
2. **Fix M1 (`flow.rs` estimator):**
   - Accumulate delivered bytes across consecutive `Streaming` epochs instead of discarding `< 32 KiB` epochs every 50 ms, so small TUI frames accurately measure link rate and shrink the window promptly on 3G.
   - Do **not** drop `StreamOpts::MIN_WINDOW` blindly to 8 KiB while `Raw` mode uses `flow.rs` (a window below `MIN_SAMPLE_BYTES` traps recovery); instead, keep `Raw` mode's estimator sound and give `StateSync` its own small wire-byte pacing budget.
3. **Fix M2 (byte-level liveness + chunked large frames):**
   - Wrap the client transport reader in a lightweight byte-counting adapter that updates `last_rx_us` on every successful `read()` > 0 bytes (not only after a full message completes).
   - Chunk `FileData` (e.g., 64 KiB chunks) and scale/lower `InstallDaemon` chunk size (e.g., 128 KiB on slow links or dynamic timeout) so transfers never trip `DEAD_AFTER` or 15 s RPC timeouts on 3G.
   - Honor `defer_images: bool` in snapshots/streams on slow/metered links (send image placement stubs; fetch pixels on demand via `FetchImage` in chunks).
4. **Fix M3 (stop killing healthy links):**
   - Replace `check_alive`'s destructive 2 s/4 s `list_sessions()` timeout with a lightweight `Ping` probe (Phase 1) and **hedged reconnect** (Phase 2).
5. **Fix M4 (unblock local desktop):**
   - Move `encode_server` (zstd compression) outside the `subs` lock in `Session::subscribe` and `Session::resync`.

---

### Pillar 1 (Phase 1): Unified Connection Policy (U2), `WatchStatus` (U3) & Kill Polling

1. **Move cellular/metered policy natively into `goatty-client::Connection` (U2 — retire `wire.rs`):**
   - Add runtime-updatable `ConnectionPolicy` on `Connection`:
     - `heartbeat_interval`: 5 s foreground, 45 s background (applies to **Tailscale, LAN, and SSH** equally).
     - `metered` / `saves_data`: initial `history = 0..=200` lines, `defer_images = true`, default `StateSync`.
     - Byte counter callback (`on_bytes(rx, tx)`) covering all transports (fixes zero data-use reporting on Tailscale/LAN).
     - Fast `probe(timeout)` using `Ping`/`Pong` instead of `list_sessions()`.
   - Delete `crates/goatty-mobile-core/src/wire.rs` (which parsed frames mid-stream and would break streaming zstd anyway).
2. **`StreamMode::StatusOnly` (`WatchStatus`, U3) for hidden tabs (mobile & desktop):**
   - Hidden tabs switch to `StatusOnly`: **0 B/s of terminal output**.
   - Daemon pushes lightweight `ServerMsg::PaneEvent` / `PaneStatus` updates (piggybacking on `pump_output`'s existing `ui_events` drain at `session.rs:941` which currently discards everything except `CwdChanged`): `ProgramStatus` (agent blocked/working/done), `Bell`, `Notification`, `Process`, `Title`, `CommandFinished`, `Cwd`, `Exited`.
   - Switching to a hidden tab sends `SetStreamMode(Active/StateSync)` → single compressed visible-screen patch (1 RTT, ~2–4 KB).
3. **Eliminate mobile's 5 s `watch_link` polling loop (`conn.rs:1432`):**
   - Push debounced `ServerMsg::SessionMetaChanged` for **all sessions on the host** (including unattached/unopened sessions, preserving the exact behavior `conn.rs:1430` relies on — `WorkspacesChanged` is already pushed).
   - Idle foreground network traffic drops to near zero.

---

### Pillar 2 (Phase 2): Hybrid `ScreenPatch` State Sync + Stateless Resume + Streaming Zstd + Hedged Reconnect

This delivers the **20×–100× TUI bandwidth reduction** and **fast tunnel recovery** across **all** transports (Tailscale, LAN, and SSH).

#### 2.1 Cumulative `ScreenPatch` with Per-Row Generations (Fixes Both v1 Blockers)
Instead of stop-and-wait `from_state == client_state` or pure-VT row overwrites (which lose `WRAPLINE`, stale `semantic_prompt` marks, and trigger `OSC 133;A`/`zle=1` side effects):

```rust
struct ScreenPatch {
    session: SessionId,
    /// Bumped on resize, reflow, primary↔alt switch, or daemon restart.
    /// Epoch mismatch on client triggers a full screen sync (closes resize races).
    epoch: u64,
    /// Patches are cumulative: holds every row whose row_gen > base_gen.
    /// Client applies if `base_gen <= client_gen < gen` (loss/duplication/reorder safe!).
    base_gen: u64,
    gen: u64,
    cols: u16,
    rows: u16,
    top_line: Option<u64>,
    cursor: CursorState,
    modes: u32,
    kitty_flags: u8,
    shell_state: ShellStateSnapshot, // explicit state without replaying OSC side effects
    /// Newly scrolled-off primary lines since base_gen (capped, e.g. ≤120 lines;
    /// larger jumps record a LineMap gap filled lazily by FetchHistory).
    scrolled_lines: Vec<RowPatch>,
    /// Dirty visible rows since base_gen.
    dirty_rows: Vec<RowPatch>,
}

struct RowPatch {
    /// Absolute host line (primary) or screen row (alt screen).
    line: i64,
    /// Applied directly to rio-vt grid (preserves soft-wrap for copy/search/reflow).
    wrap: bool,
    /// Applied directly to rio-vt grid (clears stale prompt marks without side effects).
    mark: SemanticPromptKind,
    /// Minimal canonical VT for the row's cells/styles/wide chars/graphemes/OSC 8 links.
    vt_text: Vec<u8>,
}
```

- **Leverages `rio-vt`'s existing `Row::dirty` bit:** `rio-vt` already sets `Row::dirty` on writes and carries it across full-screen scrolls. The session sampler inspects only dirty rows under the `term` lock, resolves their styles & computes a content hash (filtering out identical TUI rewrites!), increments `session.gen`, stamps `row_gen[line] = session.gen`, clears `Row::dirty`, and stores the compact `RowPatch` in a small per-session ring/map keyed by `line`.
- **Reliable ordered one-shot event channel (active & `StatusOnly` panes):**
  - `Bell`, `ClipboardStore` (respecting OSC 52 policy), `Notification`, `CommandFinished`, `CommandLine`, `ProgramStatus`, `Title`, `Git`, `Cwd` are emitted as explicit ordered `ServerMsg::TermEvent` messages (not buried in coalesced screen state), so coalescing never drops a bell, notification, or command-finished mark!
- **On ordered links (TCP / SSH):** each subscriber diffs from its last **sent** `gen` (no stop-and-wait, full pipelining at paced cadence `clamp(min_rtt / 2, 16 ms, 80 ms)`, plus immediate flush on interactive echo).
- **Mode 2026 (Synchronized Output):** respect `rio-vt`'s sync state with a smart deadline (e.g., hold up to ~250 ms — not 100 ms which tears slow frames — and detect rapid `2026l`/`2026h` back-to-back loops so the client never starves).
- **Stateless Resume (No Token Cache, No 2 MB Budget!):**
  - On reconnect (or `StatusOnly → StateSync`), the client sends `AttachResume { req, session, epoch, last_gen, size, opts }`.
  - If `epoch` matches the session's current epoch and `last_gen` is within the session's recent row-gen history → daemon immediately sends a single cumulative `ScreenPatch` (0–4 KB, no `RIS`, scrollback preserved!).
  - If `epoch` mismatches (resized, screen-switched, or daemon restarted) → daemon falls back seamlessly to `Attached` (compressed, low history on metered links, rest lazy via `FetchHistory`).
  - Zero resume tokens, zero 64-entry cache, zero 5-minute TTL!

#### 2.2 Streaming Zstd (In the Writer, After Lane Scheduling)
- Enabled for remote connections (`!endpoint.is_direct()`) via `ClientMsg::SetCompression { mode: StreamZstd { window_log: 16 } }` (64 KiB sliding window, level 1, ~200 KB RAM **per connection**, ~5 µs per 2 KB patch).
- **Runs in `writer.rs` *after* `Lanes` fair-queueing** (because streaming zstd depends on exact wire order!).
- Skip already-compressed `ServerMsg::Zstd` frames (never double-compress).
- Flush zstd (`ZSTD_e_flush`) only when the writer queue drains to idle (matching `writer.rs`'s existing flush-on-idle rule) so small interactive patches go out immediately while bursts compress together.
- **Pace on wire bytes, not uncompressed bytes**, so `StateSync` pacing reflects true 3G link consumption (target max 1–2 packets / ~4–8 KB in flight per active pane on slow links).
- Keep `bridge_rw` for now (with app-level pacing its buffers stay nearly empty, and it preserves restart drain & write timeouts). Skip `TCP_NOTSENT_LOWAT` as a primary lever since it only reaches LAN (Tailscale on Unix uses a Unix socket to `tailscaled`, SSH uses `sshd`).

#### 2.3 Hedged Reconnect (Fast Tunnel Recovery Over TCP, Tailscale & SSH)
- After ~2 s of silence while waiting for an expected reply/echo (or on OS `network_changed` / foreground resume):
  - **Do NOT kill the existing connection immediately** (fixes M3!).
  - Open a second **hedged** connection in parallel and send stateless `AttachResume(epoch, last_gen)`.
  - Whichever link delivers first wins: if the hedged connection wins, it **evicts the old connection on the daemon immediately** (via a connection/client ID or `evict_conn`), transferring size control immediately (fixing `pane.rs:713`) and triggering daemon-side synthetic Kitty key release (fixing the 60 s `SILENT_AFTER` wait!). If the old link recovers first, cancel the hedge.
- Eliminates waiting out TCP's 3–15 s backed-off RTO after a 5 s train tunnel!

---

### Pillar 3 (Phase 3 — Or Repeats/InputAck Pulled Forward to Phase 1): Sticky Keys & Mosh++ Prediction

1. **Sequenced input + Mosh-style delayed echo ack (`InputAck`):**
   - `ClientMsg::InputV2 { session, seq: u64, flags: InputFlags, key_id: u32, data: Vec<u8> }` (remote links only; direct links keep raw `Input`).
   - Daemon **cannot** know the exact instant a remote program finishes reacting to a PTY write. Following Mosh (`ECHO_TIMEOUT = 50 ms`), after writing `seq` to the PTY, the daemon schedules `ServerMsg::InputAck { session, ack_seq: seq }` on `Lane::Session` (never `Lane::Reply`!) once 50 ms have elapsed since the write (coalesced to the newest `seq` written ≥50 ms ago), while the client retains its measured `echo_delay` for slow hosts and nested `ssh`.
2. **Time-based ack-gated repeat throttling (not a fixed cap of 2!):**
   - A fixed cap of 2 limits 100 ms RTT to 20/s and 400 ms RTT to 5/s even on healthy links.
   - Instead, cap in-flight repeats by **time & RTT**: allow `max_in_flight = ceil(repeat_rate × srtt) + 2` while `InputAck` is advancing on schedule, and **stop queueing repeats immediately whenever an ack is overdue** (`oldest_unacked_age > max(2 × srtt, 250 ms)`).
   - Gate **only** events flagged `REPEAT`, never `Press` (so fast typed `jjjj` is never dropped).
   - Also flag & gate:
     - **Mobile keybar / arrow joystick repeats**
     - **Android soft-keyboard continuous deletes** (detect rapid repeated single-char deletes in `Pane::text(delete, "")`)
     - **Wheel-to-arrow steps** (`pane.rs:953-964`) and **mouse motion** events (coalesce motion to latest cell when stalled).
3. **Synthetic Kitty key release (safe encoding + eviction):**
   - Client tracks held `key_id`s (desktop already has `keys_down` at `view.rs:388`, just needs release on focus-out `:455` + mobile app background).
   - **Encode `Release` at send time against the current `TermMode`** (never store pre-encoded bytes — if the TUI exited, pre-encoded CSI-u bytes would inject garbage into the shell!).
   - Send client-side synthetic `Release` on **focus-out and app background** (not during a stall where it can't be delivered anyway). If the key is still physically held afterwards, send the next repeat as a `Press`.
   - On daemon side: when a connection closes or is **evicted by a hedged/resumed reconnect**, if the session is *still* in `KITTY_EVENT_TYPES`, inject freshly encoded `Release` sequences for that connection's held keys.
4. **Urgent `Ctrl+C` & blackout input policy:**
   - Urgent `Ctrl+C` discards **only queued `REPEAT`s**, never typed text (in `vim` or `claude-code`, `Ctrl+C` is not always SIGINT and dropping prior text corrupts edits).
   - **Blackout input policy (explicit — confirmed with user):** With `input_seq`, replay is exactly-once safe on the daemon. Buffer typed non-repeat text (up to 64 KiB) during a blackout and **replay automatically in exact order when the link recovers** (never silently discarding typed commands or prompting). Held `REPEAT` events are still gated/dropped during stalls so only intentional typed input replays.
5. **Mosh++ Predictive Echo (`goatty-term/src/predict.rs`):**
   - Drive confirmation/mismatch checks from `InputAck` (`ack_seq >= guess.seq`) so 3G jitter no longer expires valid predictions into `glitch = true` (stale guesses render in a subtly dimmed underline until `ack_seq` arrives).
   - **Preserve `spoiled_prompt` security:** Do NOT remove `spoiled_prompt` globally (ZLE widgets can call `read -s` while `zle=1`). Exempt **only** a fixed allowlist of safe editing keys: `Left`, `Right`, `Home`, `End`, `Backspace`, `Delete`.
   - Predict Backspace into confirmed cells, Left/Right cursor movement within the row, and Delete.
   - **TUI prediction (`ALT_SCREEN` & `KITTY_KEYBOARD`):**
     - Require `TermMode::SHOW_CURSOR` (apps that hide the hardware cursor and draw a custom glyph cursor would misplace guesses).
     - Decode printable chars before Kitty CSI-u encoding; always start tentative (hidden) until 1 char echoes at cursor, reset to tentative on `Esc`/`Enter`/`Ctrl+...`.
     - Verify individually against **`claude-code`, `codex`, `fzf`, `tmux`, and `vim`** before enabling by default per TUI mode.

---

### Pillar 4 (Phase 4 — Data-Driven): QUIC Transport (`quinn`) on Direct Tailscale & LAN

**Why Phase 4 is evaluated after Phase 2 measurements:**
- On Tailscale, WireGuard already roams underneath (inner tailnet IPs don't change), and behind cellular CGNAT Tailscale often routes via **DERP (TCP/443)** where QUIC still sits over TCP.
- With one visible pane, cumulative `ScreenPatch`, streaming zstd, and hedged reconnect, Phase 2 may already achieve the 20× target on all paths (including SSH and DERP!).
- **When QUIC adds real additional value:** Direct (non-DERP) Tailscale and lossy Wi-Fi/LAN where 3–5% packet loss still causes measurable HoL stalls between `ScreenPatch`es, bulk `FetchHistory`/`ReadFile`, and input.

**Revised, Simpler QUIC Design (if Phase 2 direct-Tailscale measurements warrant it):**
- **Bind strictly on Tailscale interface IPs (`100.x` / `fd7a:...`) and private LAN IPv4** (with dynamic interface re-check in `Host::check()` since Tailscale may come up after `goattyd`, and automatic fallback to `tailscale serve --tcp` for userspace Tailscale or UDP-blocked ACLs/firewalls).
- **Cut SSH-bootstrapped public UDP** (violates the Tailscale/LAN-only bind rule and adds public firewall/DoS surface).
- **Cut Phase 4 WebSocket/WebTransport** (no public `goattyd` server; Tailscale DERP already covers port 443).
- **Use short QUIC streams instead of RFC 9221 datagrams:**
  - Control stream (high prio): existing gateway handshake bound to TLS exporter (preserving pairing, revocation, refusal codes, and instant close on unpair), `Hello`, `InputV2` (reliable stream — handles pastes cleanly, zero 256 B truncation!), `InputAck`, `TermEvent`, `Workspaces`, `WatchStatus`.
  - **One short unidirectional stream per `ScreenPatch`, reset (`STOP_SENDING`/`RESET_STREAM`) when superseded!** Eliminates the 1232-byte Tailscale MTU split, eliminates the trained zstd dictionary, and eliminates the large-diff fallback path while still giving **zero HoL blocking** between patches and never retransmitting obsolete frames!
  - Bulk streams (low prio): `FetchHistory`, `ReadFile`, `InstallDaemon`, `FetchImage`.
- **Correct MTU & safety details:**
  - Cap `quinn` MTU discovery `upper_bound` at **1232 bytes** on Tailscale (1280 WireGuard MTU minus IPv6/UDP headers).
  - Use `quinn`'s default Cubic (BBR in `quinn` is marked experimental) unless benchmarked safe.
  - Never allow mutating messages (`Input`, `Create`, `Kill`) in 0-RTT (replayable).
  - Use **separate `quinn::Endpoint`s for Tailnet vs LAN** so mobile `rebind()` on network change never disrupts the other endpoint.

---

## 4. Implementation Order (Revised)

| Phase | Scope | Verification Gate |
|---|---|---|
| **0. Measure & fix M1–M4** | `train-3g` in `mobile/testhost/run.sh`, TUI + mixed local/remote benchmarks in `netbench`, fix M1 (`flow.rs`), M2 (byte liveness + chunking), M3 (remove 2 s/4 s kill), M4 (compress outside `subs` lock) | Record `main` vs Phase 0 A/B numbers; local+remote mixed gate ≥95% |
| **1. Policy + Sticky-Key Fast Wins** | U2 (`ConnectionPolicy`, retire `wire.rs`, bring data saver & 45 s bg heartbeat to Tailscale/LAN), U3 (`StatusOnly`), `SessionMetaChanged` (kill 5 s mobile poll), time-based repeat cap + `InputAck` + synthetic Kitty `Release` | 0 runaway deletes on 2 s loss; 0 stuck Kitty keys; idle cellular ≤1 KB/min |
| **2. State Sync + Resume + Hedge** | Cumulative `ScreenPatch` (with `Row::dirty`, per-row `gen`, `epoch`), reliable `TermEvent` channel, stateless `(epoch, gen)` resume, streaming zstd in `writer.rs`, hedged reconnect (with old-conn eviction) | TUI ≤4 KB/s on `train-3g`; blackout recovery ≤1.5 s; local desktop ≥98% of `main` |
| **3. Mosh++ Prediction** | `InputAck`-driven confirmation, safe `spoiled_prompt` allowlist, Backspace/arrow/Delete prediction, `SHOW_CURSOR`-gated TUI prediction tested app-by-app (`claude-code`, `codex`, `fzf`, `tmux`, `vim`) | Echo-to-screen p95 ≤25 ms on `train-3g`; 0 password/vim-normal leaks |
| **4. QUIC (Data-Driven)** | Direct Tailscale & LAN `quinn` transport (short-stream-per-patch + reliable input + exporter-bound gateway auth + 1232 MTU cap + TCP fallback) if Phase 2 direct-Tailscale `train-3g` still shows HoL stalls | Measure direct Tailscale 5% loss p95 latency vs Phase 2 TCP |

---

## Implementation & Measured Results (Phases 0–3, Protocol v21)

Phases 0–3 are implemented across `goatty-proto`, `goatty-term`, `goatty-client`, `goatty-daemon`, `goatty-plain`, `goatty-mobile-core`, and `goatty-app` (Phase 4 QUIC remains deferred per user decision; `PROTOCOL_VERSION = 21`, `MIN_PROTOCOL_VERSION = 20`, append-only).

### Measured Release Benchmarks (`target/release/examples/netbench`)

| Benchmark | Measured Result | Gate / Baseline |
|---|---|---|
| `local` 200 MB lossless flood (median of 3 interleaved rounds) | **`215 MB/s`** (`0.90–0.93 s`, 0 resyncs), echo p50 `0.256 ms` | Solo local baseline |
| `mixed` (local 200 MB flood + concurrent 3G **real `StateSync`+zstd** client) | **`215 MB/s` local** (`209 / 215 / 228 MB/s`), remote `5–6 patches`, `0 resyncs` | **100%** of solo local (exceeds ≥95% gate; recovered from 9–16 MB/s before C2 fix) |
| `proxy` 200 MB flood (fast loopback proxy) | **`174–235 MB/s`**, window `256 → 8192 KiB`, echo p50 `0.260 ms` | Fast remote links ramp uncompressed |
| `train` (350 ms RTT, 250 kbps 3G, 100f@20fps styled TUI) — `raw (legacy)` | `9.43 s`, **`265.5 KB`** (`28.17 KB/s`), `1 resync`, window `64 KiB`, RTT `3.80 s` | Legacy baseline (bufferbloated) |
| `train` (same 3G TUI) — `StateSync + streaming zstd` | `5.74 s`, **`1.3 KB`** (`0.22 KB/s`), `33 patches`, **`0 resyncs`**, RTT `351.4 ms` | **`207.2×` wire reduction**, flat RTT |
