//! What goattyd and its clients say to each other about the shared config:
//! goatty's `goatty_shell::shared::api`, in JSON.

use goatty_client::Connection;
use goatty_config::shared::{Entry, SharedDoc, VersionVector};
use serde::{Deserialize, Serialize};

use crate::CoreError;
use crate::setup::first_line;

/// How much of it one message carries.
pub const PAGE_BYTES: usize = 16 << 20;

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Status,
    Pull {
        have: VersionVector,
    },
    /// Merge these. A host that follows applies them before it answers.
    Push {
        entries: Vec<Entry>,
    },
    /// Believe this device, which is the one that's connected.
    Trust {
        device: String,
        name: String,
    },
    Apply,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Status(Box<Status>),
    Entries {
        entries: Vec<Entry>,
        #[serde(default)]
        more: bool,
    },
    Done,
}

/// What a host has, and whom it believes.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(default)]
pub struct Status {
    /// Its device key, which is its id.
    pub host: String,
    pub name: String,
    pub have: VersionVector,
    /// Whether it follows; `None`: nobody decided.
    pub member: Option<bool>,
    pub roots: Vec<String>,
    pub trusted: Vec<String>,
    /// Shared plugins somebody has to look at there.
    pub needs_review: Vec<Review>,
    pub last_apply: Option<Applied>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
pub struct Review {
    pub id: String,
    pub reason: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Deserialize)]
#[serde(default)]
pub struct Applied {
    pub ok: bool,
    pub lines: Vec<String>,
}

impl Applied {
    /// What went wrong. The lines also tell what went well, and older ones
    /// what a host can't use of it, which its own pages say.
    pub fn problem(&self) -> Option<String> {
        const FINE: [&str; 6] = ["applied ", "installed ", "Installed ", "uninstalled ", "kept ", "⚠"]; // ui-text: as goattyd writes it
        let mut lines = self.lines.iter().map(|l| l.trim()).filter(|l| !l.is_empty());
        lines.find(|l| !self.ok && !FINE.iter().any(|f| l.starts_with(f)) && !l.contains(" can't be installed here: ")).map(str::to_string)
    }
}

/// Whoever answers: a host, or one of the tests'.
pub trait Peer {
    fn ask(&self, request: &Request) -> Result<Reply, CoreError>;

    fn status(&self, request: &Request) -> Result<Status, CoreError> {
        match self.ask(request)? {
            Reply::Status(s) => Ok(*s),
            _ => Err(unexpected()),
        }
    }
}

fn unexpected() -> CoreError {
    CoreError::from("The host answered something this app doesn't know.".to_string())
}

impl Peer for Connection {
    fn ask(&self, request: &Request) -> Result<Reply, CoreError> {
        let json = serde_json::to_string(request).map_err(CoreError::failed)?;
        let reply = self.shared(json).map_err(first_line)?;
        serde_json::from_str(&reply).map_err(|_| unexpected())
    }
}

/// Everything the peer has and `known` doesn't.
pub fn pull(peer: &dyn Peer, known: &SharedDoc) -> Result<SharedDoc, CoreError> {
    let mut new = SharedDoc::default();
    let mut have = known.version();
    loop {
        let Reply::Entries { entries, more } = peer.ask(&Request::Pull { have: have.clone() })? else { return Err(unexpected()) };
        let added = new.merge(entries);
        if !more {
            return Ok(new);
        }
        if added == 0 {
            return Err("The host keeps sending the same settings.".to_string().into());
        }
        for (device, t) in new.version() {
            let e = have.entry(device).or_default();
            *e = (*e).max(t);
        }
    }
}
