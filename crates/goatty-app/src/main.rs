//! goatty desktop client.
//!
//! The window is always a client of a goattyd (local or remote) unless
//! `--local` is given. See `goatty --help`, and `goatty_config` for the
//! `GOATTY_*` environment variables.

#![cfg_attr(all(windows, not(debug_assertions)), windows_subsystem = "windows")]

mod actions;
mod agent;
mod app;
#[cfg(target_os = "macos")]
mod app_menu;
mod askpass;
mod cli;
mod close_confirm;
mod command_palette;
mod commands;
mod connect;
mod custom_commands;
mod fonts;
mod forward;
mod host_look;
mod hosts;
mod links;
mod output_view;
mod paste_confirm;
mod pickers;
mod plugin_commands;
mod plugin_updates;
mod program;
mod prompt_theme_sync;
mod routes;
mod session;
mod settings;
mod settings_window;
mod shared_sync;
mod shell_path;
mod shell_setup;
mod shell_sync;
mod smoke;
mod snippets;
#[cfg(windows)]
mod start_menu;
mod tab_rename;
mod tailnet;
mod terminal;
mod toast;
mod typing;
mod ui;
mod update;
mod welcome;
mod window_effects;
mod workspace;
mod wsl;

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
        suppress_unused_egl_probe();
        askpass::run(req);
    }
    #[cfg(target_os = "macos")]
    macos_gui_path();
    // Ultra-fast single-instance window handoff for plain `goatty` or
    // `goatty --new` / `-n`: bypasses `AttachConsole`, clap command-tree
    // construction, logger init, `settings.json`, and `windows.json` when a
    // GUI instance (active or in warm standby) is already running in the same
    // environment.
    if try_fast_window_handoff() {
        return Ok(());
    }
    // Under `#![windows_subsystem = "windows"]` (release builds), attach to
    // the parent console when invoked from a shell without redirected stdio so
    // `--help`, `--version`, and CLI subcommands write to it. Detached before
    // opening the GUI window.
    #[cfg(windows)]
    let parent_console = attach_parent_console();
    // Finder on old macOS versions passes `-psn_<n>_<n>` to apps it starts.
    let args: Vec<_> = std::env::args_os().filter(|a| !a.to_string_lossy().starts_with("-psn_")).collect();
    let cli = Cli::parse_from(&args);
    if cli.ui_gallery {
        ui::gallery::run();
    }
    // Subcommands work without a window (and without a display).
    // `goatty open <URL>` and bare `goatty goatty://…` hand off to a running
    // GUI if one is reachable, or fall through to start the GUI normally.
    let mut pending_urls: Vec<String> = Vec::new();
    if let Some(cmd) = cli.cmd.as_ref() {
        if matches!(cmd, cli::Command::Host(_)) {
            return forward::run(&args[1..]);
        }
        if let Some(option) = cli.window_option() {
            anyhow::bail!("{option} only applies when opening a terminal window");
        }
        let remote = !cli.remote.is_empty();
        match cmd {
            cli::Command::Run(_) => {
                if remote {
                    anyhow::bail!("--ssh, --via, --tailnet, and --wsl don't apply to `run` (it targets the running goatty window)");
                }
                let Some(cli::Command::Run(args)) = cli.cmd else { unreachable!() };
                let placement = if args.float {
                    links::PanePlacement::Floating
                } else if let Some(dir) = args.split {
                    match dir {
                        cli::SplitDir::Right => links::PanePlacement::SplitRight,
                        cli::SplitDir::Down => links::PanePlacement::SplitDown,
                        cli::SplitDir::Left => links::PanePlacement::SplitLeft,
                        cli::SplitDir::Up => links::PanePlacement::SplitUp,
                    }
                } else {
                    links::PanePlacement::Tab
                };
                let cwd = match args.cwd {
                    Some(dir) => {
                        let abs = if dir.is_absolute() { dir } else { std::env::current_dir().map(|c| c.join(&dir)).unwrap_or(dir) };
                        Some(abs.to_string_lossy().into_owned())
                    }
                    None => std::env::current_dir().ok().map(|p| p.to_string_lossy().into_owned()),
                };
                let req = links::PaneLaunch {
                    placement,
                    argv: args.command,
                    cwd,
                    title: args.title,
                    keep_open: args.keep_open,
                    no_focus: args.no_focus,
                    source_session: goatty_config::current_session_id(),
                };
                let sid = links::send_run_pane(req)?;
                if let Some(id) = sid {
                    println!("{id}");
                }
                return Ok(());
            }
            cli::Command::Open { url } => {
                if remote {
                    anyhow::bail!("--ssh, --via, and --tailnet don't apply to `open`");
                }
                if !cli.urls.is_empty() {
                    anyhow::bail!("pass one URL to `goatty open <URL>`");
                }
                pending_urls.push(url.clone());
            }
            cli::Command::CustomCmd(_) => {
                if remote {
                    anyhow::bail!("--ssh, --via, --tailnet, and --wsl don't apply to `command`");
                }
                let Some(cli::Command::CustomCmd(c)) = cli.cmd else { unreachable!() };
                return commands::custom_command(c);
            }
            cli::Command::Keybind(_) => {
                if remote {
                    anyhow::bail!("--ssh, --via, --tailnet, and --wsl don't apply to `keybind`");
                }
                let Some(cli::Command::Keybind(c)) = cli.cmd else { unreachable!() };
                return commands::keybind(c);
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
            cli::Command::Update { check, yes } => {
                if remote {
                    anyhow::bail!("--ssh and --via don't apply to `update` (goatty updates the goattyd on a host when it connects)");
                }
                return update::cli(*check, *yes);
            }
            cli::Command::Host(_) => unreachable!("forwarded above"),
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
            cli::Command::ShortcutId { lnks } => {
                #[cfg(windows)]
                return start_menu::set_ids(lnks);
                #[cfg(not(windows))]
                {
                    let _ = lnks;
                    anyhow::bail!("shortcut-id is for goatty's Windows installer");
                }
            }
        }
    } else if let Some(word) = cli.urls.first().filter(|u| !u.contains(':')) {
        // clap takes a word it has no command for as a link.
        anyhow::bail!(
            "goatty has no command `{word}` (see `goatty --help`, and `goattyd --help` for running the daemon); to run a program in a new window: `goatty -e {word}`"
        );
    } else if !cli.urls.is_empty() {
        if cli.plain || !cli.remote.is_empty() {
            anyhow::bail!("--ssh, --via, --tailnet, and --plain don't apply when opening a goatty:// link");
        }
        if !cli.smoke_test
            && let Some(option) = cli.window_option()
        {
            anyhow::bail!("{option} doesn't apply when opening a goatty:// link");
        }
        pending_urls = cli.urls.clone();
    }

    let mut initial_links: Vec<links::Link> = Vec::new();
    if cli.smoke_test && !pending_urls.is_empty() {
        anyhow::bail!("--smoke-test doesn't open goatty:// links");
    }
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
    // Fast-path single-instance window handoff BEFORE logger init, reading
    // `settings.json`, or locking `windows.json`: if another `goatty` GUI
    // process (active or in warm standby) is already running in the same
    // environment and no `GOATTY_*` env overrides or custom `--via` apply,
    // ask it to open the window directly (reusing its warm GPU/fonts/pool).
    let env_overrides = goatty_config::ClientSettings::env_overrides(|k| std::env::var(k).ok());
    let endpoint = cli.endpoint()?;
    let options = goatty_config::RunOptions::parse(&cli.options).map_err(|e| anyhow::anyhow!("--option: {e}"))?;
    let start_dir = cli.start_dir()?;
    let look = program::WindowLook::from_cli(&cli);
    // A process with settings of its own opens its windows itself.
    let hand_off = env_overrides.is_empty() && options.is_empty() && !cli.smoke_test;
    let program = program::Program::from_cli(&cli, start_dir.clone());
    if let Some(program) = program.clone().filter(|_| hand_off)
        && let Some(running) = links::send_program(links::ProgramLaunch { program, look: look.clone() })?
    {
        #[cfg(windows)]
        if parent_console {
            detach_parent_console();
        }
        std::process::exit(running.wait());
    }
    if hand_off
        && program.is_none()
        && initial_links.is_empty()
        && let Some(ep) = endpoint.as_ref()
        && let Some(req) = links::WindowLaunch::from_cli_fast(&cli, ep, start_dir.clone())
        && links::send_open_window(req) == links::SendOutcome::Delivered
    {
        return Ok(());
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
    // Before anything can fail on the way to the window.
    if cli.smoke_test {
        smoke::enable();
    }
    let settings_path = goatty_config::client_file();
    let loaded_settings: goatty_config::Loaded<goatty_config::ClientSettings> =
        settings_path.as_deref().map(goatty_config::store::load).unwrap_or_default();
    let mut client = loaded_settings.value.clone();
    client.apply_env(|k| std::env::var(k).ok());
    options.apply(&mut client);
    let on_launch = client.workspace.on_launch;
    let is_transparent = client.terminal.is_transparent();
    // Before the GPU threads start: a program that doesn't exist ends goatty here.
    let program = program.map(program::start_own).transpose()?;
    // Start Vulkan pre-initialization before reading/locking `windows.json`
    // so driver init overlaps reopen state I/O too.
    prepare_gui_process(is_transparent);

    let run_for = app::RunFor { look, options };
    if let Some(window) = program {
        app::run(Initial::Program(window), run_for, Vec::new(), initial_links, Some((settings_path, loaded_settings)));
        smoke::finish();
        program::exit(program::own_exit_status());
    }
    let mode = cli.attach_mode(on_launch == OnLaunch::New);
    // Plain `goatty`: every window of the last run, with its tabs on every
    // host (#252). `--ssh`, `--new` and `--attach` ask for something else.
    // The smoke test opens one new window of its own: it reopens no windows of
    // the last run and hands nothing to a running goatty.
    let mut reopen = if cli.smoke_test {
        Vec::new()
    } else if on_launch == OnLaunch::Reattach && mode == AttachMode::Join(None) && matches!(endpoint, Some(Endpoint::Local)) {
        workspace::reopen::take_for_launch()
    } else {
        if on_launch != OnLaunch::Reattach {
            workspace::reopen::forget_dead();
        }
        Vec::new()
    };
    if !reopen.is_empty() {
        let first = Initial::Reopen(reopen.remove(0), Vec::new());
        app::run(
            first,
            run_for,
            reopen.into_iter().map(|r| Initial::Reopen(r, Vec::new())).collect(),
            initial_links,
            Some((settings_path, loaded_settings)),
        );
        smoke::finish();
        return Ok(());
    }
    let initial = match endpoint {
        None => {
            // No daemon: this process owns the shell and the host settings.
            // Initial size is a guess; the terminal resizes on first layout.
            let daemon_name = if cfg!(windows) { "goattyd.exe" } else { "goattyd" };
            let daemon = goatty_client::sibling(daemon_name);
            let host = Arc::new(HostService::from_env(daemon));
            log::info!("backend: local pty");
            let session = Session::local(TermSize::new(100, 30), &host, start_dir)?;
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
            Initial::Connect(ConnectPlan {
                endpoint,
                mode,
                initial_links: Vec::new(),
                plain,
                conn: None,
                join: None,
                active_tab: None,
                run: None,
                cwd: start_dir,
            })
        }
    };
    app::run(initial, run_for, Vec::new(), initial_links, Some((settings_path, loaded_settings)));
    smoke::finish();
    Ok(())
}

/// macOS: an app started from Finder or the Dock gets launchd's PATH
/// (`/usr/bin:/bin:/usr/sbin:/sbin`), and so would the goattyd it starts and
/// the programs either runs directly (editors for links, `ssh`, plugin
/// tools). Started from a terminal (`TERM` set), PATH stays.
#[cfg(target_os = "macos")]
fn macos_gui_path() {
    if std::env::var_os("TERM").is_some() {
        return;
    }
    let current = std::env::var("PATH").unwrap_or_default();
    let path = goatty_term::pty::login_path(&current);
    if path != current {
        // SAFETY: called first thing in `main`, before goatty starts any
        // thread, so nothing reads the environment concurrently.
        unsafe { std::env::set_var("PATH", path) };
    }
}

/// Zero-clap fast handoff for the common `goatty` and `goatty --new` / `-n`
/// invocations when a matching GUI process is already running (or in standby).
fn try_fast_window_handoff() -> bool {
    let mut args = std::env::args_os().skip(1).filter(|a| !a.to_string_lossy().starts_with("-psn_"));
    let mode = match (args.next(), args.next()) {
        (None, None) => links::LaunchMode::Default,
        (Some(arg), None) if arg == "--new" || arg == "-n" => links::LaunchMode::New,
        _ => return false,
    };
    if !goatty_config::ClientSettings::env_overrides(|k| std::env::var(k).ok()).is_empty() {
        return false;
    }
    let req = links::WindowLaunch {
        mode,
        endpoint: links::LaunchEndpoint::Local,
        settings: None,
        cwd: session::launch_dir(),
        look: Default::default(),
    };
    links::send_open_window(req) == links::SendOutcome::Delivered
}

/// Single-threaded pre-GUI setup (called only when this process will actually
/// open a window, after single-instance handoff was checked).
fn prepare_gui_process(transparent: bool) {
    suppress_unused_egl_probe();
    #[cfg(target_os = "linux")]
    gpui_wgpu::WgpuContext::start_prewarm(transparent);
    #[cfg(windows)]
    {
        let _ = transparent;
        gpui_windows::start_prewarm();
    }
    #[cfg(not(any(target_os = "linux", windows)))]
    let _ = transparent;
    // goatty's completions in the managed shell, kept current off the UI thread
    // after a short delay so clap completion generation never competes with
    // Frame 1 or cold shell startup.
    let _ = std::thread::Builder::new().name("completions".into()).spawn(|| {
        std::thread::sleep(std::time::Duration::from_millis(500));
        let shell = if cfg!(windows) { clap_complete::Shell::PowerShell } else { clap_complete::Shell::Zsh };
        goatty_shell::completions::write_own_if_stale(goatty_shell::Dirs::from_env().as_ref(), "goatty", || cli::completion_script(shell));
    });
}

/// On Linux, `gpui_wgpu` requests `Backends::VULKAN | Backends::GL`, causing
/// `wgpu-hal` to load `libEGL`, create a GL context, and query hundreds of GL
/// extensions (~55–70 ms) only to discard the GL adapter when Vulkan succeeds.
/// When a hardware Vulkan ICD is installed and the user has not explicitly
/// configured EGL/software GL, point GLVND at a non-existent sentinel so the
/// EGL probe fails in ~0.1 ms. All child processes spawned by goatty strip
/// this sentinel via `goatty_proto::process::clean_child_env`.
///
/// Must be called on the main thread before any other threads are spawned.
fn suppress_unused_egl_probe() {
    #[cfg(target_os = "linux")]
    {
        use goatty_proto::process::{SUPPRESSED_EGL_ENV, SUPPRESSED_EGL_SENTINEL};
        if std::env::var_os(SUPPRESSED_EGL_ENV).is_some()
            || std::env::var_os("__EGL_VENDOR_LIBRARY_DIRS").is_some()
            || std::env::var_os("LIBGL_ALWAYS_SOFTWARE").is_some()
        {
            return;
        }
        if !has_hardware_vulkan_icd() {
            return;
        }
        // SAFETY: called in `main()` before any worker threads are spawned.
        unsafe {
            std::env::set_var(SUPPRESSED_EGL_ENV, SUPPRESSED_EGL_SENTINEL);
        }
    }
}

#[cfg(target_os = "linux")]
fn has_hardware_vulkan_icd() -> bool {
    let is_hw_icd = |path: &std::path::Path| -> bool {
        if !path.is_file() {
            return false;
        }
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            return false;
        };
        if !name.ends_with(".json") {
            return false;
        }
        let lower = name.to_ascii_lowercase();
        !(lower.contains("lvp") || lower.contains("swiftshader") || lower.contains("virtio"))
    };
    for var in ["VK_DRIVER_FILES", "VK_ICD_FILENAMES"] {
        if let Some(val) = std::env::var_os(var).filter(|v| !v.is_empty()) {
            return std::env::split_paths(&val).any(|p| is_hw_icd(&p));
        }
    }
    for dir in ["/etc/vulkan/icd.d", "/usr/share/vulkan/icd.d", "/usr/local/share/vulkan/icd.d", "/run/opengl-driver/share/vulkan/icd.d"] {
        if let Ok(entries) = std::fs::read_dir(dir)
            && entries.flatten().any(|e| is_hw_icd(&e.path()))
        {
            return true;
        }
    }
    false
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
