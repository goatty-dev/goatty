//! goatty desktop client.
//!
//! The window is always a client of a goattyd (local or remote) unless
//! `--local` is given. See `goatty --help`, and `goatty_config` for the
//! `GOATTY_*` environment variables.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod agent;
mod app;
mod askpass;
mod cli;
mod close_confirm;
mod command_palette;
mod commands;
mod connect;
mod custom_commands;
mod fonts;
mod hosts;
mod links;
mod output_view;
mod paste_confirm;
mod pickers;
mod plugin_commands;
mod plugin_updates;
mod session;
mod settings;
mod settings_window;
mod shared_sync;
mod shell_path;
mod shell_setup;
mod shell_sync;
mod snippets;
mod tailnet;
mod terminal;
mod toast;
mod typing;
mod ui;
mod welcome;
mod window_effects;
mod workspace;

use anyhow::Result;
use clap::Parser;
use std::sync::Arc;

use goatty_client::Endpoint;
use goatty_config::OnLaunch;
use goatty_shell::HostService;
use goatty_term::TermSize;

use crate::app::Initial;
use crate::cli::Cli;
use crate::connect::ConnectPlan;
use crate::session::{AttachMode, Session, Spawner};
use crate::workspace::saved::Startup;

pub const CLIENT: &str = concat!("goatty ", env!("CARGO_PKG_VERSION"));

fn main() -> Result<()> {
    // Started by ssh to ask a question (we set SSH_ASKPASS to ourselves).
    // ssh redirects stdio over pipes, which works directly under the Windows
    // GUI subsystem without attaching to a console.
    if let Some(req) = goatty_client::askpass::request_from_env() {
        askpass::run(req);
    }
    // Under `#![windows_subsystem = "windows"]` (release builds), attach to
    // the parent console when invoked from a shell without redirected stdio so
    // `--help`, `--version`, and CLI subcommands write to it. Detached before
    // opening the GUI window.
    #[cfg(windows)]
    let parent_console = attach_parent_console();
    let cli = Cli::parse();
    // Subcommands work without a window (and without a display).
    // `goatty open <URL>` and bare `goatty goatty://…` hand off to a running
    // GUI if one is reachable, or fall through to start the GUI normally.
    let mut pending_urls: Vec<String> = Vec::new();
    if let Some(cmd) = cli.cmd.as_ref() {
        if cli.plain {
            anyhow::bail!("--plain only applies when opening a terminal window");
        }
        let remote = !cli.remote.is_empty();
        match cmd {
            cli::Command::Open { url } => {
                if remote {
                    anyhow::bail!("--ssh, --via, and --tailnet don't apply to `open`");
                }
                if !cli.urls.is_empty() {
                    anyhow::bail!("pass one URL to `goatty open <URL>`");
                }
                pending_urls.push(url.clone());
            }
            cli::Command::Settings(c) => {
                if remote && !matches!(c, cli::SettingsCmd::Export { .. } | cli::SettingsCmd::Import { .. }) {
                    anyhow::bail!(
                        "--ssh and --via only apply to `settings export` and `settings import` (run `goattyd settings` on the host for its host.json)"
                    );
                }
                let endpoint = cli.endpoint()?;
                let Some(cli::Command::Settings(c)) = cli.cmd else { unreachable!() };
                return commands::settings(c, endpoint);
            }
            cli::Command::Theme(_) => {
                if remote {
                    anyhow::bail!("--ssh and --via don't apply to `theme`");
                }
                let Some(cli::Command::Theme(c)) = cli.cmd else { unreachable!() };
                return commands::theme(c);
            }
            cli::Command::Net(c) => {
                let is_pair = matches!(c, cli::NetCmd::Pair { .. });
                if remote && (!is_pair || cli.remote.via.is_some() || cli.remote.tailnet.is_some()) {
                    anyhow::bail!("--ssh, --via, and --tailnet don't apply here (use `goatty net pair --ssh HOST`)");
                }
                let top_ssh = cli.remote.ssh;
                let top_daemon = cli.remote.remote_daemon;
                let Some(cli::Command::Net(c)) = cli.cmd else { unreachable!() };
                return commands::net(c, top_ssh, top_daemon);
            }
            cli::Command::Sync { .. } => {
                if remote {
                    anyhow::bail!("give the hosts to `goatty sync` as arguments: `goatty sync HOST…`");
                }
                let Some(cli::Command::Sync { hosts, join, keep, separate, trust }) = cli.cmd else { unreachable!() };
                return commands::sync(hosts, join, keep, separate, trust);
            }
            cli::Command::Icat(_) => {
                if remote {
                    anyhow::bail!("--ssh and --via don't apply to `icat` (run it in the remote shell: `icat FILE`)");
                }
                let Some(cli::Command::Icat(args)) = cli.cmd else { unreachable!() };
                return args.run();
            }
            cli::Command::Completions { shell } => {
                if remote {
                    anyhow::bail!("--ssh and --via don't apply to `completions`");
                }
                print!("{}", cli::completion_script(*shell));
                return Ok(());
            }
            cli::Command::ApplySystemPath { plan, result, sha256 } => {
                return goatty_shell::path_edit::run_elevated_plan(plan, result, sha256);
            }
        }
    } else if !cli.urls.is_empty() {
        if cli.plain || !cli.remote.is_empty() {
            anyhow::bail!("--ssh, --via, --tailnet, and --plain don't apply when opening a goatty:// link");
        }
        pending_urls = cli.urls.clone();
    }

    let mut initial_links: Vec<links::Link> = Vec::new();
    if !pending_urls.is_empty() {
        // Validate every URL strictly before attempting handoff or launch.
        let parsed: Vec<(String, links::Link)> = pending_urls
            .into_iter()
            .map(|raw| links::parse(&raw).map(|link| (raw, link)).map_err(anyhow::Error::from))
            .collect::<Result<_>>()?;
        // Try handing off to a running GUI process first.
        let mut all_delivered = true;
        let mut undelivered = Vec::new();
        for (raw, link) in parsed {
            match links::send_to_running(&raw)? {
                links::SendOutcome::Delivered => {}
                links::SendOutcome::NoRunningApp => {
                    all_delivered = false;
                    undelivered.push(link);
                }
            }
        }
        if all_delivered {
            return Ok(());
        }
        initial_links.extend(undelivered);
    }
    if let Some(page) = &cli.settings {
        initial_links
            .push(links::Link::Settings { page: settings_window::Page::from_name(page).map(links::PageTarget::Known), setting: None });
    }

    #[cfg(windows)]
    if parent_console {
        detach_parent_console();
    }
    // goatty's own crates at info; dependencies (wgpu, zbus, ...) only warn, and
    // rio_vt only logs errors so unhandled OSC sequences (e.g. systemd OSC 3008) stay quiet (#20).
    env_logger::Builder::from_env(
        env_logger::Env::default().default_filter_or("warn,goatty=info,goatty_client=info,goatty_term=info,rio_vt=error"),
    )
    .init();
    // goatty's completions in the managed shell, kept current off the UI thread.
    let _ = std::thread::Builder::new().name("completions".into()).spawn(|| {
        let shell = if cfg!(windows) { clap_complete::Shell::PowerShell } else { clap_complete::Shell::Zsh };
        let script = cli::completion_script(shell);
        goatty_shell::completions::write_own(goatty_shell::Dirs::from_env().as_ref(), "goatty", &script);
    });
    let client = goatty_config::load_client().value;
    let on_launch = client.workspace.on_launch;

    let mode = cli.attach_mode(on_launch == OnLaunch::New);
    let endpoint = cli.endpoint()?;
    // Plain `goatty`: every window of the last run, with its tabs on every
    // host (#252). `--ssh`, `--new` and `--attach` ask for something else.
    let mut reopen = if on_launch == OnLaunch::Reattach && mode == AttachMode::Join(None) && matches!(endpoint, Some(Endpoint::Local)) {
        workspace::reopen::take_for_launch()
    } else {
        if on_launch != OnLaunch::Reattach {
            workspace::reopen::forget_dead();
        }
        Vec::new()
    };
    if !reopen.is_empty() {
        let first = Initial::Reopen(reopen.remove(0), Vec::new());
        app::run(first, reopen.into_iter().map(|r| Initial::Reopen(r, Vec::new())).collect(), initial_links);
        return Ok(());
    }
    let initial = match endpoint {
        None => {
            // No daemon: this process owns the shell and the host settings.
            // Initial size is a guess; the terminal resizes on first layout.
            let daemon_name = if cfg!(windows) { "goattyd.exe" } else { "goattyd" };
            let daemon = std::env::current_exe().ok().map(|e| e.with_file_name(daemon_name)).filter(|d| d.exists());
            let host = Arc::new(HostService::from_env(daemon));
            log::info!("backend: local pty");
            let session = Session::local(TermSize::new(100, 30), &host, None)?;
            Initial::Ready { startup: Startup::Session(session), spawner: Spawner::Local(host) }
        }
        // Connecting (and creating or attaching the session) happens in the
        // window, which opens right away (#37). `--plain`, or the host set to
        // plain SSH (Settings → Hosts), runs `ssh host` in a local session.
        Some(mut endpoint) => {
            let plain = match &mut endpoint {
                Endpoint::Ssh(target) => {
                    // ssh's prompts come up in goatty's dialogs.
                    target.askpass = std::env::current_exe().ok();
                    cli.plain || client.ssh.plain(&target.host)
                }
                _ => false,
            };
            log::info!("backend: goattyd via {}", endpoint.label());
            Initial::Connect(ConnectPlan { endpoint, mode, initial_links: Vec::new(), plain, conn: None, join: None, active_tab: None })
        }
    };
    app::run(initial, Vec::new(), initial_links);
    Ok(())
}

