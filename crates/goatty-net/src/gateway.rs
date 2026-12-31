//! The gateway handshake: what every connection to a host's tailnet port
//! goes through before the goatty protocol.
//!
//! Newline-delimited JSON, one message each way per step:
//!
//! ```text
//! host   → { gateway: 1, goatty, name, key, nonce, commit, protocol }   greeting
//! client → { op: "probe" }                         → { answer: "probe", pairing }, then closed
//! client → { op: "auth", key, nonce, sig }         → { answer: "welcome", sig } → goatty protocol
//! client → { op: "pair", key, nonce, name, sig }   → { answer: "confirm", reveal, sig } … { answer: "paired" }
//!                                                    (or { answer: "refused", reason, code })
//! ```
//!
//! The pairing code comes from both keys, the host's pairing nonce and the
//! client's nonce. The host only *commits* to its pairing nonce in the
//! greeting (`commit` = a hash of its key and the nonce) and reveals it
//! after the client sent its own, so neither side can pick its nonce after
//! seeing the other's. Without that, a device in the middle could try
//! about a million nonces until both screens showed the same code.
//!
//! Every signature covers both public keys and both nonces (fresh per
//! connection), so neither can be replayed: the client's proves it holds
//! a paired key, the host's that it is the host the client pinned. When both
//! sides support ephemeral X25519 (`eph`), both ephemeral public keys are
//! signed into the handshake and the stream switches to framed
//! ChaCha20-Poly1305 end-to-end encryption (mandatory on LAN TCP; automatic
//! over Tailscale with backward compatibility for older daemons). Pairing is
//! only possible while the host's user has the pairing window open. Short-code
//! pairing uses balanced CPace-Ristretto255 PAKE with mutual key confirmation.
//!
//! After `pair` the client says nothing until the host's answer, and it
//! cancels by closing the connection. The host watches for that while its user
//! compares the digits ([`ClientStream::hung_up`]) and withdraws the request:
//! a client that is gone is never asked about, nor paired.

use std::collections::VecDeque;
use std::io::{BufRead, Read, Write};
use std::time::{Duration, Instant};

use anyhow::{Context, Result, bail};
use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};

use crate::crypto::{CpacePeer, EphemeralKey, SessionCipher};
use crate::identity::{self, Identity};
use crate::pairing::{self, Device, Devices};
use crate::{Paths, hex};

/// The gateway handshake's version (in the greeting).
pub const VERSION: u32 = 1;
/// Longest line either side accepts.
const MAX_LINE: usize = 4096;
/// At most this many pairing requests wait for the host's user at once.
const MAX_PENDING: usize = 3;
/// At most this many pairing attempts per opened window.
const MAX_PAIR_ATTEMPTS: u32 = 10;
/// At most this many short-code PAKE attempts per opened pairing window.
const MAX_SHORT_CODE_ATTEMPTS: u32 = 5;
/// After this many failed authentications within a minute, refuse every
/// authentication for the rest of that minute.
const MAX_FAILURES_PER_MINUTE: usize = 20;
/// How often a waiting pairing request checks that its client is still there.
/// Only while one waits, and a decision doesn't wait for it.
const HANGUP_CHECK: Duration = Duration::from_millis(250);
/// How long [`Gateway::decide`] waits to learn what became of a confirmation.
/// It takes a write of `devices.json`, so this only bounds a stuck disk.
const SETTLE_TIMEOUT: Duration = Duration::from_secs(3);
/// How long a pairing window stays open unless closed earlier.
pub const PAIRING_WINDOW: Duration = Duration::from_secs(5 * 60);

/// The host's first message.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Greeting {
    pub gateway: u32,
    /// The host's goatty version.
    pub goatty: String,
    /// The host's name (its hostname).
    pub name: String,
    /// The host's public key (hex).
    pub key: String,
    /// Fresh per connection: what the client signs to authenticate.
    pub nonce: String,
    /// The host's commitment to its pairing nonce ([`commitment`]),
    /// revealed in `Confirm` once the client sent its nonce.
    pub commit: String,
    /// The goatty protocol versions the host's goattyd speaks.
    pub protocol: (u32, u32),
    /// The host's operating system (`linux`, `macos`, `windows`), when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub os: Option<String>,
    /// Ephemeral X25519 public key (64 hex chars) for end-to-end session
    /// encryption. Present in all builds that support encrypted streams.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub eph: Option<String>,
}

/// The commitment to a pairing nonce: SHA-256 over the host's key and the
/// nonce (hex).
pub fn commitment(host_key: &str, pair_nonce: &str) -> String {
    use sha2::{Digest, Sha256};
    hex(&Sha256::digest(transcript(PAIR_COMMIT, host_key, pair_nonce, "", "")))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
enum Hello {
    Probe,
    Auth {
        key: String,
        nonce: String,
        sig: String,
        /// Ephemeral X25519 public key (64 hex chars) when negotiating E2E
        /// ChaCha20-Poly1305 encryption.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        eph: Option<String>,
    },
    Pair {
        key: String,
        nonce: String,
        name: String,
        sig: String,
    },
    PairToken {
        key: String,
        nonce: String,
        name: String,
        sig: String,
        proof: String,
    },
    PairCode {
        key: String,
        nonce: String,
        name: String,
        /// Client's CPace-Ristretto255 public element (64 hex chars).
        cpace: String,
        sig: String,
    },
}

/// Client's second message in CPace short-code pairing, sent only after the
/// client verified the host's `CodeChallenge` confirmation tag.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct CodeConfirm {
    confirm: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "answer", rename_all = "snake_case")]
enum Answer {
    Probe {
        pairing: bool,
    },
    Welcome {
        sig: String,
    },
    /// `reveal`: the pairing nonce the greeting committed to.
    Confirm {
        reveal: String,
        sig: String,
    },
    /// Host's CPace-Ristretto255 response and key-confirmation tag.
    CodeChallenge {
        cpace: String,
        confirm: String,
        sig: String,
    },
    Paired,
    TokenPaired {
        sig: String,
    },
    Refused {
        reason: String,
        code: Refusal,
    },
}

/// Why a host refused.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    /// This device's key isn't paired with the host (any more).
    NotPaired,
    /// Pairing isn't open on the host.
    PairingClosed,
    /// The host's user rejected the pairing, or the window closed first.
    Rejected,
    /// Too many attempts; try later.
    TooMany,
    BadRequest,
}

/// What went wrong talking to a gateway, for the GUI to act on.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GatewayError {
    Refused {
        code: Refusal,
        reason: String,
    },
    /// The host shows another key than the one pinned when pairing.
    HostKeyChanged {
        name: String,
    },
    /// Whatever answered isn't a goatty gateway.
    NotGoatty,
}

impl std::fmt::Display for GatewayError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            GatewayError::Refused { reason, .. } => f.write_str(reason),
            GatewayError::HostKeyChanged { name } => write!(
                f,
                "{name} shows a different goatty key than when you paired: refusing to connect (if it was reinstalled, forget it and pair again)"
            ),
            GatewayError::NotGoatty => f.write_str("no goatty answers on that port"),
        }
    }
}

impl std::error::Error for GatewayError {}

impl GatewayError {
    /// The refusal behind `e`, if a gateway refused.
    pub fn refusal(e: &anyhow::Error) -> Option<Refusal> {
        e.chain().find_map(|c| match c.downcast_ref::<GatewayError>() {
            Some(GatewayError::Refused { code, .. }) => Some(*code),
            _ => None,
        })
    }
}

fn transcript_parts(parts: &[&str]) -> Vec<u8> {
    let mut out = Vec::new();
    for part in parts {
        out.extend_from_slice(&(part.len() as u32).to_le_bytes());
        out.extend_from_slice(part.as_bytes());
    }
    out
}

fn transcript(domain: &str, host_key: &str, host_nonce: &str, client_key: &str, client_nonce: &str) -> Vec<u8> {
    transcript_parts(&[domain, host_key, host_nonce, client_key, client_nonce])
}

fn auth_e2e_transcript(
    domain: &str,
    host_key: &str,
    host_nonce: &str,
    host_eph: &str,
    client_key: &str,
    client_nonce: &str,
    client_eph: &str,
) -> Vec<u8> {
    transcript_parts(&[domain, host_key, host_nonce, host_eph, client_key, client_nonce, client_eph])
}

const AUTH: &str = "goatty-gateway-auth-v1";
const AUTH_HOST: &str = "goatty-gateway-auth-host-v1";
const AUTH_E2E: &str = "goatty-gateway-auth-e2e-v1";
const AUTH_HOST_E2E: &str = "goatty-gateway-auth-host-e2e-v1";
const PAIR: &str = "goatty-gateway-pair-v1";
const PAIR_HOST: &str = "goatty-gateway-pair-host-v1";
const PAIR_COMMIT: &str = "goatty-gateway-pair-commit-v1";
const PAIR_TOKEN: &str = "goatty-gateway-pair-token-v1";
const PAIR_TOKEN_HOST: &str = "goatty-gateway-pair-token-host-v1";
const PAIR_TOKEN_PROOF: &str = "goatty-gateway-pair-token-proof-v1";
const PAIR_CODE: &str = "goatty-gateway-pair-code-v2";
const PAIR_CODE_HOST: &str = "goatty-gateway-pair-code-host-v2";
const PAIR_CODE_SID: &str = "goatty-gateway-pair-code-sid-v2";

fn token_proof(host_key: &str, host_nonce: &str, client_key: &str, client_nonce: &str, secret: &str) -> String {
    use sha2::{Digest, Sha256};
    let mut h = Sha256::new();
    for part in [PAIR_TOKEN_PROOF, host_key, host_nonce, client_key, client_nonce, secret] {
        h.update((part.len() as u32).to_le_bytes());
        h.update(part.as_bytes());
    }
    hex(&h.finalize())
}

