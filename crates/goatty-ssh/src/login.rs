//! [`Login`]: one host, reached through its jump hosts, logged in once.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::Duration;

use parking_lot::Mutex;
use russh::client::{self, Handle};
use russh::keys::{Algorithm, PublicKey, PublicKeyOrCertificate};
use russh::{Preferred, kex};
use tokio::io::{AsyncRead, AsyncWrite};
use tokio::sync::watch;
use zeroize::Zeroizing;

use crate::hostkeys::{Check, tidy};
use crate::keys::fingerprint;
use crate::{Certificate, Error, Exec, HostKeys, KeyInfo, Result, SoftwareKey, agent, auth, connect, exec, runtime, shell::Terminal};

/// Key exchange and one login step, not counting time spent on questions.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(20);
/// Opening a channel on an existing login. A login that was fine a while ago
/// may hang on a network that is gone: don't wait long before a new one.
const CHANNEL_TIMEOUT: Duration = Duration::from_secs(6);

/// One host on the way, the last one being the destination.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hop {
    /// The app's id for the saved host: which secrets belong to it.
    pub id: String,
    /// With `port`, also the name its key is saved under, whatever the route.
    pub host: String,
    pub port: u16,
    pub user: String,
    /// Where to reach it, the best first. They race, and all of them must
    /// show the same host key. Empty: only `host` and `port`.
    pub routes: Vec<Route>,
}

/// One address of a host.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct Route {
    pub host: String,
    pub port: u16,
}

impl Hop {
    pub fn new(id: &str, host: &str, port: u16, user: &str) -> Self {
        Self { id: id.into(), host: host.into(), port, user: user.into(), routes: Vec::new() }
    }

    fn ways(&self) -> Vec<Route> {
        if self.routes.is_empty() { vec![Route { host: self.host.clone(), port: self.port }] } else { self.routes.clone() }
    }
}

/// Something to log in with.
#[derive(Clone)]
pub enum Credential {
    Password(Zeroizing<String>),
    Key(SoftwareKey),
    /// A P-256 key in the platform's key store: [`Ask::sign`] signs with it.
    /// `public` is its `authorized_keys` line.
    Stored {
        id: String,
        public: String,
    },
    /// A key with a certificate for it. Where the certificate is refused, the
    /// key is tried on its own.
    Certified {
        certificate: Certificate,
        key: Box<Credential>,
    },
}

impl fmt::Debug for Credential {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Credential::Password(_) => f.write_str("Password(…)"),
            Credential::Key(k) => k.fmt(f),
            Credential::Stored { id, .. } => write!(f, "Stored({id})"),
            Credential::Certified { certificate, key } => write!(f, "Certified({}, {key:?})", certificate.info().key_id),
        }
    }
}

/// What a host accepted for a login. Neither: it wanted nothing (Tailscale
/// SSH does that).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct LoggedIn {
    pub key: bool,
    /// A password, a one-time code or the like, saved or typed.
    pub answers: bool,
}

/// A host key the user hasn't seen yet.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HostKeyQuestion {
    pub hop: Hop,
    pub algorithm: String,
    /// `SHA256:…`, as `ssh-keygen -l` prints it.
    pub fingerprint: String,
    /// The host was confirmed before, with a key of another type.
    pub known_before: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prompt {
    pub text: String,
    /// Show what is typed (a user name or one-time code), rather than dots.
    pub echo: bool,
}

/// What the host wants to know during the login.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Question {
    pub hop: Hop,
    /// The host's own title and instructions; often empty.
    pub title: String,
    pub instructions: String,
    pub prompts: Vec<Prompt>,
    /// The last answer was wrong.
    pub retry: bool,
    /// The saved password was wrong, and nothing was answered since.
    pub saved_refused: bool,
    /// It's the account's password, which can be saved.
    pub can_remember: bool,
}

pub struct Reply {
    /// One per prompt.
    pub answers: Vec<Zeroizing<String>>,
    /// Save the password once it worked.
    pub remember: bool,
}

/// A program on a host wants to use one of the phone's keys (agent
/// forwarding).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyUse {
    /// The host the request came from. Anyone with root there can make it.
    pub hop: Hop,
    pub key: KeyInfo,
    pub purpose: KeyPurpose,
}

