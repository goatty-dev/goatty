//! GPUI bootstrap: settings, key bindings, the main window.

use std::path::PathBuf;

use goatty_config::{ClientSettings, Loaded};
use gpui::{App, AppContext, Bounds, Global, Pixels, WindowBounds, WindowOptions, px, size};

use crate::actions::{OpenSettings, ReloadShells};
use crate::command_palette;
use crate::connect::ConnectPlan;
use crate::links::{self, AppListener, Link, LinkInbox};
use crate::session::Spawner;
use crate::settings::AppSettings;
use crate::settings_window;
use crate::toast::{self, Toast};
use crate::workspace::saved::{SavedWindow, Startup};
use crate::workspace::{PrestartedWindow, Workspace};

/// Keeps the per-process GUI link socket alive until quit.
struct LinkServer(Option<AppListener>);
impl Global for LinkServer {}

/// What a terminal window starts with.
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
    /// A tab dragged out of another window (#463), and where the window goes.
    Moved(Box<crate::workspace::MovedTab>, Bounds<Pixels>),
}

/// `more`: further windows to open (the other windows of the last run).
pub fn run(
    initial: Initial,
    more: Vec<Initial>,
    initial_links: Vec<Link>,
    preloaded_settings: Option<(Option<PathBuf>, Loaded<ClientSettings>)>,
) {
    // Start connecting to goattyd and joining/attaching workspaces BEFORE
    // GPUI initializes Wayland, fontdb, and Vulkan/wgpu, so daemon work runs
    // in parallel with GPU setup and Frame 1 renders the live terminal.
    let prestarted_first = PrestartedWindow::start(&initial);
    let prestarted_more: Vec<Option<PrestartedWindow>> = more.iter().map(PrestartedWindow::start).collect();

    let inbox = LinkInbox::new();
    let app = gpui_platform::application().with_assets(crate::ui::icons::Assets);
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
        AppSettings::init(cx, preloaded_settings);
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
        links::init_active_writer(cx);
        match AppListener::bind(inbox.clone()) {
            Ok(listener) => cx.set_global(LinkServer(Some(listener))),
            Err(e) => log::warn!("couldn't open app link socket: {e:#}"),
        }
        cx.on_app_quit(|cx| {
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
                let incoming_links = drain_inbox.drain();
                let incoming_windows = drain_inbox.drain_windows();
                if incoming_links.is_empty() && incoming_windows.is_empty() {
                    continue;
                }
                cx.update(|cx| {
                    for req in incoming_windows {
                        let (plan, win_links) = req.into_plan();
                        let initial = Initial::Connect(plan);
                        let pre = PrestartedWindow::start(&initial);
                        open_terminal_window_with(cx, initial, pre, win_links, false);
                        cx.activate(true);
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
        crate::plugin_updates::init(cx);
        crate::prompt_theme_sync::init(cx);
        crate::update::init(cx);
        crate::snippets::init(cx);
        // The WSL distributions, for the new-tab menu and the palette.
        crate::wsl::refresh(cx);

        let show_welcome = crate::welcome::should_show_first_run(allow_auto_onboarding(&initial, &more, &initial_links));
        cx.background_executor().spawn(async { crate::terminal::cleanup_stale_remote_cache() }).detach();
        open_terminal_window_with(cx, initial, prestarted_first, initial_links, show_welcome);
        for (initial, pre) in more.into_iter().zip(prestarted_more) {
            open_terminal_window_with(cx, initial, pre, Vec::new(), false);
        }
        // Quit with the last window (the settings window may outlive the
        // terminal window briefly, or close first). macOS apps keep running
        // without windows: the Dock icon or the menu bar opens one again.
        cx.on_window_closed(|cx, id| {
            crate::workspace::reopen::window_closed(cx, id);
            if cx.windows().is_empty() && !cfg!(target_os = "macos") {
                cx.quit();
            }
        })
        .detach();
        cx.activate(true);
    });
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
    open_terminal_window_with(cx, initial, None, initial_links, false);
}

fn open_terminal_window_with(
    cx: &mut App,
    initial: Initial,
    prestarted: Option<PrestartedWindow>,
    initial_links: Vec<Link>,
    show_welcome: bool,
) {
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
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            app_id: Some("dev.goatty.goatty".into()),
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
            window.set_window_title("goatty");
            crate::smoke::watch(window);
            cx.new(|cx| Workspace::new(initial, prestarted, show_welcome, window, cx))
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
            }),
            ..local_plan(AttachMode::Join(None))
        });
        assert!(!allow_auto_onboarding(&tailnet, &[], &[]));

        let settings_link = [Link::Settings { page: None, setting: None }];
        assert!(!allow_auto_onboarding(&plain, &[], &settings_link));

        let url_link = [Link::PluginsBrowse];
        assert!(!allow_auto_onboarding(&plain, &[], &url_link));

        let reopen = Initial::Reopen(
            crate::workspace::reopen::WindowRecord { pid: 1, key: 1, hosts: Vec::new(), active: 0, window: None },
            Vec::new(),
        );
        assert!(!allow_auto_onboarding(&reopen, &[], &[]));
        assert!(!allow_auto_onboarding(&plain, &[reopen], &[]));
    }
}
