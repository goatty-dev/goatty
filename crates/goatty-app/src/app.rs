//! GPUI bootstrap: settings, key bindings, the main window.

use std::path::PathBuf;

use goatty_config::{ClientSettings, Loaded};
use gpui::{App, AppContext, Bounds, Global, Pixels, WindowOptions, px, size};

use crate::actions::{OpenSettings, ReloadShells};
use crate::command_palette;
use crate::connect::ConnectPlan;
use crate::links::{self, AppListener, Link, LinkInbox};
use crate::program::{ProgramWindow, WindowLook};
use crate::session::Spawner;
use crate::settings::AppSettings;
use crate::settings_window;
use crate::toast::{self, Toast};
use crate::workspace::saved::{SavedWindow, Startup};
use crate::workspace::{PrestartedWindow, Workspace};

/// Keeps the per-process GUI link socket alive until quit.
struct LinkServer(Option<AppListener>);
impl Global for LinkServer {}

/// Warm zero-window standby state on Linux/Windows: when the last terminal
/// window closes while the local `goattyd` is running, keep the initialized
/// GPU/font/Wayland process alive and hold the local daemon connection warm so
/// reopening `goatty` takes milliseconds instead of a full cold Vulkan init.
/// Exits automatically as soon as `goattyd` disconnects or stops, or when an
/// updated `goatty` binary launches.
struct Standby {
    enabled: bool,
    conn: Option<std::sync::Arc<goatty_client::Connection>>,
    watch_gen: u64,
}
impl Global for Standby {}

/// What a terminal window starts with.
// One per window, moved a few times while it opens: not worth a box.
#[allow(clippy::large_enum_variant)]
pub enum Initial {
    /// A session to show right away (`--local`).
    Ready { startup: Startup, spawner: Spawner },
    /// A goattyd to connect to first: the window opens at once, its tab
    /// shows the connect screen meanwhile (`crate::connect`, #37).
    Connect(ConnectPlan),
    /// A window from the last run, with its tabs on every host (#252).
    /// The second field: initial links (`--settings[=PAGE]`, `goatty open`),
    /// applied once the active tab's host is there.
    Reopen(crate::workspace::reopen::WindowRecord, Vec<Link>),
    /// The program of `goatty -e` (#697).
    Program(ProgramWindow),
    /// A tab dragged out of another window (#463), and where the window goes.
    Moved(Box<crate::workspace::MovedTab>, Bounds<Pixels>),
}

/// What this process is for, from its command line.
#[derive(Default)]
pub struct RunFor {
    /// How the first window looks.
    pub look: WindowLook,
    /// `goatty -o`.
    pub options: goatty_config::RunOptions,
}

