//! Byte-stream transports to a goattyd.
//!
//! Every remote transport has the same shape: run a command whose stdio is
//! piped to `goattyd proxy` on the target host. The proxy connects to (or
//! starts) that host's daemon and relays bytes. This one mechanism covers:
//!
//! * `ssh host` — reuses `~/.ssh/config`, agent, keys, ProxyJump,
//!   ControlMaster, known_hosts and Tailscale SSH, with no SSH code in goatty,
//! * `wsl.exe -d <distro>` for this computer's WSL distributions ([`crate::wsl`]),
//! * `docker exec -i box`, `kubectl exec -i pod --`, `distrobox enter`, …,
//! * the local proxy itself (used by tests to cover the remote path end to end).
//!
//! The daemon socket stays private to its host (0600, 0700 dir), so goatty
//! never opens a network port.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::path::PathBuf;
use std::process::{Child, ChildStderr, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use goatty_proto::StreamOpts;
use parking_lot::{Condvar, Mutex};

use crate::ipc::LocalStream;
use crate::remote;

/// Where a goattyd lives and how to reach it.
#[derive(Debug, Clone)]
pub enum Endpoint {
    /// The daemon on this machine (auto-started if needed).
    Local,
    /// goattyd on another host, through the system's `ssh`.
    Ssh(SshTarget),
    /// goattyd in a WSL distribution of this Windows computer, through
    /// `wsl.exe` ([`SshTarget::wsl`], [`crate::wsl`]).
    Wsl(SshTarget),
    /// `program args…` speaks the protocol on its stdio (normally it ends in
    /// `goattyd proxy`).
    Command { label: String, program: String, args: Vec<String> },
    /// goattyd on a paired host of the user's tailnet, through its gateway
    /// (`goatty_net`).
    Tailnet(TailnetTarget),
}

/// A host on the user's tailnet that this computer paired with.
#[derive(Debug, Clone)]
pub struct TailnetTarget {
    /// Its MagicDNS name: how the pinned hosts are keyed.
    pub dns: String,
    /// Its Tailscale host name, as shown.
    pub name: String,
    /// goatty's tailnet files on this computer (device key, pinned hosts);
    /// `None` without `$HOME` (never a shared temporary directory).
    pub paths: Option<goatty_net::Paths>,
    pub tailscale: goatty_net::tailscale::Tailscale,
}

/// How an [`SshTarget`]'s commands reach it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Via {
    /// The system's OpenSSH client: `ssh … host <command>`.
    #[default]
    Ssh,
    /// `wsl.exe -d <distro> … sh -c <command>`: a WSL distribution of this
    /// computer ([`crate::wsl`]).
    Wsl,
}

/// A host goatty runs commands on through a program: the system's OpenSSH
/// client, or `wsl.exe` for a WSL distribution ([`Via`]). Finding,
/// installing and restarting goattyd there ([`crate::remote`]) work the
/// same way for both.
#[derive(Debug, Clone)]
pub struct SshTarget {
    /// Anything ssh accepts: `user@host`, an alias from `~/.ssh/config`, a
    /// Tailscale MagicDNS name. For WSL: the distribution's name.
    pub host: String,
    /// goattyd's path on the host, instead of searching for it.
    pub remote_daemon: Option<String>,
    /// Program for ssh's prompts (passphrases, host keys) instead of a
    /// terminal: `SSH_ASKPASS` with `SSH_ASKPASS_REQUIRE=force`. The GUI
    /// passes itself (see [`crate::askpass`]).
    pub askpass: Option<PathBuf>,
    /// The ssh client to run (tests substitute a fake).
    pub program: String,
    /// The host turned out to run Windows (its OpenSSH runs commands with
    /// cmd.exe or PowerShell, not sh): goattyd is started and installed the
    /// Windows way ([`remote`]). Learned on the first connect and shared by
    /// clones, so reconnects go straight there.
    pub windows: Arc<std::sync::atomic::AtomicBool>,
    /// How commands reach the host.
    pub via: Via,
    /// Cached `AF_VSOCK` endpoint for a WSL2 distribution, learned from
    /// `goattyd wsl-keep` and shared across clones for fast reconnects (#574).
    pub wsl_vsock: Arc<Mutex<Option<crate::wsl::VsockEndpoint>>>,
    /// The `ControlPath` goatty's ssh runs to this host share a login
    /// through ([`SshTarget::shared_login`]), decided on the first run and
    /// shared by clones; `None` inside: they don't share one.
    pub shared_login: Arc<std::sync::OnceLock<Option<String>>>,
}

/// How long a shared ssh login stays open after goatty's last ssh run to
/// the host ended (`ControlPersist`): long enough for an install, a restart
/// and the reconnects after it, and for opening another window soon after.
pub const SHARED_LOGIN_PERSIST: &str = "300";

