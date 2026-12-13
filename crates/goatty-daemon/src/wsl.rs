//! `goattyd wsl-keep`: keeps a WSL distribution running while goattyd
//! serves there (#452).
//!
//! WSL stops a distribution, and every process in it, a few seconds after
//! the last `wsl.exe` attached to it exits. goatty on Windows therefore runs
//! this command in a `wsl.exe` of its own that outlives the window
//! (`goatty_client::wsl::keep`): it starts the daemon when none answers on
//! the socket, prints [`goatty_client::wsl::KEEP_READY`] once one does, and
//! then stays for as long as a goattyd serves the socket. A restart
//! (re-exec, sessions kept) closes the connection for a moment; the keeper
//! connects again. `goattyd stop` ends it, and the distribution stops as
//! WSL decides.
//!
//! One keeper per socket: a second one (every connect from goatty starts
//! one) finds the first holding the lock, makes sure the daemon is up,
//! says so and leaves.
//!
//! goatty updates goattyd in the distribution like on any host: it installs
//! the new build and restarts the daemon in place. The keeper notices on its
//! next connection that the daemon now runs a newer build and becomes that
//! build too (`exec`), so it never keeps an old binary in use: the next
//! install can delete it, and the keeper's own fixes arrive with the update.

use std::io::{Read, Write};
use std::path::Path;
use std::time::{Duration, Instant};

use anyhow::{Context, Result};

/// How long a keeper waits for the daemon to answer again (after a
/// restart) before it lets the distribution go.
const RECONNECT: Duration = Duration::from_secs(15);

/// `goattyd wsl-keep`.
pub fn keep() -> Result<()> {
    let dir = goatty_proto::runtime_dir();
    std::fs::create_dir_all(&dir).with_context(|| format!("create {}", dir.display()))?;
    let lock = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .truncate(false)
        .open(dir.join("wsl-keep.lock"))
        .context("open the keeper's lock")?;
    let first = lock.try_lock().is_ok();
    drop(goatty_client::connect_or_spawn_daemon(std::env::current_exe().ok())?);
    announce()?;
    if first {
        hold(&goatty_proto::socket_path(), RECONNECT);
    }
    Ok(())
}

/// Tell goatty the daemon is up. It stops reading then, so nothing may write
/// to stdout or stderr again.
fn announce() -> Result<()> {
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", goatty_client::wsl::KEEP_READY)?;
    out.flush()?;
    drop(out);
    quiet_stdio();
    Ok(())
}

#[cfg(unix)]
fn quiet_stdio() {
    use std::os::fd::AsRawFd;
    let Ok(null) = std::fs::OpenOptions::new().read(true).write(true).open("/dev/null") else { return };
    for fd in [1, 2] {
        // SAFETY: `null` is an open descriptor; dup2 onto stdout/stderr
        // replaces them atomically, and nothing holds Rust handles to the
        // old ones.
        unsafe { libc::dup2(null.as_raw_fd(), fd) };
    }
}

#[cfg(not(unix))]
fn quiet_stdio() {}

/// Stay while a goattyd serves `socket`: one connection that never speaks
/// (the daemon doesn't reap silent connections that never pinged) ends
/// when the daemon does or re-executes itself; then connect again, for up
/// to `reconnect`.
fn hold(socket: &Path, reconnect: Duration) {
    loop {
        let Some(mut stream) = connect_within(socket, reconnect) else {
            log::info!("goattyd is gone; letting the distribution stop");
            return;
        };
        #[cfg(target_os = "linux")]
        if let Some(newer) = newer_daemon(&stream, socket) {
            // The connection closes with this program (close-on-exec).
            become_keeper(&newer);
        }
        let mut buf = [0u8; 256];
        while matches!(stream.read(&mut buf), Ok(n) if n > 0) {}
    }
}

/// The daemon's program on `stream`, when it's a newer goattyd than this
/// one (after an update and restart). Only a newer build: it knows
/// `wsl-keep` too, while an older one might not and the keeper would end.
#[cfg(target_os = "linux")]
fn newer_daemon(stream: &goatty_client::LocalStream, socket: &Path) -> Option<std::path::PathBuf> {
    let pid = stream.peer_owner_pid(socket).ok()?;
    let exe = std::fs::read_link(format!("/proc/{pid}/exe")).ok()?;
    let ours = std::fs::read_link("/proc/self/exe").ok()?;
    if exe == ours || !exe.is_file() {
        return None;
    }
    let theirs = version_of(exe.file_name()?.to_str()?)?;
    goatty_client::remote::is_older_version(env!("CARGO_PKG_VERSION"), theirs).then_some(exe)
}

/// The version in an installed goattyd's file name (`goattyd-0.4.5-p18`,
/// [`goatty_client::remote::binary_name`]).
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
fn version_of(file_name: &str) -> Option<&str> {
    let rest = file_name.strip_prefix("goattyd-")?;
    let (version, protocol) = rest.rsplit_once("-p")?;
    (!version.is_empty() && !protocol.is_empty() && protocol.bytes().all(|b| b.is_ascii_digit())).then_some(version)
}

/// Go on as `exe wsl-keep`: the lock is released with this program and the
/// new one takes it (or finds another keeper and leaves). Only returns when
/// the exec failed; this keeper then holds on as it is.
#[cfg(target_os = "linux")]
fn become_keeper(exe: &Path) {
    use std::os::unix::process::CommandExt;
    log::info!("goattyd was updated: the keeper continues as {}", exe.display());
    let err = std::process::Command::new(exe).arg("wsl-keep").exec();
    log::warn!("couldn't run {} as the keeper: {err}", exe.display());
}

fn connect_within(socket: &Path, within: Duration) -> Option<goatty_client::LocalStream> {
    let deadline = Instant::now() + within;
    loop {
        if let Ok(s) = goatty_client::LocalStream::connect(socket) {
            return Some(s);
        }
        if Instant::now() >= deadline {
            return None;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
}

#[cfg(test)]
mod version_tests {
    use super::version_of;

    #[test]
    fn reads_the_version_of_an_installed_goattyd() {
        assert_eq!(version_of("goattyd-0.4.5-rc.1-p18"), Some("0.4.5-rc.1"));
        assert_eq!(version_of(&goatty_client::remote::binary_name()), Some(env!("CARGO_PKG_VERSION")));
        assert_eq!(version_of("goattyd"), None);
        assert_eq!(version_of("goattyd-0.4.5-pre"), None);
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn holds_until_the_daemon_is_gone() {
        let dir = tempfile::tempdir().unwrap();
        let socket = dir.path().join("d.sock");
        let listener = goatty_client::LocalListener::bind(&socket).unwrap();
        let held = std::thread::spawn({
            let socket = socket.clone();
            move || hold(&socket, Duration::from_millis(500))
        });
        // A "restart": the first connection closes, a second one comes.
        drop(listener.accept().unwrap());
        let second = listener.accept().unwrap();
        std::thread::sleep(Duration::from_millis(100));
        assert!(!held.is_finished(), "the keeper stays while the daemon answers");
        drop(second);
        drop(listener);
        let _ = std::fs::remove_file(&socket);
        held.join().unwrap();
    }
}