/// Session ID for CPace short-code pairing, binding both Ed25519 keys and
/// both fresh handshake nonces.
fn cpace_sid(host_key: &str, host_nonce: &str, client_key: &str, client_nonce: &str) -> [u8; 32] {
    use sha2::{Digest, Sha256};
    Sha256::digest(transcript(PAIR_CODE_SID, host_key, host_nonce, client_key, client_nonce)).into()
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn send<T: Serialize>(w: &mut impl Write, msg: &T) -> Result<()> {
    let mut line = serde_json::to_vec(msg)?;
    line.push(b'\n');
    w.write_all(&line)?;
    w.flush()?;
    Ok(())
}

/// One line, read a byte at a time so nothing after it is consumed: the
/// goatty protocol that follows a welcome is read by someone else.
fn read_line_unbuffered(r: &mut impl Read) -> Result<String> {
    let mut line = Vec::new();
    let mut byte = [0u8];
    loop {
        if r.read(&mut byte)? == 0 {
            bail!("connection closed during the gateway handshake");
        }
        if byte[0] == b'\n' {
            break;
        }
        line.push(byte[0]);
        if line.len() > MAX_LINE {
            bail!("gateway handshake line too long");
        }
    }
    Ok(String::from_utf8(line)?)
}

fn read_line(r: &mut impl BufRead) -> Result<String> {
    let mut line = Vec::new();
    let n = r.take(MAX_LINE as u64 + 1).read_until(b'\n', &mut line)?;
    if n == 0 {
        bail!("connection closed during the gateway handshake");
    }
    if line.last() != Some(&b'\n') {
        bail!("gateway handshake line too long");
    }
    line.pop();
    Ok(String::from_utf8(line)?)
}

/// A client's connection, as the host side of the handshake needs it.
pub trait ClientStream: Read + Write {
    /// Whether the client is gone (it closed the connection, or the connection
    /// broke). Asked while a client has nothing to say, so one that talks
    /// counts as gone too: its bytes would hide the end of the connection
    /// behind them. Never blocks, takes nothing off the stream, and doesn't
    /// depend on its timeouts.
    ///
    /// A connection that died without a word (no route, no power) still counts
    /// as there.
    fn hung_up(&mut self) -> bool;
}

/// What a `peek` for [`ClientStream::hung_up`] says.
fn peeked_end(peeked: std::io::Result<usize>) -> bool {
    use std::io::ErrorKind::{Interrupted, WouldBlock};
    match peeked {
        Ok(_) => true,
        Err(e) => !matches!(e.kind(), WouldBlock | Interrupted),
    }
}

#[cfg(unix)]
fn socket_hung_up(s: &impl std::os::fd::AsRawFd) -> bool {
    let mut byte = 0u8;
    // SAFETY: the descriptor is open for as long as `s` is borrowed, and the
    // buffer is one writable byte that outlives the call.
    let n = unsafe { libc::recv(s.as_raw_fd(), (&raw mut byte).cast(), 1, libc::MSG_PEEK | libc::MSG_DONTWAIT) };
    peeked_end(usize::try_from(n).map_err(|_| std::io::Error::last_os_error()))
}

#[cfg(unix)]
impl ClientStream for std::os::unix::net::UnixStream {
    fn hung_up(&mut self) -> bool {
        socket_hung_up(self)
    }
}

impl ClientStream for std::net::TcpStream {
    #[cfg(unix)]
    fn hung_up(&mut self) -> bool {
        socket_hung_up(self)
    }

    /// Winsock has no `MSG_DONTWAIT`. Nothing else uses the socket during the
    /// handshake, so it can be non-blocking for a moment.
    #[cfg(not(unix))]
    fn hung_up(&mut self) -> bool {
        if self.set_nonblocking(true).is_err() {
            return true;
        }
        let gone = peeked_end(self.peek(&mut [0u8]));
        self.set_nonblocking(false).is_err() || gone
    }
}

/// Facts about the host for the greeting.
#[derive(Debug, Clone)]
pub struct HostInfo {
    pub name: String,
    pub goatty: String,
    pub protocol: (u32, u32),
}

/// A pairing request waiting for the host's user.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PendingPair {
    pub id: u32,
    /// The name the device gave.
    pub name: String,
    pub key: String,
    /// The code its screen shows.
    pub code: String,
}

/// The pairing window, when open.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct PairingWindow {
    pub secs_left: u64,
    pub pending: Vec<PendingPair>,
    /// Requests whose device cancelled (or lost its connection) before it was
    /// paired, unless it asked again since. Always empty from an older goattyd.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub withdrawn: Vec<PendingPair>,
    /// Single-use pairing code (`goatty-pair:…`) that lets a client pair in
    /// one paste without a second confirmation step on this host. Populated by
    /// [`crate::host::Host::status`] when Tailscale or LAN is active.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub token: Option<String>,
    /// Single-use short pairing code (`XXXX-XXXX`), easy to type on a phone or
    /// laptop when pairing with a discovered device.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub short_code: Option<String>,
}

#[derive(Default)]
struct PairingState {
    open_until: Option<Instant>,
    attempts: u32,
    short_code_failures: u32,
    /// The requests whose connections wait, with the user's decision. A
    /// confirmed one stays until it's settled (paired, or the client was gone).
    pending: Vec<(PendingPair, Option<bool>)>,
    /// The latest request of each device that left before it was paired.
    withdrawn: Vec<PendingPair>,
    next_id: u32,
    /// Single-use 128-bit secret (hex) active for the current pairing window.
    token_secret: Option<String>,
    /// Single-use 8-char Crockford Base32 short code (`XXXX-XXXX`) active for
    /// the current pairing window.
    short_code: Option<String>,
    /// The device that opened the window, if it wasn't this host's user.
    shared_by: Option<String>,
}

impl PairingState {
    fn is_open(&self) -> bool {
        self.open_until.is_some_and(|t| Instant::now() < t)
    }
}

/// What became of a pairing request with six digits.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    /// Saved, and the client was told.
    Paired,
    /// The host's user said no, the window closed, or everything was forgotten.
    Rejected,
    /// The client went away first: not paired.
    Withdrawn,
}

/// The host side: answers handshakes, keeps the pairing window and the
/// paired devices.
pub struct Gateway {
    identity: Identity,
    paths: Paths,
    info: HostInfo,
    pairing: Mutex<PairingState>,
    changed: Condvar,
    failures: Mutex<VecDeque<Instant>>,
    /// Held across every read-modify-write of `devices.json`. The number
    /// counts `forget_all`s: an approved pairing that started before one
    /// isn't saved.
    devices: Mutex<u64>,
}

/// The outcome of a handshake that went through.
#[derive(Debug)]
pub enum Accepted {
    /// A paired device (legacy unencrypted over WireGuard): the goatty
    /// protocol follows directly on the stream.
    Device(Device),
    /// A paired device with negotiated end-to-end ChaCha20-Poly1305 encryption:
    /// wrap the stream with `SessionCipher` before running the goatty protocol.
    EncryptedDevice(Device, SessionCipher),
    /// A probe or a pairing: the connection is done.
    Done,
}

impl Gateway {
    pub fn new(paths: Paths, info: HostInfo) -> Result<Self> {
        let identity = Identity::load_or_create(&paths.key())?;
        Ok(Self {
            identity,
            paths,
            info,
            pairing: Mutex::default(),
            changed: Condvar::new(),
            failures: Mutex::default(),
            devices: Mutex::new(0),
        })
    }

    pub fn public_key(&self) -> String {
        self.identity.public()
    }

    /// Accept pairing requests for `duration`, generating fresh single-use
    /// pairing codes (a 128-bit token secret and an 8-character short code)
    /// for this window.
    pub fn open_pairing(&self, duration: Duration) {
        self.open_pairing_for(duration, None);
    }

    /// [`Self::open_pairing`], asked for by the paired device named
    /// `shared_by`: who pairs now was let in by that device.
    pub fn open_pairing_for(&self, duration: Duration, shared_by: Option<String>) {
        let secret = crate::random::<16>().ok().map(|b| hex(&b));
        let short_code = pairing::generate_short_code().ok();
        let mut p = self.pairing.lock();
        p.open_until = Some(Instant::now() + duration);
        p.attempts = 0;
        p.short_code_failures = 0;
        p.withdrawn.clear();
        p.token_secret = secret;
        p.short_code = short_code;
        p.shared_by = shared_by;
        self.changed.notify_all();
    }

    /// Let the paired device `key` share this host, or not any more.
    pub fn set_share(&self, key: &str, share: bool) -> Result<()> {
        let _lock = self.devices.lock();
        let mut d = Devices::load(&self.paths.devices())?;
        let Some(device) = d.devices.iter_mut().find(|d| d.key == key) else {
            bail!("no device with that key is paired");
        };
        if device.share != share {
            device.share = share;
            d.save(&self.paths.devices())?;
        }
        Ok(())
    }

    /// Stop accepting pairing requests; waiting ones are rejected and any
    /// active pairing codes are invalidated.
    pub fn close_pairing(&self) {
        let mut p = self.pairing.lock();
        p.open_until = None;
        p.token_secret = None;
        p.short_code = None;
        for (_, decision) in &mut p.pending {
            decision.get_or_insert(false);
        }
        self.changed.notify_all();
    }

    /// The active single-use pairing secret, if the window is open.
    pub fn pairing_secret(&self) -> Option<String> {
        let p = self.pairing.lock();
        p.is_open().then(|| p.token_secret.clone()).flatten()
    }

    /// The active single-use short pairing code (`XXXX-XXXX`), if the window
    /// is open.
    pub fn pairing_short_code(&self) -> Option<String> {
        let p = self.pairing.lock();
        p.is_open().then(|| p.short_code.clone()).flatten()
    }

    /// Whether the pairing window is currently open.
    pub fn is_pairing_open(&self) -> bool {
        self.pairing.lock().is_open()
    }

    /// When the current pairing window closes, if open.
    pub fn pairing_open_until(&self) -> Option<Instant> {
        let p = self.pairing.lock();
        p.open_until.filter(|&t| Instant::now() < t)
    }

    /// The pairing window, if it's open.
    pub fn pairing(&self) -> Option<PairingWindow> {
        let p = self.pairing.lock();
        let until = p.open_until.filter(|_| p.is_open())?;
        Some(PairingWindow {
            secs_left: until.saturating_duration_since(Instant::now()).as_secs().max(1),
            pending: p.pending.iter().filter(|(_, d)| d.is_none()).map(|(r, _)| r.clone()).collect(),
            withdrawn: p.withdrawn.iter().filter(|w| !p.pending.iter().any(|(r, _)| r.key == w.key)).cloned().collect(),
            token: None,
            short_code: p.short_code.clone(),
        })
    }

    /// Directly authorize a device's public key on this host (used over an
    /// already-authenticated local or SSH control link).
    pub fn authorize_device(&self, key: &str, name: &str, shared_by: Option<String>) -> Result<Device> {
        if !identity::is_public_key(key) {
            bail!("invalid device public key");
        }
        let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
        let name = if name.is_empty() { "goatty".into() } else { name };
        let device = Device { shared_by, ..Device::new(key, &name) };
        let _lock = self.devices.lock();
        let mut d = Devices::load(&self.paths.devices())?;
        d.add(device.clone());
        d.save(&self.paths.devices())?;
        log::info!("authorized device {name} ({})", identity::short(key));
        Ok(device)
    }