/// The OpenSSH client to run: `ssh` from `PATH`. On Windows, when it isn't
/// on `PATH`, the one Windows ships (`%SystemRoot%\System32\OpenSSH\ssh.exe`,
/// Windows 10 1809 and later) if it's there.
pub fn ssh_program() -> String {
    #[cfg(windows)]
    {
        let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join("ssh.exe").is_file()));
        if !on_path && let Some(root) = std::env::var_os("SystemRoot").filter(|r| !r.is_empty()) {
            let bundled = PathBuf::from(root).join(r"System32\OpenSSH\ssh.exe");
            if bundled.is_file() {
                return bundled.to_string_lossy().into_owned();
            }
        }
    }
    "ssh".into()
}

impl SshTarget {
    pub fn new(host: &str) -> Self {
        Self {
            host: host.into(),
            remote_daemon: None,
            askpass: None,
            program: ssh_program(),
            windows: Arc::default(),
            via: Via::Ssh,
            wsl_vsock: Arc::default(),
            shared_login: Arc::default(),
        }
    }

    /// The WSL distribution `distro` of this computer.
    pub fn wsl(distro: &str) -> Self {
        Self { program: crate::wsl::program(), via: Via::Wsl, ..Self::new(distro) }
    }

    /// A WSL distribution rather than an SSH host.
    pub fn is_wsl(&self) -> bool {
        self.via == Via::Wsl
    }

    /// Whether the host is known to run Windows.
    pub fn is_windows(&self) -> bool {
        self.windows.load(std::sync::atomic::Ordering::Relaxed)
    }

    pub(crate) fn set_windows(&self) {
        self.windows.store(true, std::sync::atomic::Ordering::Relaxed);
    }

    /// `ssh … host <remote>`: no remote PTY (we carry raw bytes), no `~`
    /// escapes, keepalives so a dead link is noticed, prompts through the
    /// askpass program when there is one. `remote` runs in the user's login
    /// shell on the host, so it must be valid there (we wrap ours in `sh -c`).
    pub fn command(&self, remote: &str) -> Command {
        self.command_with(remote, true)
    }