/// `more`: further windows to open (the other windows of the last run).
pub fn run(
    initial: Initial,
    run_for: RunFor,
    more: Vec<Initial>,
    initial_links: Vec<Link>,
    preloaded_settings: Option<(Option<PathBuf>, Loaded<ClientSettings>)>,
) {
    let is_local_pty = matches!(initial, Initial::Ready { .. });
    let one_program = matches!(initial, Initial::Program(_));
    let RunFor { look, options } = run_for;
    // This process ends with its own windows: no other goatty opens one here,
    // which would keep whoever ran `goatty -e` waiting for it, or give it the
    // settings of `-o`.
    let own = one_program || !options.is_empty();
    // Start connecting to goattyd and joining/attaching workspaces BEFORE
    // GPUI initializes Wayland, fontdb, and Vulkan/wgpu, so daemon work runs
    // in parallel with GPU setup and Frame 1 renders the live terminal.
    let prestarted_first = PrestartedWindow::start(&initial);
    let prestarted_more: Vec<Option<PrestartedWindow>> = more.iter().map(PrestartedWindow::start).collect();

    let inbox = LinkInbox::new();
    let app = gpui_platform::application().with_assets(crate::ui::icons::Assets).with_quit_mode(gpui::QuitMode::Explicit);
    // macOS (and any platform delivering URLs to a running app): feed the same
    // inbox as the per-process app socket.
    let url_inbox = inbox.clone();
    app.on_open_urls(move |urls| {
        for raw in urls {
            match links::parse(&raw) {
                Ok(link) => url_inbox.push(link),
                Err(e) => log::warn!("ignoring invalid URL from OS ({raw:?}): {e}"),
            }
        }
    });
    // macOS: a click on the Dock icon with no window open opens one.
    #[cfg(target_os = "macos")]
    app.on_reopen(crate::app_menu::reopen);
    app.run(move |cx: &mut App| {
        // Before anything can save settings.json without the old sync choices (#313).
        crate::shared_sync::migrate_once();
        AppSettings::init(cx, preloaded_settings, options);
        // Prewarm cosmic-text's font matching cache on a background thread so
        // it overlaps with open_window()'s Vulkan device & pipeline init
        // instead of stalling the first frame (~20 ms).
        {
            let ts = cx.text_system().clone();
            let app_settings = cx.global::<AppSettings>();
            let ui_font = gpui::font(app_settings.ui_font.clone());
            let mut ui_medium = ui_font.clone();
            ui_medium.weight = gpui::FontWeight::MEDIUM;
            let mut ui_semibold = ui_font.clone();
            ui_semibold.weight = gpui::FontWeight::SEMIBOLD;
            let term_base =
                crate::fonts::terminal(app_settings.client.font.family.as_deref().unwrap_or(goatty_config::FontSettings::BUNDLED));
            let mut term_bold = term_base.clone();
            term_bold.weight = gpui::FontWeight::BOLD;
            let mut term_italic = term_base.clone();
            term_italic.style = gpui::FontStyle::Italic;
            let mut term_bold_italic = term_bold.clone();
            term_bold_italic.style = gpui::FontStyle::Italic;
            let _ = std::thread::Builder::new().name("font-prewarm".into()).spawn(move || {
                ts.prewarm_fonts(&[ui_font, ui_medium, ui_semibold, term_base, term_bold, term_italic, term_bold_italic]);
            });
        }
        crate::window_effects::init(cx);
        crate::agent::notify::init(cx);
        crate::workspace::reopen::init(cx);
        crate::workspace::store::init(cx);
        crate::routes::init(cx);
        crate::host_look::init(cx);
        links::init_active_writer(cx);
        let has_listener = match AppListener::bind(inbox.clone(), !own) {
            Ok(listener) => {
                cx.set_global(LinkServer(Some(listener)));
                true
            }
            Err(e) => {
                log::warn!("couldn't open app link socket: {e:#}");
                false
            }
        };
        let standby_enabled = !cfg!(target_os = "macos") && !crate::smoke::enabled() && !is_local_pty && !own && has_listener;
        crate::hosts::pool::set_keep_local(standby_enabled);
        cx.set_global(Standby { enabled: standby_enabled, conn: None, watch_gen: 0 });
        cx.on_app_quit(|cx| {
            crate::hosts::pool::set_keep_local(false);
            if cx.has_global::<Standby>() {
                let s = cx.global_mut::<Standby>();
                s.enabled = false;
                s.conn = None;
                s.watch_gen = s.watch_gen.wrapping_add(1);
            }
            if cx.has_global::<LinkServer>() {
                drop(cx.global_mut::<LinkServer>().0.take());
            }
            async {}
        })
        .detach();
        let (wake, wake_rx) = inbox.subscribe();
        let drain_inbox = inbox.clone();
        cx.spawn(async move |cx| {
            while wake_rx.recv_async().await.is_ok() {
                wake.clear();
                let standby_exit = drain_inbox.take_standby_exit();
                let incoming_links = drain_inbox.drain();
                let incoming_windows = drain_inbox.drain_windows();
                let incoming_programs = drain_inbox.drain_programs();
                let incoming_panes = drain_inbox.drain_panes();
                let incoming_asks = drain_inbox.drain_asks();
                if !standby_exit
                    && incoming_links.is_empty()
                    && incoming_windows.is_empty()
                    && incoming_programs.is_empty()
                    && incoming_panes.is_empty()
                    && incoming_asks.is_empty()
                {
                    continue;
                }
                let recorded = if incoming_windows.is_empty() {
                    None
                } else {
                    cx.background_executor().spawn(async { crate::workspace::reopen::recorded_keys() }).await
                };
                cx.update(|cx| {
                    for ask in incoming_asks {
                        crate::askpass::show(cx, ask);
                    }
                    if standby_exit
                        && cx.windows().is_empty()
                        && incoming_windows.is_empty()
                        && incoming_programs.is_empty()
                        && incoming_links.is_empty()
                        && incoming_panes.is_empty()
                    {
                        cx.quit();
                        return;
                    }
                    for (program, look) in incoming_programs {
                        open_terminal_window_with(cx, Initial::Program(program), None, Vec::new(), look, false, true);
                        cx.activate(true);
                    }
                    for mut req in incoming_windows {
                        let look = std::mem::take(&mut req.look);
                        let on_launch = cx.global::<AppSettings>().client.workspace.on_launch;
                        if crate::workspace::reopen::none_open(cx)
                            && req.mode == links::LaunchMode::Default
                            && matches!(req.endpoint, links::LaunchEndpoint::Local)
                            && on_launch == goatty_config::OnLaunch::Reattach
                        {
                            let mut records = crate::workspace::reopen::take_standby_records(cx, recorded.as_deref());
                            if !records.is_empty() {
                                let mut first_links = Vec::new();
                                if let Some(page) = req.settings {
                                    first_links.push(Link::Settings {
                                        page: settings_window::Page::from_name(&page).map(links::PageTarget::Known),
                                        setting: None,
                                    });
                                }
                                let first = Initial::Reopen(records.remove(0), Vec::new());
                                let pre_first = PrestartedWindow::start(&first);
                                let more: Vec<Initial> = records.into_iter().map(|r| Initial::Reopen(r, Vec::new())).collect();
                                let pre_more: Vec<Option<PrestartedWindow>> = more.iter().map(PrestartedWindow::start).collect();
                                open_terminal_window_with(cx, first, pre_first, first_links, look, false, true);
                                for (initial, pre) in more.into_iter().zip(pre_more) {
                                    open_terminal_window_with(cx, initial, pre, Vec::new(), WindowLook::default(), false, true);
                                }
                                cx.activate(true);
                                continue;
                            }
                        }
                        let (plan, win_links) = req.into_plan_with(&cx.global::<AppSettings>().client);
                        let initial = Initial::Connect(plan);
                        let pre = PrestartedWindow::start(&initial);
                        open_terminal_window_with(cx, initial, pre, win_links, look, false, true);
                        cx.activate(true);
                    }
                    for pending in incoming_panes {
                        let source_sid = pending.req.source_session;
                        let no_focus = pending.req.no_focus;
                        let mut target = None;
                        if let Some(sid) = source_sid {
                            for handle in cx.windows() {
                                let has = handle
                                    .update(cx, |root, _, cx| {
                                        root.downcast::<Workspace>().is_ok_and(|ws| ws.read(cx).has_daemon_session(sid, cx))
                                    })
                                    .unwrap_or(false);
                                if has {
                                    target = Some(handle);
                                    break;
                                }
                            }
                        }
                        if target.is_none() {
                            target = cx
                                .active_window()
                                .filter(|h| h.update(cx, |root, _, _| root.downcast::<Workspace>().is_ok()).unwrap_or(false));
                        }
                        if target.is_none() {
                            target = cx
                                .windows()
                                .into_iter()
                                .find(|h| h.update(cx, |root, _, _| root.downcast::<Workspace>().is_ok()).unwrap_or(false));
                        }
                        if let Some(handle) = target {
                            let mut pending = Some(pending);
                            let dispatched = handle.update(cx, |root, window, cx| {
                                let Ok(ws) = root.downcast::<Workspace>() else { return false };
                                if !no_focus {
                                    window.activate_window();
                                }
                                if let Some(p) = pending.take() {
                                    ws.update(cx, |ws, cx| ws.run_from_cli(p.req, p.reply, window, cx));
                                }
                                true
                            });
                            if !matches!(dispatched, Ok(true))
                                && let Some(p) = pending
                            {
                                let _ = p.reply.send(Err("no open goatty terminal window found".into()));
                            }
                        } else {
                            let _ = pending.reply.send(Err("no open goatty terminal window found".into()));
                        }
                    }
                    for link in incoming_links {
                        links::apply(cx, link);
                    }
                });
            }
        })
        .detach();
        cx.on_action(|_: &OpenSettings, cx| settings_window::open(cx));
        cx.on_action(|_: &ReloadShells, cx| reload_shells(cx));
        #[cfg(target_os = "macos")]
        crate::app_menu::init(cx);
        command_palette::register_builtins(cx);
        crate::custom_commands::init(cx);
        crate::plugin_commands::init(cx);
        crate::prompt_theme_sync::init(cx);
        crate::snippets::init(cx);

        let show_welcome = crate::welcome::should_show_first_run(allow_auto_onboarding(&initial, &more, &initial_links));
        open_terminal_window_with(cx, initial, prestarted_first, initial_links, look, show_welcome, false);
        for (initial, pre) in more.into_iter().zip(prestarted_more) {
            open_terminal_window_with(cx, initial, pre, Vec::new(), WindowLook::default(), false, false);
        }
        // Start background maintenance after `open_window()` has committed the
        // initial surface so it overlaps compositor/DWM present instead of
        // delaying Frame 1.
        // Not for a window that's only there for one program.
        if !one_program {
            crate::plugin_updates::init(cx);
            crate::update::init(cx);
        }
        // Which hosts are the same computer.
        crate::hosts::read_ssh_config(cx);
        // The WSL distributions, for the new-tab menu and the palette. Delay
        // slightly on Windows so `wsl.exe --list` doesn't contend with Frame 1
        // or initial PowerShell startup.
        if cfg!(windows) {
            cx.spawn(async move |cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(250)).await;
                cx.update(crate::wsl::refresh);
            })
            .detach();
        } else {
            crate::wsl::refresh(cx);
        }
        cx.background_executor().spawn(async { crate::terminal::cleanup_stale_remote_cache() }).detach();
        // Quit with the last window unless warm standby keeps this process
        // ready while the local `goattyd` is running. macOS apps always keep
        // running without windows (the Dock icon or menu bar opens one again).
        cx.on_window_closed(move |cx, id| {
            crate::workspace::reopen::window_closed(cx, id);
            if cx.windows().is_empty() && own {
                if cfg!(target_os = "macos") {
                    // Quitting ends the process there without coming back
                    // to `main`, and with status 0.
                    let status = crate::program::own_exit_status();
                    if status != 0 {
                        if cx.has_global::<LinkServer>() {
                            drop(cx.global_mut::<LinkServer>().0.take());
                        }
                        crate::terminal::cleanup_remote_cache();
                        crate::program::exit(status);
                    }
                }
                cx.quit();
            } else if cx.windows().is_empty() && !cfg!(target_os = "macos") {
                let standby_ok = cx.try_global::<Standby>().is_some_and(|s| s.enabled);
                if standby_ok
                    && let Some(conn) = crate::hosts::pool::live(&goatty_client::Endpoint::Local)
                    && conn.is_connected()
                {
                    let watch_gen = {
                        let s = cx.global_mut::<Standby>();
                        s.watch_gen = s.watch_gen.wrapping_add(1);
                        s.conn = Some(conn.clone());
                        s.watch_gen
                    };
                    log::debug!("entering warm standby while local goattyd is running");
                    cx.spawn(async move |cx| {
                        loop {
                            cx.background_executor().timer(std::time::Duration::from_millis(150)).await;
                            let done = cx.update(|cx| {
                                let Some(s) = cx.try_global::<Standby>() else { return true };
                                if s.watch_gen != watch_gen || !cx.windows().is_empty() {
                                    return true;
                                }
                                if !conn.is_connected() {
                                    log::debug!("local goattyd disconnected during standby; exiting");
                                    cx.quit();
                                    return true;
                                }
                                false
                            });
                            if done {
                                break;
                            }
                        }
                    })
                    .detach();
                } else {
                    cx.quit();
                }
            }
        })
        .detach();
        cx.activate(true);
    });
    crate::workspace::reopen::wait_written();
    crate::workspace::store::wait_written();
    crate::terminal::cleanup_remote_cache();
}

