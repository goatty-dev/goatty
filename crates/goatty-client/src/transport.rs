//! Byte-stream transports to a goattyd.
//!
//! Every remote transport has the same shape: run a command whose stdio is
//! piped to `goattyd proxy` on the target host. The proxy connects to (or
//! starts) that host's daemon and relays bytes. This one mechanism covers:
//!
//! * `ssh host` — reuses `~/.ssh/config`, agent, keys, ProxyJump,
//!   ControlMaster, known_hosts and Tailscale SSH, with no SSH code in goatty,
//! * a [`RemoteShell`] on [`SshTarget::with_shell`] for clients without a
//!   system `ssh` binary (such as mobile apps that embed an SSH library),
//! * `wsl.exe -d <distro>` for this computer's WSL distributions ([`crate::wsl`]),
//! * `docker exec -i box`, `kubectl exec -i pod --`, `distrobox enter`, …,
//! * the local proxy itself (used by tests to cover the remote path end to end).
//!
//! The daemon socket stays private to its host (0600, 0700 dir), so goatty
//! never opens a network port.

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use goatty_net::identity::Identity;
use goatty_net::link::DialTarget;
use goatty_net::pairing::KnownHost;
use goatty_net::tailscale::Tailscale;
use goatty_proto::StreamOpts;
use parking_lot::{Condvar, Mutex};

use crate::ipc::LocalStream;
use crate::remote;

/// Where a goattyd lives and how to reach it.
#[derive(Debug, Clone)]
pub enum Endpoint {
    /// The daemon on this machine (auto-started if needed).
    Local,
    /// goattyd on another host, through the system's `ssh` or a [`RemoteShell`].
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
    pub tailscale: Tailscale,
    /// The key, the pinned host and the connection come from the client
    /// itself ([`TailnetTarget::embedded`]): `paths` and `tailscale` aren't used.
    /// Boxed to keep [`Endpoint`] small.
    pub embedded: Option<Box<EmbeddedTailnet>>,
}

/// What a client brings along to reach a paired host without the `tailscale`
/// command and without goatty's files (goatty's mobile apps).
#[derive(Debug, Clone)]
pub struct EmbeddedTailnet {
    /// This device's key, the one the host was paired with.
    pub identity: Arc<Identity>,
    /// The host as pairing returned it ([`crate::tailnet::embedded`]).
    pub host: KnownHost,
    pub dialer: Arc<dyn TailnetDialer>,
}

impl TailnetTarget {
    /// A paired host reached through the client's own [`TailnetDialer`].
    pub fn embedded(identity: Arc<Identity>, host: KnownHost, dialer: Arc<dyn TailnetDialer>) -> Self {
        Self {
            dns: host.dns.clone(),
            name: host.name.clone(),
            paths: None,
            tailscale: Tailscale::with_program("tailscale"),
            embedded: Some(Box::new(EmbeddedTailnet { identity, host, dialer })),
        }
    }
}