    /// Like [`Self::command`]. Not `interactive`: `BatchMode=yes`, so ssh
    /// fails instead of asking for a password or passphrase (automatic
    /// reconnects must not pop up a prompt on every attempt).
    ///
    /// For a WSL distribution: `wsl.exe -d <distro> --cd ~ --exec sh -c
    /// <remote>` ([`crate::wsl`]); `interactive` doesn't matter there.
    pub fn command_with(&self, remote: &str, interactive: bool) -> Command {
        if self.is_wsl() {
            return crate::wsl::command(self, remote);
        }
        let mut c = Command::new(&self.program);
        if !interactive {
            c.args(["-o", "BatchMode=yes"]);
        }
        c.args(["-T", "-e", "none", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3", "-o", "ConnectTimeout=10"]);
        if let Some(path) = self.shared_login() {
            c.args(["-o", "ControlMaster=auto", "-o"]).arg(format!("ControlPath=\"{path}\""));
            c.args(["-o", &format!("ControlPersist={SHARED_LOGIN_PERSIST}")]);
        }
        // `--`: a host that starts with `-` is a host, not an option.
        c.arg("--").arg(&self.host).arg(remote);
        if let Some(askpass) = &self.askpass {
            c.env("SSH_ASKPASS", askpass_path(askpass))
                .env("SSH_ASKPASS_REQUIRE", "force")
                .env(crate::askpass::ENV, crate::askpass::value());
            // Win32-OpenSSH before 8.4 ignores SSH_ASKPASS_REQUIRE and only
            // uses askpass when DISPLAY is set (and there's no console).
            #[cfg(windows)]
            if std::env::var_os("DISPLAY").is_none() {
                c.env("DISPLAY", "1");
            }
        }
        goatty_proto::process::hide_console(&mut c);
        c
    }
}

impl SshTarget {
    /// The `ControlPath` through which goatty's ssh runs to this host share
    /// one login (OpenSSH connection sharing), so connecting, an install, a
    /// restart and the reconnects after it ask for a password once, not once
    /// each. The first run becomes the master; it stays
    /// [`SHARED_LOGIN_PERSIST`] seconds after the last run ended.
    ///
    /// `None` (each run logs in by itself) when the user's ssh config sets
    /// its own `ControlPath` for the host (theirs is used then), on Windows
    /// (Win32-OpenSSH has no connection sharing), or when goatty's runtime
    /// directory isn't private to the user or too long for a socket path.
    pub fn shared_login(&self) -> Option<&str> {
        self.shared_login.get_or_init(|| self.decide_shared_login()).as_deref()
    }

    #[cfg(windows)]
    fn decide_shared_login(&self) -> Option<String> {
        None
    }

    #[cfg(unix)]
    fn decide_shared_login(&self) -> Option<String> {
        if self.is_wsl() || user_control_path(&self.program, &self.host) {
            return None;
        }
        let dir = goatty_proto::runtime_dir();
        if let Err(e) = private_dir(&dir) {
            log::info!("ssh runs to {} won't share a login: {e}", self.host);
            return None;
        }
        shared_login_path(&dir)
    }
}

/// `ControlPath` for goatty's shared ssh logins in `dir`: `ssh-%C` (`%C`:
/// a hash of the user, host and port). `None` when the path can't be one
/// (a socket path's limit, 104 bytes on macOS, counting the 17-byte suffix
/// ssh adds while it creates the socket; a `"` can't be quoted).
#[cfg(unix)]
fn shared_login_path(dir: &std::path::Path) -> Option<String> {
    let dir = dir.to_str()?;
    if dir.contains('"') || dir.len() + "/ssh-".len() + 40 + 17 >= 100 {
        return None;
    }
    Some(format!("{}/ssh-%C", dir.replace('%', "%%")))
}

/// `dir` exists, belongs to this user and only they can enter it (created
/// 0700 when missing), so nobody else can use a shared login's socket.
#[cfg(unix)]
fn private_dir(dir: &std::path::Path) -> std::io::Result<()> {
    use std::os::unix::fs::{DirBuilderExt, MetadataExt};
    std::fs::DirBuilder::new().recursive(true).mode(0o700).create(dir)?;
    let meta = std::fs::metadata(dir)?;
    // SAFETY: getuid has no preconditions and can't fail.
    let me = unsafe { libc::getuid() };
    if meta.uid() != me || meta.mode() & 0o077 != 0 {
        return Err(std::io::Error::other(format!("{} isn't private to this user", dir.display())));
    }
    Ok(())
}

/// Whether the user's ssh config sets a `ControlPath` for `host` (`ssh -G`
/// prints the options that apply, without connecting): then their own
/// connection sharing applies, as configured.
#[cfg(unix)]
fn user_control_path(program: &str, host: &str) -> bool {
    let mut c = Command::new(program);
    c.args(["-G", "--", host]).stdin(Stdio::null()).stderr(Stdio::null());
    match c.output() {
        Ok(out) if out.status.success() => sets_control_path(&String::from_utf8_lossy(&out.stdout)),
        _ => false,
    }
}

/// `ssh -G` output names a `ControlPath` (it prints `none`, or nothing,
/// when there's none).
#[cfg(any(unix, test))]
fn sets_control_path(config: &str) -> bool {
    config.lines().any(|l| {
        let mut words = l.split_whitespace();
        words.next().is_some_and(|k| k.eq_ignore_ascii_case("controlpath")) && words.next().is_some_and(|v| v != "none")
    })
}

/// `SSH_ASKPASS` for `path`. On Windows a path with spaces
/// (`C:\Program Files\goatty\goatty.exe`) becomes its 8.3 short form when
/// the volume has one, as older Win32-OpenSSH builds don't quote it when they
/// start the program.
fn askpass_path(path: &std::path::Path) -> PathBuf {
    #[cfg(windows)]
    if path.as_os_str().to_string_lossy().contains(' ')
        && let Some(short) = short_path(path)
    {
        return short;
    }
    path.to_path_buf()
}

#[cfg(windows)]
fn short_path(path: &std::path::Path) -> Option<PathBuf> {
    use std::ffi::OsString;
    use std::os::windows::ffi::{OsStrExt, OsStringExt};
    use windows_sys::Win32::Storage::FileSystem::GetShortPathNameW;
    let wide: Vec<u16> = path.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut buf = vec![0u16; 1024];
    // SAFETY: `wide` is NUL-terminated and `buf` is writable for its length.
    let n = unsafe { GetShortPathNameW(wide.as_ptr(), buf.as_mut_ptr(), buf.len() as u32) } as usize;
    if n == 0 || n >= buf.len() {
        return None;
    }
    let short = PathBuf::from(OsString::from_wide(&buf[..n]));
    // Volumes without 8.3 names give the long path back.
    (!short.as_os_str().to_string_lossy().contains(' ')).then_some(short)
}

pub(crate) fn sh_quote(s: &str) -> String {
    format!("'{}'", s.replace('\'', "'\\''"))
}

impl Endpoint {
    /// goattyd on `host` via `ssh host … goattyd proxy`.
    pub fn ssh(host: &str, remote_daemon: Option<&str>) -> Self {
        Endpoint::Ssh(SshTarget { remote_daemon: remote_daemon.map(String::from), ..SshTarget::new(host) })
    }

    /// goattyd in the WSL distribution `distro`.
    pub fn wsl(distro: &str, remote_daemon: Option<&str>) -> Self {
        Endpoint::Wsl(SshTarget { remote_daemon: remote_daemon.map(String::from), ..SshTarget::wsl(distro) })
    }

    /// The host behind an SSH or WSL endpoint, which goatty can install
    /// goattyd on and restart it ([`crate::remote`]).
    pub fn remote_target(&self) -> Option<&SshTarget> {
        match self {
            Endpoint::Ssh(t) | Endpoint::Wsl(t) => Some(t),
            _ => None,
        }
    }

    /// An arbitrary command line, run by `sh -c`, so quoting, variables and
    /// pipes work as in a shell. Labelled by its first word.
    ///
    /// Windows has no `sh`: there the line is split into words (`'…'` and
    /// `"…"` group, backslashes are path separators) and run directly, so
    /// `wsl.exe -d Ubuntu -- goattyd proxy` or `docker exec -i box goattyd
    /// proxy` work, but pipes and variables don't.
    pub fn command_line(cmdline: &str) -> Result<Self> {
        let label = cmdline.split_whitespace().next().context("empty --via command")?.to_string();
        if cfg!(windows) {
            let mut words = split_words(cmdline)?.into_iter();
            let program = words.next().context("empty --via command")?;
            return Ok(Endpoint::Command { label, program, args: words.collect() });
        }
        Ok(Endpoint::Command { label, program: "sh".into(), args: vec!["-c".into(), cmdline.to_string()] })
    }

    pub fn is_local(&self) -> bool {
        matches!(self, Endpoint::Local)
    }

    pub fn label(&self) -> &str {
        match self {
            Endpoint::Local => "local",
            Endpoint::Ssh(t) | Endpoint::Wsl(t) => &t.host,
            Endpoint::Command { label, .. } => label,
            Endpoint::Tailnet(t) => &t.name,
        }
    }

    /// Stable identifier distinguishing this endpoint from others that might
    /// report the same `user@hostname` label (used to namespace cached remote files).
    pub fn cache_key(&self) -> String {
        use std::fmt::Write;
        match self {
            Endpoint::Local => "local".into(),
            Endpoint::Ssh(t) => {
                let daemon = t.remote_daemon.as_deref().unwrap_or("");
                format!("ssh:{}:{}:{}:{}:{}:{}", t.program.len(), t.program, t.host.len(), t.host, daemon.len(), daemon)
            }
            Endpoint::Wsl(t) => {
                let daemon = t.remote_daemon.as_deref().unwrap_or("");
                format!("wsl:{}:{}:{}:{}", t.host.len(), t.host, daemon.len(), daemon)
            }
            Endpoint::Command { program, args, .. } => {
                let mut key = format!("cmd:{}:{}:{}", program.len(), program, args.len());
                for arg in args {
                    let _ = write!(key, ":{}:{}", arg.len(), arg);
                }
                key
            }
            Endpoint::Tailnet(t) => format!("tailnet:{}:{}:{}:{}", t.dns.len(), t.dns, t.name.len(), t.name),
        }
    }

    /// Stream parameters suited to this kind of link.
    pub fn default_opts(&self) -> StreamOpts {
        if matches!(self, Endpoint::Local | Endpoint::Wsl(_)) { StreamOpts::LOCAL } else { StreamOpts::REMOTE }
    }

    /// `interactive: false` for automatic retries: ssh never prompts.
    pub fn connect(&self, interactive: bool) -> Result<Transport> {
        match self {
            Endpoint::Local => {
                let s = connect_or_spawn_daemon(None)?;
                let w = s.try_clone()?;
                let closer = s.try_clone()?;
                Ok(Transport {
                    reader: BufReader::with_capacity(256 << 10, Box::new(s)),
                    writer: Box::new(w),
                    closer: Closer(Arc::new(Mutex::new(Some(CloseHandle::Socket(closer))))),
                    stderr: StderrTail::default(),
                })
            }
            Endpoint::Ssh(t) => {
                let remote = if t.is_windows() {
                    remote::windows_proxy_command(t.remote_daemon.as_deref())?
                } else {
                    format!("sh -c {}", sh_quote(&remote::proxy_script(t.remote_daemon.as_deref())))
                };
                spawn_stdio(t.command_with(&remote, interactive), &t.host)
            }
            Endpoint::Wsl(t) => {
                #[cfg(windows)]
                {
                    let cached = t.wsl_vsock.lock().clone();
                    if let Some(ep) = cached {
                        match crate::wsl::hyperv::connect_vsock(&ep) {
                            Ok(tr) => return Ok(tr),
                            Err(e) => {
                                log::debug!("cached WSL AF_HYPERV endpoint for {} failed ({e:#}); refreshing via wsl-keep", t.host);
                                *t.wsl_vsock.lock() = None;
                            }
                        }
                    }
                    if let Some(ep) = crate::wsl::keep(t, Duration::from_secs(20)) {
                        match crate::wsl::hyperv::connect_vsock(&ep) {
                            Ok(tr) => {
                                *t.wsl_vsock.lock() = Some(ep);
                                return Ok(tr);
                            }
                            Err(e) => {
                                log::info!("AF_HYPERV connect to WSL {} failed ({e:#}); falling back to wsl.exe proxy", t.host);
                            }
                        }
                    }
                }
                #[cfg(not(windows))]
                {
                    let _ = crate::wsl::keep(t, Duration::from_secs(20));
                }
                // Already run by sh there: no login shell to get past.
                spawn_stdio(t.command_with(&remote::proxy_script(t.remote_daemon.as_deref()), interactive), &t.host)
            }
            Endpoint::Command { program, args, label } => {
                let mut c = Command::new(program);
                c.args(args);
                goatty_proto::process::hide_console(&mut c);
                spawn_stdio(c, label)
            }
            Endpoint::Tailnet(t) => crate::tailnet::connect(t),
        }
    }
}

/// `cmdline` split into words without a shell: whitespace separates them,
/// `'…'` and `"…"` group (and may be part of a word), nothing else is
/// special, so Windows paths keep their backslashes.
fn split_words(cmdline: &str) -> Result<Vec<String>> {
    let mut words = Vec::new();
    let mut word: Option<String> = None;
    let mut quote: Option<char> = None;
    for c in cmdline.chars() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => word.get_or_insert_default().push(c),
            None if c == '\'' || c == '"' => {
                quote = Some(c);
                word.get_or_insert_default();
            }
            None if c.is_whitespace() => words.extend(word.take()),
            None => word.get_or_insert_default().push(c),
        }
    }
    if let Some(q) = quote {
        bail!("unclosed {q} in the --via command");
    }
    words.extend(word);
    Ok(words)
}

