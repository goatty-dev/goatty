//! What the GUI and `goattyd net` ask a goattyd about its availability on
//! the tailnet, as JSON (`Net`, protocol v12). New operations need no
//! protocol bump.

use serde::{Deserialize, Serialize};

use crate::gateway::PairingWindow;
use crate::pairing::Device;
use crate::tailscale::{Permission, State};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    Status,
    /// Make this host available on the tailnet (on `port`, default: the
    /// one it had, else [`crate::DEFAULT_PORT`]).
    Enable {
        port: Option<u16>,
    },
    /// Remove goatty's Serve route. Paired devices stay paired.
    Disable,
    /// Make this host discoverable and reachable on the local network (LAN)
    /// over an encrypted gateway TCP listener + mDNS (`_goatty._tcp.local.`).
    EnableLan {
        port: Option<u16>,
    },
    /// Stop listening and advertising on the local network (LAN). Paired
    /// devices stay paired.
    DisableLan,
    /// Accept pairing requests for `secs` (default 5 minutes).
    OpenPairing {
        secs: Option<u64>,
    },
    ClosePairing,
    /// Confirm or reject a waiting pairing request.
    Decide {
        id: u32,
        accept: bool,
    },
    /// Authorize a device's public key directly (over an already-authenticated
    /// local or SSH control link).
    AuthorizeDevice {
        key: String,
        name: String,
    },
    /// Forget the devices whose key starts with `key` (8+ hex digits).
    Revoke {
        key: String,
    },
    /// Disable and forget every paired device.
    Leave,
}

/// Every request is answered with the status after it, or an error.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "reply", rename_all = "snake_case")]
pub enum Reply {
    Status(Box<NetStatus>),
    Error { message: String },
}

impl Reply {
    pub fn into_result(self) -> anyhow::Result<NetStatus> {
        match self {
            Reply::Status(s) => Ok(s.with_current_advice()),
            Reply::Error { message } => Err(anyhow::anyhow!(message)),
        }
    }
}

/// This host's availability on Tailscale and the local network (LAN).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NetStatus {
    pub tailscale: State,
    /// The user wants this host available over Tailscale Serve.
    pub available: bool,
    pub port: u16,
    pub route: RouteStatus,
    /// The Tailscale gateway socket is listening.
    pub listening: bool,
    pub pairing: Option<PairingWindow>,
    pub devices: Vec<Device>,
    /// This host's public key (hex), for comparing by eye.
    pub key: String,
    /// The user wants this host discoverable and reachable on the local network.
    #[serde(default)]
    pub lan_available: bool,
    /// The LAN gateway TCP port.
    #[serde(default = "default_port")]
    pub lan_port: u16,
    /// The encrypted LAN TCP listener is active.
    #[serde(default)]
    pub lan_listening: bool,
    /// Local IPv4 addresses advertised on the LAN.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub lan_addrs: Vec<String>,
    /// Why the LAN listener isn't running, if `lan_available` is true.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub lan_error: Option<String>,
}

fn default_port() -> u16 {
    crate::DEFAULT_PORT
}

impl NetStatus {
    /// The permission advice of the current goatty, whichever goattyd wrote
    /// it ([`Permission::current`]).
    fn with_current_advice(mut self) -> Self {
        if let RouteStatus::Permission(p) = &mut self.route {
            *p = p.clone().current();
        }
        self
    }
}

/// goatty's Serve route.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "route", rename_all = "snake_case")]
pub enum RouteStatus {
    /// None (availability is off).
    Off,
    /// In place: tailnet connections reach the gateway.
    Active,
    /// Tailscale isn't usable (see `tailscale`).
    NoTailscale,
    /// The port serves something else, which goatty leaves alone.
    PortTaken {
        what: String,
    },
    /// Tailscale doesn't let this user change Serve: run one of these.
    Permission(Permission),
    Failed {
        message: String,
    },
}

impl RouteStatus {
    /// One line for the CLI and the settings page.
    pub fn describe(&self, port: u16) -> String {
        match self {
            RouteStatus::Off => "not available on the tailnet".into(),
            RouteStatus::Active => format!("available on the tailnet, port {port}"),
            RouteStatus::NoTailscale => "waiting for Tailscale".into(),
            RouteStatus::PortTaken { what } => {
                format!("port {port} already serves {what}; goatty leaves it alone: pick another port")
            }
            RouteStatus::Permission(p) => format!("Tailscale doesn't let goatty add its route: {}", p.summary()),
            RouteStatus::Failed { message } => message.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A goattyd before 0.4.6 offers the operator: every client shows only
    /// the `sudo tailscale serve` line.
    #[test]
    fn an_old_goattyds_operator_advice_is_dropped() {
        let old = r#"{"reply":"status","tailscale":{"state":"not_installed"},"available":false,"port":7422,
            "route":{"route":"permission","operator":"sudo tailscale set --operator=u",
                     "direct":"sudo tailscale serve --bg --tcp=7422 unix:/run/x.sock","advice":""},
            "listening":false,"pairing":null,"devices":[],"key":""}"#;
        let s = serde_json::from_str::<Reply>(old).unwrap().into_result().unwrap();
        let RouteStatus::Permission(p) = &s.route else { panic!("{:?}", s.route) };
        assert!(p.operator.is_empty(), "{p:?}");
        assert!(!s.route.describe(7422).contains("--operator"), "{}", s.route.describe(7422));
    }
}
