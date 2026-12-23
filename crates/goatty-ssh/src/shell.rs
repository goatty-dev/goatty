//! A terminal on the host, for hosts without goattyd.

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use russh::client::Msg;
use russh::{Channel, Pty};

use crate::login::Live;

/// A terminal's size in cells, and in pixels where known (else 0).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Size {
    pub cols: u32,
    pub rows: u32,
    pub width: u32,
    pub height: u32,
}

/// What to open with [`Login::shell`](crate::Login::shell).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Terminal {
    /// `$TERM`.
    pub term: String,
    pub size: Size,
    /// Run this instead of the login shell, `tmux new -A` for example.
    pub command: Option<String>,
    /// Variables for the shell. Most hosts only take `LANG` and `LC_*`.
    pub env: Vec<(String, String)>,
    /// Let programs there use the phone's keys, asking every time
    /// ([`Ask::use_key`](crate::Ask::use_key)).
    pub forward_agent: bool,
}

/// Counts a shell that may use the phone's keys, as long as it's open.
pub(crate) struct Forwarding(Arc<AtomicUsize>);

impl Forwarding {
    fn new(count: &Arc<AtomicUsize>) -> Self {
        count.fetch_add(1, Ordering::AcqRel);
        Self(count.clone())
    }
}

impl Drop for Forwarding {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

impl Terminal {
    pub(crate) async fn start(&self, channel: &Channel<Msg>, live: &Live) -> Result<Option<Forwarding>, russh::Error> {
        for (name, value) in &self.env {
            channel.set_env(false, name.as_str(), value.as_str()).await?;
        }
        // Counted before the host can ask.
        let forwarding = self.forward_agent.then(|| Forwarding::new(&live.forwarding));
        if forwarding.is_some() {
            channel.agent_forward(false).await?;
        }
        let Size { cols, rows, width, height } = self.size;
        // Everything else as the host has it. This one can't be known there,
        // and without it backspace deletes half a letter.
        let modes = [(Pty::IUTF8, 1)];
        channel.request_pty(false, &self.term, cols, rows, width, height, &modes).await?;
        match self.command.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
            Some(command) => channel.exec(true, command).await?,
            None => channel.request_shell(true).await?,
        }
        Ok(forwarding)
    }
}