/// Run `cmd` with the protocol on its stdin/stdout. Its stderr (ssh errors,
/// the remote script's messages) is logged and kept for error reports.
/// ssh asks for passphrases on `/dev/tty` or through askpass, never on
/// stderr, so capturing it doesn't hide prompts.
fn spawn_stdio(mut cmd: Command, label: &str) -> Result<Transport> {
    let program = cmd.get_program().to_string_lossy().into_owned();
    let mut child = cmd
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .with_context(|| format!("couldn't run {program}"))?;
    let stdin = child.stdin.take().context("child stdin")?;
    let stdout = child.stdout.take().context("child stdout")?;
    let stderr = child.stderr.take().map(|e| StderrTail::spawn(e, label)).unwrap_or_default();
    Ok(Transport {
        reader: BufReader::with_capacity(256 << 10, Box::new(stdout)),
        writer: Box::new(stdin),
        closer: Closer(Arc::new(Mutex::new(Some(CloseHandle::Child(child, stderr.clone()))))),
        stderr,
    })
}

/// The last lines a transport command wrote to stderr.
#[derive(Clone, Default)]
pub struct StderrTail(Arc<(Mutex<TailState>, Condvar)>);

#[derive(Default)]
struct TailState {
    lines: VecDeque<String>,
    done: bool,
    /// The command's exit code, once the closer reaped it.
    exit: Option<i32>,
}