    /// The host's user confirmed (or rejected) pairing request `id`. After a
    /// confirmation this waits a moment for its outcome, and fails if the
    /// device had cancelled by then.
    pub fn decide(&self, id: u32, accept: bool) -> Result<()> {
        let cancelled = |r: &PendingPair| anyhow::anyhow!("{} cancelled the pairing", r.name);
        let mut p = self.pairing.lock();
        if let Some(r) = p.withdrawn.iter().find(|r| r.id == id) {
            return Err(cancelled(r));
        }
        let Some((_, decision)) = p.pending.iter_mut().find(|(r, d)| r.id == id && d.is_none()) else {
            bail!("no pairing request {id} is waiting (it was cancelled, or the window closed)");
        };
        *decision = Some(accept);
        self.changed.notify_all();
        if accept {
            let until = Instant::now() + SETTLE_TIMEOUT;
            while p.pending.iter().any(|(r, _)| r.id == id) && !self.changed.wait_until(&mut p, until).timed_out() {}
            if let Some(r) = p.withdrawn.iter().find(|r| r.id == id) {
                return Err(cancelled(r));
            }
        }
        Ok(())
    }

    pub fn devices(&self) -> Result<Vec<Device>> {
        Ok(Devices::load(&self.paths.devices())?.devices)
    }

    /// Forget the devices whose key starts with `prefix` (8+ hex digits).
    pub fn revoke(&self, prefix: &str) -> Result<Vec<Device>> {
        let _lock = self.devices.lock();
        let mut d = Devices::load(&self.paths.devices())?;
        let gone = d.revoke(prefix);
        if !gone.is_empty() {
            d.save(&self.paths.devices())?;
        }
        Ok(gone)
    }