/// What the request says the signature is for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyPurpose {
    /// An SSH login as this user. Where to isn't known.
    Login {
        user: String,
    },
    /// A signature for a file or a commit (`git`, `file`).
    Signature {
        namespace: String,
    },
    Unknown,
}

/// What only the user or the platform can answer. Called on threads that may
/// block for as long as it takes.
pub trait Ask: Send + Sync + 'static {
    /// What to log in with, in the order to try. `interactive: false`: only
    /// what is available without asking for a fingerprint or the like.
    fn credentials(&self, hop: &Hop, interactive: bool) -> Vec<Credential>;
    /// The fingerprints of the host's keys, if they are known from somewhere
    /// safe. Then nobody is asked: a key that isn't among them is refused.
    fn expected_keys(&self, _hop: &Hop) -> Vec<String> {
        Vec::new()
    }
    /// Should this host be trusted from now on?
    fn host_key(&self, question: &HostKeyQuestion) -> bool;
    /// `None`: the user cancelled.
    fn answer(&self, question: &Question) -> Option<Reply>;
    /// The password worked and the user wants it saved.
    fn remember_password(&self, hop: &Hop, password: &str);
    /// Sign `data` with the platform's key `id` (ECDSA P-256 with SHA-256).
    /// Returns the ASN.1 signature, as key stores make it.
    fn sign(&self, id: &str, data: &[u8]) -> std::result::Result<Vec<u8>, String>;
    /// Text the host shows before the login.
    fn banner(&self, _hop: &Hop, _text: &str) {}
    /// The keys programs on the host may ask for, while a shell with
    /// [`Terminal::forward_agent`](crate::Terminal::forward_agent) is open:
    /// their `authorized_keys` lines.
    fn agent_keys(&self, _hop: &Hop) -> Vec<String> {
        Vec::new()
    }
    /// Such a program wants a signature. Asked every time.
    fn use_key(&self, _request: &KeyUse) -> bool {
        false
    }
    /// The key itself, once the user agreed to its use.
    fn agent_key(&self, _key: &KeyInfo) -> Option<Credential> {
        None
    }
}

/// Counts open questions, so time limits only count time spent on the
/// network.
#[derive(Clone, Default)]
pub(crate) struct Clock(Arc<AtomicUsize>);

impl Clock {
    /// Run something that may wait for the user, off the async threads.
    pub async fn ask<T: Send + 'static>(&self, f: impl FnOnce() -> T + Send + 'static) -> Result<T> {
        self.0.fetch_add(1, Ordering::AcqRel);
        let r = tokio::task::spawn_blocking(f).await;
        self.0.fetch_sub(1, Ordering::AcqRel);
        r.map_err(|_| Error::Cancelled)
    }

    pub async fn limit<T>(&self, host: &str, limit: Duration, work: impl Future<Output = T>) -> Result<T> {
        const TICK: Duration = Duration::from_millis(250);
        tokio::pin!(work);
        let mut spent = Duration::ZERO;
        loop {
            tokio::select! {
                r = &mut work => return Ok(r),
                () = tokio::time::sleep(TICK) => {
                    if self.0.load(Ordering::Acquire) == 0 {
                        spent += TICK;
                    }
                    if spent >= limit {
                        return Err(Error::Timeout { host: host.into() });
                    }
                }
            }
        }
    }
}

/// What russh calls during a connection to one hop.
pub(crate) struct Events {
    hop: Hop,
    /// The address in use, of several maybe.
    at: String,
    /// Another route is left: a key that isn't the saved one means that
    /// something else has this address here, and is no reason to stop.
    more: bool,
    /// Shells with agent forwarding that are open on this connection.
    forwarding: Arc<AtomicUsize>,
    ask: Arc<dyn Ask>,
    host_keys: HostKeys,
    interactive: bool,
    clock: Clock,
    /// Why we ended the connection: russh reports only that it ended.
    failed: Arc<Mutex<Option<Error>>>,
    /// The user confirmed a host key on this connection.
    confirmed: Arc<std::sync::atomic::AtomicBool>,
}