const TAIL_LINES: usize = 40;

impl StderrTail {
    fn spawn(stderr: ChildStderr, label: &str) -> Self {
        let tail = Self::default();
        let t = tail.clone();
        let label = label.to_string();
        let spawned = std::thread::Builder::new().name("transport-stderr".into()).spawn(move || {
            for line in BufReader::new(stderr).lines() {
                let Ok(line) = line else { break };
                log::info!("{label}: {line}");
                let mut s = t.0.0.lock();
                if s.lines.len() == TAIL_LINES {
                    s.lines.pop_front();
                }
                s.lines.push_back(line);
            }
            t.0.0.lock().done = true;
            t.0.1.notify_all();
        });
        if spawned.is_err() {
            tail.0.0.lock().done = true;
        }
        tail
    }

    /// Lines captured so far, without waiting for the command to exit.
    pub(crate) fn snapshot(&self) -> Vec<String> {
        self.0.0.lock().lines.iter().cloned().collect()
    }

    /// The command's exit code, when it exited on its own (or was reaped
    /// by [`Closer::reap`]) with one.
    pub fn exit(&self) -> Option<i32> {
        self.0.0.lock().exit
    }

    /// The lines so far.
    pub fn lines(&self) -> Vec<String> {
        self.0.0.lock().lines.iter().cloned().collect()
    }

    /// The lines once the command closed stderr (it exited), or after
    /// `timeout`.
    pub fn wait(&self, timeout: Duration) -> Vec<String> {
        let deadline = Instant::now() + timeout;
        let mut s = self.0.0.lock();
        while !s.done {
            if self.0.1.wait_until(&mut s, deadline).timed_out() {
                break;
            }
        }
        s.lines.iter().cloned().collect()
    }
}

