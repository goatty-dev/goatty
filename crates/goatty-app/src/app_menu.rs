//! The macOS menu bar (#225): the app menu (About, Settings…, Services,
//! Hide, Quit), Shell, Edit, View, Window and Help, and what a click on the
//! Dock icon does when no window is open. macOS keeps goatty running after
//! its last window closes, like other Mac apps; the Dock icon or
//! Cmd+N opens a window again.
//!
//! The menu items run the same actions as the shortcuts, so they show the
//! user's keys. The app-level actions here (Quit, Hide…) get their keys in
//! [`bindings`], since applying settings replaces every binding.

use gpui::{App, KeyBinding, Menu, MenuItem, OsAction, SystemMenuType, actions};

use crate::actions::{
    ClosePane, CloseTab, Copy, DecreaseFontSize, Find, IncreaseFontSize, NewTab, NewWindow, NextTab, OpenSettings, Paste, PreviousTab,
    ResetFontSize, SplitDown, SplitRight, ToggleCommandPalette, TogglePaneZoom,
};
use crate::app::Initial;
use crate::connect::ConnectPlan;
use crate::session::AttachMode;

actions!(goatty_app, [About, Quit, Hide, HideOthers, ShowAll, CloseWindow, Minimize, Zoom, ToggleFullScreen, OpenWebsite, ReportIssue]);

const WEBSITE: &str = "https://github.com/goatty-dev/goatty";
const ISSUES: &str = "https://github.com/goatty-dev/goatty/issues/new/choose";

/// Install the menu bar and the handlers for its app-level actions.
pub fn init(cx: &mut App) {
    cx.on_action(|_: &About, cx| crate::settings_window::open_at(cx, Some(crate::settings_window::Page::About)));
    cx.on_action(|_: &Quit, cx| cx.quit());
    cx.on_action(|_: &Hide, cx| cx.hide());
    cx.on_action(|_: &HideOthers, cx| cx.hide_other_apps());
    cx.on_action(|_: &ShowAll, cx| cx.unhide_other_apps());
    cx.on_action(|_: &OpenWebsite, cx| cx.open_url(WEBSITE));
    cx.on_action(|_: &ReportIssue, cx| cx.open_url(ISSUES));
    cx.on_action(|_: &CloseWindow, cx| with_active_window(cx, |window, _| window.remove_window()));
    cx.on_action(|_: &Minimize, cx| with_active_window(cx, |window, _| window.minimize_window()));
    cx.on_action(|_: &Zoom, cx| with_active_window(cx, |window, _| window.zoom_window()));
    cx.on_action(|_: &ToggleFullScreen, cx| with_active_window(cx, |window, _| window.toggle_fullscreen()));
    // A window's workspace handles New Window itself (another view of its
    // workspace); this is the menu item with no window open.
    cx.on_action(|_: &NewWindow, cx| open_window(cx));
    cx.set_menus(menus());
}

/// What a click on the Dock icon does: a window when none is open.
pub fn reopen(cx: &mut App) {
    if cx.windows().is_empty() {
        open_window(cx);
    }
}

/// Keys for the app-level actions (the Mac's own).
pub fn bindings() -> Vec<KeyBinding> {
    vec![
        KeyBinding::new("cmd-q", Quit, None),
        KeyBinding::new("cmd-h", Hide, None),
        KeyBinding::new("cmd-alt-h", HideOthers, None),
        KeyBinding::new("cmd-m", Minimize, None),
        KeyBinding::new("cmd-shift-w", CloseWindow, Some("!Terminal")),
        KeyBinding::new("ctrl-cmd-f", ToggleFullScreen, None),
        // Cmd+N with no terminal focused (the settings window).
        KeyBinding::new("cmd-n", NewWindow, Some("!Terminal")),
    ]
}

fn menus() -> Vec<Menu> {
    vec![
        Menu::new("goatty").items([
            MenuItem::action("About goatty", About),
            MenuItem::separator(),
            MenuItem::action("Settings…", OpenSettings),
            MenuItem::separator(),
            MenuItem::os_submenu("Services", SystemMenuType::Services),
            MenuItem::separator(),
            MenuItem::action("Hide goatty", Hide),
            MenuItem::action("Hide Others", HideOthers),
            MenuItem::action("Show All", ShowAll),
            MenuItem::separator(),
            MenuItem::action("Quit goatty", Quit),
        ]),
        Menu::new("Shell").items([
            MenuItem::action("New Window", NewWindow),
            MenuItem::action("New Tab", NewTab),
            MenuItem::separator(),
            MenuItem::action("Split Right", SplitRight),
            MenuItem::action("Split Down", SplitDown),
            MenuItem::action("Zoom Pane", TogglePaneZoom),
            MenuItem::separator(),
            MenuItem::action("Close Pane", ClosePane),
            MenuItem::action("Close Tab", CloseTab),
            MenuItem::action("Close Window", CloseWindow),
        ]),
        Menu::new("Edit").items([
            MenuItem::os_action("Copy", Copy, OsAction::Copy),
            MenuItem::os_action("Paste", Paste, OsAction::Paste),
            MenuItem::separator(),
            MenuItem::action("Find…", Find),
        ]),
        Menu::new("View").items([
            MenuItem::action("Bigger Text", IncreaseFontSize),
            MenuItem::action("Smaller Text", DecreaseFontSize),
            MenuItem::action("Actual Size", ResetFontSize),
            MenuItem::separator(),
            MenuItem::action("Command Palette…", ToggleCommandPalette),
            MenuItem::separator(),
            MenuItem::action("Enter Full Screen", ToggleFullScreen),
        ]),
        Menu::new("Window").items([
            MenuItem::action("Minimize", Minimize),
            MenuItem::action("Zoom", Zoom),
            MenuItem::separator(),
            MenuItem::action("Show Next Tab", NextTab),
            MenuItem::action("Show Previous Tab", PreviousTab),
        ]),
        Menu::new("Help").items([MenuItem::action("goatty Website", OpenWebsite), MenuItem::action("Report an Issue…", ReportIssue)]),
    ]
}

fn with_active_window(cx: &mut App, f: impl FnOnce(&mut gpui::Window, &mut App)) {
    if let Some(handle) = cx.active_window().or_else(|| cx.windows().into_iter().next()) {
        let _ = handle.update(cx, |_, window, cx| f(window, cx));
    }
}

/// A terminal window on this computer's goattyd, like starting goatty.
fn open_window(cx: &mut App) {
    let plan = ConnectPlan {
        endpoint: goatty_client::Endpoint::Local,
        mode: AttachMode::Join(None),
        initial_links: Vec::new(),
        plain: false,
        conn: None,
        join: None,
        active_tab: None,
        run: None,
        cwd: None,
    };
    crate::app::open_terminal_window(cx, Initial::Connect(plan), Vec::new());
    cx.activate(true);
}
