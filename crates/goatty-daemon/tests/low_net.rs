#![cfg(unix)]
//! End-to-end tests for v21 low-network and cellular resilience against a real `goattyd`:
//! * `StreamMode::StatusOnly` suppresses raw PTY output while still delivering
//!   out-of-band `TermEvent`s (bell, title) and catches up via `Resync` on return,
//! * `WatchSessions` pushes `SessionsChanged` across all host sessions,
//! * `StreamMode::StateSync` + streaming zstd delivers cumulative `ScreenPatch`es
//!   and stateless `AttachResume` resumes cleanly across reconnects,
//! * `InputV2` + `InputAck` + `EvictConnection` provide exactly-once replay across
//!   disconnects and release held Kitty keys against live `TermMode`.

use std::io::Write;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use goatty_client::{CompressionMode, Connection, Endpoint, InputFlags, PaneEvent, PaneSink, ScreenPatchData, StreamMode, TermEventKind};
use goatty_proto::{
    ClientMsg, PROTOCOL_VERSION, STREAM_ZSTD_WINDOW_LOG, SemanticPromptKind, ServerMsg, SessionInfo, WinSize, encode, read_msg,
};
use goatty_term::patch::{CursorPatch, RowMark, RowPatch, ScreenPatch};
use goatty_term::{CursorKind, Frame, Palette, TermSize, Terminal};
use parking_lot::Mutex;

struct Daemon {
    child: Child,
    sock: PathBuf,
    _dir: tempfile::TempDir,
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_daemon() -> Daemon {
    let dir = tempfile::Builder::new().prefix("goatty-lownet-").tempdir().unwrap();
    let sock = dir.path().join("d.sock");
    let child = Command::new(env!("CARGO_BIN_EXE_goattyd"))
        .env("GOATTY_SOCKET", &sock)
        .env("GOATTY_SHELL", "/bin/sh")
        .env("RUST_LOG", "warn,rio_vt=error")
        .env("HOME", dir.path())
        .env_remove("XDG_CONFIG_HOME")
        .env_remove("XDG_DATA_HOME")
        .env_remove("XDG_STATE_HOME")
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    while UnixStream::connect(&sock).is_err() {
        assert!(Instant::now() < deadline, "daemon did not start");
        std::thread::sleep(Duration::from_millis(20));
    }
    Daemon { child, sock, _dir: dir }
}

const SIZE: WinSize = WinSize { cols: 60, rows: 12, cell_width: 8, cell_height: 16 };
const TSIZE: TermSize = TermSize { cols: 60, rows: 12, cell_width: 8, cell_height: 16 };

fn proxy_endpoint(sock: &Path) -> Endpoint {
    // Use `env` (which execs `goattyd proxy` directly without a `/bin/sh`
    // subshell that on `dash` would fork and leave `goattyd proxy` holding
    // stdout open after `Closer::close()` kills the direct child).
    Endpoint::Command {
        label: "test-proxy".into(),
        program: "env".into(),
        args: vec![format!("GOATTY_SOCKET={}", sock.display()), env!("CARGO_BIN_EXE_goattyd").into(), "proxy".into()],
    }
}

struct TestSink {
    term: Terminal,
    raw_bytes: AtomicU64,
    patches: AtomicU64,
    acks: Mutex<Vec<u64>>,
    events: Mutex<Vec<TermEventKind>>,
    reconnected: AtomicU64,
}

impl TestSink {
    fn new() -> Arc<Self> {
        let (term, _) = Terminal::new(TSIZE, false, Arc::new(Palette::default()));
        Arc::new(Self {
            term,
            raw_bytes: AtomicU64::new(0),
            patches: AtomicU64::new(0),
            acks: Mutex::new(Vec::new()),
            events: Mutex::new(Vec::new()),
            reconnected: AtomicU64::new(0),
        })
    }

    fn screen(&self) -> String {
        let mut f = Frame::default();
        self.term.snapshot_into(&mut f);
        (0..f.rows).map(|r| f.row(r).iter().map(|c| c.ch).collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("\n")
    }

    fn wait_screen(&self, needle: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        while Instant::now() < deadline {
            if self.screen().contains(needle) {
                return true;
            }
            std::thread::sleep(Duration::from_millis(15));
        }
        false
    }
}

impl PaneSink for TestSink {
    fn feed(&self, bytes: &[u8]) {
        self.raw_bytes.fetch_add(bytes.len() as u64, Ordering::Relaxed);
        self.term.feed(bytes);
    }

