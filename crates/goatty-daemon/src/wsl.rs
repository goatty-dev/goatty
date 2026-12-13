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
//!
//! An empty goattyd lets the distribution go (#568): with no sessions and
//! no window connected for the host's `wsl.idle_minutes`, the daemon
//! exits ([`release_when_idle`]), the keeper finds nothing to reconnect to
//! and leaves, and WSL stops the distribution as it does for any other
//! idle one. Nothing is killed: a session counts whatever runs in it. The
//! next connect starts the keeper and goattyd again.

use std::io::{Read, Write};
use std::path::Path;
#[cfg(target_os = "linux")]
use std::sync::Arc;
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
    let socket = goatty_proto::socket_path();
    drop(goatty_client::connect_or_spawn_daemon(std::env::current_exe().ok())?);
    announce(&socket)?;
    if first {
        hold(&socket, RECONNECT);
    }
    Ok(())
}

/// Tell goatty the daemon is up. It stops reading then, so nothing may write
/// to stdout or stderr again.
fn announce(socket: &Path) -> Result<()> {
    #[cfg(target_os = "linux")]
    let vsock = read_vsock_info(socket);
    #[cfg(not(target_os = "linux"))]
    let vsock: Option<goatty_client::wsl::VsockEndpoint> = {
        let _ = socket;
        None
    };
    let mut out = std::io::stdout().lock();
    writeln!(out, "{}", goatty_client::wsl::format_keep_ready(vsock.as_ref()))?;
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

/// How often [`release_when_idle`] looks.
#[cfg(target_os = "linux")]
const IDLE_CHECK: Duration = Duration::from_secs(5);

/// A connection that hasn't said anything yet counts as a window for this
/// long: it may be one connecting right now.
#[cfg(target_os = "linux")]
const CONNECTING: Duration = Duration::from_secs(15);

/// In a WSL distribution, end goattyd once it has had nothing to keep for
/// the host's `wsl.idle_minutes` (`wsl.release_when_idle`), so WSL can stop
/// the distribution (#568). Anywhere else, and under socket activation
/// (systemd would only start it again for the keeper), nothing happens.
#[cfg(target_os = "linux")]
pub(crate) fn release_when_idle(daemon: &Arc<crate::server::Daemon>) -> std::io::Result<()> {
    use std::sync::atomic::Ordering;
    if !in_wsl() {
        return Ok(());
    }
    let d = daemon.clone();
    std::thread::Builder::new().name("wsl-idle".into()).spawn(move || {
        let mut clock = IdleClock::default();
        loop {
            std::thread::sleep(IDLE_CHECK);
            if d.socket_activated.load(Ordering::SeqCst) {
                return;
            }
            let w = d.host.settings().value.wsl;
            let after = w.release_when_idle.then(|| Duration::from_secs(u64::from(w.idle_minutes) * 60));
            if !clock.expired(busy(&d), Instant::now(), after) {
                continue;
            }
            // Once more, with new sessions held back and no new connection
            // registered: then nothing can need this daemon any more.
            let _admission = d.admission.write();
            let conns = d.conns.lock();
            if d.restarting.load(Ordering::SeqCst) || !d.sessions.lock().is_empty() || has_clients(&conns) {
                clock = IdleClock::default();
                continue;
            }
            log::info!(
                "no sessions and no windows for {} min: ending, so WSL can stop the distribution (wsl.release_when_idle)",
                w.idle_minutes
            );
            d.leave();
        }
    })?;
    Ok(())
}

/// Something here still needs goattyd: a session (whatever runs in it), a
/// window, a restart under way, or this host being available on the
/// tailnet (paired devices reach it there, not through WSL).
#[cfg(target_os = "linux")]
fn busy(d: &crate::server::Daemon) -> bool {
    use std::sync::atomic::Ordering;
    d.restarting.load(Ordering::SeqCst)
        || !d.sessions.lock().is_empty()
        || d.net.lock().as_ref().is_some_and(|n| n.state().available)
        || has_clients(&d.conns.lock())
}

#[cfg(target_os = "linux")]
fn has_clients(conns: &std::collections::HashMap<u64, Arc<crate::client::Liveness>>) -> bool {
    let now = Instant::now();
    conns.values().any(|c| c.is_client(now, CONNECTING))
}

/// Whether this runs in WSL (1 or 2): its kernel says so.
#[cfg(target_os = "linux")]
fn in_wsl() -> bool {
    std::fs::read_to_string("/proc/sys/kernel/osrelease").is_ok_and(|r| r.to_ascii_lowercase().contains("microsoft"))
}

/// Path to the daemon's private `AF_VSOCK` endpoint file, next to `socket`
/// (inside its `0700` directory, so sandboxed `GOATTY_SOCKET` daemons stay
/// isolated from the user's real daemon).
#[cfg(target_os = "linux")]
fn vsock_info_path(socket: &Path) -> std::path::PathBuf {
    std::path::PathBuf::from(format!("{}.vsock", socket.display()))
}

#[cfg(target_os = "linux")]
fn read_vsock_info(socket: &Path) -> Option<goatty_client::wsl::VsockEndpoint> {
    let content = std::fs::read_to_string(vsock_info_path(socket)).ok()?;
    goatty_client::wsl::VsockEndpoint::parse_file_line(&content)
}

/// Remove the `AF_VSOCK` endpoint file on daemon shutdown.
#[cfg(target_os = "linux")]
pub(crate) fn remove_vsock_info(socket: &Path) {
    let _ = std::fs::remove_file(vsock_info_path(socket));
}

/// Bind an ephemeral `AF_VSOCK` listener inside WSL2 so Windows clients can
/// connect directly over `AF_HYPERV` without `wsl.exe` relay pipes (#574).
///
/// Every accepted connection must send the 48-byte `VSOCK_MAGIC` + per-daemon
/// random token header within 2 s before the protocol `Hello` handshake starts.
/// On non-WSL hosts, WSL 1 (`EAFNOSUPPORT`), or restricted kernels this is a
/// silent no-op and clients transparently use the `wsl.exe` proxy path.
#[cfg(target_os = "linux")]
pub(crate) fn start_vsock(daemon: &Arc<crate::server::Daemon>) {
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::net::UnixStream;

    if !in_wsl() {
        return;
    }

    // SAFETY: `socket` with valid constants has no preconditions.
    let raw = unsafe { libc::socket(libc::AF_VSOCK, libc::SOCK_STREAM | libc::SOCK_CLOEXEC, 0) };
    if raw < 0 {
        let err = std::io::Error::last_os_error();
        log::debug!("wsl vsock unavailable ({err}); clients will use wsl.exe proxy");
        return;
    }
    // SAFETY: `raw` is a newly created file descriptor owned by us.
    let fd = unsafe { OwnedFd::from_raw_fd(raw) };

    // SAFETY: `sockaddr_vm` is a plain C struct; zero-init clears padding/flags.
    let mut addr: libc::sockaddr_vm = unsafe { std::mem::zeroed() };
    addr.svm_family = libc::AF_VSOCK as libc::sa_family_t;
    addr.svm_cid = libc::VMADDR_CID_ANY;
    addr.svm_port = libc::VMADDR_PORT_ANY;

    // SAFETY: `fd` is a valid AF_VSOCK socket and `addr` is a valid `sockaddr_vm`.
    if unsafe { libc::bind(fd.as_raw_fd(), (&raw const addr).cast(), std::mem::size_of::<libc::sockaddr_vm>() as libc::socklen_t) } < 0 {
        let err = std::io::Error::last_os_error();
        log::debug!("wsl vsock bind failed ({err}); clients will use wsl.exe proxy");
        return;
    }

    let mut len = std::mem::size_of::<libc::sockaddr_vm>() as libc::socklen_t;
    // SAFETY: `addr` is writable for `len` bytes and `fd` is a bound AF_VSOCK socket.
    if unsafe { libc::getsockname(fd.as_raw_fd(), (&raw mut addr).cast(), &mut len) } < 0 {
        let err = std::io::Error::last_os_error();
        log::warn!("wsl vsock getsockname failed ({err})");
        return;
    }
    let port = addr.svm_port;
    if port == 0 || port == libc::VMADDR_PORT_ANY {
        log::warn!("wsl vsock returned invalid ephemeral port {port}");
        return;
    }

    // SAFETY: `fd` is a bound AF_VSOCK stream socket.
    if unsafe { libc::listen(fd.as_raw_fd(), 64) } < 0 {
        let err = std::io::Error::last_os_error();
        log::warn!("wsl vsock listen failed ({err})");
        return;
    }

    let mut token = [0u8; goatty_client::wsl::VSOCK_TOKEN_LEN];
    if let Err(e) = getrandom::fill(&mut token) {
        log::warn!("wsl vsock token generation failed ({e})");
        return;
    }

    let ep = goatty_client::wsl::VsockEndpoint { port, token };
    let info_path = vsock_info_path(&daemon.socket);
    let tmp_path = std::path::PathBuf::from(format!("{}.tmp.{}", info_path.display(), std::process::id()));
    let write_res = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(&tmp_path)
        .and_then(|mut f| writeln!(f, "{}", ep.to_file_line()))
        .and_then(|()| std::fs::rename(&tmp_path, &info_path));
    if let Err(e) = write_res {
        let _ = std::fs::remove_file(&tmp_path);
        log::warn!("couldn't publish WSL vsock info at {}: {e}", info_path.display());
        return;
    }

    log::info!("goattyd listening on WSL AF_VSOCK port {port}");
    let d = daemon.clone();
    if let Err(e) = std::thread::Builder::new().name("wsl-vsock".into()).spawn(move || {
        let _keep_fd = fd;
        loop {
            // SAFETY: `_keep_fd` is a listening AF_VSOCK socket; null addr pointers are valid.
            let cfd = unsafe { libc::accept4(_keep_fd.as_raw_fd(), std::ptr::null_mut(), std::ptr::null_mut(), libc::SOCK_CLOEXEC) };
            if cfd < 0 {
                let err = std::io::Error::last_os_error();
                if err.kind() == std::io::ErrorKind::Interrupted {
                    continue;
                }
                log::warn!("wsl vsock accept: {err}");
                std::thread::sleep(Duration::from_millis(50));
                continue;
            }
            // SAFETY: `cfd` is a newly accepted socket descriptor owned by us.
            let owned = unsafe { OwnedFd::from_raw_fd(cfd) };
            let stream = goatty_client::LocalStream::from(UnixStream::from(owned));
            let d = d.clone();
            std::thread::spawn(move || {
                if !authenticate_vsock(&stream, &token) {
                    log::debug!("rejected unauthenticated AF_VSOCK connection");
                    return;
                }
                if let Err(e) = crate::client::handle(d, stream) {
                    log::debug!("vsock client error: {e:#}");
                }
            });
        }
    }) {
        log::warn!("couldn't spawn wsl-vsock accept thread: {e}");
        let _ = std::fs::remove_file(&info_path);
    }
}

#[cfg(target_os = "linux")]
fn authenticate_vsock(stream: &goatty_client::LocalStream, expected: &[u8; goatty_client::wsl::VSOCK_TOKEN_LEN]) -> bool {
    use goatty_client::wsl::{VSOCK_HEADER_LEN, VSOCK_MAGIC, constant_time_eq};
    if stream.set_read_timeout(Some(Duration::from_secs(2))).is_err() {
        return false;
    }
    let mut hdr = [0u8; VSOCK_HEADER_LEN];
    let mut reader = stream;
    if reader.read_exact(&mut hdr).is_err() {
        return false;
    }
    if stream.set_read_timeout(None).is_err() {
        return false;
    }
    &hdr[..VSOCK_MAGIC.len()] == VSOCK_MAGIC && constant_time_eq(&hdr[VSOCK_MAGIC.len()..], expected)
}

/// How long the daemon has had nothing to keep.
#[derive(Default)]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
struct IdleClock {
    since: Option<Instant>,
}

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl IdleClock {
    /// Whether it has been idle for `after` at `now` (`None`: never let
    /// go). Anything `busy` starts the wait over.
    fn expired(&mut self, busy: bool, now: Instant, after: Option<Duration>) -> bool {
        let Some(after) = after.filter(|_| !busy) else {
            self.since = None;
            return false;
        };
        now.saturating_duration_since(*self.since.get_or_insert(now)) >= after
    }
}

#[cfg(test)]
mod idle_tests {
    use super::*;

    #[test]
    fn lets_go_only_after_a_whole_idle_wait() {
        let t0 = Instant::now();
        let s = |n| t0 + Duration::from_secs(n);
        let after = Some(Duration::from_secs(60));
        let mut c = IdleClock::default();
        assert!(!c.expired(false, s(0), after));
        assert!(!c.expired(false, s(59), after));
        assert!(!c.expired(true, s(60), after), "a session or a window starts the wait over");
        assert!(!c.expired(false, s(61), after));
        assert!(!c.expired(false, s(120), after));
        assert!(c.expired(false, s(121), after));
        assert!(!c.expired(false, s(500), None), "never when it's off");
        assert!(!c.expired(false, s(501), after), "turning it on starts the wait");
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

    #[cfg(target_os = "linux")]
    #[test]
    fn vsock_auth_accepts_valid_header_and_rejects_bad_ones() {
        let token = [0x5au8; goatty_client::wsl::VSOCK_TOKEN_LEN];
        let ep = goatty_client::wsl::VsockEndpoint { port: 12345, token };

        // Valid header succeeds and leaves subsequent bytes readable.
        let (mut client, server) = goatty_client::LocalStream::pair().unwrap();
        client.write_all(&ep.auth_header()).unwrap();
        client.write_all(b"hi").unwrap();
        assert!(authenticate_vsock(&server, &token));
        let mut tail = [0u8; 2];
        (&server).read_exact(&mut tail).unwrap();
        assert_eq!(&tail, b"hi");

        // Wrong token is rejected.
        let (mut client, server) = goatty_client::LocalStream::pair().unwrap();
        let bad = goatty_client::wsl::VsockEndpoint { port: 12345, token: [0x5bu8; goatty_client::wsl::VSOCK_TOKEN_LEN] };
        client.write_all(&bad.auth_header()).unwrap();
        assert!(!authenticate_vsock(&server, &token));

        // Wrong magic is rejected.
        let (mut client, server) = goatty_client::LocalStream::pair().unwrap();
        let mut hdr = ep.auth_header();
        hdr[0] = b'X';
        client.write_all(&hdr).unwrap();
        assert!(!authenticate_vsock(&server, &token));

        // Truncated/EOF stream is rejected.
        let (mut client, server) = goatty_client::LocalStream::pair().unwrap();
        client.write_all(b"short").unwrap();
        drop(client);
        assert!(!authenticate_vsock(&server, &token));
    }
}