pub(crate) enum CloseHandle {
    Socket(LocalStream),
    /// A transport command, and where its exit code goes.
    Child(Child, StderrTail),
    Net(goatty_net::link::Closer),
    #[cfg(windows)]
    HvSocket(Arc<crate::wsl::hyperv::HvSocket>),
}

/// Tears a transport down from any thread, unblocking its reader.
#[derive(Clone)]
pub struct Closer(pub(crate) Arc<Mutex<Option<CloseHandle>>>);

impl Closer {
    pub fn close(&self) {
        self.reap(Duration::ZERO);
    }

    /// Like [`Self::close`], but a transport command gets up to `grace` to
    /// exit on its own first, so its exit code is its own (ssh passes on
    /// the remote command's) rather than the kill's.
    pub fn reap(&self, grace: Duration) {
        match self.0.lock().take() {
            Some(CloseHandle::Socket(s)) => {
                let _ = s.shutdown(std::net::Shutdown::Both);
            }
            Some(CloseHandle::Child(mut c, tail)) => {
                let deadline = Instant::now() + grace;
                let status = loop {
                    match c.try_wait() {
                        Ok(Some(status)) => break Some(status),
                        Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(10)),
                        _ => {
                            let _ = c.kill();
                            break c.wait().ok();
                        }
                    }
                };
                tail.0.0.lock().exit = status.and_then(|s| s.code());
            }
            Some(CloseHandle::Net(c)) => c.close(),
            #[cfg(windows)]
            Some(CloseHandle::HvSocket(s)) => s.shutdown(),
            None => {}
        }
    }
}

pub struct Transport {
    /// Buffered so the client can tell when it has drained everything the
    /// transport delivered (that's when it acknowledges).
    pub reader: BufReader<Box<dyn Read + Send>>,
    pub writer: Box<dyn Write + Send>,
    pub closer: Closer,
    /// What the transport command said on stderr (empty for sockets).
    pub stderr: StderrTail,
}

fn try_connect_existing(primary: &std::path::Path, legacy: Option<&std::path::Path>) -> Option<LocalStream> {
    if let Ok(s) = LocalStream::connect(primary) {
        return Some(s);
    }
    legacy.and_then(|p| LocalStream::connect(p).ok())
}

/// Connect to the local goattyd, starting it if needed: through the user
/// service (systemd on Linux, launchd on macOS, Scheduled Task on Windows)
/// when installed ([`crate::service`]), else detached from this session.
/// `daemon_exe` defaults to `goattyd` (or `goattyd.exe`) next to the current binary.
pub fn connect_or_spawn_daemon(daemon_exe: Option<PathBuf>) -> Result<LocalStream> {
    let path = goatty_proto::socket_path();
    let legacy = goatty_proto::legacy_socket_path();
    if let Some(s) = try_connect_existing(&path, legacy.as_deref()) {
        return Ok(s);
    }
    let dir = goatty_proto::runtime_dir();
    let log_path = dir.join("goattyd.log");
    // Only for the socket the service listens on (not a GOATTY_SOCKET sandbox).
    let is_service = crate::service::unit_socket_path().is_some_and(|p| p == path) && crate::service::installed();
    let via_service = is_service && {
        if crate::service::service_active() {
            // The service's daemon is already running (e.g. its socket was
            // removed by cache cleanup and the daemon's 2 s watchdog is about
            // to re-bind it). Leave it untouched so its sessions survive.
            true
        } else {
            match crate::service::start_socket() {
                Ok(()) => true,
                Err(e) => {
                    log::warn!("couldn't start goattyd's user service, starting it directly: {e:#}");
                    false
                }
            }
        }
    };
    if !via_service {
        spawn_daemon(daemon_exe, &dir, &log_path)?;
    }
    // Under a user service, give a running daemon's 2 s socket watchdog ample
    // time to re-bind if its socket file vanished.
    let wait = if via_service { Duration::from_secs(4) } else { Duration::from_secs(3) };
    let deadline = Instant::now() + wait;
    let mut backoff = Duration::from_millis(1);
    loop {
        if let Ok(s) = LocalStream::connect(&path) {
            return Ok(s);
        }
        if Instant::now() > deadline {
            if via_service {
                bail!("goattyd did not come up; see {}", crate::service::logs_hint());
            }
            bail!("goattyd did not come up; see {}", log_path.display());
        }
        std::thread::sleep(backoff);
        backoff = (backoff * 2).min(Duration::from_millis(20));
    }
}