impl Events {
    async fn verify(&self, key: &PublicKeyOrCertificate) -> Result<()> {
        let hop = &self.hop;
        let key = match key {
            PublicKeyOrCertificate::PublicKey { key, .. } => key.clone(),
            // Not offered by us (`Preferred::host_key_certificates`).
            PublicKeyOrCertificate::Certificate(_) => return Err(Error::HostKeyUnknown { host: hop.host.clone() }),
        };
        let check = self.host_keys.check(&hop.host, hop.port, &key)?;
        let expected = self.ask.expected_keys(hop);
        match check {
            Check::Known => Ok(()),
            Check::Unknown | Check::OtherTypes if !expected.is_empty() => {
                if !expected.contains(&fingerprint(&key)) {
                    return Err(Error::HostKeyUnexpected {
                        host: hop.host.clone(),
                        port: hop.port,
                        at: self.at.as_str().into(),
                        fingerprint: fingerprint(&key),
                    });
                }
                self.host_keys.add(&hop.host, hop.port, &key)
            }
            Check::Revoked => {
                Err(Error::Key(format!("Host key verification failed: the key {} of {} is marked as revoked", fingerprint(&key), hop.host)))
            }
            Check::OtherTypes if self.more => Err(Error::HostKeyUnknown { host: hop.host.clone() }),
            Check::Changed { saved } => Err(Error::HostKeyChanged {
                host: hop.host.clone(),
                port: hop.port,
                at: self.at.as_str().into(),
                algorithm: key.algorithm().as_str().into(),
                fingerprint: fingerprint(&key),
                saved,
            }),
            Check::Unknown | Check::OtherTypes if !self.interactive => Err(Error::HostKeyUnknown { host: hop.host.clone() }),
            Check::Unknown | Check::OtherTypes => {
                let question = HostKeyQuestion {
                    hop: hop.clone(),
                    algorithm: key.algorithm().as_str().into(),
                    fingerprint: fingerprint(&key),
                    known_before: check == Check::OtherTypes,
                };
                let ask = self.ask.clone();
                if !self.clock.ask(move || ask.host_key(&question)).await? {
                    return Err(Error::Cancelled);
                }
                self.confirmed.store(true, Ordering::Release);
                self.host_keys.add(&hop.host, hop.port, &key)
            }
        }
    }
}

impl client::Handler for Events {
    type Error = russh::Error;

    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> std::result::Result<bool, russh::Error> {
        match self.verify(key).await {
            Ok(()) => Ok(true),
            Err(e) => {
                *self.failed.lock() = Some(e);
                Ok(false)
            }
        }
    }

    async fn auth_banner(&mut self, banner: &str, _session: &mut client::Session) -> std::result::Result<(), russh::Error> {
        let (ask, hop, text) = (self.ask.clone(), self.hop.clone(), banner.to_string());
        tokio::task::spawn_blocking(move || ask.banner(&hop, &text));
        Ok(())
    }

    async fn server_channel_open_agent_forward(
        &mut self,
        channel: russh::Channel<client::Msg>,
        reply: client::ChannelOpenHandle,
        _session: &mut client::Session,
    ) -> std::result::Result<(), russh::Error> {
        // Only what a shell asked for: a host can try this at any time.
        if self.forwarding.load(Ordering::Acquire) == 0 {
            log::warn!("{} wanted to use the phone's keys without being allowed to", self.hop.host);
            reply.reject(russh::ChannelOpenFailure::AdministrativelyProhibited).await;
            return Ok(());
        }
        reply.accept().await;
        tokio::spawn(agent::serve(channel.into_stream(), self.ask.clone(), self.hop.clone(), self.forwarding.clone()));
        Ok(())
    }
}

/// An established login. The jump hosts' connections carry the next one's.
pub(crate) struct Live {
    /// The destination is the last one.
    hops: Vec<Handle<Events>>,
    /// How the destination was logged in to.
    by: LoggedIn,
    /// How the first hop was reached.
    route: Route,
    /// See [`Events::forwarding`], of the destination.
    pub(crate) forwarding: Arc<AtomicUsize>,
}

impl Live {
    fn target(&self) -> Option<&Handle<Events>> {
        self.hops.last()
    }

    fn is_closed(&self) -> bool {
        self.hops.iter().any(Handle::is_closed)
    }
}

