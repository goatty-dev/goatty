//! The shell goatty's features run on, when this host lacks it: zsh on
//! Unix, PowerShell 7.6 or newer on Windows. The first-run setup asks the
//! user to install it before anything else, because without it the plugins,
//! suggestions, highlighting, the prompt, snippets and expansions don't run
//! (on Unix, sessions then start the login shell as is).
//!
//! goatty never installs the shell itself: it names the command and the user
//! runs it. `scripts/get-goatty.sh` and `.ps1` check the same before they
//! finish, so keep their wording and versions in step with this file.

use std::io::Read;
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// The PowerShell goatty's shell is made and tested for (the current LTS).
pub const POWERSHELL_RECOMMENDED: (u32, u32) = (7, 6);

/// What installs PowerShell 7 (side by side with Windows PowerShell 5.1).
pub const POWERSHELL_INSTALL: &str = "winget install --id Microsoft.PowerShell --source winget";
/// What brings an installed PowerShell 7 up to date.
pub const POWERSHELL_UPGRADE: &str = "winget upgrade --id Microsoft.PowerShell --source winget";

/// How long asking `pwsh` for its version may take (a cold start of .NET).
const VERSION_TIMEOUT: Duration = Duration::from_secs(8);

/// The shell this host should have and doesn't (or has too old).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Requirement {
    /// What to do: "Install zsh first", "Update PowerShell".
    pub title: String,
    /// Why, in a sentence or two.
    pub why: String,
    /// The command (or, on NixOS, the configuration line) that installs it, to
    /// copy. `None`: the package manager's, which goatty doesn't know.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    /// Without it sessions don't run goatty's shell at all (zsh missing);
    /// otherwise they do, with less (an old PowerShell).
    #[serde(default)]
    pub required: bool,
}

/// What the zsh features need, for the messages here and in the scripts.
const ZSH_FEATURES: &str = "plugins, autosuggestions, syntax highlighting, fuzzy history, the smart prompt, snippets and expansions";

/// zsh isn't installed; sessions start `fallback` (the login shell) as is.
pub fn zsh_missing(fallback: &str) -> Requirement {
    let command = crate::launch::zsh_install_command().map(str::to_owned);
    Requirement {
        title: "Install zsh first".into(),
        why: format!(
            "goatty's shell runs on zsh: {ZSH_FEATURES} all need it. Until it's installed, sessions start {fallback} as is.{}",
            if command.is_none() { " Install it with your package manager." } else { "" }
        ),
        command,
        required: true,
    }
}

/// Windows: sessions run `program`, a PowerShell at `version` (`None`: it
/// couldn't be asked). Something to say when it's older than
/// [`POWERSHELL_RECOMMENDED`].
pub fn powershell(program: &str, version: Option<(u32, u32)>) -> Option<Requirement> {
    let (want_major, want_minor) = POWERSHELL_RECOMMENDED;
    let want = format!("{want_major}.{want_minor}");
    if crate::launch::is_windows_powershell(program) {
        return Some(Requirement {
            title: format!("Install PowerShell {want}"),
            why: format!(
                "Sessions run Windows PowerShell 5.1. goatty's shell is made and tested for PowerShell {want} or newer, which brings inline autosuggestions and a much faster startup. It installs next to 5.1, and goatty uses it from then on."
            ),
            command: Some(POWERSHELL_INSTALL.into()),
            required: false,
        });
    }
    let (major, minor) = version?;
    if (major, minor) >= POWERSHELL_RECOMMENDED {
        return None;
    }
    let command = if major < 7 { POWERSHELL_INSTALL } else { POWERSHELL_UPGRADE };
    Some(Requirement {
        title: "Update PowerShell".into(),
        why: format!("Sessions run PowerShell {major}.{minor}. goatty's shell is made and tested for PowerShell {want} or newer."),
        command: Some(command.into()),
        required: false,
    })
}

/// Ask the PowerShell `program` for its version (without a profile). `None`
/// when it doesn't answer in time or says something else.
pub fn powershell_version(program: &str) -> Option<(u32, u32)> {
    let mut cmd = Command::new(program);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", "$PSVersionTable.PSVersion.ToString()"])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        // CREATE_NO_WINDOW: no console flashes up from goattyd.
        cmd.creation_flags(0x0800_0000);
    }
    let mut child = cmd.spawn().ok()?;
    let mut out = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut s = String::new();
        let _ = out.read_to_string(&mut s);
        s
    });
    let start = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if start.elapsed() < VERSION_TIMEOUT => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                log::info!("{program} didn't say its version in time");
                return None;
            }
        }
    }
    parse_version(&reader.join().ok()?)
}

/// "7.4.6", "7.6.0-preview.4", "5.1.22621.4391": major and minor.
fn parse_version(text: &str) -> Option<(u32, u32)> {
    let mut parts = text.trim().split(['.', '-']);
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    Some((major, minor))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions_parse() {
        assert_eq!(parse_version("7.4.6\r\n"), Some((7, 4)));
        assert_eq!(parse_version("7.6.0-preview.4"), Some((7, 6)));
        assert_eq!(parse_version("5.1.22621.4391"), Some((5, 1)));
        assert_eq!(parse_version(""), None);
        assert_eq!(parse_version("PowerShell"), None);
    }

    #[test]
    fn old_powershells_are_named() {
        let pwsh = r"C:\Program Files\PowerShell\7\pwsh.exe";
        assert_eq!(powershell(pwsh, Some((7, 6))), None);
        assert_eq!(powershell(pwsh, Some((7, 7))), None);
        assert_eq!(powershell(pwsh, Some((8, 0))), None);
        assert_eq!(powershell(pwsh, None), None, "unknown: nothing to say");

        let old = powershell(pwsh, Some((7, 4))).unwrap();
        assert_eq!(old.title, "Update PowerShell");
        assert!(old.why.contains("7.4") && old.why.contains("7.6"), "{}", old.why);
        assert_eq!(old.command.as_deref(), Some(POWERSHELL_UPGRADE));
        assert!(!old.required);

        let six = powershell(r"C:\Program Files\PowerShell\6\pwsh.exe", Some((6, 2))).unwrap();
        assert_eq!(six.command.as_deref(), Some(POWERSHELL_INSTALL), "a 6 isn't upgraded to 7 by winget");

        let legacy = powershell(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe", None).unwrap();
        assert_eq!(legacy.title, "Install PowerShell 7.6");
        assert_eq!(legacy.command.as_deref(), Some(POWERSHELL_INSTALL));
    }

    #[test]
    fn missing_zsh_is_required_and_says_what_it_unlocks() {
        let r = zsh_missing("/bin/bash");
        assert!(r.required);
        assert_eq!(r.title, "Install zsh first");
        assert!(r.why.contains("/bin/bash") && r.why.contains("plugins"), "{}", r.why);
    }

    #[cfg(unix)]
    #[test]
    fn a_shell_that_says_nothing_has_no_version() {
        assert_eq!(powershell_version("/bin/true"), None);
        assert_eq!(powershell_version("/nonexistent/pwsh"), None);
    }
}