    /// Forget every paired device.
    pub fn forget_all(&self) -> Result<()> {
        let mut epoch = self.devices.lock();
        *epoch += 1;
        // Waiting requests are rejected too.
        self.close_pairing();
        match std::fs::remove_file(self.paths.devices()) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.into()),
            _ => Ok(()),
        }
    }

    fn failed(&self) {
        self.failures.lock().push_back(Instant::now());
    }

    fn too_many_failures(&self) -> bool {
        let mut f = self.failures.lock();
        while f.front().is_some_and(|t| t.elapsed() > Duration::from_secs(60)) {
            f.pop_front();
        }
        f.len() >= MAX_FAILURES_PER_MINUTE
    }

    /// Run the handshake on a new connection (the caller sets a read
    /// timeout). Reads unbuffered: after [`Accepted::Device`] or
    /// [`Accepted::EncryptedDevice`] the stream is positioned at the goatty
    /// protocol (wrapped in [`SessionCipher`] for encrypted connections).
    pub fn accept(&self, stream: &mut impl ClientStream) -> Result<Accepted> {
        self.accept_with(stream, false)
    }

    /// Like [`Self::accept`], optionally requiring end-to-end ChaCha20-Poly1305
    /// encryption (`require_encryption = true` for LAN TCP connections).
    pub fn accept_with(&self, stream: &mut impl ClientStream, require_encryption: bool) -> Result<Accepted> {
        self.accept_with_io(stream, require_encryption, || {})
    }

    /// Like [`Self::accept_with`], invoking `before_answer` right before a
    /// six-digit pairing's final answer is sent, so callers using an absolute
    /// I/O deadline can grant a fresh one. Not earlier: neither the human's
    /// wait nor a slow write of `devices.json` may use it up.
    pub(crate) fn accept_with_io(
        &self,
        stream: &mut impl ClientStream,
        require_encryption: bool,
        before_answer: impl FnMut(),
    ) -> Result<Accepted> {
        let nonce = hex(&crate::random::<32>()?);
        let pair_nonce = hex(&crate::random::<32>()?);
        let host_eph = EphemeralKey::generate()?;
        let host_eph_hex = host_eph.public_hex();
        let host_key = self.identity.public();
        send(
            stream,
            &Greeting {
                gateway: VERSION,
                goatty: self.info.goatty.clone(),
                name: self.info.name.clone(),
                key: host_key.clone(),
                nonce: nonce.clone(),
                commit: commitment(&host_key, &pair_nonce),
                protocol: self.info.protocol,
                os: Some(std::env::consts::OS.into()),
                eph: Some(host_eph_hex.clone()),
            },
        )?;
        let hello: Hello = match serde_json::from_str(&read_line_unbuffered(stream)?) {
            Ok(h) => h,
            Err(e) => {
                refuse(stream, Refusal::BadRequest, "not a goatty gateway request")?;
                bail!("bad gateway request: {e}");
            }
        };
        match hello {
            Hello::Probe => {
                send(stream, &Answer::Probe { pairing: self.pairing.lock().is_open() })?;
                Ok(Accepted::Done)
            }
            Hello::Auth { key, nonce: client_nonce, sig, eph: client_eph } => {
                if require_encryption && client_eph.is_none() {
                    refuse(stream, Refusal::BadRequest, "end-to-end encryption is required on this connection (update goatty)")?;
                    bail!("refused unencrypted auth on encrypted-only gateway");
                }
                let msg = match &client_eph {
                    Some(ce) => auth_e2e_transcript(AUTH_E2E, &host_key, &nonce, &host_eph_hex, &key, &client_nonce, ce),
                    None => transcript(AUTH, &host_key, &nonce, &key, &client_nonce),
                };
                // A valid signature from a paired key always gets in: failed
                // attempts by others must not lock paired devices out.
                let device = identity::verify(&key, &msg, &sig).ok().and_then(|()| {
                    let _lock = self.devices.lock();
                    Devices::load(&self.paths.devices()).ok()?.get(&key).cloned()
                });
                let Some(device) = device else {
                    if self.too_many_failures() {
                        // Slow down whoever is trying (one thread per connection).
                        std::thread::sleep(Duration::from_secs(1));
                        refuse(stream, Refusal::TooMany, "too many failed attempts; try again in a minute")?;
                        bail!("refused an authentication: too many failures");
                    }
                    self.failed();
                    refuse(stream, Refusal::NotPaired, &format!("this device isn't paired with {}", self.info.name))?;
                    bail!("refused key {}: not paired or bad signature", identity::short(&key));
                };
                if let Some(ce) = client_eph {
                    let shared = match host_eph.agree(&ce) {
                        Ok(s) => s,
                        Err(e) => {
                            refuse(stream, Refusal::BadRequest, "invalid ephemeral key")?;
                            return Err(e);
                        }
                    };
                    let host_msg = auth_e2e_transcript(AUTH_HOST_E2E, &host_key, &nonce, &host_eph_hex, &key, &client_nonce, &ce);
                    let sig = self.identity.sign(&host_msg);
                    let transcript_hash: [u8; 32] = {
                        use sha2::{Digest, Sha256};
                        Sha256::digest(&host_msg).into()
                    };
                    let cipher = SessionCipher::derive(&shared, &transcript_hash, false);
                    send(stream, &Answer::Welcome { sig })?;
                    Ok(Accepted::EncryptedDevice(device, cipher))
                } else {
                    let sig = self.identity.sign(&transcript(AUTH_HOST, &host_key, &nonce, &key, &client_nonce));
                    send(stream, &Answer::Welcome { sig })?;
                    Ok(Accepted::Device(device))
                }
            }
            Hello::Pair { key, nonce: client_nonce, name, sig } => {
                let nonces = Nonces { auth: &nonce, pair: &pair_nonce, client: &client_nonce };
                self.pair(stream, &host_key, nonces, &key, &name, &sig, before_answer)?;
                Ok(Accepted::Done)
            }
            Hello::PairToken { key, nonce: client_nonce, name, sig, proof } => {
                self.pair_token(stream, &host_key, &nonce, &key, &client_nonce, &name, &sig, &proof)?;
                Ok(Accepted::Done)
            }
            Hello::PairCode { key, nonce: client_nonce, name, cpace, sig } => {
                self.pair_code(stream, &host_key, &nonce, &key, &client_nonce, &name, &cpace, &sig)?;
                Ok(Accepted::Done)
            }
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn pair_token(
        &self,
        stream: &mut impl ClientStream,
        host_key: &str,
        host_nonce: &str,
        key: &str,
        client_nonce: &str,
        name: &str,
        sig: &str,
        proof: &str,
    ) -> Result<()> {
        if identity::verify(key, &transcript(PAIR_TOKEN, host_key, host_nonce, key, client_nonce), sig).is_err() {
            refuse(stream, Refusal::BadRequest, "bad signature")?;
            bail!("token pairing request with a bad signature");
        }
        let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
        let name = if name.is_empty() { "goatty".into() } else { name };
        let epoch = *self.devices.lock();
        let secret = {
            let mut p = self.pairing.lock();
            if !p.is_open() {
                drop(p);
                let reason = format!("pairing isn't open on {}: run `goattyd net pair` there first", self.info.name);
                refuse(stream, Refusal::PairingClosed, &reason)?;
                return Ok(());
            }
            p.attempts += 1;
            if p.attempts > MAX_PAIR_ATTEMPTS {
                drop(p);
                refuse(stream, Refusal::TooMany, "too many pairing attempts; run `goattyd net pair` again")?;
                return Ok(());
            }
            let Some(secret) = p.token_secret.clone() else {
                drop(p);
                refuse(stream, Refusal::PairingClosed, "this pairing code was already used; generate a new one")?;
                return Ok(());
            };
            secret
        };
        let expected = token_proof(host_key, host_nonce, key, client_nonce, &secret);
        if !ct_eq(proof.as_bytes(), expected.as_bytes()) {
            refuse(stream, Refusal::Rejected, "invalid or expired pairing code")?;
            return Ok(());
        }
        let saved = {
            let current = self.devices.lock();
            // Consume the token atomically under the pairing lock so two
            // concurrent requests cannot redeem the same single-use code.
            let mut p = self.pairing.lock();
            if *current != epoch || !p.is_open() || p.token_secret.as_deref() != Some(secret.as_str()) {
                false
            } else {
                let mut d = Devices::load(&self.paths.devices())?;
                d.add(Device { shared_by: p.shared_by.clone(), ..Device::new(key, &name) });
                d.save(&self.paths.devices())?;
                // Single-use: close the pairing window and reject any waiting requests.
                p.open_until = None;
                p.token_secret = None;
                p.short_code = None;
                for (_, decision) in &mut p.pending {
                    decision.get_or_insert(false);
                }
                self.changed.notify_all();
                true
            }
        };
        if saved {
            log::info!("paired with {name} ({}) via pairing code", identity::short(key));
            let sig = self.identity.sign(&transcript(PAIR_TOKEN_HOST, host_key, host_nonce, key, client_nonce));
            send(stream, &Answer::TokenPaired { sig })?;
        } else {
            refuse(stream, Refusal::Rejected, "the pairing code expired or was already used")?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn pair_code(
        &self,
        stream: &mut impl ClientStream,
        host_key: &str,
        host_nonce: &str,
        key: &str,
        client_nonce: &str,
        name: &str,
        client_cpace_hex: &str,
        sig: &str,
    ) -> Result<()> {
        let client_msg = transcript_parts(&[PAIR_CODE, host_key, host_nonce, key, client_nonce, client_cpace_hex]);
        if identity::verify(key, &client_msg, sig).is_err() {
            refuse(stream, Refusal::BadRequest, "bad signature")?;
            bail!("short-code pairing request with a bad signature");
        }
        let Ok(client_pub) = crate::unhex::<32>(client_cpace_hex) else {
            refuse(stream, Refusal::BadRequest, "invalid CPace element")?;
            bail!("short-code pairing request with invalid CPace hex");
        };
        let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
        let name = if name.is_empty() { "goatty".into() } else { name };
        let epoch = *self.devices.lock();
        // Count the attempt BEFORE sending `CodeChallenge` so an attacker
        // disconnecting early still consumes an online guess.
        let (active_code, attempt_num) = {
            let mut p = self.pairing.lock();
            if !p.is_open() {
                drop(p);
                let reason = format!(
                    "pairing isn't open on {}: open Settings → Network → Show pairing code (or run `goattyd net pair`) there first",
                    self.info.name
                );
                refuse(stream, Refusal::PairingClosed, &reason)?;
                return Ok(());
            }
            p.attempts += 1;
            if p.attempts > MAX_PAIR_ATTEMPTS {
                drop(p);
                refuse(stream, Refusal::TooMany, "too many pairing attempts; generate a new pairing code")?;
                return Ok(());
            }
            if p.short_code_failures >= MAX_SHORT_CODE_ATTEMPTS {
                p.open_until = None;
                p.token_secret = None;
                p.short_code = None;
                for (_, decision) in &mut p.pending {
                    decision.get_or_insert(false);
                }
                self.changed.notify_all();
                drop(p);
                refuse(stream, Refusal::TooMany, "too many wrong codes; the pairing window closed — generate a new code")?;
                return Ok(());
            }
            let Some(code) = p.short_code.clone() else {
                drop(p);
                refuse(stream, Refusal::PairingClosed, "this pairing code was already used; generate a new one")?;
                return Ok(());
            };
            p.short_code_failures += 1;
            (code, p.short_code_failures)
        };
        // Ensure an exhausted attempt window is closed on EVERY unsuccessful
        // exit path (including write errors or CPace errors before CodeConfirm).
        struct ExhaustGuard<'a> {
            gateway: &'a Gateway,
            active_code: &'a str,
            armed: bool,
        }
        impl Drop for ExhaustGuard<'_> {
            fn drop(&mut self) {
                if !self.armed {
                    return;
                }
                let mut p = self.gateway.pairing.lock();
                if p.short_code.as_deref() == Some(self.active_code) {
                    p.open_until = None;
                    p.token_secret = None;
                    p.short_code = None;
                    for (_, decision) in &mut p.pending {
                        decision.get_or_insert(false);
                    }
                    self.gateway.changed.notify_all();
                }
            }
        }
        let mut exhaust_guard = ExhaustGuard { gateway: self, active_code: &active_code, armed: attempt_num >= MAX_SHORT_CODE_ATTEMPTS };

        let Some(norm) = pairing::normalize_short_code(&active_code) else {
            refuse(stream, Refusal::PairingClosed, "no short pairing code is active")?;
            return Ok(());
        };
        let sid = cpace_sid(host_key, host_nonce, key, client_nonce);
        let host_cpace = CpacePeer::start(&norm, &sid)?;
        let host_pub = host_cpace.public;
        let host_cpace_hex = host_cpace.public_hex();
        let (host_confirm, expected_client_confirm) = match host_cpace.finish(client_cpace_hex, &sid, &client_pub, &host_pub) {
            Ok(tags) => tags,
            Err(e) => {
                refuse(stream, Refusal::BadRequest, "invalid CPace element")?;
                return Err(e);
            }
        };
        let host_confirm_hex = hex(&host_confirm);
        let host_msg = transcript_parts(&[
            PAIR_CODE_HOST,
            host_key,
            host_nonce,
            key,
            client_nonce,
            client_cpace_hex,
            &host_cpace_hex,
            &host_confirm_hex,
        ]);
        let host_sig = self.identity.sign(&host_msg);
        send(stream, &Answer::CodeChallenge { cpace: host_cpace_hex, confirm: host_confirm_hex, sig: host_sig })?;

        let confirm_line = read_line_unbuffered(stream)?;
        let client_confirm: CodeConfirm = match serde_json::from_str(&confirm_line) {
            Ok(c) => c,
            Err(_) => {
                refuse(stream, Refusal::BadRequest, "expected key confirmation")?;
                bail!("bad CPace confirmation message");
            }
        };
        let expected_hex = hex(&expected_client_confirm);
        if !ct_eq(client_confirm.confirm.as_bytes(), expected_hex.as_bytes()) {
            if attempt_num >= MAX_SHORT_CODE_ATTEMPTS {
                refuse(stream, Refusal::TooMany, "too many wrong codes; the pairing window closed — generate a new code")?;
            } else {
                refuse(stream, Refusal::Rejected, "wrong pairing code")?;
            }
            return Ok(());
        }
        let saved = {
            let current = self.devices.lock();
            let mut p = self.pairing.lock();
            if *current != epoch || !p.is_open() || p.short_code.as_deref() != Some(active_code.as_str()) {
                false
            } else {
                let mut d = Devices::load(&self.paths.devices())?;
                d.add(Device { shared_by: p.shared_by.clone(), ..Device::new(key, &name) });
                d.save(&self.paths.devices())?;
                p.open_until = None;
                p.token_secret = None;
                p.short_code = None;
                for (_, decision) in &mut p.pending {
                    decision.get_or_insert(false);
                }
                self.changed.notify_all();
                true
            }
        };
        if saved {
            exhaust_guard.armed = false;
            log::info!("paired with {name} ({}) via short pairing code (CPace)", identity::short(key));
            send(stream, &Answer::Paired)?;
        } else {
            refuse(stream, Refusal::Rejected, "the pairing code expired or was already used")?;
        }
        Ok(())
    }

    #[allow(clippy::too_many_arguments)]
    fn pair(
        &self,
        stream: &mut impl ClientStream,
        host_key: &str,
        n: Nonces<'_>,
        key: &str,
        name: &str,
        sig: &str,
        mut before_answer: impl FnMut(),
    ) -> Result<()> {
        if identity::verify(key, &transcript(PAIR, host_key, n.auth, key, n.client), sig).is_err() {
            refuse(stream, Refusal::BadRequest, "bad signature")?;
            bail!("pairing request with a bad signature");
        }
        let name: String = name.chars().filter(|c| !c.is_control()).take(64).collect();
        let name = if name.is_empty() { "goatty".into() } else { name };
        let code = pairing::code(host_key, n.pair, key, n.client);
        let epoch = *self.devices.lock();
        let (id, shared_by) = {
            let mut p = self.pairing.lock();
            if !p.is_open() {
                drop(p);
                let reason = format!("pairing isn't open on {}: choose \"Show pairing code\" there first", self.info.name);
                refuse(stream, Refusal::PairingClosed, &reason)?;
                return Ok(());
            }
            // Decided requests stay until their own connection takes the decision.
            p.attempts += 1;
            let waiting = p.pending.iter().filter(|(_, d)| d.is_none()).count();
            if p.attempts > MAX_PAIR_ATTEMPTS || waiting >= MAX_PENDING {
                drop(p);
                refuse(stream, Refusal::TooMany, "too many pairing requests; open the pairing window again")?;
                return Ok(());
            }
            p.next_id += 1;
            let id = p.next_id;
            p.pending.push((PendingPair { id, name: name.clone(), key: key.into(), code: code.clone() }, None));
            self.changed.notify_all();
            (id, p.shared_by.clone())
        };
        log::info!("pairing request from {name} ({}), code {code}", identity::short(key));
        let sig = self.identity.sign(&transcript(PAIR_HOST, host_key, n.pair, key, n.client));
        let outcome = match send(stream, &Answer::Confirm { reveal: n.pair.into(), sig }) {
            Ok(()) => {
                let decided = self.wait_for_decision(stream, id);
                match decided {
                    Outcome::Paired => {
                        let device = Device { shared_by, ..Device::new(key, &name) };
                        self.save_and_tell(stream, device, epoch, &mut before_answer)
                    }
                    other => Ok(other),
                }
            }
            Err(_) => Ok(Outcome::Withdrawn),
        };
        self.settle(id, *outcome.as_ref().unwrap_or(&Outcome::Rejected));
        match outcome? {
            Outcome::Paired => log::info!("paired with {name} ({})", identity::short(key)),
            Outcome::Withdrawn => log::info!("{name} ({}) cancelled the pairing", identity::short(key)),
            Outcome::Rejected => {
                before_answer();
                refuse(stream, Refusal::Rejected, "the pairing wasn't confirmed on the host")?;
            }
        }
        Ok(())
    }

    /// Until the host's user decides on request `id`, the window closes, or
    /// the client hangs up. That comes before a confirmation: `Paired` means
    /// confirmed while the client was still there.
    fn wait_for_decision(&self, stream: &mut impl ClientStream, id: u32) -> Outcome {
        let mut p = self.pairing.lock();
        loop {
            let decision = p.pending.iter().find(|(r, _)| r.id == id).and_then(|(_, d)| *d);
            if decision == Some(false) {
                return Outcome::Rejected;
            }
            if stream.hung_up() {
                return Outcome::Withdrawn;
            }
            if decision == Some(true) {
                return Outcome::Paired;
            }
            let Some(until) = p.open_until.filter(|_| p.is_open()) else { return Outcome::Rejected };
            let _ = self.changed.wait_until(&mut p, until.min(Instant::now() + HANGUP_CHECK));
        }
    }

    /// Save a confirmed `device` and tell its client, or neither: if the client
    /// is gone by the time it can be told, `devices.json` goes back to what it
    /// was. All under the `devices` lock, so nobody authenticates with an entry
    /// that is taken back. The client is told last because it may connect as
    /// soon as it knows.
    ///
    /// What can't be known here is whether the client read the answer: if the
    /// connection breaks after `Paired` went out, the device stays saved.
    fn save_and_tell(
        &self,
        stream: &mut impl ClientStream,
        device: Device,
        epoch: u64,
        before_answer: &mut impl FnMut(),
    ) -> Result<Outcome> {
        let current = self.devices.lock();
        // Everything was forgotten meanwhile (`Leave`): this approval goes too.
        if *current != epoch {
            return Ok(Outcome::Rejected);
        }
        let before = Devices::load(&self.paths.devices())?;
        if stream.hung_up() {
            return Ok(Outcome::Withdrawn);
        }
        let mut after = before.clone();
        after.add(device);
        after.save(&self.paths.devices())?;
        before_answer();
        if stream.hung_up() || send(stream, &Answer::Paired).is_err() {
            before.save(&self.paths.devices()).context("couldn't take back a pairing whose device was gone")?;
            return Ok(Outcome::Withdrawn);
        }
        Ok(Outcome::Paired)
    }

    /// Request `id` is over: free its slot, and remember it if its client left.
    fn settle(&self, id: u32, outcome: Outcome) {
        let mut p = self.pairing.lock();
        if let Some(i) = p.pending.iter().position(|(r, _)| r.id == id) {
            let (request, _) = p.pending.remove(i);
            p.withdrawn.retain(|w| w.key != request.key);
            if outcome == Outcome::Withdrawn {
                p.withdrawn.push(request);
            }
        }
        self.changed.notify_all();
    }
}

/// The nonces of one gateway connection.
#[derive(Clone, Copy)]
struct Nonces<'a> {
    /// The greeting's (the client signs it).
    auth: &'a str,
    /// The pairing nonce the greeting committed to.
    pair: &'a str,
    /// The client's.
    client: &'a str,
}