struct Inner {
    hops: Vec<Hop>,
    ask: Arc<dyn Ask>,
    host_keys: HostKeys,
    /// One login at a time: others wait for it and use it.
    live: tokio::sync::Mutex<Option<Arc<Live>>>,
    /// How the newest login went.
    by: Mutex<Option<LoggedIn>>,
    route: Mutex<Option<Route>>,
    /// Changes when everything in progress should stop.
    stop: watch::Sender<u64>,
}

/// One host, logged in at most once. Clones share the login.
#[derive(Clone)]
pub struct Login(Arc<Inner>);

impl fmt::Debug for Login {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let way: Vec<String> = self.0.hops.iter().map(|h| format!("{}@{}:{}", h.user, h.host, h.port)).collect();
        write!(f, "Login({})", way.join(" → "))
    }
}

impl Login {
    /// `hops`: the jump hosts in order, then the destination. Nothing is
    /// connected yet.
    pub fn new(mut hops: Vec<Hop>, ask: Arc<dyn Ask>, host_keys: HostKeys) -> Self {
        assert!(!hops.is_empty(), "a login needs a host");
        for h in &mut hops {
            h.host = tidy(&h.host);
            for r in &mut h.routes {
                r.host = tidy(&r.host);
            }
        }
        Self(Arc::new(Inner {
            hops,
            ask,
            host_keys,
            live: tokio::sync::Mutex::new(None),
            by: Mutex::new(None),
            route: Mutex::new(None),
            stop: watch::Sender::new(0),
        }))
    }

    pub fn destination(&self) -> &Hop {
        &self.0.hops[self.0.hops.len() - 1]
    }

    /// What the destination accepted the last time; `None` before that.
    pub fn logged_in(&self) -> Option<LoggedIn> {
        *self.0.by.lock()
    }

    /// Which of the first hop's routes the last login took; `None` before that.
    pub fn route(&self) -> Option<Route> {
        self.0.route.lock().clone()
    }

    /// Open a terminal on the destination, as `ssh -t host` would, logging in
    /// first if needed. It ends when the connection does.
    pub fn shell(&self, terminal: &Terminal, interactive: bool) -> Result<Exec> {
        self.block_on(self.open(Some(terminal), "", interactive))
    }

    /// Run `command` on the destination, as `ssh host <command>` would,
    /// logging in first if needed. `interactive: false`: fail instead of
    /// asking the user anything.
    pub fn exec(&self, command: &str, interactive: bool) -> Result<Exec> {
        self.block_on(self.open(None, command, interactive))
    }

    /// Log in without running anything.
    pub fn connect(&self, interactive: bool) -> Result<()> {
        self.block_on(async { self.live(interactive).await.map(|_| ()) })
    }

    /// Whether the login still answers. One that doesn't is dropped, and what
    /// runs over it ends. Blocks for a few seconds at most.
    pub fn check(&self) -> bool {
        runtime().block_on(async {
            let Ok(slot) = tokio::time::timeout(CHANNEL_TIMEOUT, self.0.live.lock()).await else { return true };
            let Some(live) = slot.clone() else { return false };
            drop(slot);
            let Some(target) = live.target() else { return false };
            let answers = match tokio::time::timeout(CHANNEL_TIMEOUT, target.channel_open_session()).await {
                Ok(Ok(channel)) => {
                    let _ = channel.close().await;
                    true
                }
                // It says no, so it's there.
                Ok(Err(russh::Error::ChannelOpenFailure(_))) => true,
                _ => false,
            };
            if !answers {
                self.reset();
            }
            answers
        })
    }

    /// Give up on what is in progress ([`Self::exec`] returns
    /// [`Error::Cancelled`]) and drop the login. The next command logs in
    /// again. For "Cancel" buttons and network changes.
    pub fn reset(&self) {
        self.0.stop.send_modify(|n| *n += 1);
        let inner = self.0.clone();
        runtime().spawn(async move {
            if let Some(live) = inner.live.lock().await.take() {
                for h in live.hops.iter().rev() {
                    let bye = h.disconnect(russh::Disconnect::ByApplication, "", "");
                    let _ = tokio::time::timeout(Duration::from_secs(1), bye).await;
                }
            }
        });
    }