/// Opens connections to tailnet hosts, for clients that must do it themselves
/// (a phone binds the socket to the VPN's network first).
pub trait TailnetDialer: std::fmt::Debug + Send + Sync {
    /// Connect to `target` over the tailnet, giving up after `timeout`. Called
    /// for every connection, automatic reconnects included, never on the UI
    /// thread. The target may have a name, an IPv4 address, an IPv6 address or
    /// several of them; which to try, and in what order, is up to the dialer.
    /// An error comes back from [`Endpoint::connect`] as it is, so callers can
    /// downcast it.
    fn dial(&self, target: &DialTarget, timeout: Duration) -> Result<TcpStream>;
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

/// Runs commands on a host without the system's ssh program, for clients that
/// embed an SSH library (goatty's mobile apps).
pub trait RemoteShell: std::fmt::Debug + Send + Sync {
    /// Start `command` on the host as `ssh host <command>` would (run by the user's login shell,
    /// no PTY). `interactive: false`: fail instead of asking the user anything.
    fn exec(&self, command: &str, interactive: bool) -> Result<RemoteProcess>;
}

/// A command running on the host through a [`RemoteShell`].
pub struct RemoteProcess {
    /// Dropping it sends EOF.
    pub stdin: Box<dyn Write + Send>,
    pub stdout: Box<dyn Read + Send>,
    pub stderr: Box<dyn Read + Send>,
    pub control: Box<dyn RemoteProcessControl>,
}

pub trait RemoteProcessControl: Send {
    /// Wait up to `timeout` for the command to end. `None`: still running, or it ended without an exit code.
    fn wait(&mut self, timeout: Duration) -> Option<i32>;
    /// Close the channel; unblocks the readers and the writer.
    fn kill(&mut self);
}

/// A host goatty runs commands on through a program — the system's OpenSSH
/// client, `wsl.exe` for a WSL distribution ([`Via`]) — or through an embedded
/// [`RemoteShell`]. Finding, installing and restarting goattyd there
/// ([`crate::remote`]) work the same way for all of them.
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
    /// ssh's `ConnectTimeout`, in seconds ([`CONNECT_TIMEOUT`]).
    pub connect_timeout: u32,
    /// Connect only to a goattyd that already runs there, never start one
    /// ([`Endpoint::only_running`]).
    pub only_running: bool,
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
    /// Embedded SSH implementation used instead of running `program`
    /// ([`SshTarget::with_shell`]). When set, connection sharing, askpass
    /// and `ssh -G` are skipped.
    pub shell: Option<Arc<dyn RemoteShell>>,
}

/// How long a shared ssh login stays open after goatty's last ssh run to
/// the host ended (`ControlPersist`): long enough for an install, a restart
/// and the reconnects after it, and for opening another window soon after.
pub const SHARED_LOGIN_PERSIST: &str = "300";

/// How long ssh may take to reach a host, in seconds.
pub const CONNECT_TIMEOUT: u32 = 10;
/// The same for a route with another one to try after it
/// ([`Endpoint::with_quick_timeout`]): away from home, the home network's
/// address shouldn't hold up the one that works.
const QUICK_CONNECT_TIMEOUT: u32 = 5;

/// The OpenSSH client to run: `ssh` from `PATH`. On Windows, when it isn't
/// on `PATH`, the one Windows ships (`%SystemRoot%\System32\OpenSSH\ssh.exe`,
/// Windows 10 1809 and later) if it's there.
pub fn ssh_program() -> String {
    ssh_tool("ssh")
}

/// [`ssh_program`] for another of OpenSSH's programs (`ssh-keyscan`).
pub(crate) fn ssh_tool(name: &str) -> String {
    #[cfg(windows)]
    {
        let exe = format!("{name}.exe");
        let on_path = std::env::var_os("PATH").is_some_and(|p| std::env::split_paths(&p).any(|d| d.join(&exe).is_file()));
        if !on_path && let Some(root) = std::env::var_os("SystemRoot").filter(|r| !r.is_empty()) {
            let bundled = PathBuf::from(root).join(r"System32\OpenSSH").join(&exe);
            if bundled.is_file() {
                return bundled.to_string_lossy().into_owned();
            }
        }
    }
    name.into()
}

impl SshTarget {
    pub fn new(host: &str) -> Self {
        Self {
            host: host.into(),
            remote_daemon: None,
            askpass: None,
            connect_timeout: CONNECT_TIMEOUT,
            only_running: false,
            program: ssh_program(),
            windows: Arc::default(),
            via: Via::Ssh,
            wsl_vsock: Arc::default(),
            shared_login: Arc::default(),
            shell: None,
        }
    }

