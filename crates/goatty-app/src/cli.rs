//! Command line of the `goatty` binary.

use std::path::PathBuf;

use anyhow::Result;
use clap::{Parser, Subcommand, ValueEnum};
use goatty_client::Endpoint;
use goatty_shell::cli::HostCommand;

use crate::session::AttachMode;

#[derive(Debug, Default, Clone, clap::Args)]
pub struct RemoteArgs {
    /// Use goattyd on HOST, via `ssh HOST goattyd proxy`.
    #[arg(long, value_name = "HOST", conflicts_with_all = ["via", "tailnet", "wsl"])]
    pub ssh: Option<String>,

    /// Path of goattyd on the SSH host or in the WSL distribution, if it isn't
    /// in PATH (requires `--ssh` or `--wsl`).
    #[arg(long, value_name = "PATH")]
    pub remote_daemon: Option<String>,

    /// Use goattyd behind any stdio command, e.g. 'docker exec -i box goattyd proxy'.
    /// It runs under `sh -c`, so quote arguments as in a shell (on Windows it is split
    /// into words and run directly).
    #[arg(long, value_name = "CMD", conflicts_with_all = ["ssh", "tailnet", "wsl"])]
    pub via: Option<String>,

    /// Use goattyd on a paired LAN or Tailscale host (name, MagicDNS, or IP).
    #[arg(long, visible_alias = "net", value_name = "HOST", conflicts_with_all = ["ssh", "via", "wsl"])]
    pub tailnet: Option<String>,

    /// Windows: use goattyd in the WSL distribution DISTRO (`wsl.exe -l` lists
    /// them), which keeps running while goattyd has sessions there.
    #[arg(long, value_name = "DISTRO", conflicts_with_all = ["ssh", "via", "tailnet"])]
    pub wsl: Option<String>,
}

impl RemoteArgs {
    pub fn is_empty(&self) -> bool {
        self.ssh.is_none() && self.via.is_none() && self.tailnet.is_none() && self.wsl.is_none() && self.remote_daemon.is_none()
    }
}

/// Where the commands of [`HostCommand`] act, and what only goattyd has.
const AFTER_HELP: &str = "\
list, workspaces, kill, send, shell, plugin, alias, snippet, expansion, agent-skill, agent-hooks and ssh-code act on this computer, \
not on the host of the current tab: run them as `goattyd …` on that host.

`goattyd --help` has the rest: running the daemon (restart, stop, service), this computer's shell settings (settings, sync) and letting \
other devices connect to it (net).";

#[derive(Debug, Parser)]
#[command(name = "goatty", version, about = "A fast, batteries-included terminal", styles = goatty_config::cli_style::clap_styles(), after_help = AFTER_HELP)]
pub struct Cli {
    /// Always create a new session: a fresh tab in the most recently active workspace (default: restore the windows of the last run, else join that workspace, with a fresh shell when it has no tabs).
    #[arg(long, conflicts_with_all = ["attach", "local"])]
    pub new: bool,

    /// Attach to a specific session (see `goatty list`).
    #[arg(long, value_name = "ID", conflicts_with = "local")]
    pub attach: Option<u64>,

    /// No daemon: this window owns the shell, which ends when it closes.
    #[arg(long, conflicts_with_all = ["ssh", "via", "tailnet", "wsl"])]
    pub local: bool,

    #[command(flatten)]
    pub remote: RemoteArgs,

    /// With --ssh: a plain `ssh HOST` in a local session instead of goattyd on HOST.
    /// Nothing is installed there, and goatty's shell setup doesn't reach it.
    #[arg(long, requires = "ssh", conflicts_with_all = ["new", "attach", "remote_daemon"])]
    pub plain: bool,