pub(crate) fn allow_auto_onboarding(initial: &Initial, more: &[Initial], initial_links: &[Link]) -> bool {
    more.is_empty()
        && initial_links.is_empty()
        && matches!(
            initial,
            Initial::Connect(plan) if plan.endpoint.is_local() && !matches!(plan.mode, crate::session::AttachMode::Id(_))
        )
}

/// Open a terminal window starting with `initial`. `initial_links`
/// (`--settings[=PAGE]`, `goatty open <URL>`) are applied once the window's
/// host is known.
pub fn open_terminal_window(cx: &mut App, initial: Initial, initial_links: Vec<Link>) {
    open_terminal_window_with(cx, initial, None, initial_links, WindowLook::default(), false, false);
}

/// A window whose connect screen says why connecting for `plan` failed
/// (`Workspace::open_failed_tab`).
pub fn open_failed_window(cx: &mut App, plan: ConnectPlan, error: anyhow::Error) {
    let pre = PrestartedWindow::failed(error);
    open_terminal_window_with(cx, Initial::Connect(plan), Some(pre), Vec::new(), WindowLook::default(), false, false);
}

fn open_terminal_window_with(
    cx: &mut App,
    initial: Initial,
    prestarted: Option<PrestartedWindow>,
    initial_links: Vec<Link>,
    look: WindowLook,
    show_welcome: bool,
    activate_window: bool,
) {
    if cx.has_global::<Standby>() {
        let s = cx.global_mut::<Standby>();
        s.conn = None;
        s.watch_gen = s.watch_gen.wrapping_add(1);
    }
    let (initial, initial_links) = match initial {
        Initial::Connect(mut plan) => {
            plan.initial_links.extend(initial_links);
            (Initial::Connect(plan), Vec::new())
        }
        Initial::Reopen(record, mut links) => {
            links.extend(initial_links);
            (Initial::Reopen(record, links), Vec::new())
        }
        ready => (ready, initial_links),
    };
    // A restored layout resizes the window when it arrives (`Workspace`);
    // a reopened window knows its size right away.
    if let Initial::Reopen(record, _) = &initial {
        crate::workspace::reopen::reserve(cx, record.clone());
    }
    let (w, h) = match &initial {
        Initial::Reopen(r, _) => r.window.map_or(SavedWindow::DEFAULT, |w| w.size()),
        _ => SavedWindow::DEFAULT,
    };
    let bounds = match &initial {
        Initial::Moved(_, bounds) => *bounds,
        _ => Bounds::centered(None, size(px(w), px(h)), cx),
    };
    let title_bar = cx.global::<AppSettings>().client.window.title_bar;
    let opened = cx.open_window(
        WindowOptions {
            window_bounds: Some(look.bounds(bounds)),
            app_id: Some(look.app_id()),
            titlebar: Some(crate::workspace::titlebar_options(title_bar)),
            window_background: crate::window_effects::WindowEffects::current(cx)
                .background_appearance(&cx.global::<AppSettings>().client.terminal),
            window_decorations: Some(crate::workspace::requested_decorations(title_bar)),
            // macOS: goatty's title bar moves the window itself, so clicks on
            // the tabs in it aren't delayed or taken for a window drag.
            app_owns_titlebar_drag: crate::workspace::caption(title_bar) == crate::workspace::Caption::Mac,
            ..Default::default()
        },
        |window, cx| {
            window.set_window_title(look.title.as_deref().unwrap_or("goatty"));
            crate::smoke::watch(window);
            if activate_window {
                window.activate_window();
            }
            cx.new(|cx| Workspace::new(initial, prestarted, look.title, show_welcome, window, cx))
        },
    );
    if let Err(e) = opened {
        log::error!("couldn't open the terminal window: {e:#}");
        crate::smoke::window_failed(&e);
        // From the command line there's nothing else; from the palette the
        // other windows stay.
        if cx.windows().is_empty() {
            cx.quit();
        }
        return;
    }
    for link in initial_links {
        links::apply(cx, link);
    }
}