    /// A host reached through an embedded SSH library ([`RemoteShell`]) rather
    /// than the system's `ssh` program.
    pub fn with_shell(host: &str, shell: Arc<dyn RemoteShell>) -> Self {
        Self { shell: Some(shell), ..Self::new(host) }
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
        c.args(["-T", "-e", "none", "-o", "ServerAliveInterval=10", "-o", "ServerAliveCountMax=3", "-o"]);
        c.arg(format!("ConnectTimeout={}", self.connect_timeout));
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
    /// Run a one-shot command on the host, optionally streaming `stdin` into
    /// it, and collect its exit status and output.
    pub(crate) fn run(&self, remote: &str, stdin: Option<std::fs::File>, interactive: bool) -> Result<RemoteOutput> {
        if let Some(shell) = &self.shell {
            return run_shell(shell.as_ref(), remote, stdin, interactive);
        }
        let mut cmd = self.command_with(remote, interactive);
        match stdin {
            Some(file) => cmd.stdin(Stdio::from(file)),
            None => cmd.stdin(Stdio::null()),
        };
        let out = cmd.stdout(Stdio::piped()).stderr(Stdio::piped()).output().with_context(|| format!("couldn't run {}", self.program))?;
        Ok(RemoteOutput { exit: out.status.code(), stdout: out.stdout, stderr: out.stderr })
    }
}

/// Collected result of a one-shot command run on an [`SshTarget`].
pub(crate) struct RemoteOutput {
    pub exit: Option<i32>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
}

impl RemoteOutput {
    pub(crate) fn success(&self) -> bool {
        self.exit == Some(0)
    }
}

/// How long [`run_shell`] waits for the exit code after stdout and stderr hit EOF.
const REMOTE_RUN_EXIT_WAIT: Duration = Duration::from_secs(10);

fn run_shell(shell: &dyn RemoteShell, remote: &str, stdin: Option<std::fs::File>, interactive: bool) -> Result<RemoteOutput> {
    let RemoteProcess { stdin: mut remote_stdin, mut stdout, mut stderr, mut control } = shell.exec(remote, interactive)?;
    let (stdout, stderr, write_err) = std::thread::scope(|s| {
        let out = s.spawn(move || {
            let mut buf = Vec::new();
            let _ = stdout.read_to_end(&mut buf);
            buf
        });
        let err = s.spawn(move || {
            let mut buf = Vec::new();
            let _ = stderr.read_to_end(&mut buf);
            buf
        });
        let write_err = stdin.and_then(|mut file| std::io::copy(&mut file, &mut remote_stdin).and_then(|_| remote_stdin.flush()).err());
        // Dropping stdin sends EOF so the remote command can finish.
        drop(remote_stdin);
        let stdout = out.join().unwrap_or_default();
        let stderr = err.join().unwrap_or_default();
        (stdout, stderr, write_err)
    });
    let exit = control.wait(REMOTE_RUN_EXIT_WAIT).or_else(|| {
        control.kill();
        control.wait(Duration::ZERO)
    });
    if exit.is_none()
        && stderr.is_empty()
        && stdout.is_empty()
        && let Some(err) = write_err
    {
        return Err(err.into());
    }
    Ok(RemoteOutput { exit, stdout, stderr })
}

impl SshTarget {
    /// The `ControlPath` through which goatty's ssh runs to this host share
    /// one login (OpenSSH connection sharing), so connecting, an install, a
    /// restart and the reconnects after it ask for a password once, not once
    /// each. The first run becomes the master; it stays
    /// [`SHARED_LOGIN_PERSIST`] seconds after the last run ended.
    ///
    /// `None` (each run logs in by itself) when using a [`RemoteShell`], when
    /// the user's ssh config sets its own `ControlPath` for the host (theirs
    /// is used then), on Windows (Win32-OpenSSH has no connection sharing), or
    /// when goatty's runtime directory isn't private to the user or too long
    /// for a socket path.
    pub fn shared_login(&self) -> Option<&str> {
        if self.shell.is_some() {
            return None;
        }
        self.shared_login.get_or_init(|| self.decide_shared_login()).as_deref()
    }

    #[cfg(windows)]
    fn decide_shared_login(&self) -> Option<String> {
        None
    }

