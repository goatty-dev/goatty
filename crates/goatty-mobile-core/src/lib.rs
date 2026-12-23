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
pub mod conn;
pub mod demo;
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
pub mod network;
mod notices;
pub mod output;
pub mod pane;
pub mod platform;
pub mod questions;
pub mod render;
mod routes;
pub mod settings;
pub mod shapes;
pub mod tailnet;
pub mod theme;
mod wire;
pub mod workspace;

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;
use std::time::{SystemTime, UNIX_EPOCH};

pub use app::{App, AppConfig, AppDescription};
pub use install::{InstallStep, VERSION as DAEMON_VERSION};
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
    #[error("Tailscale is off on this phone.")]
    TailscaleOff,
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
