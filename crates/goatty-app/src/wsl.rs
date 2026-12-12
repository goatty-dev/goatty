//! WSL distributions and Windows' own shells as places for new tabs (#452).
//!
//! Each WSL distribution of this computer is a host ([`HostRef::Wsl`]):
//! goattyd runs inside it, reached through `wsl.exe` (`goatty_client::wsl`),
//! so its sessions survive closing goatty and every window can attach to
//! them, with goatty's shell there too. goatty installs goattyd there the way
//! it does on an SSH host, after asking. Without it (declined, or no goattyd
//! for the distribution) **plain WSL** opens `wsl.exe -d <distro>` in a
//! session of this computer's goattyd instead: nothing is installed, and the
//! session still survives closing the window.
//!
//! The new-tab menu and the palette also open Windows' own shells in a tab
//! on this computer ([`SHELLS`]): PowerShell 7 as it is (without goatty's
//! managed config, when it's installed), Command Prompt and the older
//! Windows PowerShell 5.1 that comes with Windows (#490).
//!
//! The distributions (and whether PowerShell 7 is installed) are read off
//! the UI thread into the [`WslList`] global, with the SSH hosts
//! (`hosts::refresh`).

use std::sync::Arc;

use goatty_client::wsl::Distro;
use goatty_config::OpenIn;
use gpui::{App, Global};

use crate::command_palette::Command;
use crate::hosts::{self, HostRef, OpenRequest};
use crate::settings::AppSettings;
use crate::ui::icons::Icon;

/// The WSL distributions found last.
#[derive(Default)]
pub struct WslList {
    pub distros: Arc<Vec<Distro>>,
    /// `pwsh.exe` (PowerShell 7) is on `PATH`.
    pub pwsh: bool,
    reading: bool,
}

impl Global for WslList {}

/// Read the distributions again in the background (Windows only).
pub fn refresh(cx: &mut App) {
    if !cfg!(windows) {
        return;
    }
    let list = cx.default_global::<WslList>();
    if list.reading {
        return;
    }
    list.reading = true;
    cx.spawn(async move |cx| {
        let (found, pwsh) = cx.background_executor().spawn(async move { (goatty_client::wsl::distros(), on_path(PWSH)) }).await;
        cx.update(|cx| {
            let list = cx.global_mut::<WslList>();
            list.pwsh = pwsh;
            if *list.distros == found {
                list.reading = false;
            } else {
                log::debug!("wsl: {} distributions", found.len());
                cx.set_global(WslList { distros: Arc::new(found), pwsh, reading: false });
            }
        });
    })
    .detach();
}

/// The distributions from the last read.
pub fn current(cx: &App) -> Vec<Distro> {
    cx.try_global::<WslList>().map(|l| l.distros.to_vec()).unwrap_or_default()
}

/// `wsl.exe -d <distro> --cd ~`: a plain WSL session, run by this
/// computer's goattyd.
pub fn plain_argv(distro: &str) -> Vec<String> {
    vec![goatty_client::wsl::program(), "-d".into(), distro.into(), "--cd".into(), "~".into()]
}

/// How a distribution is named where hosts are listed: "Ubuntu (WSL)".
pub fn label(distro: &str) -> String {
    format!("{distro} (WSL)")
}

/// The id prefix of a distribution's palette command ([`HostRef::from_command_id`]).
pub const ID_PREFIX: &str = "wsl.host:";

/// Open a session in `distro` the way hosts open (`ssh.open_in`: a new tab
/// or window).
pub fn connect(cx: &mut App, distro: &str) {
    let place = cx.global::<AppSettings>().client.ssh.open_in;
    hosts::open(cx, OpenRequest { host: HostRef::Wsl(distro.to_string()), attach: hosts::default_attach(cx), conn: None, place });
}

/// The palette's command for `d`. Its id carries the distribution, so the
/// host switcher lists its sessions.
pub fn command(d: &Distro) -> Command {
    let name = d.name.clone();
    let mut c = Command::handler(&format!("{ID_PREFIX}{}", d.name), "WSL", &format!("Open {}", d.name), move |_, cx| connect(cx, &name));
    c = c.keywords(&["wsl", "linux", "distribution", "distro", "subsystem"]);
    let live = hosts::live_detail(&HostRef::Wsl(d.name.clone()));
    let what = match (d.default, d.version) {
        (true, 1) => "default WSL 1 distribution",
        (true, _) => "default WSL distribution",
        (false, 1) => "WSL 1 distribution",
        (false, _) => "WSL distribution",
    };
    c.detail = Some(live.map_or_else(|| what.to_string(), |l| format!("{l} · WSL")).into());
    c.only_when_searched = true;
    c
}

