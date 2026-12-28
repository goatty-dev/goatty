//! What the core needs from the phone's operating system.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

use crate::tailnet::TailnetWay;

/// Something the user can read about why the platform couldn't do it.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum PlatformError {
    /// The user closed the fingerprint prompt or the like.
    #[error("cancelled")]
    Cancelled,
    #[error("{why}")]
    Failed { why: String },
}

impl From<uniffi::UnexpectedUniFFICallbackError> for PlatformError {
    fn from(e: uniffi::UnexpectedUniFFICallbackError) -> Self {
        Self::Failed { why: e.reason }
    }
}

/// Something changed that the UI shows: read it again.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum Topic {
    /// Saved computers, their connections and sessions.
    Hosts,
    /// Open terminals: titles, programs, link state.
    Panes,
    /// Questions waiting for the user ([`crate::App::questions`]).
    Questions,
    /// The open workspace, and what the start screen shows.
    Workspaces,
    Keys,
    Settings,
    /// Modifiers held on the key bar.
    Modifiers,
    /// How the hosts' shells are set up ([`crate::App::setup`]).
    Setup,
}

/// A one-time event in a terminal.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PaneEvent {
    Bell,
    /// A program put text on the clipboard (OSC 52), as the settings allow.
    /// `notify`: tell the user.
    Copy {
        text: String,
        notify: bool,
    },
    /// A program tried to, and the settings don't allow it.
    CopyDenied,
    /// The command line asked for with [`crate::Pane::line_edit`].
    CommandLine {
        text: String,
    },
    /// Somebody else sizes the session, and it's shown at their size.
    Watching,
    Exited {
        code: Option<u32>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum NoticeKind {
    /// A coding agent waits for the user.
    Waiting,
    /// It finished.
    Done,
    Failed,
    /// A program asked for a notification.
    Program,
}

/// Plain text, cleaned of anything that could disguise it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Notice {
    /// One per pane.
    pub key: String,
    pub kind: NoticeKind,
    pub title: String,
    pub body: String,
    pub host_id: String,
    pub session: u64,
    /// The workspace the pane is in, to go there.
    pub workspace: Option<String>,
    pub tab: Option<u64>,
    /// In Unix seconds.
    pub at: u64,
    /// Show it in the app, …
    pub in_app: bool,
    /// … or as one of the system's.
    pub system: bool,
}

/// Implemented by the app. Methods are called on the core's own threads and
/// must not call back into the core before they return, except where noted.
/// `secret_get`, `sign`, `create_key` and `download` may take as long as the
/// user needs; the others must return at once.
#[uniffi::export(with_foreign)]
pub trait Platform: Send + Sync {
    fn changed(&self, topic: Topic);
    /// The terminal looks different: pull a frame when the display is next
    /// ready. Not called again until then.
    fn pane_dirty(&self, pane: u64);
    fn pane_event(&self, pane: u64, event: PaneEvent);

    /// Something to tell the user, in the app or outside it. One with the
    /// same `key` replaces the last.
    fn notice(&self, notice: Notice);
    /// It's settled, or the user saw the pane.
    fn notice_over(&self, key: String);

    /// A secret from the encrypted store. `interactive: false`: `None`
    /// rather than asking for a fingerprint.
    fn secret_get(&self, name: String, interactive: bool) -> Result<Option<Vec<u8>>, PlatformError>;
    fn secret_put(&self, name: String, value: Vec<u8>) -> Result<(), PlatformError>;
    fn secret_delete(&self, name: String);

    /// Make a P-256 key that can't leave the phone's secure hardware.
    /// Returns its public half (`SubjectPublicKeyInfo`, DER).
    fn create_key(&self, id: String) -> Result<Vec<u8>, PlatformError>;
    fn delete_key(&self, id: String);
    /// ECDSA with SHA-256 over `data`, as an ASN.1 signature.
    fn sign(&self, id: String, data: Vec<u8>) -> Result<Vec<u8>, PlatformError>;

    /// How to reach `address`, an address in the tailnet. Only a VPN network
    /// that has a tailnet address itself, and whose routes lead to `address`,
    /// is [`TailnetWay::Through`].
    fn tailnet_way(&self, address: String) -> TailnetWay;

    /// How to reach `address`, a private one: the network it belongs to, 0 if
    /// the system finds the way by itself (the phone's own hotspot), or
    /// nothing if the phone isn't in its network.
    fn lan_way(&self, address: String) -> Option<u64>;

    /// Download `url` into the file `path`, telling `progress`.
    fn download(&self, url: String, path: String, progress: Arc<Progress>) -> Result<(), PlatformError>;
}

/// How far a download is.
#[derive(Default, uniffi::Object)]
pub struct Progress {
    pub(crate) done: AtomicU64,
    pub(crate) total: AtomicU64,
    pub(crate) cancelled: AtomicBool,
}

#[uniffi::export]
impl Progress {
    /// `total`: 0 while unknown. Returns false when the download should stop.
    pub fn report(&self, done: u64, total: u64) -> bool {
        self.done.store(done, Ordering::Relaxed);
        self.total.store(total, Ordering::Relaxed);
        !self.cancelled.load(Ordering::Acquire)
    }
}
