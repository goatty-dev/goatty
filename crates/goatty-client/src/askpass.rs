//! ssh's prompts in the GUI (`SSH_ASKPASS`).
//!
//! When goatty runs ssh ([`crate::SshTarget::askpass`]), it sets
//! `SSH_ASKPASS` to its own binary, `SSH_ASKPASS_REQUIRE=force` (OpenSSH ≥
//! 8.4) so ssh uses it even when goatty was started from a terminal, and
//! [`ENV`] to the pid of the goatty that runs ssh, so the binary knows it's
//! being asked a question rather than started as a terminal, and which
//! goatty to hand the question to (it shows it as a dialog in its window).
//! ssh runs `$SSH_ASKPASS "<prompt>"` and reads the answer from its stdout;
//! for yes/no questions it looks at the exit status.
//!
//! This module only decodes the request; the app shows the dialog.

/// Set in the environment of the ssh processes goatty starts: the pid of
/// the goatty process that started ssh ([`value`]), or `1` when there's
/// none to ask. Internal plumbing between goatty and itself, not a setting.
pub const ENV: &str = "GOATTY_ASKPASS";

/// [`ENV`]'s value for the ssh processes this process starts.
pub fn value() -> String {
    std::process::id().to_string()
}

/// What ssh wants to know.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AskKind {
    /// A passphrase or password: answer with the text.
    Secret,
    /// "Are you sure you want to continue connecting (yes/no/[fingerprint])?":
    /// answer `yes` or `no`.
    HostKey,
    /// A yes/no question (`SSH_ASKPASS_PROMPT=confirm`): exit 0 for yes.
    Confirm,
    /// Information only (`SSH_ASKPASS_PROMPT=none`, e.g. "touch your security
    /// key"): ssh closes it when done.
    Notice,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AskRequest {
    pub prompt: String,
    pub kind: AskKind,
    /// The goatty process that started ssh, to show the question in its
    /// window (`None`: show a window of our own).
    pub gui: Option<u32>,
}

/// The request when this process was started as ssh's askpass program.
pub fn request_from_env() -> Option<AskRequest> {
    let gui = parse_env(&std::env::var_os(ENV)?.to_string_lossy())?;
    let prompt = std::env::args().nth(1).unwrap_or_default();
    let hint = std::env::var("SSH_ASKPASS_PROMPT").ok();
    Some(AskRequest { kind: classify(&prompt, hint.as_deref()), prompt, gui })
}

/// [`ENV`]'s value: `None` when it doesn't mark an askpass run, else the pid
/// to ask (`1`, from older builds, asks no process: init is never goatty).
fn parse_env(v: &str) -> Option<Option<u32>> {
    match v.parse::<u32>() {
        Ok(1) => Some(None),
        Ok(0) | Err(_) => None,
        Ok(pid) => Some(Some(pid)),
    }
}

pub fn classify(prompt: &str, hint: Option<&str>) -> AskKind {
    match hint {
        Some("confirm") => AskKind::Confirm,
        Some("none") => AskKind::Notice,
        _ if prompt.contains("(yes/no") => AskKind::HostKey,
        _ => AskKind::Secret,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn prompts_are_classified() {
        assert_eq!(classify("Enter passphrase for key '/home/u/.ssh/id_ed25519': ", None), AskKind::Secret);
        assert_eq!(classify("u@box's password: ", None), AskKind::Secret);
        let host_key = "The authenticity of host 'box (10.0.0.2)' can't be established.\n\
                        ED25519 key fingerprint is SHA256:abc.\n\
                        Are you sure you want to continue connecting (yes/no/[fingerprint])? ";
        assert_eq!(classify(host_key, None), AskKind::HostKey);
        assert_eq!(classify("Allow use of key?", Some("confirm")), AskKind::Confirm);
        assert_eq!(classify("Confirm user presence for key ED25519-SK", Some("none")), AskKind::Notice);
    }

    #[test]
    fn the_marker_names_the_goatty_to_ask() {
        assert_eq!(parse_env("1"), Some(None));
        assert_eq!(parse_env("4242"), Some(Some(4242)));
        assert_eq!(parse_env(""), None);
        assert_eq!(parse_env("0"), None);
        assert_eq!(parse_env("yes"), None);
        assert_eq!(parse_env(&value()), Some(Some(std::process::id())));
    }
}