#[cfg(windows)]
fn attach_parent_console() -> bool {
    use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
    use windows_sys::Win32::Storage::FileSystem::{FILE_TYPE_UNKNOWN, GetFileType};
    use windows_sys::Win32::System::Console::{ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_ERROR_HANDLE, STD_OUTPUT_HANDLE};

    let has_std = |kind| {
        // SAFETY: `GetStdHandle` has no preconditions; the returned handle is
        // checked for null/invalid before querying its file type.
        let handle = unsafe { GetStdHandle(kind) };
        if handle.is_null() || handle == INVALID_HANDLE_VALUE {
            return false;
        }
        // SAFETY: `handle` is a non-null, valid standard handle.
        unsafe { GetFileType(handle) != FILE_TYPE_UNKNOWN }
    };
    if has_std(STD_OUTPUT_HANDLE) || has_std(STD_ERROR_HANDLE) {
        return false;
    }
    // SAFETY: `AttachConsole(ATTACH_PARENT_PROCESS)` safely fails with
    // `ERROR_INVALID_HANDLE` when started without a parent console (Start Menu
    // / Explorer) and never creates a new console window.
    unsafe { AttachConsole(ATTACH_PARENT_PROCESS) != 0 }
}

#[cfg(windows)]
fn detach_parent_console() {
    use windows_sys::Win32::System::Console::FreeConsole;
    // SAFETY: only called after `AttachConsole` succeeded in this process.
    unsafe {
        FreeConsole();
    }
}
