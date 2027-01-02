//! goatty's mobile apps without their UI.
//!
//! [`App`] is the whole of it: saved computers and their connections, open
//! terminals ([`Pane`]), SSH keys and settings. The UI reads state as plain
//! values whenever [`Platform::changed`] says so, and pulls each terminal's
//! picture as a display list ([`render`]).
//!
//! Methods return at once unless they say that they block; those belong on a
//! background thread.

uniffi::setup_scaffolding!();

pub mod agent;
pub mod app;
mod chord;
pub mod commands;
mod computers;
pub mod conn;
pub mod custom;
pub mod demo;
mod demo_setup;
mod files;
pub mod fuzzy;
pub mod hosts;
pub mod icons;
pub mod import;
pub mod input;
mod install;
pub mod keybar;
pub mod keys;
pub mod links;
pub mod looks;
pub mod network;
mod notices;
pub mod output;
pub mod pane;
pub mod platform;
pub mod questions;
pub mod render;
mod routes;
pub mod settings;
pub mod setup;
pub mod shapes;
pub mod sync;
pub mod tailnet;
pub mod theme;
pub mod workspace;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

pub use app::{App, AppConfig, AppDescription};
pub use install::{InstallStep, VERSION as DAEMON_VERSION, can_install};
pub use pane::Pane;
use parking_lot::{Mutex, RwLock};
pub use platform::{Notice, NoticeKind, PaneEvent, Platform, PlatformError, Progress, Topic};

/// Why something didn't work, in words for the user.
#[derive(Debug, thiserror::Error, uniffi::Error)]
pub enum CoreError {
    #[error("This host isn't connected.")]
    NotConnected,
    #[error("cancelled")]
    Cancelled,
    #[error("Tailscale is off on this phone.{}", .near.as_ref().map(|n| format!(" {n}")).unwrap_or_default())]
    TailscaleOff {
        /// Why the host wasn't reached in its own network either, if that was
        /// tried.
        near: Option<String>,
    },
    /// No way led to the host. Trying again may help, pairing included: it
    /// never heard of this phone.
    #[error("{why}")]
    NotReached { why: String },
    #[error("{why}")]
    Failed { why: String },
}

impl CoreError {
    pub(crate) fn failed(e: impl std::fmt::Display) -> Self {
        CoreError::Failed { why: format!("{e:#}") }
    }
}

impl From<anyhow::Error> for CoreError {
    fn from(e: anyhow::Error) -> Self {
        CoreError::failed(e)
    }
}

impl From<String> for CoreError {
    fn from(message: String) -> Self {
        CoreError::Failed { why: message }
    }
}

/// What every part of the app shares.
pub(crate) struct Ctx {
    platform: Arc<dyn Platform>,
    /// The app's private directory.
    dir: PathBuf,
    /// What goattyd and other clients call this one.
    client_name: String,
    /// The phone's name, for paired hosts.
    device_name: String,
    /// The key paired hosts know, once it was read.
    device: Mutex<Option<Arc<goatty_net::identity::Identity>>>,
    host_keys: goatty_ssh::HostKeys,
    hosts: Mutex<hosts::Hosts>,
    routes: Mutex<routes::Routes>,
    keys: Mutex<keys::Keys>,
    settings: RwLock<settings::Store>,
    modifiers: Mutex<keybar::Modifiers>,
    questions: questions::Questions,
    foreground: AtomicBool,
    network: Arc<network::Network>,
    usage: network::Usage,
    looks: looks::Looks,
    catalog: Mutex<workspace::catalog::Catalog>,
    /// To the thread that looks after the open workspace.
    events: flume::Sender<workspace::Event>,
}

impl Ctx {
    fn changed(&self, topic: Topic) {
        self.platform.changed(topic);
    }

    fn send(&self, event: workspace::Event) {
        let _ = self.events.send(event);
    }

    /// Only what's on screen may use data.
    fn saves_data(&self) -> bool {
        match self.settings.read().mobile.data_saver {
            settings::DataSaver::Auto => self.network.metered(),
            settings::DataSaver::On => true,
            settings::DataSaver::Off => false,
        }
    }

    /// The names of every saved way to the computer `host`, those over SSH
    /// first: goatty on a computer lets a host over Tailscale take over the
    /// color it has over SSH too.
    fn labels_of(&self, host: &str) -> Vec<String> {
        let mut hosts = self.hosts.lock().all().to_vec();
        hosts.retain(|h| self.is_same(host, &h.id));
        hosts.sort_by_key(|h| h.way == hosts::Way::Tailscale);
        hosts.iter().map(|h| h.label().to_string()).collect()
    }

    /// See [`Catalog::link_mains`].
    fn link_mains(&self) -> bool {
        let hosts = self.hosts.lock().all().to_vec();
        self.catalog.lock().link_mains(&hosts)
    }

    /// One computer has one color, whichever way leads to it. True if that
    /// changes anything.
    fn match_colors(&self) -> bool {
        let ids: Vec<String> = self.hosts.lock().all().iter().map(|h| h.id.clone()).collect();
        let labels: Vec<_> = ids.iter().map(|id| self.labels_of(id)).filter(|l| l.len() > 1).collect();
        let mut settings = self.settings.write();
        // Every one of them, not only up to the first that changes.
        let changed = labels.iter().filter(|l| settings.match_host_colors(l)).count() > 0;
        if changed && let Err(e) = settings.save() {
            log::warn!("{e}");
        }
        changed
    }
}

fn now_unix() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A random id for something saved.
fn new_id() -> String {
    let mut bytes = [0u8; 8];
    goatty_ssh::random(&mut bytes);
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}
