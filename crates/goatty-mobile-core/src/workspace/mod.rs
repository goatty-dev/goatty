//! Workspaces: goattyd's tabs and splits, shared live with every desktop
//! window that shows them.
//!
//! * [`layout`], [`saved`] and [`floating`] are goatty's own, so that both
//!   clients see and merge the same thing.
//! * [`slice`] keeps one host's part in step with goattyd, [`tabs`] is the
//!   open workspace made of them, and [`catalog`] what's known of all.
//! * [`desk`] connects them to the network and the terminals, and [`act`]
//!   is what the user does with them. [`view`] is what the UI shows.

pub mod act;
pub mod catalog;
pub(crate) mod desk;
pub(crate) mod floating;
pub(crate) mod layout;
pub(crate) mod saved;
pub(crate) mod slice;
pub(crate) mod tabs;
pub mod view;

use goatty_client::WorkspaceEvent;
use goatty_term::StatusRecord;

/// What the thread that looks after the workspace hears.
#[derive(Debug)]
pub(crate) enum Event {
    /// A host's link is up (again).
    Up {
        host: String,
    },
    /// The host said what it has.
    Lists {
        host: String,
    },
    Workspace {
        host: String,
        conn: usize,
        event: WorkspaceEvent,
    },
    PaneEnded {
        pane: u64,
        code: Option<u32>,
    },
    /// A program told about itself; `news`: worth a notification.
    Status {
        pane: u64,
        news: Option<StatusRecord>,
    },
    /// A program asked for a notification.
    Asked {
        pane: u64,
        title: String,
        body: String,
    },
    /// The app came to the front or left it.
    Foreground(bool),
}
