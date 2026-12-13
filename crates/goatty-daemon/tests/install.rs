#![cfg(unix)]
//! Updating goattyd through the connection itself (protocol v19,
//! `Platform` / `InstallDaemon`, then `Restart`): how goatty updates a host
//! it reaches over the tailnet, where there's no SSH to install with.

use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

use goatty_client::{Connection, Endpoint, remote};

struct TestDaemon {
    _dir: tempfile::TempDir,
    root: PathBuf,
    sock: PathBuf,
    child: Child,
}

impl Drop for TestDaemon {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn start_daemon() -> TestDaemon {
    let dir = tempfile::Builder::new().prefix("goatty-install-").tempdir().unwrap();
    let root = dir.path().canonicalize().unwrap();
    let sock = root.join("d.sock");
    let child = Command::new(env!("CARGO_BIN_EXE_goattyd"))
        .env("GOATTY_SOCKET", &sock)
        .env("GOATTY_SHELL", "/bin/sh")
        .env("RUST_LOG", "warn,rio_vt=error")
        .env("HOME", &root)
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
    TestDaemon { _dir: dir, root, sock, child }
}

/// Over `goattyd proxy`, as a remote client connects.
fn connect(d: &TestDaemon) -> std::sync::Arc<Connection> {
    let endpoint = Endpoint::Command {
        label: "test-proxy".into(),
        program: "env".into(),
        args: vec![
            format!("HOME={}", d.root.display()),
            format!("GOATTY_SOCKET={}", d.sock.display()),
            env!("CARGO_BIN_EXE_goattyd").into(),
            "proxy".into(),
        ],
    };
    Connection::open(endpoint, "install-test").unwrap()
}

/// A "goattyd" that only answers `--version`, `size` bytes or more.
fn fake_goattyd(dir: &Path, version: &str, size: usize) -> PathBuf {
    let path = dir.join(format!("fake-{version}"));
    let mut script = format!("#!/bin/sh\necho \"goattyd {version}\"\nexit 0\n");
    // Padding after `exit`: more than one upload part.
    script.push('#');
    script.push_str(&"x".repeat(size.saturating_sub(script.len())));
    script.push('\n');
    std::fs::write(&path, script).unwrap();
    path
}

#[test]
fn uploads_and_installs_a_build_through_the_connection() {
    let d = start_daemon();
    let conn = connect(&d);
    assert!(conn.supports_install());
    assert_eq!(conn.platform().unwrap(), format!("{}-{}", std::env::consts::ARCH, std::env::consts::OS));

    let bundled = fake_goattyd(&d.root, env!("CARGO_PKG_VERSION"), goatty_proto::INSTALL_CHUNK * 2 + 123);
    let path = conn.install_daemon(&bundled).unwrap();
    let bin = d.root.join(remote::BIN_DIR);
    assert_eq!(PathBuf::from(&path), bin.join(remote::binary_name()));
    assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(&bundled).unwrap(), "arrived whole");
    assert_eq!(std::fs::read_link(bin.join("goattyd")).unwrap(), PathBuf::from(remote::binary_name()));
    let leftovers: Vec<_> =
        std::fs::read_dir(&bin).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with('.')).collect();
    assert!(leftovers.is_empty(), "no temporary files left: {leftovers:?}");

    // A build that isn't the one announced is refused, and the connection goes on.
    let wrong = fake_goattyd(&d.root, "0.0.1", 100);
    let err = conn.install_daemon(&wrong).unwrap_err();
    assert!(format!("{err:#}").contains("unexpected goattyd version"), "{err:#}");
    assert_eq!(std::fs::read(&path).unwrap(), std::fs::read(&bundled).unwrap(), "the installed build stays");
    assert!(conn.list_sessions().is_ok());
}

struct Quiet;

impl goatty_client::PaneSink for Quiet {
    fn feed(&self, _: &[u8]) {}
    fn event(&self, _: goatty_client::PaneEvent) {}
}

#[test]
fn restarts_as_another_build_keeping_sessions() {
    let d = start_daemon();
    let conn = connect(&d);
    let pid = conn.daemon_pid();
    let size = goatty_proto::WinSize { cols: 80, rows: 24, cell_width: 8, cell_height: 16 };
    let session = conn.create(size, None, std::sync::Arc::new(Quiet)).unwrap();

    conn.restart_daemon(env!("CARGO_BIN_EXE_goattyd")).unwrap();
    conn.reconnect();
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        if conn.is_connected()
            && let Ok(list) = conn.list_sessions()
        {
            assert_eq!(conn.daemon_pid(), pid, "re-executed in place");
            assert!(list.iter().any(|s| s.id == session), "the session kept running");
            break;
        }
        assert!(Instant::now() < deadline, "the restarted goattyd didn't come back");
        std::thread::sleep(Duration::from_millis(50));
    }
}