fn refuse(w: &mut impl Write, code: Refusal, reason: &str) -> Result<()> {
    send(w, &Answer::Refused { reason: reason.into(), code })
}

fn read_answer(r: &mut impl BufRead) -> Result<Answer> {
    let line = read_line(r)?;
    serde_json::from_str(&line).map_err(|_| GatewayError::NotGoatty.into())
}

/// Read the host's greeting.
pub fn read_greeting(r: &mut impl BufRead) -> Result<Greeting> {
    let line = read_line(r).map_err(|e| e.context(GatewayError::NotGoatty))?;
    let g: Greeting = serde_json::from_str(&line).map_err(|_| GatewayError::NotGoatty)?;
    if g.gateway != VERSION || !identity::is_public_key(&g.key) {
        bail!(GatewayError::NotGoatty);
    }
    Ok(g)
}

/// What a probe found.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Probe {
    pub greeting: Greeting,
    /// The host's pairing window is open.
    pub pairing: bool,
}

/// Ask a gateway who it is (the connection is done afterwards).
pub fn probe(r: &mut impl BufRead, w: &mut impl Write) -> Result<Probe> {
    let greeting = read_greeting(r)?;
    send(w, &Hello::Probe)?;
    match read_answer(r)? {
        Answer::Probe { pairing } => Ok(Probe { greeting, pairing }),
        other => bail!("unexpected answer to a probe: {other:?}"),
    }
}

/// Authenticate with `identity` to a host whose key must be `pinned`
/// (legacy unencrypted over Tailscale WireGuard). Prefer
/// [`authenticate_encrypted`] for new callers.
pub fn authenticate(r: &mut impl BufRead, w: &mut impl Write, identity: &Identity, pinned: &str) -> Result<Greeting> {
    let g = read_greeting(r)?;
    if g.key != pinned {
        bail!(GatewayError::HostKeyChanged { name: g.name });
    }
    let key = identity.public();
    let nonce = hex(&crate::random::<32>()?);
    let sig = identity.sign(&transcript(AUTH, &g.key, &g.nonce, &key, &nonce));
    send(w, &Hello::Auth { key: key.clone(), nonce: nonce.clone(), sig, eph: None })?;
    match read_answer(r)? {
        Answer::Welcome { sig } => {
            identity::verify(&g.key, &transcript(AUTH_HOST, &g.key, &g.nonce, &key, &nonce), &sig)
                .context("the host's answer isn't signed with its key")?;
            Ok(g)
        }
        Answer::Refused { reason, code } => bail!(GatewayError::Refused { code, reason }),
        _ => bail!(GatewayError::NotGoatty),
    }
}

/// Authenticate with `identity` to a host whose key must be `pinned`,
/// negotiating end-to-end ChaCha20-Poly1305 encryption via ephemeral X25519
/// whenever the host advertises `eph` in its greeting.
///
/// When `require_encryption` is `true` (LAN TCP), refuses to connect to a host
/// that does not offer `eph`.
pub fn authenticate_encrypted(
    r: &mut impl BufRead,
    w: &mut impl Write,
    identity: &Identity,
    pinned: &str,
    require_encryption: bool,
) -> Result<(Greeting, Option<SessionCipher>)> {
    let g = read_greeting(r)?;
    if g.key != pinned {
        bail!(GatewayError::HostKeyChanged { name: g.name });
    }
    let key = identity.public();
    let nonce = hex(&crate::random::<32>()?);
    if let Some(host_eph_hex) = g.eph.clone() {
        let client_eph = EphemeralKey::generate()?;
        let client_eph_hex = client_eph.public_hex();
        let shared = client_eph.agree(&host_eph_hex).context("invalid host ephemeral key")?;
        let sig = identity.sign(&auth_e2e_transcript(AUTH_E2E, &g.key, &g.nonce, &host_eph_hex, &key, &nonce, &client_eph_hex));
        send(w, &Hello::Auth { key: key.clone(), nonce: nonce.clone(), sig, eph: Some(client_eph_hex.clone()) })?;
        match read_answer(r)? {
            Answer::Welcome { sig } => {
                let host_msg = auth_e2e_transcript(AUTH_HOST_E2E, &g.key, &g.nonce, &host_eph_hex, &key, &nonce, &client_eph_hex);
                identity::verify(&g.key, &host_msg, &sig).context("the host's answer isn't signed with its key")?;
                let transcript_hash: [u8; 32] = {
                    use sha2::{Digest, Sha256};
                    Sha256::digest(&host_msg).into()
                };
                let cipher = SessionCipher::derive(&shared, &transcript_hash, true);
                Ok((g, Some(cipher)))
            }
            Answer::Refused { reason, code } => bail!(GatewayError::Refused { code, reason }),
            _ => bail!(GatewayError::NotGoatty),
        }
    } else {
        if require_encryption {
            bail!("{} doesn't support encrypted LAN connections (update goattyd there)", g.name);
        }
        let sig = identity.sign(&transcript(AUTH, &g.key, &g.nonce, &key, &nonce));
        send(w, &Hello::Auth { key: key.clone(), nonce: nonce.clone(), sig, eph: None })?;
        match read_answer(r)? {
            Answer::Welcome { sig } => {
                identity::verify(&g.key, &transcript(AUTH_HOST, &g.key, &g.nonce, &key, &nonce), &sig)
                    .context("the host's answer isn't signed with its key")?;
                Ok((g, None))
            }
            Answer::Refused { reason, code } => bail!(GatewayError::Refused { code, reason }),
            _ => bail!(GatewayError::NotGoatty),
        }
    }
}

/// A pairing in progress on the client side: show [`Self::code`], then
/// [`Self::wait`] for the host's user.
pub struct Pairing {
    pub greeting: Greeting,
    /// The code to compare with the host's screen.
    pub code: String,
}

/// Ask the host to pair with `identity`, introducing this computer as
/// `name`. Returns once the host shows the code.
pub fn start_pairing(r: &mut impl BufRead, w: &mut impl Write, identity: &Identity, name: &str) -> Result<Pairing> {
    let g = read_greeting(r)?;
    let key = identity.public();
    let nonce = hex(&crate::random::<32>()?);
    let sig = identity.sign(&transcript(PAIR, &g.key, &g.nonce, &key, &nonce));
    send(w, &Hello::Pair { key: key.clone(), nonce: nonce.clone(), name: name.into(), sig })?;
    match read_answer(r)? {
        Answer::Confirm { reveal, sig } => {
            // The nonce must be the one the host committed to before it saw ours.
            if commitment(&g.key, &reveal) != g.commit {
                bail!("the host's pairing nonce doesn't match its commitment: refusing to pair");
            }
            identity::verify(&g.key, &transcript(PAIR_HOST, &g.key, &reveal, &key, &nonce), &sig)
                .context("the host's answer isn't signed with its key")?;
            let code = pairing::code(&g.key, &reveal, &key, &nonce);
            Ok(Pairing { greeting: g, code })
        }
        Answer::Refused { reason, code } => bail!(GatewayError::Refused { code, reason }),
        _ => bail!(GatewayError::NotGoatty),
    }
}

impl Pairing {
    /// Until the host's user confirms (`Ok`) or rejects.
    pub fn wait(&self, r: &mut impl BufRead) -> Result<()> {
        match read_answer(r)? {
            Answer::Paired => Ok(()),
            Answer::Refused { reason, code } => bail!(GatewayError::Refused { code, reason }),
            _ => bail!(GatewayError::NotGoatty),
        }
    }
}

/// Pair with a host using a one-time [`pairing::PairToken`] printed by the
/// host (`goattyd net pair` or Settings → Network). Verifies the host's key
/// before sending the proof and verifies the host's signature on the reply.
pub fn pair_with_token(
    r: &mut impl BufRead,
    w: &mut impl Write,
    identity: &Identity,
    name: &str,
    token: &pairing::PairToken,
) -> Result<Greeting> {
    let g = read_greeting(r)?;
    if g.key != token.key {
        bail!(GatewayError::HostKeyChanged { name: g.name });
    }
    let key = identity.public();
    let nonce = hex(&crate::random::<32>()?);
    let sig = identity.sign(&transcript(PAIR_TOKEN, &g.key, &g.nonce, &key, &nonce));
    let proof = token_proof(&g.key, &g.nonce, &key, &nonce, &token.secret);
    send(w, &Hello::PairToken { key: key.clone(), nonce: nonce.clone(), name: name.into(), sig, proof })?;
    match read_answer(r)? {
        Answer::TokenPaired { sig } => {
            identity::verify(&g.key, &transcript(PAIR_TOKEN_HOST, &g.key, &g.nonce, &key, &nonce), &sig)
                .context("the host's answer isn't signed with its key")?;
            Ok(g)
        }
        Answer::Refused { reason, code } => bail!(GatewayError::Refused { code, reason }),
        _ => bail!(GatewayError::NotGoatty),
    }
}