    fn block_on<T>(&self, work: impl Future<Output = Result<T>>) -> Result<T> {
        let mut stop = self.0.stop.subscribe();
        runtime().block_on(async {
            tokio::select! {
                r = work => r,
                _ = stop.changed() => Err(Error::Cancelled),
            }
        })
    }

    async fn open(&self, terminal: Option<&Terminal>, command: &str, interactive: bool) -> Result<Exec> {
        let host = &self.destination().host;
        for fresh in [false, true] {
            let live = self.live(interactive).await?;
            let Some(target) = live.target() else { break };
            match tokio::time::timeout(CHANNEL_TIMEOUT, target.channel_open_session()).await {
                Ok(Ok(channel)) => {
                    let forwards = match terminal {
                        Some(t) => t.start(&channel, &live).await.map_err(|e| Error::from_russh(host, e))?,
                        None => {
                            channel.exec(true, command).await.map_err(|e| Error::from_russh(host, e))?;
                            None
                        }
                    };
                    return Ok(exec::start(channel, live, forwards));
                }
                // The host answered: a new login wouldn't change that.
                Ok(Err(russh::Error::ChannelOpenFailure(why))) => {
                    return Err(Error::closed(host, format!("it doesn't allow another session ({why:?})")));
                }
                Ok(Err(e)) if fresh => return Err(Error::from_russh(host, e)),
                Err(_) if fresh => return Err(Error::Timeout { host: host.clone() }),
                other => {
                    log::info!("the login on {host} is gone ({}), logging in again", if other.is_err() { "no answer" } else { "closed" });
                    let mut slot = self.0.live.lock().await;
                    if slot.as_ref().is_some_and(|l| Arc::ptr_eq(l, &live)) {
                        *slot = None;
                    }
                }
            }
        }
        Err(Error::Timeout { host: host.clone() })
    }

    /// The current login, or a new one.
    async fn live(&self, interactive: bool) -> Result<Arc<Live>> {
        let mut slot = self.0.live.lock().await;
        if let Some(live) = slot.as_ref().filter(|l| !l.is_closed()) {
            return Ok(live.clone());
        }
        *slot = None;
        let live = match self.log_in(interactive).await {
            // Hosts end a login that takes too long, which reading a
            // fingerprint can. The key is saved now: go on without the user.
            Err((e @ Error::Closed { .. }, true)) => {
                log::info!("{e} while the user was asked; trying once more");
                self.log_in(interactive).await
            }
            r => r,
        };
        let live = Arc::new(live.map_err(|(e, _)| e)?);
        *slot = Some(live.clone());
        *self.0.by.lock() = Some(live.by);
        *self.0.route.lock() = Some(live.route.clone());
        Ok(live)
    }

    /// Connect and log in to every hop. With an error: whether the user
    /// confirmed a host key meanwhile.
    async fn log_in(&self, interactive: bool) -> std::result::Result<Live, (Error, bool)> {
        let mut hops: Vec<Handle<Events>> = Vec::new();
        let mut by = LoggedIn::default();
        let mut taken = None;
        let mut forwarding = Arc::default();
        for hop in &self.0.hops {
            let confirmed = Arc::new(std::sync::atomic::AtomicBool::new(false));
            let mut ways = hop.ways();
            // Another computer can have the address here that this host has at
            // home: then the next route may be the right one.
            let mut first: Option<Error> = None;
            let (handle, accepted, route) = loop {
                let r = self.reach(hops.last(), hop, &mut ways, interactive, &confirmed, &mut forwarding).await;
                match r {
                    Ok(done) => break done,
                    Err(e) if !ways.is_empty() && e.may_be_another_host() && !confirmed.load(Ordering::Acquire) => {
                        log::info!("{e}; trying the other ways to {}", hop.host);
                        // Of several, a changed key is what the user must know.
                        if first.as_ref().is_none_or(|f| !matches!(f, Error::HostKeyChanged { .. })) {
                            first = Some(e);
                        }
                    }
                    Err(e) => {
                        let e = match first {
                            Some(f) if matches!(f, Error::HostKeyChanged { .. }) || e.is_unreachable() => f,
                            _ => e,
                        };
                        return Err((e, confirmed.load(Ordering::Acquire)));
                    }
                }
            };
            taken.get_or_insert(route);
            hops.push(handle);
            by = accepted;
        }
        let route = taken.expect("a login has a hop");
        Ok(Live { hops, by, route, forwarding })
    }