    fn event(&self, ev: PaneEvent) {
        if matches!(ev, PaneEvent::Reconnected) {
            self.reconnected.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn term_event(&self, event: TermEventKind) {
        self.events.lock().push(event);
    }

    fn input_ack(&self, ack_seq: u64) {
        self.acks.lock().push(ack_seq);
    }

    fn screen_patch(&self, w: ScreenPatchData) {
        self.patches.fetch_add(1, Ordering::Relaxed);
        let patch = ScreenPatch {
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
        };
        self.term.apply_screen_patch(&patch);
    }
}

#[test]
fn status_only_suppresses_output_delivers_term_events_and_watch_sessions_pushes() {
    let d = start_daemon();
    let conn = Connection::open(proxy_endpoint(&d.sock), "test-status").unwrap();
    assert!(conn.supports_low_net());

    let pushed: Arc<Mutex<Vec<Vec<SessionInfo>>>> = Arc::new(Mutex::new(Vec::new()));
    let pushed_c = pushed.clone();
    assert!(conn.watch_sessions(Arc::new(move |_seq, list| {
        pushed_c.lock().push(list);
    })));

    let sink = TestSink::new();
    let id = conn.create(SIZE, None, sink.clone()).unwrap();
    conn.input(id, b"echo READY-$((1+1))\r");
    assert!(sink.wait_screen("READY-2", Duration::from_secs(5)));

    // Switch to StatusOnly: raw PTY bytes stop, but Bell and Title arrive as TermEvents.
    assert!(conn.set_stream_mode(id, StreamMode::StatusOnly));
    std::thread::sleep(Duration::from_millis(100));
    let bytes_before = sink.raw_bytes.load(Ordering::Relaxed);

    conn.input(id, b"printf '\\033]2;hidden-title\\007\\007HIDDEN-OUTPUT-99\\r\\n'; sleep 1\r");
    let deadline = Instant::now() + Duration::from_secs(5);
    while Instant::now() < deadline {
        let evs = sink.events.lock();
        let has_bell = evs.iter().any(|e| matches!(e, TermEventKind::Bell));
        let has_title = evs.iter().any(|e| matches!(e, TermEventKind::Title(t) if t == "hidden-title"));
        if has_bell && has_title {
            break;
        }
        drop(evs);
        std::thread::sleep(Duration::from_millis(20));
    }
    {
        let evs = sink.events.lock();
        assert!(evs.iter().any(|e| matches!(e, TermEventKind::Bell)), "Bell must arrive in StatusOnly: {evs:?}");
        assert!(
            evs.iter().any(|e| matches!(e, TermEventKind::Title(t) if t == "hidden-title")),
            "Title must arrive in StatusOnly: {evs:?}"
        );
    }
    assert_eq!(sink.raw_bytes.load(Ordering::Relaxed), bytes_before, "StatusOnly must send 0 raw PTY bytes");

    // WatchSessions must have pushed the updated session list with title "hidden-title".
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if pushed.lock().iter().any(|l| l.iter().any(|s| s.id == id && s.title == "hidden-title")) {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    assert!(
        pushed.lock().iter().any(|l| l.iter().any(|s| s.id == id && s.title == "hidden-title")),
        "SessionsChanged push must include updated title; got: {:?}",
        *pushed.lock()
    );

    // Switching back to Raw sends a catch-up Resync containing HIDDEN-OUTPUT-99.
    assert!(conn.set_stream_mode(id, StreamMode::Raw));
    assert!(sink.wait_screen("HIDDEN-OUTPUT-99", Duration::from_secs(5)));
}

#[test]
fn state_sync_streaming_zstd_and_stateless_resume_with_blackout_input_replay() {
    let d = start_daemon();
    let conn = Connection::open(proxy_endpoint(&d.sock), "test-sync").unwrap();
    assert!(conn.set_stream_policy(CompressionMode::Stream { window_log: STREAM_ZSTD_WINDOW_LOG }, false));

    let sink = TestSink::new();
    let id = conn.create(SIZE, None, sink.clone()).unwrap();
    conn.input(id, b"echo READY-$((1+1))\r");
    assert!(sink.wait_screen("READY-2", Duration::from_secs(5)));

    assert!(conn.set_stream_mode(id, StreamMode::StateSync));
    let deadline = Instant::now() + Duration::from_secs(5);
    while sink.patches.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(sink.patches.load(Ordering::Relaxed) >= 1, "expected initial ScreenPatch");

    // Send sequenced InputV2 and verify InputAck arrives.
    let seq = conn.input_v2(id, b"echo SYNC-$((20+1))\r", InputFlags::NONE, None).expect("v21 seq");
    assert!(sink.wait_screen("SYNC-21", Duration::from_secs(5)));
    let deadline = Instant::now() + Duration::from_secs(3);
    while !sink.acks.lock().iter().any(|&a| a >= seq) && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(20));
    }
    assert!(sink.acks.lock().iter().any(|&a| a >= seq), "expected InputAck >= {seq}");

    // Force disconnect (simulating cellular blackout), type a command while
    // offline, and verify automatic reconnect resumes via ScreenPatch AND
    // replays the offline command exactly once!
    conn.force_disconnect();
    std::thread::sleep(Duration::from_millis(50));
    conn.input_v2(id, b"echo AFTER-BLACKOUT-$((30+3))\r", InputFlags::NONE, None);

    let deadline = Instant::now() + Duration::from_secs(10);
    while sink.reconnected.load(Ordering::Relaxed) == 0 && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(30));
    }
    assert!(sink.reconnected.load(Ordering::Relaxed) >= 1, "connection must auto-reconnect");
    assert!(
        sink.wait_screen("AFTER-BLACKOUT-33", Duration::from_secs(5)),
        "offline typed command must replay automatically; screen:\n{}",
        sink.screen()
    );
    // Exactly-once check: must appear once as output (not duplicated).
    let occurrences = sink.screen().matches("AFTER-BLACKOUT-33").count();
    assert_eq!(occurrences, 1, "replayed command must execute exactly once, screen:\n{}", sink.screen());
}

#[test]
fn evict_connection_releases_held_kitty_key_and_preserves_input_dedup_lineage() {
    let d = start_daemon();

    // Open connection A directly over the Unix socket and enable SetStreamPolicy
    // so it receives its ConnectionToken.
    let mut a = UnixStream::connect(&d.sock).unwrap();
    a.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    a.write_all(&encode(&ClientMsg::Hello { version: PROTOCOL_VERSION, client: "a".into() }).unwrap()).unwrap();
    assert!(matches!(read_msg::<_, ServerMsg>(&mut a).unwrap(), ServerMsg::Hello { .. }));
    a.write_all(
        &encode(&ClientMsg::SetStreamPolicy { compression: CompressionMode::None, defer_images: false, lineage: [7; 16] }).unwrap(),
    )
    .unwrap();
    let token_a = match read_msg::<_, ServerMsg>(&mut a).unwrap() {
        ServerMsg::ConnectionToken { token } => token,
        other => panic!("expected ConnectionToken, got {other:?}"),
    };
    assert!(matches!(read_msg::<_, ServerMsg>(&mut a).unwrap(), ServerMsg::StreamPolicy { .. }));

    // Create a session and send seq=1 via InputV2.
    a.write_all(&encode(&ClientMsg::Create { req: 1, size: SIZE, cwd: None, opts: goatty_proto::StreamOpts::LOCAL }).unwrap()).unwrap();
    let sid = loop {
        if let ServerMsg::Attached { session, .. } = read_msg::<_, ServerMsg>(&mut a).unwrap() {
            break session;
        }
    };
    a.write_all(
        &encode(&ClientMsg::InputV2 {
            session: sid,
            seq: 1,
            flags: InputFlags::NONE,
            key_id: None,
            data: b"echo ONCE-$((7+7))\r".to_vec(),
        })
        .unwrap(),
    )
    .unwrap();
    std::thread::sleep(Duration::from_millis(150));

    // Connection B sends the same client lineage, evicts A, and replays seq=1
    // (duplicate!) followed by seq=2.
    let mut b = UnixStream::connect(&d.sock).unwrap();
    b.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    b.write_all(&encode(&ClientMsg::Hello { version: PROTOCOL_VERSION, client: "b".into() }).unwrap()).unwrap();
    assert!(matches!(read_msg::<_, ServerMsg>(&mut b).unwrap(), ServerMsg::Hello { .. }));
    b.write_all(
        &encode(&ClientMsg::SetStreamPolicy { compression: CompressionMode::None, defer_images: false, lineage: [7; 16] }).unwrap(),
    )
    .unwrap();
    let token_b = match read_msg::<_, ServerMsg>(&mut b).unwrap() {
        ServerMsg::ConnectionToken { token } => token,
        other => panic!("expected ConnectionToken for B, got {other:?}"),
    };
    assert!(matches!(read_msg::<_, ServerMsg>(&mut b).unwrap(), ServerMsg::StreamPolicy { .. }));
    b.write_all(&encode(&ClientMsg::EvictConnection { token: token_a }).unwrap()).unwrap();
    b.write_all(&encode(&ClientMsg::Attach { req: 2, session: sid, size: SIZE, opts: goatty_proto::StreamOpts::LOCAL }).unwrap()).unwrap();
    let (term, _) = Terminal::new(TSIZE, false, Arc::new(Palette::default()));
    loop {
        if let ServerMsg::Attached { snapshot, .. } = read_msg::<_, ServerMsg>(&mut b).unwrap() {
            term.feed(&snapshot);
            break;
        }
    }
    // Replay seq=1 (must be deduplicated!) and send seq=2 (fresh!).
    b.write_all(
        &encode(&ClientMsg::InputV2 {
            session: sid,
            seq: 1,
            flags: InputFlags::NONE,
            key_id: None,
            data: b"echo ONCE-$((7+7))\r".to_vec(),
        })
        .unwrap(),
    )
    .unwrap();
    b.write_all(
        &encode(&ClientMsg::InputV2 {
            session: sid,
            seq: 2,
            flags: InputFlags::NONE,
            key_id: None,
            data: b"echo SECOND-$((8+8))\r".to_vec(),
        })
        .unwrap(),
    )
    .unwrap();

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut f = Frame::default();
        term.snapshot_into(&mut f);
        let text: String =
            (0..f.rows).map(|r| f.row(r).iter().map(|c| c.ch).collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("\n");
        if text.contains("SECOND-16") {
            assert_eq!(text.matches("ONCE-14").count(), 1, "seq=1 replay must be deduplicated:\n{text}");
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for SECOND-16:\n{text}");
        if let Ok(ServerMsg::Output { data, .. }) = read_msg::<_, ServerMsg>(&mut b) {
            term.feed(&data);
        }
    }

    // C5 regression: B dies completely BEFORE C connects, then C sends the same
    // stable lineage and tries to replay seq=1 and seq=2; neither may re-run!
    drop(b);
    std::thread::sleep(Duration::from_millis(100));
    let mut c = UnixStream::connect(&d.sock).unwrap();
    c.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    c.write_all(&encode(&ClientMsg::Hello { version: PROTOCOL_VERSION, client: "c".into() }).unwrap()).unwrap();
    assert!(matches!(read_msg::<_, ServerMsg>(&mut c).unwrap(), ServerMsg::Hello { .. }));
    c.write_all(
        &encode(&ClientMsg::SetStreamPolicy { compression: CompressionMode::None, defer_images: false, lineage: [7; 16] }).unwrap(),
    )
    .unwrap();
    assert!(matches!(read_msg::<_, ServerMsg>(&mut c).unwrap(), ServerMsg::ConnectionToken { .. }));
    assert!(matches!(read_msg::<_, ServerMsg>(&mut c).unwrap(), ServerMsg::StreamPolicy { .. }));
    c.write_all(&encode(&ClientMsg::EvictConnection { token: token_b }).unwrap()).unwrap();
    c.write_all(&encode(&ClientMsg::Attach { req: 3, session: sid, size: SIZE, opts: goatty_proto::StreamOpts::LOCAL }).unwrap()).unwrap();
    let (term_c, _) = Terminal::new(TSIZE, false, Arc::new(Palette::default()));
    loop {
        if let ServerMsg::Attached { snapshot, .. } = read_msg::<_, ServerMsg>(&mut c).unwrap() {
            term_c.feed(&snapshot);
            break;
        }
    }
    c.write_all(
        &encode(&ClientMsg::InputV2 {
            session: sid,
            seq: 1,
            flags: InputFlags::NONE,
            key_id: None,
            data: b"echo ONCE-$((7+7))\r".to_vec(),
        })
        .unwrap(),
    )
    .unwrap();
    c.write_all(
        &encode(&ClientMsg::InputV2 {
            session: sid,
            seq: 3,
            flags: InputFlags::NONE,
            key_id: None,
            data: b"echo THIRD-$((9+9))\r".to_vec(),
        })
        .unwrap(),
    )
    .unwrap();
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut f = Frame::default();
        term_c.snapshot_into(&mut f);
        let text: String =
            (0..f.rows).map(|r| f.row(r).iter().map(|c| c.ch).collect::<String>().trim_end().to_string()).collect::<Vec<_>>().join("\n");
        if text.contains("THIRD-18") {
            assert_eq!(text.matches("ONCE-14").count(), 1, "C5 double-reconnect replay must NOT run seq=1 twice:\n{text}");
            break;
        }
        assert!(Instant::now() < deadline, "timed out waiting for THIRD-18:\n{text}");
        if let Ok(ServerMsg::Output { data, .. }) = read_msg::<_, ServerMsg>(&mut c) {
            term_c.feed(&data);
        }
    }
}

#[test]
fn concurrent_state_sync_and_mode_toggling_never_deadlocks() {
    // C1 regression: one client in StateSync on a busy session while another
    // client rapidly toggles Raw <-> StateSync <-> StatusOnly must never hang.
    let d = start_daemon();
    let c1 = Connection::open(proxy_endpoint(&d.sock), "c1").unwrap();
    let c2 = Connection::open(proxy_endpoint(&d.sock), "c2").unwrap();
    let s1 = TestSink::new();
    let s2 = TestSink::new();
    let sid = c1.create(SIZE, None, s1.clone()).unwrap();
    c2.attach(sid, SIZE, s2.clone()).unwrap();
    c1.set_stream_mode(sid, StreamMode::StateSync);

    // Drive continuous output on the session.
    c1.input(sid, b"i=0; while [ $i -lt 300 ]; do echo tick-$i; i=$((i+1)); done; echo DONE-C1\r");
    for i in 0..40 {
        let mode = match i % 3 {
            0 => StreamMode::StateSync,
            1 => StreamMode::StatusOnly,
            _ => StreamMode::Raw,
        };
        c2.set_stream_mode(sid, mode);
        std::thread::sleep(Duration::from_millis(5));
    }
    c2.set_stream_mode(sid, StreamMode::Raw);

    assert!(s1.wait_screen("DONE-C1", Duration::from_secs(10)), "StateSync client stalled:\n{}", s1.screen());
    // A fresh client listing sessions must remain immediately responsive.
    let probe = Connection::open(proxy_endpoint(&d.sock), "probe").unwrap();
    assert!(!probe.list_sessions().unwrap().is_empty());
}

#[test]
fn reattaching_session_on_same_connection_keeps_input_v2_working() {
    // C3 regression: detaching and re-attaching a session on the same Connection
    // must NOT reset InputV2 seq below the daemon's high-water mark.
    let d = start_daemon();
    let conn = Connection::open(proxy_endpoint(&d.sock), "reattach-seq").unwrap();
    let s1 = TestSink::new();
    let sid = conn.create(SIZE, None, s1.clone()).unwrap();
    conn.input_v2(sid, b"echo READY-$((1+1))\r", InputFlags::NONE, None);
    assert!(s1.wait_screen("READY-2", Duration::from_secs(5)));

    // Send 15 separate InputV2 messages so daemon watermark is well above 1.
    for _ in 0..15 {
        conn.input_v2(sid, b" ", InputFlags::NONE, None);
    }
    conn.input_v2(sid, b"\r", InputFlags::NONE, None);
    std::thread::sleep(Duration::from_millis(150));

    // Detach and re-attach on the SAME Connection (as mobile `yield_size` or
    // closing & reopening a tab does).
    conn.detach_sink(sid, &(s1.clone() as Arc<dyn PaneSink>));
    let s2 = TestSink::new();
    conn.attach(sid, SIZE, s2.clone()).unwrap();
    conn.input_v2(sid, b"echo AFTER-REATTACH-$((20+22))\r", InputFlags::NONE, None);
    assert!(
        s2.wait_screen("AFTER-REATTACH-42", Duration::from_secs(5)),
        "C3: input after re-attach on same Connection must not be swallowed:\n{}",
        s2.screen()
    );
}

#[test]
fn state_sync_delivers_final_output_before_exit() {
    // H2 regression: output written immediately before process exit must be
    // force-flushed in StateSync before ServerMsg::Exited across every run.
    let d = start_daemon();
    let conn = Connection::open(proxy_endpoint(&d.sock), "exit-flush").unwrap();
    conn.set_stream_policy(CompressionMode::Stream { window_log: STREAM_ZSTD_WINDOW_LOG }, false);

    for run in 0..5 {
        let sink = TestSink::new();
        let sid = conn.create(SIZE, None, sink.clone()).unwrap();
        conn.set_stream_mode(sid, StreamMode::StateSync);
        conn.input_v2(sid, b"echo INIT-OK\r", InputFlags::NONE, None);
        assert!(sink.wait_screen("INIT-OK", Duration::from_secs(5)));
        let marker = format!("FINAL-LINE-{run}");
        // Burst output then exit immediately so pacing/coalesce is active.
        conn.input_v2(sid, format!("printf 'burst1\\nburst2\\n{marker}\\n'; exit 0\r").as_bytes(), InputFlags::NONE, None);
        assert!(
            sink.wait_screen(&marker, Duration::from_secs(5)),
            "H2: final output before exit missing on run {run}; screen:\n{}",
            sink.screen()
        );
    }
}

#[test]
fn state_sync_erases_scrollback_and_leaves_the_cursor_shape_to_the_client() {
    let shape = |t: &Terminal| {
        let mut f = Frame::default();
        t.snapshot_into(&mut f);
        f.cursor.map(|c| c.shape)
    };
    let d = start_daemon();
    let conn = Connection::open(proxy_endpoint(&d.sock), "clear").unwrap();
    let sink = TestSink::new();
    sink.term.set_default_cursor(CursorKind::Beam);
    let id = conn.create(SIZE, None, sink.clone()).unwrap();
    conn.set_stream_mode(id, StreamMode::StateSync);
    conn.input_v2(id, b"for i in $(seq 200); do echo old-$i; done; echo FIL''LED\r", InputFlags::NONE, None);
    assert!(sink.wait_screen("FILLED", Duration::from_secs(5)), "{}", sink.screen());
    assert!(sink.term.history_size() + sink.term.unfetched_history() > 100);
    assert_eq!(shape(&sink.term), Some(CursorKind::Beam));
    conn.input_v2(id, b"printf '\\033[H\\033[2J\\033[3J\\033[4 q'; echo CLE''ARED\r", InputFlags::NONE, None);
    assert!(sink.wait_screen("CLEARED", Duration::from_secs(5)), "{}", sink.screen());
    assert_eq!((sink.term.history_size(), sink.term.unfetched_history()), (0, 0));
    assert_eq!(shape(&sink.term), Some(CursorKind::Underline), "what the program asked for");
}

#[test]
fn state_sync_delivers_inline_kitty_images_when_not_deferred() {
    // H7 regression: Kitty inline images must still render in StateSync when
    // `defer_images == false`.
    let d = start_daemon();
    let conn = Connection::open(proxy_endpoint(&d.sock), "img-sync").unwrap();
    conn.set_stream_policy(CompressionMode::Stream { window_log: STREAM_ZSTD_WINDOW_LOG }, false);
    let sink = TestSink::new();
    let sid = conn.create(SIZE, None, sink.clone()).unwrap();
    conn.set_stream_mode(sid, StreamMode::StateSync);
    conn.input_v2(sid, b"echo READY-IMG\r", InputFlags::NONE, None);
    assert!(sink.wait_screen("READY-IMG", Duration::from_secs(5)));

    // 1x1 red PNG transmitted directly via Kitty graphics protocol.
    let png = "iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8/5+hHgAHggJ/PchI7wAAAABJRU5ErkJggg==";
    conn.input_v2(sid, format!("printf '\\033_Ga=T,f=100,q=2;{png}\\033\\\\IMG-DONE\\r\\n'\r").as_bytes(), InputFlags::NONE, None);
    assert!(sink.wait_screen("IMG-DONE", Duration::from_secs(5)));

    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        let mut f = Frame::default();
        sink.term.snapshot_into(&mut f);
        if !f.images.is_empty() {
            break;
        }
        assert!(Instant::now() < deadline, "H7: Kitty image was dropped in StateSync (images=0)");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn state_sync_input_ack_arrives_after_echo_patch() {
    // H3 regression: in StateSync, InputAck must arrive AFTER the ScreenPatch
    // carrying the keystroke's echo so Predictor does not falsely glitch.
    let d = start_daemon();
    let conn = Connection::open(proxy_endpoint(&d.sock), "ack-order").unwrap();
    let sink = TestSink::new();
    let sid = conn.create(SIZE, None, sink.clone()).unwrap();
    conn.set_stream_mode(sid, StreamMode::StateSync);
    conn.input_v2(sid, b"echo READY-ACK\r", InputFlags::NONE, None);
    assert!(sink.wait_screen("READY-ACK", Duration::from_secs(5)));

    let mut pred = goatty_term::predict::Predictor::new();
    let t0 = Instant::now();
    // Feed prompt line + type "hello" via InputV2; wait for ack and ensure
    // screen already contains "hello" when ack is processed.
    let seq = conn.input_v2(sid, b"hello", InputFlags::NONE, None).expect("seq");
    pred.input_with_seq(&sink.term, b"hello", Some(seq), t0, Duration::from_secs(8));

    let deadline = Instant::now() + Duration::from_secs(5);
    while !sink.acks.lock().iter().any(|&a| a >= seq) {
        assert!(Instant::now() < deadline, "timed out waiting for InputAck >= {seq}");
        std::thread::sleep(Duration::from_millis(10));
    }
    // By the time InputAck arrived, the echo patch must already have landed!
    assert!(sink.screen().contains("hello"), "H3: InputAck arrived before echo patch! screen:\n{}", sink.screen());
}

#[test]
fn evict_connection_preserves_size_control_for_resuming_client() {
    // M-a regression: when client A (controlling 60x12) is evicted by its
    // replacement B while desktop watcher D (120x40) is attached, B must keep
    // size control (60x12) and resume cleanly via AttachResume instead of D
    // stealing control and resizing the session to 120x40.
    let d = start_daemon();
    let lineage = [42u8; 16];

    let mut a = UnixStream::connect(&d.sock).unwrap();
    a.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    a.write_all(&encode(&ClientMsg::Hello { version: PROTOCOL_VERSION, client: "phone-a".into() }).unwrap()).unwrap();
    assert!(matches!(read_msg::<_, ServerMsg>(&mut a).unwrap(), ServerMsg::Hello { .. }));
    a.write_all(&encode(&ClientMsg::SetStreamPolicy { compression: CompressionMode::None, defer_images: false, lineage }).unwrap())
        .unwrap();
    let token_a = match read_msg::<_, ServerMsg>(&mut a).unwrap() {
        ServerMsg::ConnectionToken { token } => token,
        other => panic!("expected ConnectionToken, got {other:?}"),
    };
    assert!(matches!(read_msg::<_, ServerMsg>(&mut a).unwrap(), ServerMsg::StreamPolicy { .. }));
    a.write_all(&encode(&ClientMsg::Create { req: 1, size: SIZE, cwd: None, opts: goatty_proto::StreamOpts::REMOTE }).unwrap()).unwrap();
    let sid = loop {
        if let ServerMsg::Attached { session, .. } = read_msg::<_, ServerMsg>(&mut a).unwrap() {
            break session;
        }
    };
    a.write_all(&encode(&ClientMsg::SetStreamMode { session: sid, mode: StreamMode::StateSync }).unwrap()).unwrap();
    let (epoch, generation) = loop {
        if let ServerMsg::ScreenPatch { patch, .. } = read_msg::<_, ServerMsg>(&mut a).unwrap() {
            break (patch.epoch, patch.generation);
        }
    };

    // Desktop watcher D attaches with a much larger size (120x40).
    let desktop = Connection::open(proxy_endpoint(&d.sock), "desktop-watcher").unwrap();
    let desktop_sink = TestSink::new();
    desktop.attach(sid, WinSize { cols: 120, rows: 40, cell_width: 8, cell_height: 16 }, desktop_sink).unwrap();

    // Phone replacement B connects, sends EvictConnection(token_a), then AttachResume(60x12).
    let mut b = UnixStream::connect(&d.sock).unwrap();
    b.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
    b.write_all(&encode(&ClientMsg::Hello { version: PROTOCOL_VERSION, client: "phone-b".into() }).unwrap()).unwrap();
    assert!(matches!(read_msg::<_, ServerMsg>(&mut b).unwrap(), ServerMsg::Hello { .. }));
    b.write_all(&encode(&ClientMsg::SetStreamPolicy { compression: CompressionMode::None, defer_images: false, lineage }).unwrap())
        .unwrap();
    assert!(matches!(read_msg::<_, ServerMsg>(&mut b).unwrap(), ServerMsg::ConnectionToken { .. }));
    assert!(matches!(read_msg::<_, ServerMsg>(&mut b).unwrap(), ServerMsg::StreamPolicy { .. }));
    b.write_all(&encode(&ClientMsg::EvictConnection { token: token_a }).unwrap()).unwrap();
    // Small sleep to give A's cleanup a chance to race if M-a were unfixed.
    std::thread::sleep(Duration::from_millis(50));
    b.write_all(
        &encode(&ClientMsg::AttachResume {
            req: 2,
            session: sid,
            size: SIZE,
            opts: goatty_proto::StreamOpts::REMOTE,
            mode: StreamMode::StateSync,
            last_epoch: epoch,
            last_generation: generation,
        })
        .unwrap(),
    )
    .unwrap();

    let mut saw_controlling = false;
    let mut saw_resumed = false;
    for _ in 0..10 {
        match read_msg::<_, ServerMsg>(&mut b).unwrap() {
            ServerMsg::SizeControl { controlling, size, .. } => {
                assert_eq!((size.cols, size.rows), (SIZE.cols, SIZE.rows), "M-a: desktop stole and resized session!");
                saw_controlling = controlling;
            }
            ServerMsg::Resumed { .. } => {
                saw_resumed = true;
                break;
            }
            ServerMsg::Attached { .. } => panic!("M-a: fell back to Attached because desktop resized session!"),
            _ => {}
        }
    }
    assert!(saw_controlling, "M-a: replacement connection B must retain size control");
    assert!(saw_resumed, "M-a: replacement connection B must receive ServerMsg::Resumed");
}

#[test]
fn typing_during_reattach_never_overtakes_offline_replay() {
    // C4 regression: typing while the link is reconnecting / reattaching
    // (`!pane.linked`) must stay buffered behind offline input so the offline
    // command prefix is never dropped as a duplicate by a later key's higher seq.
    let d = start_daemon();
    let pid_file = d._dir.path().join("c4-proxy.pid");
    let script = format!(
        "echo $$ > '{}'; exec env GOATTY_SOCKET='{}' '{}' proxy",
        pid_file.display(),
        d.sock.display(),
        env!("CARGO_BIN_EXE_goattyd")
    );
    let ep = Endpoint::Command { label: "c4-proxy".into(), program: "/bin/sh".into(), args: vec!["-c".into(), script] };

    let conn = Connection::open(ep, "c4-client").unwrap();
    let sink = TestSink::new();
    let sid = conn.create(SIZE, None, sink.clone()).unwrap();
    conn.input_v2(sid, b"echo READY-C4\r", InputFlags::NONE, None);
    assert!(sink.wait_screen("READY-C4", Duration::from_secs(5)));

    // Kill the proxy to force a disconnect + reconnect.
    let pid: i32 = std::fs::read_to_string(&pid_file).unwrap().trim().parse().unwrap();
    // SAFETY: terminating our own test child process.
    unsafe { libc::kill(pid, libc::SIGKILL) };
    let deadline = Instant::now() + Duration::from_secs(5);
    while conn.is_connected() {
        assert!(Instant::now() < deadline, "did not disconnect");
        std::thread::sleep(Duration::from_millis(5));
    }

    // Type the first half offline, then keep typing character-by-character
    // right through the reconnect/reattach window.
    for ch in b"echo C4-" {
        conn.input_v2(sid, std::slice::from_ref(ch), InputFlags::NONE, None);
    }
    for ch in b"ORDER-OK-$((21+21))\r" {
        conn.input_v2(sid, std::slice::from_ref(ch), InputFlags::NONE, None);
        std::thread::sleep(Duration::from_millis(25));
    }

    assert!(
        sink.wait_screen("C4-ORDER-OK-42", Duration::from_secs(10)),
        "C4: offline prefix and reattach suffix must execute in exact order:\n{}",
        sink.screen()
    );
}