/// Ask the host's running managed shells to reload (the command and the
/// shortcut; the settings window has its own button). The result shows as
/// a toast.
fn reload_shells(cx: &mut App) {
    let Some(link) = cx.try_global::<settings_window::HostLinkGlobal>().and_then(|g| g.0.clone()) else {
        toast::show(cx, Toast::warning("Can't reload shells").body("This window isn't connected to a goatty host."));
        return;
    };
    reload_shells_on(link, cx);
}

/// Ask `link`'s host to reload its running managed shells, with a progress
/// toast that turns into the result (the settings window's button too).
/// One per host: reloading two hosts shows two toasts.
pub fn reload_shells_on(link: settings_window::HostLink, cx: &mut App) {
    let key = format!("shell.reload:{}", link.label());
    let id = toast::show(cx, Toast::loading("Reloading shells…").key(key.clone()));
    let retry = link.clone();
    cx.spawn(async move |cx| {
        let result = cx.background_executor().spawn(async move { link.reload_shells() }).await;
        cx.update(|cx| toast::update(cx, id, reload_result(result, retry).key(key)));
    })
    .detach();
}

fn reload_result(result: anyhow::Result<u32>, link: settings_window::HostLink) -> Toast {
    match result {
        Ok(0) => Toast::info("No goatty shells to reload").body("Only managed shells can reload; none are running."),
        Ok(n) => Toast::success(if n == 1 { "Asked 1 shell to reload".to_string() } else { format!("Asked {n} shells to reload") })
            .body("Idle prompts restart now, busy shells after their current command."),
        Err(e) => Toast::error("Couldn't reload shells")
            .body(format!("{e:#}"))
            .action("Retry", move |_, cx| reload_shells_on(link.clone(), cx))
            .action("Shell settings", |_, cx| settings_window::open_at(cx, Some(settings_window::Page::Shell))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::session::AttachMode;
    use goatty_client::Endpoint;

    fn local_plan(mode: AttachMode) -> ConnectPlan {
        ConnectPlan {
            endpoint: Endpoint::Local,
            mode,
            initial_links: Vec::new(),
            plain: false,
            conn: None,
            join: None,
            active_tab: None,
            run: None,
            cwd: None,
        }
    }

    #[test]
    fn auto_onboarding_respects_cli_overrides() {
        let plain = Initial::Connect(local_plan(AttachMode::Join(None)));
        assert!(allow_auto_onboarding(&plain, &[], &[]));

        let new_tab = Initial::Connect(local_plan(AttachMode::New));
        assert!(allow_auto_onboarding(&new_tab, &[], &[]));

        let attach = Initial::Connect(local_plan(AttachMode::Id(7)));
        assert!(!allow_auto_onboarding(&attach, &[], &[]));

        let ssh = Initial::Connect(ConnectPlan { endpoint: Endpoint::ssh("box", None), ..local_plan(AttachMode::Join(None)) });
        assert!(!allow_auto_onboarding(&ssh, &[], &[]));

        let via = Initial::Connect(ConnectPlan {
            endpoint: Endpoint::command_line("docker exec -i box goattyd proxy").unwrap(),
            ..local_plan(AttachMode::Join(None))
        });
        assert!(!allow_auto_onboarding(&via, &[], &[]));

        let tailnet = Initial::Connect(ConnectPlan {
            endpoint: Endpoint::Tailnet(goatty_client::TailnetTarget {
                dns: "box.tail.ts.net".into(),
                name: "box".into(),
                paths: None,
                tailscale: goatty_net::tailscale::Tailscale::system(),
                embedded: None,
            }),
            ..local_plan(AttachMode::Join(None))
        });
        assert!(!allow_auto_onboarding(&tailnet, &[], &[]));

        let settings_link = [Link::Settings { page: None, setting: None }];
        assert!(!allow_auto_onboarding(&plain, &[], &settings_link));

        let url_link = [Link::PluginsBrowse];
        assert!(!allow_auto_onboarding(&plain, &[], &url_link));

        let reopen = Initial::Reopen(
            crate::workspace::reopen::WindowRecord {
                pid: 1,
                key: 1,
                workspace: goatty_proto::WorkspaceUid::MAIN,
                hosts: Vec::new(),
                active: 0,
                window: None,
                closed: false,
            },
            Vec::new(),
        );
        assert!(!allow_auto_onboarding(&reopen, &[], &[]));
        assert!(!allow_auto_onboarding(&plain, &[reopen], &[]));
    }
}