    /// One try at `hop`, over the first of `ways` that answers, which is then
    /// taken out of the list.
    async fn reach(
        &self,
        before: Option<&Handle<Events>>,
        hop: &Hop,
        ways: &mut Vec<Route>,
        interactive: bool,
        confirmed: &Arc<std::sync::atomic::AtomicBool>,
        forwarding: &mut Arc<AtomicUsize>,
    ) -> Result<(Handle<Events>, LoggedIn, Route)> {
        let Some(before) = before else {
            let (stream, i) = match connect::first(ways).await {
                Ok(r) => r,
                Err(e) => {
                    ways.clear();
                    return Err(e);
                }
            };
            let route = ways.remove(i);
            let (handle, by) = self.hop((hop, &route), stream, interactive, confirmed, !ways.is_empty(), forwarding).await?;
            return Ok((handle, by, route));
        };
        let route = ways.remove(0);
        let open = before.channel_open_direct_tcpip(route.host.as_str(), route.port.into(), "127.0.0.1", 0);
        let channel =
            tokio::time::timeout(HANDSHAKE_TIMEOUT, open).await.map_err(|_| Error::Timeout { host: hop.host.clone() })?.map_err(|e| {
                log::info!("from the jump host to {}: {e}", hop.host);
                Error::Unreachable { host: hop.host.clone(), why: "can't be reached from the jump host".into() }
            })?;
        let (handle, by) = self.hop((hop, &route), channel.into_stream(), interactive, confirmed, !ways.is_empty(), forwarding).await?;
        Ok((handle, by, route))
    }

    async fn hop(
        &self,
        (hop, at): (&Hop, &Route),
        stream: impl AsyncRead + AsyncWrite + Unpin + Send + 'static,
        interactive: bool,
        confirmed: &Arc<std::sync::atomic::AtomicBool>,
        more: bool,
        forwarding: &mut Arc<AtomicUsize>,
    ) -> Result<(Handle<Events>, LoggedIn)> {
        *forwarding = Arc::default();
        let clock = Clock::default();
        let failed = Arc::new(Mutex::new(None));
        let events = Events {
            hop: hop.clone(),
            at: at.host.clone(),
            more,
            forwarding: forwarding.clone(),
            ask: self.0.ask.clone(),
            host_keys: self.0.host_keys.clone(),
            interactive,
            clock: clock.clone(),
            failed: failed.clone(),
            confirmed: confirmed.clone(),
        };
        let mut config = client::Config::default();
        config.client_id = russh::SshId::Standard(std::borrow::Cow::Borrowed(concat!("SSH-2.0-goatty_mobile_", env!("CARGO_PKG_VERSION"))));
        // goattyd's own ping notices a dead link much sooner; this is for
        // logins without a running command.
        config.keepalive_interval = Some(Duration::from_secs(45));
        config.keepalive_max = 2;
        config.preferred = preferred(&self.0.host_keys.algorithms(&hop.host, hop.port));
        let config = Arc::new(config);
        let connected = clock.limit(&hop.host, HANDSHAKE_TIMEOUT, client::connect_stream(config, stream, events)).await;
        // Our own reason says more than "disconnected".
        let ours = failed.lock().take();
        let mut handle = match (connected, ours) {
            (_, Some(e)) => return Err(e),
            (Ok(Ok(handle)), None) => handle,
            (Ok(Err(e)), None) => return Err(Error::from_russh(&hop.host, e)),
            (Err(e), None) => return Err(e),
        };
        let by = auth::log_in(&mut handle, hop, &self.0.ask, interactive, &clock, HANDSHAKE_TIMEOUT).await?;
        Ok((handle, by))
    }
}

/// How long a server may take to show its key to [`shows_one_of`].
const LOOK_TIMEOUT: Duration = Duration::from_secs(8);

/// Looks at the server's key and leaves.
struct Look {
    saved: Vec<PublicKey>,
    found: Arc<AtomicBool>,
}

impl client::Handler for Look {
    type Error = russh::Error;