    /// Run COMMAND in a window of its own, which closes when it ends (must be
    /// the last option: everything after it belongs to COMMAND). goatty waits
    /// for it and exits with its status. The window isn't part of a
    /// workspace, and closing it ends COMMAND.
    #[arg(
        short = 'e',
        long = "command",
        value_name = "COMMAND",
        num_args = 1..,
        allow_hyphen_values = true,
        conflicts_with_all = ["new", "attach", "ssh", "via", "tailnet", "wsl", "plain", "settings"]
    )]
    pub exec: Vec<String>,

    /// Start the shell (or the command of -e) in DIR, in a new tab. With
    /// --ssh and the like, DIR is a folder on that host.
    #[arg(short = 'd', long, visible_aliases = ["directory", "cwd"], value_name = "DIR", conflicts_with_all = ["attach", "plain"])]
    pub working_directory: Option<PathBuf>,

    /// Title of the window, in place of the ones its programs set.
    #[arg(short = 'T', long, value_name = "TITLE")]
    pub title: Option<String>,

    /// Wayland app id and X11 window class, for the desktop's window rules
    /// (no effect on Windows and macOS).
    #[arg(long, visible_alias = "class", value_name = "ID")]
    pub app_id: Option<String>,

    /// With -e: keep the window open after COMMAND ends.
    #[arg(long, visible_aliases = ["keep-open", "wait-after-command"], requires = "exec")]
    pub hold: bool,

    /// Open the window maximized.
    #[arg(long, visible_alias = "maximize", conflicts_with = "fullscreen")]
    pub maximized: bool,

    /// Open the window in full screen.
    #[arg(long)]
    pub fullscreen: bool,

    /// Use VALUE for a setting in this window only, without saving it, e.g.
    /// `-o font.size=15` (repeatable; the keys are those of `goatty settings show --all`).
    #[arg(short = 'o', long = "option", visible_alias = "override", value_name = "KEY=VALUE")]
    pub options: Vec<String>,

    /// Also open the settings window, optionally at a page (appearance,
    /// shell, path, prompt, history, aliases, plugins, shortcuts, workspace, profile).
    #[arg(long, value_name = "PAGE", num_args = 0..=1, default_missing_value = "appearance")]
    pub settings: Option<String>,

    /// Exit 0 once the first window has drawn a frame, non-zero if the app
    /// fails before (release.yml's check of the packages, `crate::smoke`).
    /// Run it with its own `GOATTY_SOCKET` and HOME: `scripts/gui-smoke.sh`.
    #[arg(long, hide = true)]
    pub smoke_test: bool,

    /// Open a window showing goatty's dialogs, notifications, buttons and
    /// tones over a terminal, in two dark and two light themes (Tab steps
    /// through them), for checking the UI by eye (`ui::gallery`).
    #[arg(long, hide = true)]
    pub ui_gallery: bool,

    /// `goatty://` link(s) to open (shorthand for `goatty open <URL>`).
    #[arg(value_name = "URL", conflicts_with = "exec")]
    pub urls: Vec<String>,

    #[command(subcommand)]
    pub cmd: Option<Command>,
}