fn spawn_daemon(daemon_exe: Option<PathBuf>, dir: &std::path::Path, log_path: &std::path::Path) -> Result<()> {
    let daemon_name = format!("goattyd{}", std::env::consts::EXE_SUFFIX);
    let daemon = match daemon_exe {
        Some(p) => p,
        None => {
            let exe = crate::own_exe().context("where is this program")?;
            let d = exe.with_file_name(&daemon_name);
            if !d.exists() {
                bail!("{daemon_name} not found next to {} (build it with `cargo build -p goatty-daemon`)", exe.display());
            }
            d
        }
    };
    std::fs::create_dir_all(dir)?;
    let log = std::fs::OpenOptions::new().create(true).append(true).open(log_path)?;
    log::info!("starting {}", daemon.display());
    let mut cmd = Command::new(&daemon);
    cmd.arg("serve").stdin(Stdio::null()).stdout(log.try_clone()?).stderr(log);
    goatty_proto::process::clean_child_env(&mut cmd);
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        // SAFETY: setsid is async-signal-safe; detaches goattyd from our
        // session so it survives the GUI, its launching terminal, or the SSH
        // session that started it.
        unsafe {
            cmd.pre_exec(|| {
                libc::setsid();
                Ok(())
            });
        }
    }
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        use windows_sys::Win32::System::Threading::{CREATE_BREAKAWAY_FROM_JOB, CREATE_NEW_PROCESS_GROUP, DETACHED_PROCESS};
        // Detach from any parent console and start a fresh process group so
        // goattyd survives GUI/terminal exit without flashing a console window
        // (stdin/stdout/stderr are explicitly redirected above; note Win32
        // ignores CREATE_NO_WINDOW when combined with DETACHED_PROCESS).
        // Started by `goattyd proxy` in an SSH session, it would be in the
        // session's job object, which Win32-OpenSSH may end with the session:
        // leave it when the job allows that, else start it inside.
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP | CREATE_BREAKAWAY_FROM_JOB);
        if cmd.spawn().is_ok() {
            return Ok(());
        }
        cmd.creation_flags(DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP);
    }
    cmd.spawn().context("spawn goattyd")?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ssh_command_is_safe() {
        let mut t = SshTarget::new("-oProxyCommand=evil");
        t.askpass = Some("/opt/goatty".into());
        t.shared_login = Arc::new(std::sync::OnceLock::from(None));
        let c = t.command("true");
        let args: Vec<_> = c.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let host = args.iter().position(|a| a == "-oProxyCommand=evil").unwrap();
        assert_eq!(args[host - 1], "--", "the host can't be read as an option");
        assert_eq!(args.last().unwrap(), "true");
        let envs: Vec<_> =
            c.get_envs().map(|(k, v)| (k.to_string_lossy().into_owned(), v.map(|v| v.to_string_lossy().into_owned()))).collect();
        assert!(envs.contains(&("SSH_ASKPASS_REQUIRE".into(), Some("force".into()))));
        assert!(envs.contains(&("GOATTY_ASKPASS".into(), Some(std::process::id().to_string()))));
        assert!(envs.contains(&("SSH_ASKPASS".into(), Some("/opt/goatty".into()))));
        assert!(!args.contains(&"BatchMode=yes".to_string()));
        let batch: Vec<_> = t.command_with("true", false).get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(batch.contains(&"BatchMode=yes".to_string()));
        assert_eq!(sh_quote("it's"), "'it'\\''s'");
    }

    #[test]
    fn the_users_own_control_path_is_noticed() {
        assert!(sets_control_path("user me\ncontrolmaster auto\ncontrolpath ~/.ssh/cm-%C\n"));
        assert!(!sets_control_path("user me\ncontrolmaster false\ncontrolpath none\n"));
        assert!(!sets_control_path("user me\nport 22\n"));
    }

    #[cfg(unix)]
    #[test]
    fn shared_logins_live_in_the_runtime_dir() {
        let dir = tempfile::tempdir().unwrap();
        let run = dir.path().join("run");
        private_dir(&run).unwrap();
        let p = shared_login_path(std::path::Path::new("/run/user/1000/goatty")).unwrap();
        assert_eq!(p, "/run/user/1000/goatty/ssh-%C");
        assert_eq!(shared_login_path(std::path::Path::new("/tmp/a%b")).unwrap(), "/tmp/a%%b/ssh-%C");
        assert!(shared_login_path(&std::path::Path::new("/").join("x".repeat(60))).is_none(), "too long for a socket");
        // A directory others can enter is no place for a login.
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&run, std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(private_dir(&run).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn ssh_runs_share_a_login() {
        let mut t = SshTarget::new("box");
        t.shared_login = Arc::new(std::sync::OnceLock::from(Some("/run/user/1000/goatty/ssh-%C".to_string())));
        let args: Vec<_> = t.command("true").get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let host = args.iter().position(|a| a == "box").unwrap();
        for opt in ["ControlMaster=auto", "ControlPath=\"/run/user/1000/goatty/ssh-%C\"", "ControlPersist=300"] {
            let at = args.iter().position(|a| a == opt).unwrap_or_else(|| panic!("{opt} missing in {args:?}"));
            assert!(at < host && args[at - 1] == "-o", "{args:?}");
        }
        t.shared_login = Arc::new(std::sync::OnceLock::from(None));
        let args: Vec<_> = t.command("true").get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        assert!(!args.iter().any(|a| a.starts_with("Control")), "{args:?}");
    }

    #[cfg(unix)]
    #[test]
    fn command_line_keeps_quoted_arguments() {
        let e = Endpoint::command_line("printf '%s|' 'a b' \"c  d\" e").unwrap();
        assert_eq!(e.label(), "printf");
        let Endpoint::Command { program, args, .. } = e else { panic!("not a command endpoint") };
        let out = Command::new(program).args(args).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "a b|c  d|e|");
        assert!(Endpoint::command_line("  ").is_err());
    }

    #[test]
    fn words_split_without_a_shell() {
        let w = |s: &str| split_words(s).unwrap();
        assert_eq!(w("wsl.exe -d Ubuntu -- goattyd proxy"), ["wsl.exe", "-d", "Ubuntu", "--", "goattyd", "proxy"]);
        assert_eq!(
            w(r#"  "C:\Program Files\Docker\docker.exe" exec -i 'my box'  x"#),
            [r"C:\Program Files\Docker\docker.exe", "exec", "-i", "my box", "x"]
        );
        assert_eq!(w(r#"a"b c"d '' e"#), ["ab cd", "", "e"]);
        assert!(w("   ").is_empty());
        assert!(split_words("ssh 'box").is_err());
    }

    #[cfg(windows)]
    #[test]
    fn command_line_runs_without_sh_on_windows() {
        let Endpoint::Command { program, args, label } = Endpoint::command_line("wsl.exe -d 'Ubuntu 24.04' -- goattyd proxy").unwrap()
        else {
            panic!("not a command endpoint")
        };
        assert_eq!((label.as_str(), program.as_str()), ("wsl.exe", "wsl.exe"));
        assert_eq!(args, ["-d", "Ubuntu 24.04", "--", "goattyd", "proxy"]);
    }

    #[cfg(unix)]
    #[test]
    fn stderr_tail_keeps_the_last_lines() {
        let mut child = Command::new("sh")
            .args(["-c", "i=0; while [ $i -lt 50 ]; do echo line$i >&2; i=$((i+1)); done"])
            .stderr(Stdio::piped())
            .spawn()
            .unwrap();
        let tail = StderrTail::spawn(child.stderr.take().unwrap(), "test");
        let lines = tail.wait(Duration::from_secs(5));
        child.wait().unwrap();
        assert_eq!(lines.len(), TAIL_LINES);
        assert_eq!(lines.last().unwrap(), "line49");
    }

    #[test]
    fn endpoint_cache_keys_distinguish_targets() {
        let ssh_a = Endpoint::ssh("prod-a", None);
        let ssh_b = Endpoint::ssh("prod-b", None);
        let ssh_a_custom = Endpoint::ssh("prod-a", Some("/opt/goattyd"));
        assert_ne!(ssh_a.cache_key(), ssh_b.cache_key());
        assert_ne!(ssh_a.cache_key(), ssh_a_custom.cache_key());

        let cmd_a = Endpoint::command_line("docker exec -i box-a goattyd proxy").unwrap();
        let cmd_b = Endpoint::command_line("docker exec -i box-b goattyd proxy").unwrap();
        assert_ne!(cmd_a.cache_key(), cmd_b.cache_key());
        assert_ne!(cmd_a.cache_key(), ssh_a.cache_key());
        assert_ne!(Endpoint::Local.cache_key(), ssh_a.cache_key());
    }

    #[test]
    fn try_connect_existing_falls_back_to_legacy_socket_and_prefers_primary() {
        use crate::ipc::LocalListener;

        let dir = tempfile::tempdir().unwrap();
        let primary = dir.path().join("primary.sock");
        let legacy = dir.path().join("legacy.sock");

        assert!(try_connect_existing(&primary, Some(&legacy)).is_none());

        let legacy_listener = LocalListener::bind(&legacy).unwrap();
        let client = try_connect_existing(&primary, Some(&legacy)).expect("should fall back to legacy socket");
        let mut server = legacy_listener.accept().unwrap();
        server.write_all(b"legacy").unwrap();
        let mut buf = [0u8; 6];
        let mut client = client;
        client.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"legacy");

        let primary_listener = LocalListener::bind(&primary).unwrap();
        let client = try_connect_existing(&primary, Some(&legacy)).expect("should prefer primary socket");
        let mut server = primary_listener.accept().unwrap();
        server.write_all(b"primry").unwrap();
        let mut client = client;
        client.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"primry");
    }
}
