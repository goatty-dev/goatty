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
//!
//! The async runtime behind it is private. Callbacks run on blocking threads,
//! so they may wait for the user.

mod auth;
mod connect;
mod error;
mod exec;
mod hostkeys;
mod keys;
mod login;

pub use error::{Error, Result};
pub use exec::{Control, Exec, Stdin, Stdout};
pub use hostkeys::{HostKeys, KnownHost};
pub use keys::{KeyInfo, KeyKind, SoftwareKey, p256_line, parse_public_key, random};
pub use login::{Ask, Credential, Hop, HostKeyQuestion, LoggedIn, Login, Prompt, Question, Reply};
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