/// A Windows shell goatty opens in a tab of its own on this computer.
pub struct Shell {
    /// The palette command's id.
    pub id: &'static str,
    pub label: &'static str,
    /// What sets it apart, shown next to the label in the new-tab menu and
    /// as the palette command's detail.
    pub detail: &'static str,
    /// What runs, looked up in the daemon's `PATH`.
    pub program: &'static str,
    pub icon: Icon,
    pub keywords: &'static [&'static str],
}

const PWSH: &str = "pwsh.exe";

/// Windows' own shells, next to goatty's managed PowerShell (a plain new
/// tab). PowerShell 7 is listed only when it's installed ([`shells`]).
pub const SHELLS: [Shell; 3] = [
    Shell {
        id: "tab.new_pwsh",
        label: "PowerShell 7",
        detail: "without goatty's config",
        program: PWSH,
        icon: Icon::PowerShell,
        keywords: &["powershell", "pwsh", "7", "plain", "profile", "ps"],
    },
    Shell {
        id: "tab.new_cmd",
        label: "Command Prompt",
        detail: "cmd.exe",
        program: "cmd.exe",
        icon: Icon::CommandPrompt,
        keywords: &["cmd", "command prompt", "batch", "dos"],
    },
    Shell {
        id: "tab.new_windows_powershell",
        label: "Windows PowerShell 5.1",
        detail: "older, built into Windows",
        program: "powershell.exe",
        icon: Icon::PowerShell,
        keywords: &["powershell", "windows powershell", "5.1", "legacy", "old", "ps"],
    },
];

/// The [`SHELLS`] this computer has (Windows only).
pub fn shells(cx: &App) -> impl Iterator<Item = &'static Shell> {
    let pwsh = cx.try_global::<WslList>().is_some_and(|l| l.pwsh);
    SHELLS.iter().filter(move |s| cfg!(windows) && (s.program != PWSH || pwsh))
}

/// Whether the palette lists command `id`: not a shell this computer lacks.
pub fn lists(cx: &App, id: &str) -> bool {
    !SHELLS.iter().any(|s| s.id == id) || shells(cx).any(|s| s.id == id)
}

/// `program` is in a folder on `PATH`. App execution aliases (the Store's
/// PowerShell) are reparse points that don't resolve: their own metadata counts.
fn on_path(program: &str) -> bool {
    std::env::var_os("PATH").is_some_and(|path| in_dirs(&path, program))
}

fn in_dirs(path: &std::ffi::OsStr, program: &str) -> bool {
    std::env::split_paths(path).any(|dir| dir.join(program).symlink_metadata().is_ok())
}

/// Open `program` in a new tab on this computer, the way a new tab opens
/// there (`OpenIn::Tab` of the active window).
pub fn open_shell(cx: &mut App, program: &str) {
    hosts::open_command(cx, vec![program.to_string()], OpenIn::Tab);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn plain_wsl_runs_the_distribution_from_home() {
        let argv = plain_argv("Ubuntu 24.04");
        assert_eq!(argv[1..], ["-d", "Ubuntu 24.04", "--cd", "~"]);
        assert!(argv[0].to_ascii_lowercase().ends_with("wsl.exe"));
    }

    #[test]
    fn shells_have_their_own_ids_and_say_what_they_are() {
        let ids: std::collections::BTreeSet<_> = SHELLS.iter().map(|s| s.id).collect();
        assert_eq!(ids.len(), SHELLS.len());
        let old = SHELLS.iter().find(|s| s.program == "powershell.exe").unwrap();
        assert!(old.label.contains("5.1"), "Windows PowerShell says it's the old one: {}", old.label);
    }

    #[test]
    fn finds_programs_on_path() {
        let (a, b) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        std::fs::write(b.path().join("pwsh.exe"), "").unwrap();
        let path = std::env::join_paths([a.path(), b.path()]).unwrap();
        assert!(in_dirs(&path, "pwsh.exe"));
        assert!(!in_dirs(&path, "cmd.exe"));
    }

    #[test]
    fn distributions_are_hosts_of_their_own() {
        let d = Distro { name: "Ubuntu".into(), default: true, version: 2 };
        assert_eq!(HostRef::from_command_id(&command(&d).id), Some(HostRef::Wsl("Ubuntu".into())));
    }
}
