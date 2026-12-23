use std::fmt;

pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Why a login or a command failed.
///
/// goatty's client decides from the text whether retrying makes sense: errors
/// only the user can fix contain "Permission denied" or "Host key
/// verification failed", as OpenSSH's do (`needs_user_input` in
/// goatty-client).
#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("couldn't find {host}: {why}")]
    Resolve { host: String, why: String },
    #[error("couldn't reach {host}: {why}")]
    Unreachable { host: String, why: String },
    #[error("{host} didn't answer in time")]
    Timeout { host: String },
    /// The host shows another key than the one saved. Never overridden here:
    /// the user has to remove the saved key first.
    #[error("Host key verification failed: {host} shows a different key than before ({algorithm} {fingerprint}, saved: {saved})")]
    HostKeyChanged { host: String, port: u16, algorithm: String, fingerprint: String, saved: String },
    #[error("Host key verification failed: the key of {host} isn't confirmed yet")]
    HostKeyUnknown { host: String },
    /// `asked`: the user was asked (rather than an automatic try, which only
    /// uses what is saved).
    #[error("Permission denied: {host} refused the login as {user} ({why})")]
    Denied { host: String, user: String, asked: bool, why: String },
    #[error("the login was cancelled")]
    Cancelled,
    #[error("{host} closed the connection: {why}")]
    Closed { host: String, why: String },
    /// The host and this app have no algorithm in common.
    #[error("{host} only offers SSH algorithms this app doesn't support: {why}")]
    NoCommonAlgorithm { host: String, why: String },
    #[error("{0}")]
    Key(String),
    #[error("{0}")]
    Io(#[from] std::io::Error),
}

/// The reason without the system's number for it, "(os error 104)".
pub(crate) fn plain(why: impl fmt::Display) -> String {
    let why = why.to_string();
    why.split(" (os error ").next().unwrap_or_default().to_owned()
}

impl Error {
    /// The user has to do something (confirm a key, log in) before another
    /// try can work.
    pub fn needs_user(&self) -> bool {
        matches!(self, Error::HostKeyChanged { .. } | Error::HostKeyUnknown { .. } | Error::Denied { .. } | Error::Cancelled)
    }

    pub(crate) fn closed(host: &str, why: impl fmt::Display) -> Self {
        Error::Closed { host: host.into(), why: plain(why) }
    }

    pub(crate) fn from_russh(host: &str, e: russh::Error) -> Self {
        use russh::Error as E;
        match e {
            E::NoCommonAlgo { kind, theirs, .. } => {
                Error::NoCommonAlgorithm { host: host.into(), why: format!("{kind:?}: {}", theirs.join(", ")) }
            }
            E::ConnectionTimeout | E::KeepaliveTimeout | E::InactivityTimeout | E::Elapsed(_) => Error::Timeout { host: host.into() },
            E::Disconnect | E::HUP | E::RecvError | E::SendError => Error::closed(host, "connection lost"),
            E::IO(e) => Error::closed(host, e),
            e => Error::closed(host, e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_are_for_people() {
        let e = Error::from_russh("devbox", russh::Error::IO(std::io::Error::from_raw_os_error(104)));
        assert_eq!(e.to_string(), "devbox closed the connection: Connection reset by peer");
        assert_eq!(plain("no route"), "no route");
    }
}