/// Pair with a discovered host using its single-use short pairing code
/// (`XXXX-XXXX`) via balanced CPace-Ristretto255 PAKE with mutual key
/// confirmation. Proves the host actually knows the short code before sending
/// client confirmation or pinning the host's key.
pub fn pair_with_short_code(
    r: &mut impl BufRead,
    w: &mut impl Write,
    identity: &Identity,
    name: &str,
    expected_key: Option<&str>,
    short_code: &str,
) -> Result<Greeting> {
    let norm = pairing::normalize_short_code(short_code).context("invalid pairing code (expected an 8-character code like XXXX-XXXX)")?;
    let g = read_greeting(r)?;
    if let Some(expected) = expected_key
        && g.key != expected
    {
        bail!(GatewayError::HostKeyChanged { name: g.name });
    }
    let key = identity.public();
    let nonce = hex(&crate::random::<32>()?);
    let sid = cpace_sid(&g.key, &g.nonce, &key, &nonce);
    let client_cpace = CpacePeer::start(&norm, &sid)?;
    let client_pub = client_cpace.public;
    let client_cpace_hex = client_cpace.public_hex();
    let client_msg = transcript_parts(&[PAIR_CODE, &g.key, &g.nonce, &key, &nonce, &client_cpace_hex]);
    let sig = identity.sign(&client_msg);
    send(w, &Hello::PairCode { key: key.clone(), nonce: nonce.clone(), name: name.into(), cpace: client_cpace_hex.clone(), sig })?;

    let (host_cpace_hex, host_confirm_hex) = match read_answer(r)? {
        Answer::CodeChallenge { cpace, confirm, sig } => {
            let host_msg = transcript_parts(&[PAIR_CODE_HOST, &g.key, &g.nonce, &key, &nonce, &client_cpace_hex, &cpace, &confirm]);
            identity::verify(&g.key, &host_msg, &sig).context("the host's answer isn't signed with its key")?;
            (cpace, confirm)
        }
        Answer::Refused { reason, code } => bail!(GatewayError::Refused { code, reason }),
        _ => bail!(GatewayError::NotGoatty),
    };
    let host_pub = crate::unhex::<32>(&host_cpace_hex).context("invalid host CPace element")?;
    let (expected_host_confirm, client_confirm) = client_cpace.finish(&host_cpace_hex, &sid, &client_pub, &host_pub)?;
    let expected_host_hex = hex(&expected_host_confirm);
    if !ct_eq(host_confirm_hex.as_bytes(), expected_host_hex.as_bytes()) {
        // Abort before sending client confirmation: either the code was
        // mistyped or an impostor host answered without knowing the code.
        bail!(GatewayError::Refused {
            code: Refusal::Rejected,
            reason: format!("wrong pairing code for {} (or host could not prove it knows the code)", g.name),
        });
    }
    send(w, &CodeConfirm { confirm: hex(&client_confirm) })?;
    match read_answer(r)? {
        Answer::Paired => Ok(g),
        Answer::Refused { reason, code } => bail!(GatewayError::Refused { code, reason }),
        _ => bail!(GatewayError::NotGoatty),
    }
}

#[cfg(test)]
mod tests {
    use std::io::BufReader;
    use std::net::{TcpListener, TcpStream};
    use std::sync::Arc;

    use super::*;

