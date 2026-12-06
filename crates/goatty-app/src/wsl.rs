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
//! The new-tab menu and the palette also open Windows' Command Prompt and
//! Windows PowerShell in a tab on this computer ([`SHELLS`]).
//!
//! The distributions are read off the UI thread into the [`WslList`] global,
//! with the SSH hosts (`hosts::refresh`).

use std::sync::Arc;

use goatty_client::wsl::Distro;
use goatty_config::OpenIn;
use gpui::{App, Global};

use crate::command_palette::Command;
use crate::hosts::{self, HostRef, OpenRequest};
use crate::settings::AppSettings;

/// The WSL distributions found last.
#[derive(Default)]
pub struct WslList {
    pub distros: Arc<Vec<Distro>>,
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
        let found = cx.background_executor().spawn(async move { goatty_client::wsl::distros() }).await;
        cx.update(|cx| {
            if *cx.global::<WslList>().distros == found {
                cx.global_mut::<WslList>().reading = false;
            } else {
                log::debug!("wsl: {} distributions", found.len());
                cx.set_global(WslList { distros: Arc::new(found), reading: false });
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
    /// What runs, looked up in the daemon's `PATH`.
    pub program: &'static str,
    pub keywords: &'static [&'static str],
}

/// Windows' own shells, next to goatty's managed PowerShell.
pub const SHELLS: [Shell; 2] = [
    Shell { id: "tab.new_cmd", label: "Command Prompt", program: "cmd.exe", keywords: &["cmd", "command prompt", "batch", "dos"] },
    Shell {
        id: "tab.new_windows_powershell",
        label: "Windows PowerShell",
        program: "powershell.exe",
        keywords: &["powershell", "windows powershell", "5.1", "ps"],
    },
];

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
    fn distributions_are_hosts_of_their_own() {
        let d = Distro { name: "Ubuntu".into(), default: true, version: 2 };
        assert_eq!(HostRef::from_command_id(&command(&d).id), Some(HostRef::Wsl("Ubuntu".into())));
    }
}