    #[cfg(unix)]
    fn decide_shared_login(&self) -> Option<String> {
        if self.is_wsl() || self.shell.is_some() || user_control_path(&self.program, &self.host) {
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

    /// Direct machine-local transport (`Local` Unix socket/pipe or WSL2
    /// `AF_VSOCK`): keeps the zero-overhead raw path with no compression,
    /// state-sync coalescing, or remote repeat throttling.
    pub fn is_direct(&self) -> bool {
        matches!(self, Endpoint::Local | Endpoint::Wsl(_))
    }

    /// Whether both take the same way to the same goattyd.
    pub fn same(&self, other: &Endpoint) -> bool {
        match (self, other) {
            (Endpoint::Local, Endpoint::Local) => true,
            (Endpoint::Ssh(a), Endpoint::Ssh(b)) | (Endpoint::Wsl(a), Endpoint::Wsl(b)) => {
                a.host == b.host && a.remote_daemon == b.remote_daemon
            }
            (Endpoint::Tailnet(a), Endpoint::Tailnet(b)) => a.dns == b.dns,
            (Endpoint::Command { label: a, program: pa, args: aa }, Endpoint::Command { label: b, program: pb, args: ab }) => {
                a == b && pa == pb && aa == ab
            }
            _ => false,
        }
    }

    /// This endpoint, without starting goattyd there: connecting fails
    /// ([`remote::is_not_running`]) when none runs. A paired host's goattyd
    /// answers itself, so it always runs. (Connecting to a WSL distribution
    /// starts both, whatever this says.)
    #[must_use]
    pub fn only_running(mut self) -> Self {
        if let Endpoint::Ssh(t) = &mut self {
            t.only_running = true;
        }
        self
    }

    /// This endpoint, giving up sooner when nothing answers.
    pub(crate) fn with_quick_timeout(mut self) -> Self {
        if let Endpoint::Ssh(t) = &mut self {
            t.connect_timeout = t.connect_timeout.min(QUICK_CONNECT_TIMEOUT);
        }
        self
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
                if t.shell.is_some() {
                    format!("ssh:embedded:{}:{}:{}:{}", t.host.len(), t.host, daemon.len(), daemon)
                } else {
                    format!("ssh:{}:{}:{}:{}:{}:{}", t.program.len(), t.program, t.host.len(), t.host, daemon.len(), daemon)
                }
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
                    if t.only_running {
                        remote::ensure_running_windows(t, interactive)?;
                    }
                    remote::windows_proxy_command(t.remote_daemon.as_deref())?
                } else {
                    format!("sh -c {}", sh_quote(&remote::proxy_script(t.remote_daemon.as_deref(), t.only_running)))
                };
                if let Some(shell) = &t.shell {
                    spawn_shell(shell.as_ref(), &remote, interactive, &t.host)
                } else {
                    spawn_stdio(t.command_with(&remote, interactive), &t.host)
                }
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
                spawn_stdio(t.command_with(&remote::proxy_script(t.remote_daemon.as_deref(), false), interactive), &t.host)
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
pub fn split_words(cmdline: &str) -> Result<Vec<String>> {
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
        bail!("unclosed {q} in the command");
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

/// Start `command` through an embedded [`RemoteShell`], wiring its stdio and
/// stderr tail into a [`Transport`]. Errors from `exec` are returned unchanged
/// so callers can downcast transport-specific SSH failures.
fn spawn_shell(shell: &dyn RemoteShell, command: &str, interactive: bool, label: &str) -> Result<Transport> {
    let proc = shell.exec(command, interactive)?;
    let stderr = StderrTail::spawn(proc.stderr, label);
    Ok(Transport {
        reader: BufReader::with_capacity(256 << 10, proc.stdout),
        writer: proc.stdin,
        closer: Closer(Arc::new(Mutex::new(Some(CloseHandle::Remote(proc.control, stderr.clone()))))),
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
    fn spawn(stderr: impl Read + Send + 'static, label: &str) -> Self {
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
    /// A command running through a [`RemoteShell`], and where its exit code goes.
    Remote(Box<dyn RemoteProcessControl>, StderrTail),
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
            Some(CloseHandle::Remote(mut control, tail)) => {
                let exit = if grace.is_zero() {
                    control.kill();
                    control.wait(Duration::ZERO)
                } else {
                    control.wait(grace).or_else(|| {
                        control.kill();
                        control.wait(Duration::ZERO)
                    })
                };
                tail.0.0.lock().exit = exit;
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

    #[derive(Debug, PartialEq, Eq)]
    struct FakeSshError(&'static str);

    impl std::fmt::Display for FakeSshError {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.write_str(self.0)
        }
    }

    impl std::error::Error for FakeSshError {}

    #[derive(Debug)]
    struct FailingShell {
        msg: &'static str,
        interactive: Mutex<Vec<bool>>,
    }

    impl FailingShell {
        fn new(msg: &'static str) -> Arc<Self> {
            Arc::new(Self { msg, interactive: Mutex::new(Vec::new()) })
        }
    }

    impl RemoteShell for FailingShell {
        fn exec(&self, _command: &str, interactive: bool) -> Result<RemoteProcess> {
            self.interactive.lock().push(interactive);
            Err(anyhow::Error::new(FakeSshError(self.msg)))
        }
    }

    #[test]
    fn remote_shell_cache_key_and_shared_login() {
        let shell = FailingShell::new("unused");
        let t_shell = SshTarget::with_shell("prod-a", shell.clone());
        // Debug + Clone on SshTarget keep working with a RemoteShell.
        let cloned = t_shell.clone();
        assert!(!format!("{cloned:?}").is_empty());
        assert_eq!(t_shell.shared_login(), None);

        let ep_shell = Endpoint::Ssh(t_shell.clone());
        let ep_ssh = Endpoint::ssh("prod-a", None);
        let ep_shell_other = Endpoint::Ssh(SshTarget::with_shell("prod-b", shell.clone()));
        let mut t_custom = t_shell;
        t_custom.remote_daemon = Some("/opt/goattyd".into());
        let ep_shell_custom = Endpoint::Ssh(t_custom);

        assert_ne!(ep_shell.cache_key(), ep_ssh.cache_key());
        assert_ne!(ep_shell.cache_key(), ep_shell_other.cache_key());
        assert_ne!(ep_shell.cache_key(), ep_shell_custom.cache_key());
    }

    #[test]
    fn remote_shell_exec_error_is_downcastable_and_passes_interactive() {
        let shell = FailingShell::new("host key verification failed");
        let target = SshTarget::with_shell("mobile-box", shell.clone());
        let endpoint = Endpoint::Ssh(target.clone());

        let err = endpoint.connect(false).err().expect("exec error");
        assert_eq!(err.downcast_ref::<FakeSshError>(), Some(&FakeSshError("host key verification failed")));

        let err = crate::Connection::open(endpoint, "test").err().expect("open error");
        assert_eq!(err.downcast_ref::<FakeSshError>(), Some(&FakeSshError("host key verification failed")));

        let err = crate::remote::stop_daemon(&target).unwrap_err();
        assert_eq!(err.downcast_ref::<FakeSshError>(), Some(&FakeSshError("host key verification failed")));

        assert_eq!(*shell.interactive.lock(), vec![false, true, true]);
    }

    #[cfg(unix)]
    struct ChildControl {
        child: Child,
        exit: Option<i32>,
    }

    #[cfg(unix)]
    impl RemoteProcessControl for ChildControl {
        fn wait(&mut self, timeout: Duration) -> Option<i32> {
            if let Some(code) = self.exit {
                return Some(code);
            }
            let deadline = Instant::now() + timeout;
            loop {
                match self.child.try_wait() {
                    Ok(Some(status)) => {
                        self.exit = status.code();
                        return self.exit;
                    }
                    Ok(None) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(5)),
                    _ => return None,
                }
            }
        }

        fn kill(&mut self) {
            let _ = self.child.kill();
            if let Ok(status) = self.child.wait() {
                self.exit = status.code();
            }
        }
    }

    #[cfg(unix)]
    fn find_unix_tool(name: &str) -> Option<PathBuf> {
        std::env::var_os("PATH")
            .into_iter()
            .flat_map(|p| std::env::split_paths(&p).collect::<Vec<_>>())
            .chain(["/usr/bin", "/bin", "/usr/sbin"].into_iter().map(PathBuf::from))
            .map(|d| d.join(name))
            .find(|p| p.is_file())
    }

    #[cfg(unix)]
    #[derive(Debug)]
    struct LocalShell {
        home: PathBuf,
        sysbin: PathBuf,
        override_cmd: Option<String>,
        calls: Mutex<Vec<(String, bool)>>,
    }

    #[cfg(unix)]
    impl LocalShell {
        fn new(dir: &std::path::Path) -> Arc<Self> {
            let home = dir.join("home");
            let sysbin = dir.join("sysbin");
            std::fs::create_dir_all(&home).unwrap();
            std::fs::create_dir_all(&sysbin).unwrap();
            for tool in ["sh", "uname", "mkdir", "cat", "wc", "chmod", "mv", "readlink", "rm", "ln"] {
                let src = find_unix_tool(tool).unwrap_or_else(|| panic!("{tool} not found"));
                std::os::unix::fs::symlink(src, sysbin.join(tool)).unwrap();
            }
            if let Some(src) = find_unix_tool("lsof") {
                std::os::unix::fs::symlink(src, sysbin.join("lsof")).unwrap();
            }
            Arc::new(Self { home, sysbin, override_cmd: None, calls: Mutex::new(Vec::new()) })
        }

        fn with_override(dir: &std::path::Path, cmd: &str) -> Arc<Self> {
            let base = Self::new(dir);
            Arc::new(Self {
                home: base.home.clone(),
                sysbin: base.sysbin.clone(),
                override_cmd: Some(cmd.into()),
                calls: Mutex::new(Vec::new()),
            })
        }
    }

    #[cfg(unix)]
    impl RemoteShell for LocalShell {
        fn exec(&self, command: &str, interactive: bool) -> Result<RemoteProcess> {
            self.calls.lock().push((command.to_string(), interactive));
            let actual = self.override_cmd.as_deref().unwrap_or(command);
            let mut child = Command::new(self.sysbin.join("sh"))
                .args(["-c", actual])
                .env("HOME", &self.home)
                .env("PATH", &self.sysbin)
                .env_remove("XDG_DATA_HOME")
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?;
            Ok(RemoteProcess {
                stdin: Box::new(child.stdin.take().unwrap()),
                stdout: Box::new(child.stdout.take().unwrap()),
                stderr: Box::new(child.stderr.take().unwrap()),
                control: Box::new(ChildControl { child, exit: None }),
            })
        }
    }

    #[cfg(unix)]
    #[test]
    fn remote_shell_proxy_reaches_not_installed_diagnosis() {
        if remote::MACOS_CANDIDATES.iter().any(|p| std::path::Path::new(p).exists()) {
            eprintln!("skipped: this computer has a goattyd the script finds anyway");
            return;
        }
        let dir = tempfile::tempdir().unwrap();
        let shell = LocalShell::new(dir.path());
        let target = SshTarget::with_shell("shellbox", shell.clone());

        let err = crate::Connection::open(Endpoint::Ssh(target), "test").err().expect("no goattyd");
        let Some(remote::RemoteProblem::NotInstalled { host, platform }) = err.downcast_ref::<remote::RemoteProblem>() else {
            panic!("expected RemoteProblem::NotInstalled, got: {err:#}");
        };
        assert_eq!(host, "shellbox");
        assert!(!platform.os.is_empty() && !platform.arch.is_empty(), "{platform:?}");

        let calls = shell.calls.lock();
        assert_eq!(calls.len(), 1);
        assert!(calls[0].0.contains("goatty-remote:"), "{}", calls[0].0);
        assert!(calls[0].1, "initial connect should be interactive");
    }

    #[cfg(unix)]
    #[test]
    fn remote_shell_install_uploads_large_file_and_surfaces_remote_errors() {
        let dir = tempfile::tempdir().unwrap();
        let shell = LocalShell::new(dir.path());
        let target = SshTarget::with_shell("shellbox", shell.clone());

        // > 1 MiB fake goattyd script that reports this build's version.
        let mut good = format!("#!/bin/sh\necho 'goattyd {}'\n", env!("CARGO_PKG_VERSION"));
        let pad = "# ".to_string() + &"x".repeat(98) + "\n";
        while good.len() <= 1_200_000 {
            good.push_str(&pad);
        }
        let good_path = dir.path().join("good-goattyd");
        std::fs::write(&good_path, &good).unwrap();

        remote::install(&target, &good_path).unwrap();
        let installed = shell.home.join(remote::BIN_DIR).join(remote::binary_name());
        assert_eq!(std::fs::metadata(&installed).unwrap().len(), good.len() as u64);

        // > 1 MiB fake goattyd script that fails --version with a distinct error message.
        let mut bad = "#!/bin/sh\necho 'remote binary exploded' >&2\nexit 1\n".to_string();
        while bad.len() <= 1_200_000 {
            bad.push_str(&pad);
        }
        let bad_path = dir.path().join("bad-goattyd");
        std::fs::write(&bad_path, &bad).unwrap();

        let err = remote::install(&target, &bad_path).unwrap_err();
        assert!(format!("{err:#}").contains("remote binary exploded"), "{err:#}");

        // Early remote exit during a > 1 MiB upload must report the remote error, not BrokenPipe.
        let early_dir = tempfile::tempdir().unwrap();
        let early_shell = LocalShell::with_override(early_dir.path(), "echo 'remote disk full' >&2; exit 1");
        let early_target = SshTarget::with_shell("shellbox", early_shell);
        let err = remote::install(&early_target, &good_path).unwrap_err();
        assert!(format!("{err:#}").contains("remote disk full"), "{err:#}");
    }

    #[cfg(unix)]
    #[test]
    fn remote_shell_close_unblocks_blocked_reader() {
        let dir = tempfile::tempdir().unwrap();
        // `exec cat` stays a single process blocked on stdin with no stdout,
        // so killing it closes stdout immediately without orphaned children.
        let shell = LocalShell::with_override(dir.path(), "exec cat");
        let target = SshTarget::with_shell("shellbox", shell.clone());
        let mut transport = Endpoint::Ssh(target).connect(false).unwrap();
        assert!(!shell.calls.lock()[0].1);

        let closer = transport.closer.clone();
        let (done_tx, done_rx) = flume::bounded(1);
        let reader_thread = std::thread::spawn(move || {
            let mut buf = [0u8; 64];
            let res = transport.reader.read(&mut buf);
            let _ = done_tx.send(res);
        });

        // Give the reader thread a moment to block in `read`.
        std::thread::sleep(Duration::from_millis(50));
        closer.close();

        let res = done_rx.recv_timeout(Duration::from_secs(3)).expect("closer.close() did not unblock reader");
        assert!(matches!(res, Ok(0) | Err(_)), "expected EOF or read error after close, got {res:?}");
        reader_thread.join().unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn remote_shell_skips_ssh_g() {
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let marker = dir.path().join("ssh-called");
        let fake_ssh = dir.path().join("ssh");
        std::fs::write(&fake_ssh, format!("#!/bin/sh\necho called > {}\nexit 0\n", sh_quote(&marker.display().to_string()))).unwrap();
        std::fs::set_permissions(&fake_ssh, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut target = SshTarget::with_shell("shellbox", FailingShell::new("unused"));
        target.program = fake_ssh.display().to_string();
        assert_eq!(target.shared_login(), None);
        assert!(!marker.exists(), "ssh -G must not be called when RemoteShell is set");
    }
}
