//! A small SSH client for goatty's mobile apps, with a blocking API.
//!
//! goatty's client crate runs on plain threads and expects commands on a host
//! to have a stdin, a stdout and a stderr. On a computer the system's `ssh`
//! gives it that; a phone has none. This crate fills the gap with [`russh`]:
//!
//! * [`Login`] is one host with its jump hosts. It logs in once and runs any
//!   number of commands over that login ([`Login::exec`]).
//! * Everything only the user or the platform can answer goes through
//!   [`Ask`]: unknown host keys, passwords, saved secrets, and signatures by
//!   keys that never leave the phone's key store.
//! * Host keys are kept in an OpenSSH `known_hosts` file ([`HostKeys`]).
//! * [`Login::shell`] opens a terminal, for hosts without goattyd, and can
//!   lend it the phone's keys, asking every time (agent forwarding).
//! * [`Config`] reads the hosts of an `ssh_config` file.
//!
//! The async runtime behind it is private. Callbacks run on blocking threads,
//! so they may wait for the user.

mod agent;
mod auth;
mod config;
mod connect;
mod error;
mod exec;
mod hostkeys;
mod keys;
mod login;
mod shell;

pub use config::{Config, ConfigHost, Skipped};
pub use error::{Error, Result};
pub use exec::{Control, Exec, Stdin, Stdout};
pub use hostkeys::{HostKeys, Imported, KnownHost, tidy};
pub use keys::{Certificate, CertificateInfo, KeyInfo, KeyKind, SoftwareKey, p256_line, parse_public_key, random};
pub use login::{Ask, Credential, Hop, HostKeyQuestion, KeyPurpose, KeyUse, LoggedIn, Login, Prompt, Question, Reply, Route};
pub use shell::{Size, Terminal};
pub use zeroize::Zeroizing;

/// The runtime every login shares.
fn runtime() -> &'static tokio::runtime::Runtime {
    static RUNTIME: std::sync::OnceLock<tokio::runtime::Runtime> = std::sync::OnceLock::new();
    RUNTIME.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("goatty-ssh")
            .enable_all()
            .build()
            .expect("start the SSH runtime")
    })
}