    fn stream_pair() -> (TcpStream, TcpStream) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let client = TcpStream::connect(addr).unwrap();
        let (host, _) = listener.accept().unwrap();
        let _ = client.set_nodelay(true);
        let _ = host.set_nodelay(true);
        (client, host)
    }

    fn gateway(dir: &std::path::Path) -> Arc<Gateway> {
        let info = HostInfo { name: "desk".into(), goatty: "0.1.0".into(), protocol: (7, 12) };
        Arc::new(Gateway::new(Paths::new(dir.join("host")), info).unwrap())
    }

    /// Run the host side of one connection in a thread; returns the client
    /// end and the host's outcome.
    fn connect_with(
        g: &Arc<Gateway>,
        require_encryption: bool,
    ) -> (BufReader<TcpStream>, TcpStream, std::thread::JoinHandle<Result<Accepted>>) {
        let (client, mut host) = stream_pair();
        let g = g.clone();
        let handle = std::thread::spawn(move || {
            let r = g.accept_with(&mut host, require_encryption);
            match r {
                Ok(Accepted::Device(dev)) => {
                    // The protocol follows: echo one line to prove the stream is intact.
                    let mut buf = [0u8; 5];
                    host.read_exact(&mut buf).unwrap();
                    host.write_all(&buf).unwrap();
                    Ok(Accepted::Device(dev))
                }
                Ok(Accepted::EncryptedDevice(dev, cipher)) => {
                    let (mut er, mut ew) = cipher.wrap(host.try_clone().unwrap(), host);
                    let mut buf = [0u8; 5];
                    er.read_exact(&mut buf).unwrap();
                    ew.write_all(&buf).unwrap();
                    ew.flush().unwrap();
                    Ok(Accepted::Device(dev))
                }
                other => other,
            }
        });
        let w = client.try_clone().unwrap();
        (BufReader::new(client), w, handle)
    }

    fn connect(g: &Arc<Gateway>) -> (BufReader<TcpStream>, TcpStream, std::thread::JoinHandle<Result<Accepted>>) {
        connect_with(g, false)
    }

    fn pair(g: &Arc<Gateway>, me: &Identity, accept: bool) -> Result<Greeting> {
        let (mut r, mut w, host) = connect(g);
        let p = start_pairing(&mut r, &mut w, me, "laptop")?;
        // The host's user sees the same code.
        let window = g.pairing().unwrap();
        assert_eq!(window.pending.len(), 1);
        assert_eq!(window.pending[0].code, p.code);
        assert_eq!(window.pending[0].name, "laptop");
        g.decide(window.pending[0].id, accept).unwrap();
        let r = p.wait(&mut r).map(|()| p.greeting.clone());
        assert!(matches!(host.join().unwrap().unwrap(), Accepted::Done));
        r
    }

    #[test]
    fn probe_answers_without_a_key() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        let (mut r, mut w, host) = connect(&g);
        let p = probe(&mut r, &mut w).unwrap();
        assert_eq!(p.greeting.name, "desk");
        assert_eq!(p.greeting.key, g.public_key());
        assert_eq!(p.greeting.protocol, (7, 12));
        assert!(!p.pairing);
        assert!(matches!(host.join().unwrap().unwrap(), Accepted::Done));
        g.open_pairing(PAIRING_WINDOW);
        let (mut r, mut w, _) = connect(&g);
        assert!(probe(&mut r, &mut w).unwrap().pairing);
    }

    #[test]
    fn pairing_then_authentication() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        let me = Identity::generate().unwrap();

        // Not paired: refused.
        let (mut r, mut w, host) = connect(&g);
        let err = authenticate(&mut r, &mut w, &me, &g.public_key()).unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::NotPaired));
        assert!(host.join().unwrap().is_err());

        // Pairing while the window is closed: refused.
        let (mut r, mut w, _) = connect(&g);
        let err = start_pairing(&mut r, &mut w, &me, "laptop").err().unwrap();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::PairingClosed));

        g.open_pairing(PAIRING_WINDOW);
        let err = pair(&g, &me, false).unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::Rejected));
        assert!(g.devices().unwrap().is_empty());

        let greeting = pair(&g, &me, true).unwrap();
        assert_eq!(greeting.key, g.public_key());
        assert_eq!(g.devices().unwrap()[0].key, me.public());

        // Paired: welcome, and the goatty protocol follows on the same stream.
        let (mut r, mut w, host) = connect(&g);
        authenticate(&mut r, &mut w, &me, &g.public_key()).unwrap();
        w.write_all(b"hello").unwrap();
        let mut back = [0u8; 5];
        r.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"hello");
        let Accepted::Device(d) = host.join().unwrap().unwrap() else { panic!() };
        assert_eq!(d.name, "laptop");

        // Another key pretending to be the host: the client refuses.
        let (mut r, mut w, _) = connect(&g);
        let other = Identity::generate().unwrap();
        let err = authenticate(&mut r, &mut w, &me, &other.public()).unwrap_err();
        assert!(matches!(err.downcast_ref::<GatewayError>(), Some(GatewayError::HostKeyChanged { .. })), "{err:#}");

        // Revoked: refused again.
        assert_eq!(g.revoke(&me.public()[..8]).unwrap().len(), 1);
        let (mut r, mut w, _) = connect(&g);
        let err = authenticate(&mut r, &mut w, &me, &g.public_key()).unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::NotPaired));
    }

    #[test]
    fn closing_the_window_rejects_waiting_requests() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        g.open_pairing(PAIRING_WINDOW);
        let me = Identity::generate().unwrap();
        let (mut r, mut w, host) = connect(&g);
        let p = start_pairing(&mut r, &mut w, &me, "laptop").unwrap();
        g.close_pairing();
        let err = p.wait(&mut r).unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::Rejected));
        host.join().unwrap().unwrap();
        assert!(g.pairing().is_none());
        assert!(g.decide(1, true).is_err());
    }

    fn eventually(what: &str, mut done: impl FnMut() -> bool) {
        let deadline = Instant::now() + Duration::from_secs(5);
        while !done() {
            assert!(Instant::now() < deadline, "{what} didn't happen");
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    #[test]
    fn a_client_that_hangs_up_withdraws_its_request() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        g.open_pairing(PAIRING_WINDOW);
        let me = Identity::generate().unwrap();
        // More often than requests may wait at once: each one frees its slot.
        for n in 1..=MAX_PENDING as u32 + 1 {
            let (mut r, mut w, host) = connect(&g);
            let _p = start_pairing(&mut r, &mut w, &me, "phone").unwrap();
            // A living client stays, however often it's checked on.
            std::thread::sleep(HANGUP_CHECK * 2);
            let window = g.pairing().unwrap();
            assert!(window.withdrawn.is_empty(), "asked again: {window:?}");
            assert_eq!(window.pending.len(), 1);
            let id = window.pending[0].id;

            drop((r, w));
            eventually("the withdrawal", || g.pairing().unwrap().pending.is_empty());
            assert!(matches!(host.join().unwrap().unwrap(), Accepted::Done));
            assert_eq!(g.pairing().unwrap().withdrawn, window.pending);
            // Confirming it now says why nothing happens.
            let e = g.decide(id, true).unwrap_err();
            assert_eq!(e.to_string(), "phone cancelled the pairing");
            // The attempt still counts.
            assert_eq!(g.pairing.lock().attempts, n);
        }
        assert!(g.devices().unwrap().is_empty());

        // And the next one goes through, after which nothing is said about the others.
        pair(&g, &me, true).unwrap();
        assert_eq!(g.devices().unwrap()[0].key, me.public());
        assert!(g.pairing().unwrap().withdrawn.is_empty());
    }

    #[test]
    fn cancelling_doesnt_give_more_attempts() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        g.open_pairing(PAIRING_WINDOW);
        let me = Identity::generate().unwrap();
        for _ in 0..MAX_PAIR_ATTEMPTS {
            let (mut r, mut w, host) = connect(&g);
            start_pairing(&mut r, &mut w, &me, "phone").unwrap();
            drop((r, w));
            host.join().unwrap().unwrap();
        }
        let (mut r, mut w, _) = connect(&g);
        let err = start_pairing(&mut r, &mut w, &me, "phone").err().unwrap();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::TooMany));
    }

    /// The other device's other request, and another device's, go on waiting.
    #[test]
    fn a_withdrawal_leaves_the_other_requests_alone() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        g.open_pairing(PAIRING_WINDOW);
        let (a, b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let (mut ra, mut wa, host_a) = connect(&g);
        start_pairing(&mut ra, &mut wa, &a, "a").unwrap();
        let (mut rb, mut wb, _) = connect(&g);
        let pb = start_pairing(&mut rb, &mut wb, &b, "b").unwrap();
        drop((ra, wa));
        eventually("the withdrawal", || g.pairing().unwrap().pending.len() == 1);
        host_a.join().unwrap().unwrap();
        let window = g.pairing().unwrap();
        assert_eq!((window.pending.len(), window.pending[0].name.as_str()), (1, "b"));
        assert_eq!((window.withdrawn.len(), window.withdrawn[0].name.as_str()), (1, "a"));
        g.decide(window.pending[0].id, true).unwrap();
        pb.wait(&mut rb).unwrap();
        assert_eq!(g.devices().unwrap().len(), 1);
    }

    #[test]
    fn cancelling_beats_a_confirmation_in_the_same_moment() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        let me = Identity::generate().unwrap();
        for _ in 0..20 {
            g.open_pairing(PAIRING_WINDOW);
            let (mut r, mut w, host) = connect(&g);
            start_pairing(&mut r, &mut w, &me, "phone").unwrap();
            let id = g.pairing().unwrap().pending[0].id;
            // Gone, and confirmed before the host's next look at the connection.
            // Dropping the socket alone may close it later: a program another
            // test is starting holds a copy of it until its `exec`.
            w.shutdown(std::net::Shutdown::Both).unwrap();
            drop((r, w));
            let e = g.decide(id, true).unwrap_err();
            assert!(e.to_string().contains("cancelled"), "{e:#}");
            host.join().unwrap().unwrap();
            assert!(g.devices().unwrap().is_empty());
            assert!(!Paths::new(dir.path().join("host")).devices().exists(), "never written");
        }
    }

    /// A client that is there for `there` looks and `writes` writes.
    struct Fading {
        there: usize,
        writes: usize,
    }

    impl Read for Fading {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            unreachable!("a look takes nothing off the stream")
        }
    }

    impl Write for Fading {
        fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
            self.writes = self.writes.checked_sub(1).ok_or(std::io::ErrorKind::BrokenPipe)?;
            Ok(buf.len())
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Ok(())
        }
    }

    impl ClientStream for Fading {
        fn hung_up(&mut self) -> bool {
            self.there = self.there.saturating_sub(1);
            self.there == 0
        }
    }

    #[test]
    fn a_client_that_goes_while_its_saved_isnt_paired() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        let other = g.authorize_device(&Identity::generate().unwrap().public(), "other", None).unwrap();
        let phone = |name: &str, at| Device { paired_unix: at, ..Device::new(&"ab".repeat(32), name) };
        let gone = [
            ("before the save", Fading { there: 1, writes: 9 }),
            ("after the save", Fading { there: 2, writes: 9 }),
            ("as it's told", Fading { there: 9, writes: 0 }),
        ];
        for (when, mut client) in gone {
            assert_eq!(g.save_and_tell(&mut client, phone("phone", 1), 0, &mut || {}).unwrap(), Outcome::Withdrawn, "{when}");
            assert_eq!(g.devices().unwrap(), std::slice::from_ref(&other), "{when}");
        }
        let mut client = Fading { there: 9, writes: 9 };
        // The answer's deadline starts once the slow part, the save, is done.
        let mut saved = Vec::new();
        let told = g.save_and_tell(&mut client, phone("phone", 1), 0, &mut || saved = g.devices().unwrap());
        assert_eq!(told.unwrap(), Outcome::Paired);
        assert_eq!(saved, [other.clone(), phone("phone", 1)]);
        assert_eq!(g.devices().unwrap(), [other.clone(), phone("phone", 1)]);
        // A paired device that pairs again and goes keeps the pairing it had.
        let mut client = Fading { there: 2, writes: 9 };
        assert_eq!(g.save_and_tell(&mut client, phone("new name", 2), 0, &mut || {}).unwrap(), Outcome::Withdrawn);
        assert_eq!(g.devices().unwrap(), [other, phone("phone", 1)]);
    }

    fn sees_the_end<S: ClientStream>(mut host: S, mut client: S) {
        assert!(!host.hung_up() && !host.hung_up());
        // Still blocking, and what the client gets is unharmed.
        host.write_all(b"hi").unwrap();
        let mut buf = [0u8; 2];
        client.read_exact(&mut buf).unwrap();
        // Bytes hide the end, so they count as one, and stay readable.
        client.write_all(b"yo").unwrap();
        eventually("the bytes", || host.hung_up());
        host.read_exact(&mut buf).unwrap();
        assert_eq!(&buf, b"yo");
        assert!(!host.hung_up());
        drop(client);
        eventually("the end", || host.hung_up());
        assert!(host.hung_up(), "and it stays that way");
    }

    #[test]
    fn hanging_up_shows_on_every_kind_of_connection() {
        let (client, host) = stream_pair();
        // As the callers set it: a deadline for reads doesn't matter.
        host.set_read_timeout(Some(Duration::from_secs(10))).unwrap();
        sees_the_end(host, client);
        #[cfg(unix)]
        {
            let (client, host) = std::os::unix::net::UnixStream::pair().unwrap();
            sees_the_end(host, client);
        }
        // Reset instead of closed: what was sent to the client was never read.
        let (client, mut host) = stream_pair();
        host.write_all(b"unread").unwrap();
        eventually("the bytes", || client.peek(&mut [0u8]).is_ok_and(|n| n > 0));
        drop(client);
        eventually("the reset", || host.hung_up());
    }

    #[test]
    fn a_window_that_runs_out_rejects_too() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        g.open_pairing(Duration::from_millis(300));
        let me = Identity::generate().unwrap();
        let (mut r, mut w, _) = connect(&g);
        let p = start_pairing(&mut r, &mut w, &me, "laptop").unwrap();
        let err = p.wait(&mut r).unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::Rejected));
    }

    #[test]
    fn failed_authentications_are_limited() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        let me = Identity::generate().unwrap();
        for _ in 0..MAX_FAILURES_PER_MINUTE {
            let (mut r, mut w, _) = connect(&g);
            let err = authenticate(&mut r, &mut w, &me, &g.public_key()).unwrap_err();
            assert_eq!(GatewayError::refusal(&err), Some(Refusal::NotPaired));
        }
        let (mut r, mut w, _) = connect(&g);
        let err = authenticate(&mut r, &mut w, &me, &g.public_key()).unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::TooMany));
        // Probes still work.
        let (mut r, mut w, _) = connect(&g);
        probe(&mut r, &mut w).unwrap();
        // And a paired device isn't locked out by someone else's failures.
        let paired = Identity::generate().unwrap();
        g.open_pairing(PAIRING_WINDOW);
        pair(&g, &paired, true).unwrap();
        let (mut r, mut w, host) = connect(&g);
        authenticate(&mut r, &mut w, &paired, &g.public_key()).unwrap();
        w.write_all(b"hello").unwrap();
        assert!(matches!(host.join().unwrap().unwrap(), Accepted::Device(_)));
    }

    #[test]
    fn a_reveal_that_doesnt_match_the_commitment_is_refused() {
        // A "host" that picks its pairing nonce after seeing the client's.
        let (client, mut host) = stream_pair();
        let fake = Identity::generate().unwrap();
        let fake_key = fake.public();
        std::thread::spawn(move || {
            let committed = "11".repeat(32);
            let greeting = Greeting {
                gateway: VERSION,
                goatty: "0.1.0".into(),
                name: "desk".into(),
                key: fake_key.clone(),
                nonce: "22".repeat(32),
                commit: commitment(&fake_key, &committed),
                protocol: (7, 12),
                os: None,
                eph: None,
            };
            send(&mut host, &greeting).unwrap();
            let Ok(Hello::Pair { key, nonce, .. }) = serde_json::from_str(&read_line_unbuffered(&mut host).unwrap()) else { panic!() };
            let chosen = "33".repeat(32);
            let sig = fake.sign(&transcript(PAIR_HOST, &fake_key, &chosen, &key, &nonce));
            send(&mut host, &Answer::Confirm { reveal: chosen, sig }).unwrap();
        });
        let mut w = client.try_clone().unwrap();
        let mut r = BufReader::new(client);
        let me = Identity::generate().unwrap();
        let err = start_pairing(&mut r, &mut w, &me, "laptop").err().unwrap();
        assert!(err.to_string().contains("commitment"), "{err:#}");
    }

    #[test]
    fn a_decision_waits_for_its_own_connection() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        g.open_pairing(PAIRING_WINDOW);
        let (a, b) = (Identity::generate().unwrap(), Identity::generate().unwrap());
        let (mut ra, mut wa, _) = connect(&g);
        let pa = start_pairing(&mut ra, &mut wa, &a, "a").unwrap();
        let id = g.pairing().unwrap().pending[0].id;
        // Approve a, and have b's request arrive before a's connection reads the decision.
        let mut p = g.pairing.lock();
        p.pending.iter_mut().find(|(r, _)| r.id == id).unwrap().1 = Some(true);
        drop(p);
        let (mut rb, mut wb, _) = connect(&g);
        let _pb = start_pairing(&mut rb, &mut wb, &b, "b").unwrap();
        g.changed.notify_all();
        pa.wait(&mut ra).unwrap();
        assert!(g.devices().unwrap().iter().any(|d| d.key == a.public()));
    }

    #[test]
    fn forgetting_everyone_voids_approvals_in_flight() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        g.open_pairing(PAIRING_WINDOW);
        let me = Identity::generate().unwrap();
        let (mut r, mut w, host) = connect(&g);
        let p = start_pairing(&mut r, &mut w, &me, "laptop").unwrap();
        // `Leave` lands between the request and its commit.
        *g.devices.lock() += 1;
        let id = g.pairing().unwrap().pending[0].id;
        g.decide(id, true).unwrap();
        let err = p.wait(&mut r).unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::Rejected));
        host.join().unwrap().unwrap();
        assert!(g.devices().unwrap().is_empty());
    }

    #[test]
    fn garbage_is_not_a_gateway() {
        let (a, mut b) = stream_pair();
        std::thread::spawn(move || b.write_all(b"SSH-2.0-OpenSSH_9.9\r\n"));
        let mut r = BufReader::new(a);
        let err = read_greeting(&mut r).unwrap_err();
        assert!(matches!(err.downcast_ref::<GatewayError>(), Some(GatewayError::NotGoatty)), "{err:#}");
    }

    #[test]
    fn token_pairing_is_single_use_and_checks_key_and_secret() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        let me = Identity::generate().unwrap();
        let other = Identity::generate().unwrap();

        g.open_pairing(PAIRING_WINDOW);
        let secret = g.pairing_secret().unwrap();
        let token = pairing::PairToken {
            version: 1,
            dns: "desk.tail1.ts.net".into(),
            addr: "100.64.0.1".into(),
            addr6: String::new(),
            name: "desk".into(),
            port: 7422,
            key: g.public_key(),
            secret: secret.clone(),
            lan_addr: String::new(),
            lan_port: 0,
        };

        // Wrong host key in token: client refuses before sending proof.
        let wrong_key = pairing::PairToken { key: other.public(), ..token.clone() };
        let (mut r, mut w, _host) = connect(&g);
        let err = pair_with_token(&mut r, &mut w, &me, "laptop", &wrong_key).unwrap_err();
        assert!(matches!(err.downcast_ref::<GatewayError>(), Some(GatewayError::HostKeyChanged { .. })), "{err:#}");
        // Window stays open and secret still valid!
        assert!(g.pairing().is_some());

        // Wrong secret: host refuses and leaves devices empty.
        let wrong_secret = pairing::PairToken { secret: "00".repeat(16), ..token.clone() };
        let (mut r, mut w, host) = connect(&g);
        let err = pair_with_token(&mut r, &mut w, &me, "laptop", &wrong_secret).unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::Rejected));
        assert!(matches!(host.join().unwrap().unwrap(), Accepted::Done));
        assert!(g.devices().unwrap().is_empty());

        // Valid token: pairs immediately, closes window, and cannot be reused.
        let (mut r, mut w, host) = connect(&g);
        let greeting = pair_with_token(&mut r, &mut w, &me, "laptop", &token).unwrap();
        assert_eq!(greeting.key, g.public_key());
        assert!(matches!(host.join().unwrap().unwrap(), Accepted::Done));
        assert!(g.pairing().is_none(), "single-use token closes the window");
        assert_eq!(g.devices().unwrap().len(), 1);
        assert_eq!(g.devices().unwrap()[0].key, me.public());

        // Reusing the same token is refused.
        let (mut r, mut w, host) = connect(&g);
        let err = pair_with_token(&mut r, &mut w, &other, "intruder", &token).unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::PairingClosed));
        assert!(matches!(host.join().unwrap().unwrap(), Accepted::Done));

        // Paired device can now authenticate normally.
        let (mut r, mut w, host) = connect(&g);
        authenticate(&mut r, &mut w, &me, &g.public_key()).unwrap();
        w.write_all(b"hello").unwrap();
        let mut back = [0u8; 5];
        r.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"hello");
        assert!(matches!(host.join().unwrap().unwrap(), Accepted::Device(_)));
    }

    #[test]
    fn encrypted_authentication_round_trips_and_rejects_plaintext_when_required() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        let me = Identity::generate().unwrap();
        g.authorize_device(&me.public(), "phone", None).unwrap();

        // Plaintext auth is refused when encryption is required (LAN TCP).
        let (mut r, mut w, host) = connect_with(&g, true);
        let err = authenticate(&mut r, &mut w, &me, &g.public_key()).unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::BadRequest));
        assert!(host.join().unwrap().is_err());

        // Encrypted auth succeeds and carries encrypted traffic end to end.
        let (mut r, mut w, host) = connect_with(&g, true);
        let (greeting, cipher) = authenticate_encrypted(&mut r, &mut w, &me, &g.public_key(), true).unwrap();
        assert_eq!(greeting.name, "desk");
        let cipher = cipher.expect("must negotiate E2E cipher");
        let (mut er, mut ew) = cipher.wrap(r, w);
        ew.write_all(b"howdy").unwrap();
        ew.flush().unwrap();
        let mut back = [0u8; 5];
        er.read_exact(&mut back).unwrap();
        assert_eq!(&back, b"howdy");
        assert!(matches!(host.join().unwrap().unwrap(), Accepted::Device(d) if d.name == "phone"));
    }

    #[test]
    fn stripped_eph_greeting_refused_when_encryption_required() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        let me = Identity::generate().unwrap();
        let host_id = Identity::generate().unwrap();
        let _ = g;

        let (client, mut rogue_stream) = stream_pair();
        let host_pub = host_id.public();
        std::thread::spawn(move || {
            let greeting = Greeting {
                gateway: VERSION,
                goatty: "0.4.6".into(),
                name: "desk".into(),
                key: host_id.public(),
                nonce: hex(&crate::random::<32>().unwrap()),
                commit: hex(&crate::random::<32>().unwrap()),
                protocol: (7, 20),
                os: Some("linux".into()),
                eph: None, // Stripped by MITM!
            };
            let _ = send(&mut rogue_stream, &greeting);
        });
        let mut r = BufReader::new(client.try_clone().unwrap());
        let mut w = client;
        let err = authenticate_encrypted(&mut r, &mut w, &me, &host_pub, true).unwrap_err();
        assert!(format!("{err:#}").contains("encrypted"), "{err:#}");
    }

    #[test]
    fn short_code_pairing_is_single_use_and_locks_out_after_wrong_guesses() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        let me = Identity::generate().unwrap();
        let other = Identity::generate().unwrap();

        g.open_pairing(PAIRING_WINDOW);
        let code = g.pairing_short_code().unwrap();

        // Wrong host key is caught before sending the CPace message.
        let (mut r, mut w, _host) = connect(&g);
        let err = pair_with_short_code(&mut r, &mut w, &me, "phone", Some(&other.public()), &code).unwrap_err();
        assert!(matches!(err.downcast_ref::<GatewayError>(), Some(GatewayError::HostKeyChanged { .. })));

        // Wrong code is rejected by mutual CPace confirmation without closing on the first mistake.
        let (mut r, mut w, host) = connect(&g);
        let err = pair_with_short_code(&mut r, &mut w, &me, "phone", Some(&g.public_key()), "0000-0000").unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::Rejected));
        drop((r, w));
        let _ = host.join().unwrap();
        assert!(g.pairing().is_some());

        // Valid code (lowercase, spaces instead of dash) succeeds and closes window.
        let messy = code.to_lowercase().replace('-', " ");
        let (mut r, mut w, host) = connect(&g);
        let greeting = pair_with_short_code(&mut r, &mut w, &me, "phone", Some(&g.public_key()), &messy).unwrap();
        assert_eq!(greeting.key, g.public_key());
        assert!(matches!(host.join().unwrap().unwrap(), Accepted::Done));
        assert!(g.pairing().is_none());
        assert_eq!(g.devices().unwrap().len(), 1);

        // Lockout after MAX_SHORT_CODE_ATTEMPTS wrong guesses (even if attacker disconnects early).
        g.open_pairing(PAIRING_WINDOW);
        for _ in 0..MAX_SHORT_CODE_ATTEMPTS {
            let (mut r, mut w, host) = connect(&g);
            let err = pair_with_short_code(&mut r, &mut w, &other, "bad", None, "0000-0000").unwrap_err();
            assert_eq!(GatewayError::refusal(&err), Some(Refusal::Rejected));
            drop((r, w));
            let _ = host.join().unwrap();
        }
        assert!(g.pairing().is_none(), "window closes after too many wrong short codes");
    }

    #[test]
    fn rogue_host_cannot_trick_short_code_client_into_pinning() {
        let me = Identity::generate().unwrap();
        let rogue = Identity::generate().unwrap();
        let (client, mut rogue_stream) = stream_pair();
        let handle = std::thread::spawn(move || {
            let host_nonce = hex(&crate::random::<32>().unwrap());
            let greeting = Greeting {
                gateway: VERSION,
                goatty: "0.4.6".into(),
                name: "workstation".into(),
                key: rogue.public(),
                nonce: host_nonce.clone(),
                commit: hex(&crate::random::<32>().unwrap()),
                protocol: (7, 20),
                os: Some("linux".into()),
                eph: None,
            };
            send(&mut rogue_stream, &greeting).unwrap();
            let line = read_line_unbuffered(&mut rogue_stream).unwrap();
            let Hello::PairCode { key, nonce, cpace, .. } = serde_json::from_str(&line).unwrap() else {
                panic!("expected PairCode");
            };
            // Rogue host does NOT know the real code ("H7K9-M2PR"): it tries a bogus code and signs with its own key.
            let sid = cpace_sid(&rogue.public(), &host_nonce, &key, &nonce);
            let fake = CpacePeer::start("00000000", &sid).unwrap();
            let fake_hex = fake.public_hex();
            let fake_confirm = hex(&[0xaa; 32]);
            let host_msg =
                transcript_parts(&[PAIR_CODE_HOST, &rogue.public(), &host_nonce, &key, &nonce, &cpace, &fake_hex, &fake_confirm]);
            let sig = rogue.sign(&host_msg);
            send(&mut rogue_stream, &Answer::CodeChallenge { cpace: fake_hex, confirm: fake_confirm, sig }).unwrap();
            // Client must abort and NOT send CodeConfirm.
            assert!(read_line_unbuffered(&mut rogue_stream).is_err(), "client must abort before sending confirmation");
        });
        let mut r = BufReader::new(client.try_clone().unwrap());
        let mut w = client;
        // Even with expected_key = None (or equal to the rogue's advertised key), the client MUST reject.
        let err = pair_with_short_code(&mut r, &mut w, &me, "phone", None, "H7K9-M2PR").unwrap_err();
        assert_eq!(GatewayError::refusal(&err), Some(Refusal::Rejected));
        drop((r, w));
        handle.join().unwrap();
    }

    #[test]
    fn authorize_device_allows_immediate_authentication() {
        let dir = tempfile::tempdir().unwrap();
        let g = gateway(dir.path());
        let me = Identity::generate().unwrap();
        assert!(g.authorize_device("not-a-key", "laptop", None).is_err());
        let d = g.authorize_device(&me.public(), "laptop", None).unwrap();
        assert_eq!(d.key, me.public());
        assert_eq!(d.name, "laptop");

        let (mut r, mut w, host) = connect(&g);
        authenticate(&mut r, &mut w, &me, &g.public_key()).unwrap();
        w.write_all(b"hello").unwrap();
        assert!(matches!(host.join().unwrap().unwrap(), Accepted::Device(_)));
    }
}