/// Work without a window.
#[derive(Debug, Subcommand)]
pub enum Command {
    /// Run a command (or shell) in a tab, split, or floating pane of a running goatty window.
    /// Prints the created session id (stop it later with `goatty kill <ID>`).
    Run(RunArgs),
    /// Open a `goatty://` link in a running goatty window (or start goatty).
    Open {
        /// The `goatty://` link to open.
        url: String,
    },
    /// Manage custom commands (command palette entries, optionally bound to keys).
    #[command(name = "command", subcommand, visible_alias = "cmd")]
    CustomCmd(CommandCmd),
    /// List and change keyboard shortcuts in settings.json.
    #[command(subcommand, visible_alias = "keys")]
    Keybind(KeybindCmd),
    /// Inspect and change settings, export and import profiles.
    #[command(subcommand, after_help = "This computer's shell settings (prompt, history): goattyd settings")]
    Settings(SettingsCmd),
    /// List, import, export and pick color themes.
    #[command(subcommand)]
    Theme(ThemeCmd),
    /// Pair with and manage remote computers on your tailnet (client side).
    #[command(subcommand, after_help = "To let other devices connect to this computer: goattyd net")]
    Net(NetCmd),
    /// Sync the shared shell config between this computer's goattyd and the
    /// goattyd on each HOST (ssh destinations), the way connecting does.
    #[command(after_help = "This computer's view of the shared config: goattyd sync status")]
    Sync {
        /// SSH hosts to sync with (goattyd must be installed there).
        hosts: Vec<String>,
        /// Make each HOST follow the shared config.
        #[arg(long, conflicts_with = "separate")]
        join: bool,
        /// With --join: keep each host's own differences as its overrides.
        #[arg(long, requires = "join")]
        keep: bool,
        /// Each HOST keeps its own settings.
        #[arg(long)]
        separate: bool,
        /// Trust the changes of DEVICE (a device id, as `goattyd sync status` shows it).
        #[arg(long, value_name = "DEVICE")]
        trust: Vec<String>,
    },
    /// Show images in the terminal (PNG, JPEG, GIF, WebP, BMP, TIFF, …): `icat` in goatty's shell.
    /// Uses the kitty graphics protocol, so it works in goatty, kitty, WezTerm and Ghostty.
    Icat(IcatArgs),
    /// Install the latest goatty release over this one, or say how when a
    /// package manager (AUR, Homebrew, apt, dnf) owns goatty.
    Update {
        /// Only look for a new release; install nothing.
        #[arg(long)]
        check: bool,
        /// Don't ask before an install that ends the running sessions (Windows).
        #[arg(short, long)]
        yes: bool,
    },
    #[command(flatten)]
    Host(HostCommand),
    /// Print the completion script for SHELL (goatty's managed shell has it already).
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
    /// Elevated Windows helper: applies staged system PATH edits from PLAN.
    #[command(hide = true)]
    ApplySystemPath {
        #[arg(long)]
        plan: PathBuf,
        #[arg(long)]
        result: PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Windows installer helper: gives goatty's Start Menu and desktop
    /// shortcuts goatty's App User Model ID (`start_menu.rs`).
    #[command(hide = true)]
    ShortcutId {
        #[arg(required = true)]
        lnks: Vec<PathBuf>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum SplitDir {
    Right,
    Down,
    Left,
    Up,
}

#[derive(Debug, clap::Args)]
pub struct RunArgs {
    /// Open in a new tab (default).
    #[arg(long, conflicts_with_all = ["split", "float"])]
    pub tab: bool,
    /// Open in a split pane next to the current pane.
    #[arg(long, value_enum, value_name = "DIR", conflicts_with_all = ["tab", "float"])]
    pub split: Option<SplitDir>,
    /// Open in a floating pane over the current tab.
    #[arg(long, visible_alias = "floating", conflicts_with_all = ["tab", "split"])]
    pub float: bool,
    /// Tab title or label for the launched pane.
    #[arg(long, value_name = "TITLE")]
    pub title: Option<String>,
    /// Working directory for the command (default: current directory).
    #[arg(long, value_name = "DIR")]
    pub cwd: Option<PathBuf>,
    /// Keep the pane open after the command exits so logs remain readable.
    #[arg(long, visible_alias = "hold")]
    pub keep_open: bool,
    /// Open without stealing focus from the current tab/pane.
    #[arg(long)]
    pub no_focus: bool,
    /// Command and arguments to run (omit to open an interactive shell).
    #[arg(trailing_var_arg = true, allow_hyphen_values = true, value_name = "COMMAND")]
    pub command: Vec<String>,
}

#[derive(Debug, clap::Args)]
pub struct IcatArgs {
    /// Image files (`-` reads one from standard input).
    #[arg(required = true, value_hint = clap::ValueHint::FilePath)]
    pub files: Vec<std::path::PathBuf>,
    /// At most this many columns wide (default: the terminal's width).
    #[arg(short = 'W', long, value_name = "COLUMNS")]
    pub width: Option<u16>,
    /// At most this many rows high (default: the terminal's height).
    #[arg(short = 'H', long, value_name = "ROWS")]
    pub height: Option<u16>,
    /// Send the images without asking the terminal whether it shows them.
    #[arg(long)]
    pub force: bool,
}

impl IcatArgs {
    /// Show the images; exit status 1 when one couldn't be shown.
    pub fn run(self) -> anyhow::Result<()> {
        let opts = goatty_term::icat::Options { files: self.files, width: self.width, height: self.height, force: self.force };
        if goatty_term::icat::run(&opts)? > 0 {
            std::process::exit(1);
        }
        Ok(())
    }
}

#[derive(Debug, Subcommand)]
pub enum NetCmd {
    /// Show paired hosts and auto-discovered devices on your local network (LAN) and Tailscale.
    #[command(visible_alias = "status", visible_alias = "discover")]
    List {
        /// Also list tagged and other people's devices on your tailnet.
        #[arg(long)]
        all: bool,
        /// Skip LAN and tailnet discovery; only show paired hosts.
        #[arg(long)]
        no_discover: bool,
    },
    /// Pair with a remote computer on your LAN or tailnet: pass a `goatty-pair:…`
    /// code, a short code (`XXXX-XXXX`), a discovered host or IP[:port], or
    /// `--ssh HOST` to pair over an existing SSH connection.
    Pair {
        /// A `goatty-pair:…` code, short code (`XXXX-XXXX`), or host / IP (optional :port). Asked for when left out.
        #[arg(value_name = "CODE_OR_HOST")]
        target: Option<String>,
        /// Short pairing code (`XXXX-XXXX`) from the host, when pairing with a host name or IP.
        #[arg(long, value_name = "SHORT_CODE", conflicts_with = "ssh")]
        code: Option<String>,
        /// Pair a host reachable over SSH right now (enables Tailscale Serve and authorizes this device).
        #[arg(long, value_name = "SSH_HOST", conflicts_with = "target")]
        ssh: Option<String>,
        /// Path of goattyd on the SSH host, if it isn't in PATH (requires `--ssh`).
        #[arg(long, value_name = "PATH")]
        remote_daemon: Option<String>,
    },
    /// Forget a paired host on this computer (name, MagicDNS, or IP).
    Forget { host: String },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum OpenInArg {
    Current,
    SplitRight,
    SplitDown,
    SplitLeft,
    SplitUp,
    Floating,
    Tab,
}

impl From<OpenInArg> for goatty_config::CommandOpenIn {
    fn from(v: OpenInArg) -> Self {
        match v {
            OpenInArg::Current => Self::Current,
            OpenInArg::SplitRight => Self::SplitRight,
            OpenInArg::SplitDown => Self::SplitDown,
            OpenInArg::SplitLeft => Self::SplitLeft,
            OpenInArg::SplitUp => Self::SplitUp,
            OpenInArg::Floating => Self::Floating,
            OpenInArg::Tab => Self::Tab,
        }
    }
}

#[derive(Debug, Subcommand)]
pub enum CommandCmd {
    /// List your custom commands and their bound shortcuts.
    List,
    /// Add a custom command: `goatty command add "Lazygit" --run lazygit --open-in split-right --key ctrl-alt-g`.
    Add {
        /// Title shown in the command palette and Settings → Custom commands.
        title: String,
        /// Command line to run (mutually exclusive with --keys).
        #[arg(long, conflicts_with = "keys")]
        run: Option<String>,
        /// Keystrokes/text to send to the focused pane (repeatable; mutually exclusive with --run).
        #[arg(long = "keys", value_name = "STEP", num_args = 1..)]
        keys: Vec<String>,
        /// Custom command id (`[a-z][a-z0-9-]*`, default: derived from TITLE).
        #[arg(long)]
        id: Option<String>,
        /// Where --run opens (default: current prompt).
        #[arg(long, value_enum, default_value_t = OpenInArg::Current)]
        open_in: OpenInArg,
        /// Only offer/bind while one of these foreground programs runs (repeatable).
        #[arg(long = "when-program", value_name = "PROGRAM")]
        when_program: Vec<String>,
        /// Extra search keywords for the command palette (repeatable).
        #[arg(long = "keyword", value_name = "WORD")]
        keywords: Vec<String>,
        /// Also bind this keystroke to `custom.<id>` (e.g. `ctrl-alt-g`).
        #[arg(long, value_name = "KEYSTROKE")]
        key: Option<String>,
        /// Replace an existing custom command with the same id.
        #[arg(short, long)]
        force: bool,
    },
    /// Remove custom commands (and their keybindings) by id.
    #[command(visible_alias = "rm")]
    Remove {
        #[arg(required = true)]
        ids: Vec<String>,
    },
}

#[derive(Debug, Subcommand)]
pub enum KeybindCmd {
    /// List actions and their active shortcuts (`--changed` shows only overrides).
    List {
        #[arg(long)]
        changed: bool,
    },
    /// Bind KEYSTROKE(s) to ACTION (e.g. `goatty keybind set custom.lazygit ctrl-alt-g`).
    Set {
        /// Action name (built-in, `custom.<id>`, or `plugin.<plugin>.<cmd>`).
        action: String,
        /// Keystroke(s) in GPUI spelling (e.g. `ctrl-shift-g`, `alt-l`).
        #[arg(required = true)]
        keys: Vec<String>,
        /// Keep existing bindings for ACTION instead of replacing them.
        #[arg(long)]
        add: bool,
    },
    /// Reset ACTION back to its default shortcut(s).
    Unset { action: String },
    /// Unbind all shortcuts from ACTION.
    Unbind { action: String },
}

#[derive(Debug, Subcommand)]
pub enum SettingsCmd {
    /// Where the settings files are.
    Path,
    /// Print this computer's settings: what's stored, `--all` values, or one KEY.
    Show {
        key: Option<String>,
        #[arg(long, conflicts_with = "key")]
        all: bool,
    },
    /// Check settings.json (or FILE) and the themes; exit status 1 on problems.
    Validate { file: Option<PathBuf> },
    /// Set a dotted KEY (e.g. font.size 15, theme.name nord). The running app picks it up.
    Set { key: String, value: String },
    /// Reset KEY to its default.
    Unset { key: String },
    /// Write a profile (these settings + the host's shell settings) to FILE, `-` for stdout.
    /// Use `--ssh` or `--via` for another host.
    Export {
        file: PathBuf,
        #[command(flatten)]
        remote: RemoteArgs,
    },
    /// Apply a profile from FILE (`-` for stdin). Host settings go to the local goattyd,
    /// or to the host given with `--ssh` / `--via`.
    Import {
        file: PathBuf,
        /// Don't ask.
        #[arg(short, long)]
        yes: bool,
        #[command(flatten)]
        remote: RemoteArgs,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, ValueEnum)]
pub enum ThemeFor {
    Light,
    Dark,
}

#[derive(Debug, Subcommand)]
pub enum ThemeCmd {
    /// Built-in and your own themes, and `omarchy` (the desktop's theme) on Omarchy.
    List,
    /// Import color schemes (base16 YAML/JSON, iTerm2 .itermcolors, Windows Terminal, goatty).
    Import {
        #[arg(required = true)]
        files: Vec<PathBuf>,
        /// Name for the imported theme (one scheme only).
        #[arg(long)]
        name: Option<String>,
    },
    /// Write a theme as a goatty theme file (stdout without FILE).
    Export { id: String, file: Option<PathBuf> },
    /// Use theme ID; `--for light|dark` sets that side and follows the system.
    Set {
        id: String,
        #[arg(long = "for", value_enum)]
        target: Option<ThemeFor>,
    },
    /// Delete one of your themes.
    Delete { id: String },
}

/// goatty's completion script for `shell`.
pub fn completion_script(shell: clap_complete::Shell) -> String {
    use clap::CommandFactory;
    // Without the `goatty://` links: with an argument next to the subcommands,
    // the zsh script offers every program on PATH after `goatty`, and
    // goatty's own commands again after `goatty plugin`.
    let full = Cli::command();
    let mut cmd = clap::Command::new("goatty")
        .version(env!("CARGO_PKG_VERSION"))
        .args(full.get_arguments().filter(|a| !a.is_positional()).cloned())
        .subcommands(full.get_subcommands().filter(|c| !c.is_hide_set()).cloned());
    let mut out = Vec::new();
    clap_complete::generate(shell, &mut cmd, "goatty", &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

fn merge_opt<'a>(a: Option<&'a str>, b: Option<&'a str>, flag: &str) -> Result<Option<&'a str>> {
    match (a, b) {
        (Some(_), Some(_)) => anyhow::bail!("{flag} cannot be used more than once"),
        (Some(v), None) | (None, Some(v)) => Ok(Some(v)),
        (None, None) => Ok(None),
    }
}

impl Cli {
    /// `prefer_new`: the workspace setting asks for a new session by default.
    pub fn attach_mode(&self, prefer_new: bool) -> AttachMode {
        // A folder to start in is for a shell that starts now.
        match (self.new || self.working_directory.is_some(), self.attach) {
            (true, _) => AttachMode::New,
            (false, Some(id)) => AttachMode::Id(id),
            (false, None) if prefer_new => AttachMode::New,
            (false, None) => AttachMode::Join(None),
        }
    }

    /// The first option given that is about a terminal window, for the
    /// commands that open none.
    pub fn window_option(&self) -> Option<&'static str> {
        [
            (!self.exec.is_empty(), "-e"),
            (self.working_directory.is_some(), "--working-directory"),
            (self.title.is_some(), "--title"),
            (self.app_id.is_some(), "--app-id"),
            (self.maximized, "--maximized"),
            (self.fullscreen, "--fullscreen"),
            (!self.options.is_empty(), "--option"),
            (self.smoke_test, "--smoke-test"),
            (self.plain, "--plain"),
        ]
        .into_iter()
        .find_map(|(given, name)| given.then_some(name))
    }

    /// Where the window's shell or program starts: `--working-directory`,
    /// checked when it's a folder of this computer, else on this computer
    /// where goatty was run.
    pub fn start_dir(&self) -> Result<Option<String>> {
        let here = self.remote.is_empty();
        match &self.working_directory {
            Some(dir) if here => crate::program::working_directory(dir).map(Some),
            Some(dir) => Ok(Some(dir.to_string_lossy().into_owned())),
            None if here => Ok(crate::session::launch_dir()),
            None => Ok(None),
        }
    }

    /// The daemon to use, or `None` for `--local`.
    pub fn endpoint(&self) -> Result<Option<Endpoint>> {
        let sub_remote = match &self.cmd {
            Some(Command::Settings(SettingsCmd::Export { remote, .. } | SettingsCmd::Import { remote, .. })) => Some(remote),
            _ => None,
        };
        let ssh = merge_opt(self.remote.ssh.as_deref(), sub_remote.and_then(|r| r.ssh.as_deref()), "--ssh")?;
        let via = merge_opt(self.remote.via.as_deref(), sub_remote.and_then(|r| r.via.as_deref()), "--via")?;
        let tailnet = merge_opt(self.remote.tailnet.as_deref(), sub_remote.and_then(|r| r.tailnet.as_deref()), "--tailnet")?;
        let wsl = merge_opt(self.remote.wsl.as_deref(), sub_remote.and_then(|r| r.wsl.as_deref()), "--wsl")?;
        let remote_daemon =
            merge_opt(self.remote.remote_daemon.as_deref(), sub_remote.and_then(|r| r.remote_daemon.as_deref()), "--remote-daemon")?;

        if self.local && (ssh.is_some() || via.is_some() || tailnet.is_some() || wsl.is_some() || remote_daemon.is_some()) {
            anyhow::bail!("--local cannot be used with --ssh, --via, --tailnet, or --wsl");
        }
        if remote_daemon.is_some() && ssh.is_none() && wsl.is_none() {
            anyhow::bail!("--remote-daemon requires --ssh or --wsl");
        }
        let chosen = [ssh.is_some(), via.is_some(), tailnet.is_some(), wsl.is_some()].into_iter().filter(|&b| b).count();
        if chosen > 1 {
            anyhow::bail!("--ssh, --via, --tailnet, and --wsl cannot be used together");
        }
        if wsl.is_some() && !cfg!(windows) {
            anyhow::bail!("--wsl works on Windows only");
        }
        Ok(match (ssh, via, tailnet, wsl) {
            _ if self.local => None,
            (Some(host), None, None, None) => Some(Endpoint::ssh(host, remote_daemon)),
            (None, Some(cmd), None, None) => Some(Endpoint::command_line(cmd)?),
            (None, None, Some(host), None) => Some(tailnet_endpoint(host)?),
            (None, None, None, Some(distro)) => Some(Endpoint::wsl(distro, remote_daemon)),
            (None, None, None, None) => Some(Endpoint::Local),
            _ => unreachable!(),
        })
    }
}

fn tailnet_endpoint(query: &str) -> Result<Endpoint> {
    let paths = crate::tailnet::paths().ok_or_else(|| anyhow::anyhow!("no $HOME: goatty keeps paired tailnet hosts there"))?;
    let host = goatty_client::tailnet::find_known_host(&paths, query).ok_or_else(|| {
        anyhow::anyhow!(
            "{query} isn't paired yet: run `goattyd net pair` on that host and `goatty net pair <code|host>` here (or Settings → Network)"
        )
    })?;
    Ok(Endpoint::Tailnet(goatty_client::TailnetTarget {
        dns: host.dns,
        name: host.name,
        paths: Some(paths),
        tailscale: goatty_net::tailscale::Tailscale::system(),
        embedded: None,
    }))
}

#[cfg(test)]
mod tests {
    use clap::CommandFactory;

    use super::*;

    #[test]
    fn cli_is_consistent() {
        Cli::command().debug_assert();
    }

    #[test]
    fn modes() {
        let cli = Cli::parse_from(["goatty", "--attach", "3"]);
        assert!(matches!(cli.attach_mode(true), AttachMode::Id(3)));
        assert!(matches!(Cli::parse_from(["goatty"]).attach_mode(true), AttachMode::New));
        assert!(matches!(Cli::parse_from(["goatty"]).attach_mode(false), AttachMode::Join(None)));
        assert!(matches!(cli.endpoint().unwrap(), Some(Endpoint::Local)));
        assert!(Cli::parse_from(["goatty", "--local"]).endpoint().unwrap().is_none());
        assert!(Cli::try_parse_from(["goatty", "--local", "--ssh", "h"]).is_err());
        assert!(Cli::parse_from(["goatty", "--remote-daemon", "/x"]).endpoint().is_err());
        assert!(Cli::parse_from(["goatty", "--ssh", "box", "--plain"]).plain);
        assert!(Cli::try_parse_from(["goatty", "--plain"]).is_err());
        assert!(matches!(Cli::parse_from(["goatty", "--ssh", "box"]).endpoint().unwrap(), Some(Endpoint::Ssh(t)) if t.host == "box"));
        let cli = Cli::parse_from(["goatty", "settings", "set", "font.size", "15"]);
        assert!(matches!(cli.cmd, Some(Command::Settings(SettingsCmd::Set { .. }))));
        let cli = Cli::parse_from(["goatty", "theme", "set", "nord", "--for", "dark"]);
        assert!(matches!(cli.cmd, Some(Command::Theme(ThemeCmd::Set { target: Some(ThemeFor::Dark), .. }))));

        // Endpoint flags work before, after, or split across `settings export` / `settings import`.
        let cli = Cli::parse_from(["goatty", "settings", "import", "p.json", "--ssh", "prod", "--remote-daemon", "/opt/goattyd", "--yes"]);
        assert!(matches!(cli.cmd, Some(Command::Settings(SettingsCmd::Import { yes: true, .. }))));
        assert!(matches!(
            cli.endpoint().unwrap(),
            Some(Endpoint::Ssh(t)) if t.host == "prod" && t.remote_daemon.as_deref() == Some("/opt/goattyd")
        ));
        // `goatty sync HOST… --join [--keep]`.
        let sync = Cli::try_parse_from(["goatty", "sync", "pi", "box", "--join", "--keep"]).unwrap();
        assert!(matches!(sync.cmd, Some(Command::Sync { ref hosts, join: true, keep: true, separate: false, .. }) if hosts.len() == 2));
        assert!(Cli::try_parse_from(["goatty", "sync", "pi", "--keep"]).is_err());

        let cli = Cli::parse_from(["goatty", "--ssh", "prod", "settings", "export", "-", "--remote-daemon", "/opt/goattyd"]);
        assert!(matches!(cli.cmd, Some(Command::Settings(SettingsCmd::Export { .. }))));
        assert!(matches!(
            cli.endpoint().unwrap(),
            Some(Endpoint::Ssh(t)) if t.host == "prod" && t.remote_daemon.as_deref() == Some("/opt/goattyd")
        ));

        let cli = Cli::parse_from(["goatty", "settings", "export", "-", "--via", "docker exec -i box goattyd proxy"]);
        assert!(matches!(cli.cmd, Some(Command::Settings(SettingsCmd::Export { .. }))));
        assert!(matches!(cli.endpoint().unwrap(), Some(Endpoint::Command { label, .. }) if label == "docker"));

        assert!(Cli::try_parse_from(["goatty", "settings", "import", "p.json", "--ssh", "a", "--via", "b"]).is_err());
        assert!(Cli::parse_from(["goatty", "--ssh", "a", "settings", "export", "-", "--via", "b"]).endpoint().is_err());
        assert!(Cli::parse_from(["goatty", "--via", "b", "settings", "export", "-", "--ssh", "a"]).endpoint().is_err());
        assert!(Cli::parse_from(["goatty", "--ssh", "staging", "settings", "import", "p.json", "--ssh", "prod"]).endpoint().is_err());
        assert!(Cli::parse_from(["goatty", "--via", "a", "settings", "import", "p.json", "--via", "b"]).endpoint().is_err());
        assert!(
            Cli::parse_from(["goatty", "--ssh", "prod", "--remote-daemon", "/a", "settings", "export", "-", "--remote-daemon", "/b",])
                .endpoint()
                .is_err()
        );
        assert!(Cli::parse_from(["goatty", "--local", "settings", "import", "p.json", "--ssh", "a"]).endpoint().is_err());
        assert!(Cli::parse_from(["goatty", "settings", "import", "p.json", "--remote-daemon", "/x"]).endpoint().is_err());
        assert!(Cli::try_parse_from(["goatty", "settings", "import", "p.json", "--plain"]).is_err());

        // `goatty net` subcommands and `--tailnet` flag.
        let cli = Cli::parse_from(["goatty", "net", "list", "--all", "--no-discover"]);
        assert!(matches!(cli.cmd, Some(Command::Net(NetCmd::List { all: true, no_discover: true }))));
        let cli = Cli::parse_from(["goatty", "net", "pair", "goatty-pair:abc"]);
        assert!(matches!(cli.cmd, Some(Command::Net(NetCmd::Pair { target: Some(_), ssh: None, .. }))));
        let cli = Cli::parse_from(["goatty", "net", "pair", "--ssh", "vps"]);
        assert!(matches!(cli.cmd, Some(Command::Net(NetCmd::Pair { target: None, ssh: Some(_), .. }))));
        let cli = Cli::parse_from(["goatty", "net", "forget", "vps"]);
        assert!(matches!(cli.cmd, Some(Command::Net(NetCmd::Forget { .. }))));
        assert!(Cli::try_parse_from(["goatty", "--ssh", "a", "--tailnet", "b"]).is_err());
        assert!(Cli::try_parse_from(["goatty", "--local", "--tailnet", "b"]).is_err());

        // `goatty open <URL>` and bare `goatty goatty://…` shorthand.
        let cli = Cli::parse_from(["goatty", "open", "goatty://settings/terminal?setting=links.open_on"]);
        assert!(matches!(cli.cmd, Some(Command::Open { ref url }) if url == "goatty://settings/terminal?setting=links.open_on"));
        let cli = Cli::parse_from(["goatty", "goatty://plugins/eza"]);
        assert!(cli.cmd.is_none());
        assert_eq!(cli.urls, ["goatty://plugins/eza"]);

        // `goatty run` flags and trailing command argv.
        let cli =
            Cli::parse_from(["goatty", "run", "--float", "--keep-open", "--title", "Dev", "--", "npm", "run", "dev", "--port", "3000"]);
        let Some(Command::Run(r)) = cli.cmd else { panic!("expected Run") };
        assert!(r.float && r.keep_open && !r.no_focus);
        assert_eq!(r.title.as_deref(), Some("Dev"));
        assert_eq!(r.command, ["npm", "run", "dev", "--port", "3000"]);
        assert!(Cli::try_parse_from(["goatty", "run", "--tab", "--float"]).is_err());

        // `goatty command` and `goatty keybind`.
        let cli =
            Cli::parse_from(["goatty", "command", "add", "Lazygit", "--run", "lazygit", "--open-in", "split-right", "--key", "ctrl-alt-g"]);
        assert!(matches!(cli.cmd, Some(Command::CustomCmd(CommandCmd::Add { .. }))));
        let cli = Cli::parse_from(["goatty", "keybind", "set", "custom.lazygit", "ctrl-alt-g"]);
        assert!(matches!(cli.cmd, Some(Command::Keybind(KeybindCmd::Set { .. }))));
    }

    #[test]
    fn windows_like_other_terminals_open_them() {
        let exec = |args: &[&str]| Cli::parse_from([&["goatty"], args].concat()).exec;
        // Everything after `-e` is the command's, also what goatty knows.
        assert_eq!(exec(&["-e", "bash", "-c", "ls; read"]), ["bash", "-c", "ls; read"]);
        assert_eq!(exec(&["-e", "goattyd", "list", "--new", "-e", "x"]), ["goattyd", "list", "--new", "-e", "x"]);
        assert_eq!(exec(&["-e", "list"]), ["list"]);
        assert_eq!(exec(&["-e", "ssh", "box", "--", "ls", "--", "-l"]), ["ssh", "box", "--", "ls", "--", "-l"]);
        assert_eq!(exec(&["--local", "--command", "htop"]), ["htop"]);

        // The launchers' forms (`X-TerminalArg…` in the .desktop file).
        let cli =
            Cli::parse_from(["goatty", "--app-id=org.omarchy.btop", "--title=btop", "--working-directory=/tmp", "--hold", "-e", "btop"]);
        assert_eq!((cli.app_id.as_deref(), cli.title.as_deref(), cli.hold), (Some("org.omarchy.btop"), Some("btop"), true));
        assert_eq!(cli.working_directory.as_deref(), Some(std::path::Path::new("/tmp")));
        assert_eq!(cli.exec, ["btop"]);
        assert_eq!(cli.window_option(), Some("-e"));

        // Other terminals' spellings.
        let cli = Cli::parse_from([
            "goatty",
            "--class",
            "a,b",
            "-T",
            "t",
            "-d",
            "/tmp",
            "--maximize",
            "-o",
            "font.size=15",
            "-o",
            "theme.name=nord",
        ]);
        assert_eq!(crate::program::WindowLook::from_cli(&cli).app_id(), "a");
        assert!(cli.maximized && cli.options.len() == 2);
        assert!(Cli::parse_from(["goatty", "--directory", "/tmp"]).working_directory.is_some());
        assert_eq!(crate::program::WindowLook::default().app_id(), crate::program::APP_ID);

        // A folder asks for a shell there, not for the tabs of the last run.
        assert!(matches!(Cli::parse_from(["goatty", "-d", "/tmp"]).attach_mode(false), AttachMode::New));
        assert!(Cli::parse_from(["goatty", "-d", "/no/such/folder"]).start_dir().is_err());
        let there = Cli::parse_from(["goatty", "--ssh", "box", "-d", "~/src"]).start_dir().unwrap();
        assert_eq!(there.as_deref(), Some("~/src"));
        assert_eq!(Cli::parse_from(["goatty", "--ssh", "box"]).start_dir().unwrap(), None);

        assert!(Cli::try_parse_from(["goatty", "-e"]).is_err());
        assert!(Cli::try_parse_from(["goatty", "--hold"]).is_err());
        assert!(Cli::try_parse_from(["goatty", "--ssh", "box", "-e", "ls"]).is_err());
        assert!(Cli::try_parse_from(["goatty", "--attach", "3", "-d", "/tmp"]).is_err());
        assert_eq!(Cli::parse_from(["goatty", "run", "--title", "x", "ls"]).window_option(), None);
    }

    /// goatty has every command of `HostCommand`, down to the flags, in its
    /// help and its completions.
    #[test]
    fn has_the_shared_host_commands() {
        #[derive(Parser)]
        struct Shared {
            #[command(subcommand)]
            _cmd: HostCommand,
        }
        let goatty = Cli::command();
        let help = goatty.clone().render_help().to_string();
        let zsh = completion_script(clap_complete::Shell::Zsh);
        for cmd in Shared::command().get_subcommands() {
            let name = cmd.get_name();
            assert!(goatty.find_subcommand(name).is_some(), "goatty {name}");
            assert!(AFTER_HELP.contains(name), "{name} is missing in AFTER_HELP");
            assert!(help.contains(&format!("\n  {name} ")), "{help}");
            assert!(zsh.contains(&format!("\n'{name}:")), "no completion for {name}");
        }
        assert!(zsh.contains("--script"), "flags of nested commands (`plugin create --script`)");
        assert!(matches!(
            Cli::parse_from(["goatty", "plugin", "list"]).cmd,
            Some(Command::Host(HostCommand::Plugin(goatty_shell::cli::PluginCmd::List)))
        ));
    }

    #[test]
    fn zsh_completions() {
        let s = completion_script(clap_complete::Shell::Zsh);
        assert!(s.starts_with("#compdef goatty"), "{s}");
        assert!(s.contains("--settings") && s.contains("theme"), "{s}");
        // An argument next to the subcommands breaks completing theirs.
        assert!(!s.contains("::urls"), "{s}");
        assert!(!s.contains("shortcut-id"), "hidden commands stay out");
    }
}