    // The server has signed the key exchange with it by now.
    async fn check_server_key(&mut self, key: &PublicKeyOrCertificate) -> std::result::Result<bool, russh::Error> {
        if let PublicKeyOrCertificate::PublicKey { key, .. } = key {
            self.found.store(self.saved.iter().any(|k| k.key_data() == key.key_data()), Ordering::Release);
        }
        Ok(false)
    }
}

/// See [`HostKeys::is_at`].
pub(crate) fn shows_one_of(saved: Vec<PublicKey>, stream: std::net::TcpStream) -> bool {
    let known: Vec<Algorithm> = saved.iter().map(PublicKey::algorithm).collect();
    let mut config = client::Config::default();
    config.preferred = preferred(&known);
    let found = Arc::new(AtomicBool::new(false));
    let look = Look { saved, found: found.clone() };
    runtime().block_on(async {
        let Ok(stream) = stream.set_nonblocking(true).and_then(|()| tokio::net::TcpStream::from_std(stream)) else { return };
        // It always ends with an error: the key is never accepted.
        let _ = tokio::time::timeout(LOOK_TIMEOUT, client::connect_stream(Arc::new(config), stream, look)).await;
    });
    found.load(Ordering::Acquire)
}

/// russh's algorithms, with the host key types we have for this host first.
fn preferred(known: &[Algorithm]) -> Preferred {
    let mut p = Preferred::DEFAULT;
    // russh leaves out the large fixed groups because they cost a server much
    // CPU time. For us it's one exchange per login, and some hardened hosts
    // offer nothing else. In OpenSSH's order: before group 14.
    let mut kex = p.kex.into_owned();
    let at = kex.iter().position(|k| *k == kex::DH_G14_SHA256).unwrap_or(0);
    kex.splice(at..at, [kex::DH_G16_SHA512, kex::DH_G18_SHA512]);
    p.kex = kex.into();
    if !known.is_empty() {
        // An RSA key is one key with several signature algorithms.
        let is_known =
            |a: &Algorithm| known.iter().any(|k| k == a || (matches!(k, Algorithm::Rsa { .. }) && matches!(a, Algorithm::Rsa { .. })));
        let (mut first, rest): (Vec<_>, Vec<_>) = p.key.iter().cloned().partition(is_known);
        first.extend(rest);
        p.key = first.into();
    }
    p
}

#[cfg(test)]
mod tests {
    use russh::keys::EcdsaCurve;

    use super::*;

    #[test]
    fn known_key_types_come_first() {
        let p256 = Algorithm::Ecdsa { curve: EcdsaCurve::NistP256 };
        assert_eq!(preferred(&[]).key[0], Algorithm::Ed25519);
        let p = preferred(std::slice::from_ref(&p256));
        assert_eq!(p.key[0], p256);
        assert_eq!(p.key.len(), Preferred::DEFAULT.key.len());
        let p = preferred(&[Algorithm::Rsa { hash: None }]);
        assert!(p.key[..2].iter().all(|a| matches!(a, Algorithm::Rsa { hash: Some(_) })), "{:?}", p.key);
    }

    #[test]
    fn large_groups_are_offered_after_the_quick_exchanges() {
        let kex = preferred(&[]).kex;
        let at = |name| kex.iter().position(|k| *k == name).unwrap();
        assert!(at(kex::CURVE25519) < at(kex::DH_GEX_SHA256) && at(kex::DH_GEX_SHA256) < at(kex::DH_G16_SHA512));
        assert_eq!([at(kex::DH_G18_SHA512), at(kex::DH_G14_SHA256)], [at(kex::DH_G16_SHA512) + 1, at(kex::DH_G16_SHA512) + 2]);
    }

    #[test]
    fn questions_stop_the_clock() {
        runtime().block_on(async {
            let clock = Clock::default();
            let c = clock.clone();
            let slow_user = async move { c.ask(|| std::thread::sleep(Duration::from_millis(900))).await };
            clock.limit("x", Duration::from_millis(500), slow_user).await.unwrap().unwrap();
            let hangs = clock.limit("x", Duration::from_millis(500), std::future::pending::<()>()).await;
            assert!(matches!(hangs, Err(Error::Timeout { .. })));
        });
    }
}
