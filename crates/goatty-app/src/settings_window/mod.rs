//! The settings window: every setting in the GUI (Stage 4).
//!
//! Client settings (appearance, keyboard, tabs…) apply live and are
//! saved right away. Host settings (shell, prompt, history) belong to the
//! connected goattyd's host: edits are staged as a draft, can be previewed
//! as a diff of the generated shell configuration, and are applied as a new
//! generation (validated first, rollback-able). See `docs/profiles.md`.
//!
//! The window has its own toast layer (above the bar at the bottom), so
//! feedback shown while it's active appears here. Short results (a theme
//! saved, a profile exported, shells reloaded) are toasts; the bar is for
//! what needs room or a decision: unapplied host changes and the result of
//! a preview, apply, rollback or profile import, with the diff.

mod about;
mod agent_hooks;
mod aliases;
mod appearance;
mod backup;
mod chrome;
mod commands;
mod dotfiles;
mod everywhere;
mod expansions;
mod host;
mod hosts;
mod keyboard;
pub(crate) mod kit;
mod mouse;
mod network;
mod notifications;
mod path;
mod plugin_review;
mod plugins;
mod problems;
mod prompt;
mod scope;
mod search;
mod shell;
mod shortcuts;
pub mod snippets;
mod sync;
mod tabs;
mod troubleshooting;
mod works_as;

use std::cell::Cell;
use std::time::{Duration, Instant};

use goatty_config::{Color, ColorSlot, HostSettings, Loaded, store};
use gpui::{
    App, AppContext, Bounds, Context, Entity, FocusHandle, Focusable, Global, KeyBinding, SharedString, Subscription, Window, WindowBounds,
    WindowHandle, WindowOptions, actions, px, size,
};

pub use host::{GenRow, HostLink, HostLinkGlobal};
pub use troubleshooting::progress_card;

use crate::actions::{DismissNotifications, PressNotificationButton};
use crate::settings::AppSettings;
use crate::toast::{self, Toast, ToastLayer};
use crate::ui::color_picker::{ColorPicker, ColorPickerEvent, ContrastRef};
use crate::ui::icons::Icon;
use crate::ui::smooth_scroll::SmoothScroll;
use crate::ui::text_input::{TextInput, TextInputEvent};

pub const CONTEXT: &str = "SettingsWindow";

/// The key context while no shortcut is being recorded.
const NAVIGATING: &str = "SettingsWindow && !recording";

/// The most tab stops [`SettingsWindow::move_focus`] walks to get back into a
/// dialog or menu.
const TRAP_STEPS: usize = 2048;

/// A color that was typed or dragged is saved this long after the last change
/// (letting go of the mouse or pressing Enter saves right away).
const COLOR_SAVE_DELAY: Duration = Duration::from_millis(600);

actions!(settings_window, [CloseSettings, FocusNextControl, FocusPrevControl, FocusSearch, NextPage, PrevPage]);

pub fn bindings() -> Vec<KeyBinding> {
    use crate::ui::platform_key as k;
    vec![
        // Disabled while recording a shortcut so Ctrl+W / Ctrl+, can be
        // bound. Cmd on a Mac.
        KeyBinding::new(k("ctrl-w", "cmd-w"), CloseSettings, Some(NAVIGATING)),
        KeyBinding::new(k("ctrl-,", "cmd-,"), CloseSettings, Some(NAVIGATING)),
        // Not while a shortcut is being recorded: then these are the keys to record.
        KeyBinding::new("tab", FocusNextControl, Some(NAVIGATING)),
        KeyBinding::new("shift-tab", FocusPrevControl, Some(NAVIGATING)),
        KeyBinding::new("ctrl-pagedown", NextPage, Some(NAVIGATING)),
        KeyBinding::new("ctrl-pageup", PrevPage, Some(NAVIGATING)),
        // `/` jumps to search, except where it's text: in a text field it types a slash.
        KeyBinding::new("/", FocusSearch, Some("SettingsWindow && !recording && !TextInput")),
        KeyBinding::new(k("ctrl-f", "cmd-f"), FocusSearch, Some(NAVIGATING)),
    ]
}

/// The user's keys for the notification actions that make sense here too
/// (the terminal's bindings don't reach this window). Not while a shortcut
/// is being recorded.
pub fn notification_bindings(overrides: &std::collections::BTreeMap<String, Option<String>>, cx: &App) -> Vec<KeyBinding> {
    let ctx = gpui::KeyBindingContextPredicate::parse(NAVIGATING).ok().map(std::rc::Rc::new);
    let mut v = Vec::new();
    for name in ["dismiss_notifications", "press_notification_button"] {
        for k in goatty_config::keys::keys_for(name, overrides) {
            let Some(action) = crate::actions::action_by_name(name) else { continue };
            match KeyBinding::load(&k, action, ctx.clone(), false, None, cx) {
                Ok(b) => v.push(b),
                // Already reported with the terminal's bindings.
                Err(e) => log::debug!("settings window: can't bind {k}: {e}"),
            }
        }
    }
    v
}

/// The open settings window, if any (there's at most one).
struct OpenWindow(Option<WindowHandle<SettingsWindow>>);

impl Global for OpenWindow {}

/// Open the settings window, or bring it to the front.
pub fn open(cx: &mut App) {
    open_at(cx, None);
}

fn current_host_is_windows(cx: &App) -> bool {
    cx.try_global::<HostLinkGlobal>().and_then(|g| g.0.as_ref()).map_or(cfg!(windows), HostLink::is_windows)
}

/// Open the settings window where the setting `path` is edited (a host
/// setting when `is_host`), highlighting its row; Troubleshooting (which
/// lists every problem) when no row edits it. For "Show" on a problem toast.
pub fn open_issue(cx: &mut App, is_host: bool, path: &str) {
    let windows = current_host_is_windows(cx);
    let entry = search::entry_for_platform(is_host, path, windows);
    open_at(cx, Some(entry.map_or(Page::Troubleshooting, |e| e.page)));
    if let Some(e) = entry
        && let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0)
    {
        let _ = handle.update(cx, |view, _, cx| view.open_hit(&search::Hit::Setting(e), cx));
    }
}

/// Settings → Shell with "Use goatty's shell in every terminal" picked out
/// (the command palette's way there).
pub fn open_everywhere(cx: &mut App) {
    open_at(cx, Some(Page::Shell));
    let entry = search::INDEX.iter().find(|e| e.label == everywhere::LABEL);
    if let Some(e) = entry
        && let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0)
    {
        let _ = handle.update(cx, |view, _, cx| view.open_hit(&search::Hit::Setting(e), cx));
    }
}

/// Open the Plugins page's list of installed plugins on `link`'s host,
/// fresh from it (the "Review" on a plugin update toast). The window
/// follows the active tab's host; when that's another one now (or it
/// stays on another for unapplied changes or a running install), say so
/// instead of showing that host's plugins.
pub fn open_plugin_updates(cx: &mut App, link: HostLink) {
    open_at(cx, Some(Page::Plugins));
    if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
        let _ = handle.update(cx, |view, window, cx| {
            if !view.link.as_ref().is_some_and(|l| l.same(&link)) {
                let t = Toast::info(format!("These updates are for {}", link.label()))
                    .body("Switch to a tab on that host (after applying or discarding changes here) to review them.");
                toast::show_in(window, cx, t.key("plugins.updates.host"));
                return;
            }
            if view.plugins.plan.is_none() {
                view.plugins.detail = None;
                view.plugins.tab = plugins::Tab::Installed;
                view.plugins.clear_filter(cx);
            }
            view.load_plugins(false, cx);
        });
    }
}

/// Open Settings → Appearance and show the "Create custom theme" modal.
pub fn open_create_custom_theme(cx: &mut App) {
    open_at(cx, Some(Page::Appearance));
    if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
        let _ = handle.update(cx, |view, window, cx| view.open_create_theme_modal(window, cx));
    }
}

/// Open the Hosts page with the color editor under `host`'s row (the
/// "Custom color…" of a host group's menu, #257).
pub fn open_host_color(cx: &mut App, host: &str) {
    open_at(cx, Some(Page::Hosts));
    if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
        let _ = handle.update(cx, |view, _, cx| {
            view.search.update(cx, |i, cx| i.set_text("", cx));
            view.edit_host_color(host, cx);
        });
    }
}

/// Reload the Settings window's host view after a background update (such as
/// automatic prompt-theme syncing) when the user has no unapplied draft.
pub fn refresh_host_if_clean(cx: &mut App) {
    let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) else { return };
    let _ = handle.update(cx, |view, _, cx| {
        if view.draft.is_some() || view.applying || view.busy {
            return;
        }
        if view.scope.is_some() {
            view.reload_scope(cx);
        } else {
            view.load_host(cx);
        }
    });
}

/// Show a toast in the open settings window, falling back to the app-wide
/// router if the window isn't open. Deferred so callbacks running inside an
/// active `SettingsWindow` entity update never re-enter it.
pub(super) fn show_toast(cx: &mut App, t: Toast) {
    cx.defer(move |cx| {
        if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0)
            && handle.update(cx, |_, window, cx| toast::show_in(window, cx, t.clone())).is_ok()
        {
            return;
        }
        toast::show(cx, t);
    });
}

/// Open a `goatty://settings[/<page>][?setting=<key>]` link (#305).
pub fn open_link_settings(cx: &mut App, page: Option<crate::links::PageTarget>, setting: Option<String>) {
    use crate::links::PageTarget;
    match (page, setting) {
        (None, None) => {
            open_at(cx, None);
            if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
                let _ = handle.update(cx, |view, _, cx| {
                    view.search.update(cx, |i, cx| i.set_text("", cx));
                });
            }
        }
        (Some(PageTarget::Known(p)), None) => {
            open_at(cx, Some(p));
            if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
                let _ = handle.update(cx, |view, _, cx| {
                    view.search.update(cx, |i, cx| i.set_text("", cx));
                });
            }
        }
        (Some(PageTarget::Known(p)), Some(key)) => {
            let windows = current_host_is_windows(cx);
            // A setting that moved off the named page (Shortcuts' custom
            // commands, #532) lands where it is now.
            let entry = search::entry_for_page_for(p, &key, windows).or_else(|| search::entry_for_key_for(&key, windows));
            open_at(cx, Some(entry.map_or(p, |e| e.page)));
            if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
                let _ = handle.update(cx, |view, window, cx| match entry {
                    Some(e) => view.open_hit(&search::Hit::Setting(e), cx),
                    None => {
                        view.search.update(cx, |i, cx| i.set_text("", cx));
                        toast::show_in(window, cx, Toast::info(crate::links::UNKNOWN_TOAST).key("links.unknown"));
                    }
                });
            }
        }
        (None, Some(key)) => {
            let entry = search::entry_for_key_for(&key, current_host_is_windows(cx));
            open_at(cx, entry.map(|e| e.page));
            if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
                let _ = handle.update(cx, |view, window, cx| match entry {
                    Some(e) => view.open_hit(&search::Hit::Setting(e), cx),
                    None => {
                        view.search.update(cx, |i, cx| i.set_text("", cx));
                        toast::show_in(window, cx, Toast::info(crate::links::UNKNOWN_TOAST).key("links.unknown"));
                    }
                });
            }
        }
        (Some(PageTarget::Unknown(_)), _) => {
            open_at(cx, None);
            if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
                let _ = handle.update(cx, |view, window, cx| {
                    view.search.update(cx, |i, cx| i.set_text("", cx));
                    toast::show_in(window, cx, Toast::info(crate::links::UNKNOWN_TOAST).key("links.unknown"));
                });
            }
        }
    }
}

/// Open `goatty://plugins`: Settings → Plugins → Browse (#305).
pub fn open_link_plugins_browse(cx: &mut App) {
    open_at(cx, Some(Page::Plugins));
    if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
        let _ = handle.update(cx, |view, _, cx| {
            view.search.update(cx, |i, cx| i.set_text("", cx));
            view.plugins.clear_filter(cx);
            view.plugins.detail = None;
            view.plugins.clear_review();
            view.plugins.pending_link = None;
            view.plugins.tab = plugins::Tab::Browse;
            view.scroll.reset();
            view.load_plugins(false, cx);
            cx.notify();
        });
    }
}

/// Open `goatty://plugins/<id>[?version=<v>&registry=<name>]`: the plugin's
/// install review, or its detail page if already installed (#305).
pub fn open_link_plugin(cx: &mut App, id: String, version: Option<String>, registry: Option<String>) {
    open_at(cx, Some(Page::Plugins));
    if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) {
        let _ = handle.update(cx, |view, window, cx| {
            view.search.update(cx, |i, cx| i.set_text("", cx));
            view.plugins.clear_filter(cx);
            view.open_plugin_link(plugins::PluginLink { id, version, registry }, window, cx);
        });
    }
}

/// Open the settings window at `page` (or where it was).
/// Open the settings at `page` with the shell pages on host `host` (a
/// toast about that host, #313).
/// Plugin operations reach the active tab's host only: for another host,
/// say where to go instead.
pub fn open_for_host(cx: &mut App, page: Option<Page>, host: String) {
    open_at(cx, page);
    let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0) else { return };
    let _ = handle.update(cx, |view, _, cx| {
        if view.link_host_id(cx).as_deref() == Some(host.as_str()) {
            view.set_scope(scope::Scope::Host(host), cx);
        } else {
            let label = crate::shared_sync::state(cx).map_or_else(|| "that host".to_string(), |s| s.label(&host));
            toast::show(cx, Toast::info(format!("Open a tab on {label} to review its plugins")).key("settings.plugins.host"));
        }
    });
}

pub fn open_at(cx: &mut App, page: Option<Page>) {
    crate::window_effects::refresh(cx);
    AppSettings::ensure_mono_fonts(cx);
    if let Some(handle) = cx.try_global::<OpenWindow>().and_then(|w| w.0)
        && handle
            .update(cx, |view, window, cx| {
                window.activate_window();
                view.follow_host_link(cx);
                if let Some(p) = page {
                    view.go(p, cx);
                }
            })
            .is_ok()
    {
        return;
    }
    let bounds = Bounds::centered(None, size(px(1060.), px(740.)), cx);
    let handle: anyhow::Result<WindowHandle<SettingsWindow>> = cx.open_window(
        WindowOptions {
            window_bounds: Some(WindowBounds::Windowed(bounds)),
            window_min_size: Some(size(px(760.), px(520.))),
            ..crate::workspace::secondary_window_options("goatty settings", cx)
        },
        |window, cx| {
            window.set_window_title("goatty settings");
            cx.new(|cx| {
                let mut w = SettingsWindow::new(window, cx);
                match page {
                    Some(p) => w.go(p, cx),
                    // Opened plainly (not to show one setting): start in search.
                    None => w.focus_search_on_open = true,
                }
                w
            })
        },
    );
    match handle {
        Ok(h) => cx.set_global(OpenWindow(Some(h))),
        Err(e) => log::error!("couldn't open the settings window: {e:#}"),
    }
}

/// A page of the settings window. Pages are grouped by topic ([`Group`]),
/// not by where a setting is stored: whether a page edits this computer or
/// a host shows in its header, or in a host section's heading
/// (`kit::Section::host`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Page {
    Appearance,
    Prompt,
    Keyboard,
    /// Mouse & clipboard.
    Mouse,
    /// Tabs & panes.
    Tabs,
    Notifications,
    Shell,
    Dotfiles,
    /// PATH folders (and variables, #529).
    Environment,
    History,
    Plugins,
    Aliases,
    Expansions,
    Snippets,
    /// Custom commands.
    Commands,
    Hosts,
    Network,
    /// The shared shell config (#313).
    Sync,
    Troubleshooting,
    /// Backup & reset.
    Backup,
    About,
}

/// The sidebar's groups, in order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Group {
    Look,
    Behavior,
    Shell,
    Commands,
    Connections,
    /// Troubleshooting, Backup & reset and About, under a divider.
    Maintenance,
}

impl Group {
    pub const ALL: [Group; 6] = [Group::Look, Group::Behavior, Group::Shell, Group::Commands, Group::Connections, Group::Maintenance];

    /// The caption over the group in the sidebar (`None`: a divider only).
    pub fn title(self) -> Option<&'static str> {
        match self {
            Group::Look => Some("Look"),
            Group::Behavior => Some("Behavior"),
            Group::Shell => Some("Shell"),
            Group::Commands => Some("Commands"),
            Group::Connections => Some("Connections"),
            Group::Maintenance => None,
        }
    }

    /// The group's pages, in sidebar order.
    pub fn pages(self) -> impl Iterator<Item = Page> {
        Page::ALL.into_iter().filter(move |p| p.group() == self)
    }
}

impl Page {
    /// Sidebar order (Up/Down and Ctrl+PageUp/Down follow it): looks
    /// first, then everyday behaviour, the shell, saved commands, other
    /// machines, and maintenance at the bottom.
    pub const ALL: [Page; 21] = [
        Page::Appearance,
        Page::Prompt,
        Page::Keyboard,
        Page::Mouse,
        Page::Tabs,
        Page::Notifications,
        Page::Shell,
        Page::Dotfiles,
        Page::Environment,
        Page::History,
        Page::Plugins,
        Page::Aliases,
        Page::Expansions,
        Page::Snippets,
        Page::Commands,
        Page::Hosts,
        Page::Network,
        Page::Sync,
        Page::Troubleshooting,
        Page::Backup,
        Page::About,
    ];

    pub fn group(self) -> Group {
        match self {
            Page::Appearance | Page::Prompt => Group::Look,
            Page::Keyboard | Page::Mouse | Page::Tabs | Page::Notifications => Group::Behavior,
            Page::Shell | Page::Dotfiles | Page::Environment | Page::History | Page::Plugins => Group::Shell,
            Page::Aliases | Page::Expansions | Page::Snippets | Page::Commands => Group::Commands,
            Page::Hosts | Page::Network | Page::Sync => Group::Connections,
            Page::Troubleshooting | Page::Backup | Page::About => Group::Maintenance,
        }
    }

    pub fn title(self) -> &'static str {
        match self {
            Page::Appearance => "Appearance",
            Page::Prompt => "Prompt",
            Page::Keyboard => "Keyboard",
            Page::Mouse => "Mouse & clipboard",
            Page::Tabs => "Tabs & panes",
            Page::Notifications => "Notifications",
            Page::Shell => "Shell",
            Page::Dotfiles => "Dotfiles",
            Page::Environment => "Environment",
            Page::History => "History",
            Page::Plugins => "Plugins",
            Page::Aliases => "Aliases",
            Page::Expansions => "Expansions",
            Page::Snippets => "Snippets",
            Page::Commands => "Custom commands",
            Page::Hosts => "Hosts",
            Page::Network => "Network",
            Page::Sync => "Sync",
            Page::Troubleshooting => "Troubleshooting",
            Page::Backup => "Backup & reset",
            Page::About => "About",
        }
    }

    /// Page title adapted to the connected host's OS.
    pub fn title_for(self, windows: bool) -> &'static str {
        match self {
            Page::Dotfiles if windows => "Shell profile",
            _ => self.title(),
        }
    }

    /// One line under the page title, adapted to the connected host's OS.
    pub fn summary_for(self, windows: bool) -> &'static str {
        match self {
            Page::Appearance => "Theme, fonts, cursor, tabs and window",
            Page::Prompt => "How the prompt looks and what it shows",
            Page::Keyboard => "Shortcuts and how keys behave",
            Page::Mouse => "Selecting, copying, pasting and links",
            Page::Tabs => "Startup, tabs, split panes, after a reboot",
            Page::Notifications => "When agents and programs need you",
            Page::Shell => "Which shell, your existing setup, features",
            Page::Dotfiles if windows => "What goatty uses from your PowerShell profile",
            Page::Dotfiles => "What goatty uses from your .zshrc or .bashrc",
            Page::Environment => "PATH folders and variables",
            Page::History => "What the shell remembers",
            Page::Plugins => "Tools and extensions for the shell",
            Page::Aliases => "Short names that run longer commands",
            Page::Expansions => "Words that turn into commands as you type",
            Page::Snippets => "Commands with blanks to fill in",
            Page::Commands => "Your commands in the palette and on keys",
            Page::Hosts => "Servers you open over SSH",
            Page::Network => "Your computers over Tailscale, without SSH",
            Page::Sync => "The same shell setup on every machine",
            Page::Troubleshooting => "Shell status, startup time and problems",
            Page::Backup => "Export, import, earlier versions, reset",
            Page::About => "Version and updates",
        }
    }

    pub fn icon(self) -> Icon {
        match self {
            Page::Appearance => Icon::Palette,
            Page::Prompt => Icon::Terminal,
            Page::Keyboard => Icon::Keyboard,
            Page::Mouse => Icon::MousePointer,
            Page::Tabs => Icon::Columns2,
            Page::Notifications => Icon::Bell,
            Page::Shell => Icon::Shell,
            Page::Dotfiles => Icon::FileText,
            Page::Environment => Icon::Variable,
            Page::History => Icon::History,
            Page::Plugins => Icon::Puzzle,
            Page::Aliases => Icon::Tag,
            Page::Expansions => Icon::Replace,
            Page::Snippets => Icon::Braces,
            Page::Commands => Icon::Play,
            Page::Hosts => Icon::Server,
            Page::Network => Icon::Globe,
            Page::Sync => Icon::ArrowLeftRight,
            Page::Troubleshooting => Icon::Stethoscope,
            Page::Backup => Icon::Archive,
            Page::About => Icon::Info,
        }
    }

    /// The page a name in a `goatty://settings/<page>` link, `goatty
    /// --settings=<page>` or a palette command means: its title, a slug
    /// of it, an old page name (links made before the pages were
    /// renamed keep landing), or a word for what's on it.
    pub fn from_name(name: &str) -> Option<Self> {
        let name = name.trim().to_lowercase().replace(['-', '_'], " ");
        let alias = match name.as_str() {
            "keys" | "keybindings" | "shortcuts" => Some(Page::Keyboard),
            "theme" | "themes" | "colors" | "font" => Some(Page::Appearance),
            "terminal" | "mouse" | "clipboard" | "mouse and clipboard" | "links" | "paste" | "pasting" | "selection" => Some(Page::Mouse),
            "workspace" | "tabs" | "panes" | "tabs and panes" | "restore" | "reboot" => Some(Page::Tabs),
            "notify" | "notification" => Some(Page::Notifications),
            "ssh" => Some(Page::Hosts),
            "tailscale" | "tailnet" | "pair" | "pairing" => Some(Page::Network),
            "shared" | "shared config" => Some(Page::Sync),
            "path" | "env" | "variables" => Some(Page::Environment),
            "import" | "zshrc" | "bashrc" | "rc" | "ps1" | "powershell profile" | "shell profile" | "startup" => Some(Page::Dotfiles),
            "commands" | "custom" | "custom command" => Some(Page::Commands),
            "profile" | "profiles" | "files" | "backup" | "backup and reset" | "reset" | "generations" => Some(Page::Backup),
            "diagnostics" | "doctor" | "status" | "setup" | "problems" => Some(Page::Troubleshooting),
            "snippet" | "cheatsheet" => Some(Page::Snippets),
            "expansion" | "abbreviations" | "abbr" => Some(Page::Expansions),
            _ => None,
        };
        alias.or_else(|| Self::ALL.into_iter().find(|p| p.title().eq_ignore_ascii_case(&name)))
    }

    /// Other words a page is found by in search: its old names (pages were
    /// renamed in #528) and what people call it.
    pub fn keywords(self) -> &'static str {
        match self {
            Page::Keyboard => "shortcuts keys keybindings",
            Page::Mouse => "terminal links selection paste",
            Page::Tabs => "workspace startup restore reboot",
            Page::Environment => "path variables",
            Page::Commands => "custom shortcuts palette",
            Page::Sync => "shared config hosts",
            Page::Troubleshooting => "diagnostics doctor status problems",
            Page::Backup => "profile export import generations",
            _ => "",
        }
    }

    /// Edits the connected host's settings (staged, then applied): its
    /// header shows the host, or the scope picker (#313).
    pub const fn is_host(self) -> bool {
        matches!(
            self,
            Page::Shell
                | Page::Dotfiles
                | Page::Environment
                | Page::Prompt
                | Page::History
                | Page::Aliases
                | Page::Expansions
                | Page::Snippets
                | Page::Plugins
        )
    }

    /// Has host settings on it: a host page, or a page for this computer
    /// with a host section (`kit::Section::host`, like Tabs & panes' After
    /// a reboot). Its host rows follow the scope like a host page's.
    pub fn edits_host(self) -> bool {
        self.is_host() || matches!(self, Page::Tabs)
    }

    /// Its header names the active tab's host (a host page, or a page
    /// about that host that edits nothing there).
    pub fn shows_host(self) -> bool {
        self.is_host() || matches!(self, Page::Troubleshooting)
    }
}

/// The host settings as loaded from the host.
#[derive(Debug, Clone)]
pub struct HostView {
    pub loaded: Loaded<HostSettings>,
    /// Problems the host reported with its settings file.
    pub issues: Vec<String>,
    pub env_overrides: Vec<String>,
    pub generation: Option<u32>,
}

/// Which theme setting a click in the gallery changes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeTarget {
    /// `theme.name` (not following the system).
    Fixed,
    Light,
    Dark,
}

/// A generation's changed files, (file name, unified diff), or why not.
type GenDiff = Result<Vec<(String, String)>, String>;

/// What the last preview/apply/rollback said.
#[derive(Debug, Clone)]
pub struct Outcome {
    pub ok: bool,
    pub lines: Vec<String>,
    /// (file name, unified diff)
    pub diff: Vec<(String, String)>,
    /// The shell configuration changed: offer to reload running shells.
    pub reload: bool,
    /// It worked, but not everywhere (a host couldn't apply a shared
    /// change): a warning rather than a success.
    pub warn: bool,
}

pub struct SettingsWindow {
    focus: FocusHandle,
    page: Page,
    link: Option<HostLink>,
    host: Option<HostView>,
    /// Edited host settings not yet applied (`None`: no changes).
    draft: Option<HostSettings>,
    /// Which hosts the shell pages edit (#313); `None`: the active tab's
    /// host's own file (no shared config there, or not known yet).
    scope: Option<scope::Scope>,
    /// The active tab's host's own settings (machine-only values for the
    /// other scopes).
    link_settings: Option<HostSettings>,
    /// Machine-only values whose write failed after the shared part was
    /// stored: they go back into the draft once the host's file is loaded.
    pending_machine: Option<(HostLink, scope::MachinePatch)>,

    host_error: Option<String>,
    busy: bool,
    /// An apply is on its way: edits now would be lost when it lands.
    applying: bool,
    outcome: Option<Outcome>,
    show_diff: bool,
    generations: Vec<GenRow>,
    /// The page's scroll position (back to the top on a new page).
    scroll: SmoothScroll,
    /// The sidebar navigation list's scroll position.
    nav_scroll: SmoothScroll,
    /// The compact navigation rail's scroll position.
    rail_scroll: SmoothScroll,
    /// The open dropdown menu (a select's or the font picker's id).
    menu: Option<SharedString>,
    /// The menu a mouse-down outside it just closed: the same click on its
    /// trigger must not open it again.
    menu_dismissed: Option<(SharedString, Instant)>,
    /// The open menu's frame (arrow keys work inside it) and its scroll position.
    menu_focus: FocusHandle,
    menu_scroll: SmoothScroll,
    /// The bar below the page (unapplied changes, results) when it outgrows its share of the window.
    bar_scroll: SmoothScroll,
    /// The diff preview inside the outcome card.
    diff_scroll: SmoothScroll,
    /// The open modal dialog's scrollable body.
    modal_scroll: SmoothScroll,
    /// What had focus when a menu was opened from the keyboard, to give it
    /// back when the menu closes.
    menu_opener: Option<FocusHandle>,
    /// The menu was just opened from the keyboard: focus its chosen item.
    menu_autofocus: Cell<bool>,
    /// The sidebar (or rail) as one tab stop: Up and Down change the page.
    nav_focus: FocusHandle,
    /// The same for the sidebar in the drawer.
    drawer_focus: FocusHandle,
    /// The open drawer's frame: Tab stays inside it.
    drawer_trap: FocusHandle,
    /// "Search settings" in the sidebar.
    search: Entity<TextInput>,
    font_filter: Entity<TextInput>,
    ui_font_filter: Entity<TextInput>,
    shell_path: Entity<TextInput>,
    /// The Tabs & panes page's "Programs to start again" (restore.programs).
    restore_programs: Entity<TextInput>,
    /// The Shell page's command line for "Other…" editors (shell.editor).
    editor_command: Entity<TextInput>,
    /// The editors the host has, for the Shell page's Editor dropdown.
    editors: shell::EditorsState,
    /// Environment's "Add a folder" field (shell.path).
    path_entry: Entity<TextInput>,
    file_opener: Entity<TextInput>,
    remote_file_opener: Entity<TextInput>,
    last_remote_opener: Option<String>,
    show_all_fonts: bool,
    show_all_ui_fonts: bool,
    /// The color editor is open (Appearance).
    colors_open: bool,
    /// Padding: one value for all sides, or each side.
    padding_linked: bool,
    /// A narrow window shows a rail; this opens the full sidebar over the page.
    drawer: bool,
    /// Theme gallery target when following the system.
    pub theme_target: ThemeTarget,
    /// The color being edited in the theme editor.
    pub edit_slot: ColorSlot,
    picker: Entity<ColorPicker>,
    /// A color change applied live but not yet written to settings.json:
    /// `(theme_id, slot, color)`.
    pending_color: Option<(String, ColorSlot, Color)>,
    color_save_gen: u64,
    theme_name: Entity<TextInput>,
    /// Modal to create a new custom theme from the current colors.
    create_theme_open: bool,
    create_theme_name: Entity<TextInput>,
    create_theme_error: Option<String>,
    create_theme_modal_focus: FocusHandle,
    create_theme_opener: Option<FocusHandle>,
    create_theme_restore: Option<FocusHandle>,
    /// Shortcut being recorded: the next keystroke binds to this action.
    recording: Option<String>,
    /// What the last recorded shortcut replaced or takes from the shell:
    /// (action it was recorded for, message).
    shortcut_note: Option<(String, String)>,
    plugins: plugins::PluginsPage,
    diag: troubleshooting::DiagPage,
    path: path::PathPage,
    dotfiles: dotfiles::DotfilesPage,
    everywhere: everywhere::EverywhereState,
    agent_hooks: agent_hooks::HooksState,
    aliases: aliases::AliasesPage,
    snippets: snippets::SnippetsPage,
    expansions: expansions::ExpansionsPage,
    prompt: prompt::PromptPage,
    hosts: hosts::HostsPage,
    sync: sync::SyncPage,
    net: network::NetPage,
    shortcuts: shortcuts::ShortcutsPage,
    /// Rows that just got focus from a search result, briefly highlighted.
    highlight: Option<(SharedString, Instant)>,
    /// What was just copied (a path, "about"), to say so for a moment.
    copied: Option<(SharedString, Instant)>,
    /// Backup & reset: non-builtin plugins present in the last imported profile.
    imported_plugins: Vec<String>,
    /// Backup & reset: "Reset…" was clicked once.
    confirm_reset: bool,
    /// Backup & reset: every generation, not only the recent ones.
    gens_expanded: bool,
    /// Backup & reset: the generation whose details are open.
    gen_open: Option<u32>,
    /// Backup & reset: the open generation's name, being edited.
    gen_name: Entity<TextInput>,
    /// Backup & reset: a generation's file changes (`None`: loading).
    gen_diff: Option<(u32, Option<GenDiff>)>,
    toasts: Entity<ToastLayer>,
    /// Focus the search field on the first frame (once its width is known:
    /// a narrow window has it in the closed drawer, so the page keeps focus).
    focus_search_on_open: bool,
    /// goatty's title bar and frame, when it draws them (GNOME).
    chrome: crate::workspace::ChromeState,
    _subs: Vec<Subscription>,
}

impl crate::workspace::Chromed for SettingsWindow {
    fn chrome(&mut self) -> &mut crate::workspace::ChromeState {
        &mut self.chrome
    }
}

impl Focusable for SettingsWindow {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl SettingsWindow {
    fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let font_filter = cx.new(|cx| TextInput::new("Search fonts", "", cx).bare());
        let ui_font_filter = cx.new(|cx| TextInput::new("Search fonts", "", cx).bare());
        let search = cx.new(|cx| TextInput::new("Search settings", "", cx).bare());
        let initial_windows = current_host_is_windows(cx);
        let shell_path = cx.new(|cx| TextInput::new(shell_path_placeholder(initial_windows), "", cx).label("Shell program"));
        let restore_programs = cx.new(|cx| TextInput::new("lazygit, htop", "", cx).label("Programs to start again"));
        let editor_command = cx.new(|cx| TextInput::new("code --wait", "", cx).label("Editor command"));
        let path_entry = cx.new(|cx| TextInput::new(path_entry_placeholder(initial_windows), "", cx).label("Folder to add to PATH"));
        let picker = cx.new(|cx| ColorPicker::new(cx.global::<AppSettings>().colors.get(ColorSlot::Background), cx));
        let theme_name = cx.new(|cx| TextInput::new("Name for a new theme", "", cx).label("Theme name"));
        let create_theme_name = cx.new(|cx| TextInput::new("My theme", "", cx).label("Theme name"));
        let create_theme_modal_focus = cx.focus_handle();
        let opener = cx.global::<AppSettings>().file.value.links.file_opener.clone().unwrap_or_default();
        let file_opener = cx.new(|cx| TextInput::new("code --goto {path}:{line}:{column}", opener, cx).label("Command to open files"));
        let last_remote_opener = cx.global::<AppSettings>().file.value.links.remote_file_opener.clone();
        let remote_opener = last_remote_opener.clone().unwrap_or_default();
        let remote_file_opener = cx.new(|cx| {
            TextInput::new("code --remote ssh-remote+{host} --goto {path}:{line}:{column}", remote_opener, cx)
                .label("Command to open remote files")
        });
        let gen_name = cx.new(|cx| TextInput::new("before trying fish", "", cx).label("Name for this version"));
        let net = network::NetPage::new(cx);
        let mut subs = vec![
            cx.observe_window_activation(window, |_, window, cx| {
                if window.is_window_active() {
                    crate::links::mark_active(cx);
                }
            }),
            cx.subscribe(&gen_name, |this, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    this.save_generation_name(cx);
                }
            }),
            // The colors can change underneath the editor (theme switch,
            // desktop light/dark, outside edits): keep the picker current.
            cx.observe_global::<AppSettings>(|this, cx| {
                this.sync_picker(cx);
                this.sync_remote_opener(cx);
                let committed = cx.global::<AppSettings>().committed_colors;
                if let Some(draft) = this.draft.as_mut()
                    && draft.prompt.sync_to_theme(&committed)
                {
                    cx.notify();
                }
                if this.sync_recording(cx) {
                    cx.notify();
                }
            }),
            cx.subscribe(&font_filter, |_, _, _: &TextInputEvent, cx| cx.notify()),
            cx.subscribe(&ui_font_filter, |_, _, _: &TextInputEvent, cx| cx.notify()),
            cx.subscribe(&search, |this, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    this.open_first_result(cx);
                }
                cx.notify();
            }),
            // Opened before any terminal window was active (`goatty --settings`):
            // pick up the host once there is one.
            cx.observe_global::<HostLinkGlobal>(|this, cx| {
                if this.link.is_none() {
                    this.follow_host_link(cx);
                }
            }),
            cx.subscribe(&picker, |this, _, ev: &ColorPickerEvent, cx| match *ev {
                ColorPickerEvent::Changed(c) => this.color_changed(c, cx),
                ColorPickerEvent::Committed(_) => this.flush_color(cx),
            }),
            // Closing the window right after a change must not lose it.
            cx.on_release(|this, cx| this.flush_color(cx)),
            cx.subscribe(&theme_name, |this, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    this.save_theme_as(cx);
                }
            }),
            cx.subscribe(&create_theme_name, |this, _, ev: &TextInputEvent, cx| match ev {
                TextInputEvent::Changed(_) => {
                    if this.create_theme_error.take().is_some() {
                        cx.notify();
                    }
                }
                TextInputEvent::Submitted(_) => this.submit_create_theme(cx),
            }),
            cx.subscribe(&file_opener, |_, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(text) = ev {
                    let text = text.trim().to_string();
                    AppSettings::update(cx, |s| s.links.file_opener = (!text.is_empty()).then_some(text));
                }
            }),
            cx.subscribe(&remote_file_opener, |_, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(text) = ev {
                    let text = text.trim().to_string();
                    AppSettings::update(cx, |s| s.links.remote_file_opener = (!text.is_empty()).then_some(text));
                }
            }),
            cx.subscribe(&path_entry, |this, _, ev: &TextInputEvent, cx| match ev {
                TextInputEvent::Submitted(text) => {
                    let text = text.clone();
                    this.add_path_entry(&text, cx);
                }
                // The hint under the field follows what's typed.
                _ => cx.notify(),
            }),
            cx.subscribe(&shell_path, |this, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(text) = ev {
                    let text = text.trim().to_string();
                    this.edit_host(cx, |h| h.shell.program = (!text.is_empty()).then_some(text));
                }
            }),
            cx.subscribe(&editor_command, |this, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(text) = ev {
                    let text = text.trim().to_string();
                    this.edit_host(cx, |h| h.shell.editor = (!text.is_empty()).then_some(text));
                }
            }),
            cx.subscribe(&restore_programs, |this, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(text) = ev {
                    let programs = tabs::parse_programs(text);
                    this.edit_host(cx, |h| h.restore.programs = programs);
                }
            }),
        ];
        let mut this = Self {
            focus,
            page: Page::Appearance,
            link: cx.try_global::<HostLinkGlobal>().and_then(|g| g.0.clone()),
            host: None,
            draft: None,
            scope: None,
            link_settings: None,
            pending_machine: None,
            host_error: None,
            busy: false,
            applying: false,
            outcome: None,
            show_diff: false,
            generations: Vec::new(),
            scroll: SmoothScroll::new(),
            nav_scroll: SmoothScroll::new(),
            rail_scroll: SmoothScroll::new(),
            menu: None,
            menu_dismissed: None,
            menu_focus: cx.focus_handle(),
            menu_scroll: SmoothScroll::new(),
            bar_scroll: SmoothScroll::new(),
            diff_scroll: SmoothScroll::new(),
            modal_scroll: SmoothScroll::new(),
            menu_opener: None,
            menu_autofocus: Cell::new(false),
            nav_focus: cx.focus_handle(),
            drawer_focus: cx.focus_handle(),
            drawer_trap: cx.focus_handle(),
            search,
            font_filter,
            ui_font_filter,
            shell_path,
            restore_programs,
            editor_command,
            editors: shell::EditorsState::default(),
            path_entry,
            file_opener,
            remote_file_opener,
            last_remote_opener,
            show_all_fonts: false,
            show_all_ui_fonts: false,
            colors_open: false,
            drawer: false,
            padding_linked: cx.global::<AppSettings>().file.value.terminal.padding.is_uniform(),
            theme_target: if cx.global::<AppSettings>().file.value.theme.follow_system {
                if cx.global::<AppSettings>().system_dark { ThemeTarget::Dark } else { ThemeTarget::Light }
            } else {
                ThemeTarget::Fixed
            },
            edit_slot: ColorSlot::Background,
            picker,
            pending_color: None,
            color_save_gen: 0,
            theme_name,
            create_theme_open: false,
            create_theme_name,
            create_theme_error: None,
            create_theme_modal_focus,
            create_theme_opener: None,
            create_theme_restore: None,
            recording: None,
            shortcut_note: None,
            plugins: plugins::PluginsPage::default(),
            diag: troubleshooting::DiagPage::default(),
            path: path::PathPage::new(cx),
            dotfiles: dotfiles::DotfilesPage::new(cx),
            everywhere: everywhere::EverywhereState::new(cx),
            agent_hooks: agent_hooks::HooksState::default(),
            aliases: aliases::AliasesPage::new(cx),
            snippets: snippets::SnippetsPage::new(cx),
            expansions: expansions::ExpansionsPage::new(cx),
            prompt: prompt::PromptPage::new(cx),
            hosts: hosts::HostsPage::new(cx),
            sync: sync::SyncPage::default(),
            net,
            shortcuts: shortcuts::ShortcutsPage::new(cx),
            highlight: None,
            copied: None,
            imported_plugins: Vec::new(),
            confirm_reset: false,
            gens_expanded: false,
            gen_open: None,
            gen_name,
            gen_diff: None,
            toasts: cx.new(|cx| ToastLayer::secondary(window, cx)),
            focus_search_on_open: false,
            chrome: Default::default(),
            _subs: {
                subs.extend(crate::workspace::observe_chrome(window, cx));
                subs.push(cx.observe_global::<crate::window_effects::WindowEffects>(|_, cx| cx.notify()));
                subs.push(cx.observe_global::<crate::tailnet::TailnetList>(|_, cx| cx.notify()));
                // An exchange brought news: pick or reconcile the scope, show what changed.
                subs.push(cx.observe_global::<crate::shared_sync::Shared>(|this, cx| {
                    this.reconcile_scope(cx);
                    cx.notify();
                }));
                subs.push(cx.observe_global::<crate::command_palette::CommandRegistry>(|this, cx| {
                    let canceled = this.sync_recording(cx);
                    if this.page == Page::Keyboard || canceled {
                        cx.notify();
                    }
                }));
                subs
            },
        };
        this.load_host(cx);
        this.load_plugins(false, cx);
        this.select_slot(ColorSlot::Background, cx);
        this.sync_remote_opener(cx);
        crate::hosts::refresh(cx);
        this
    }

    /// Switch to the host of the active tab of the window the settings
    /// were opened from, unless there are
    /// unapplied changes for the current one.
    fn follow_host_link(&mut self, cx: &mut Context<'_, Self>) {
        let link = cx.try_global::<HostLinkGlobal>().and_then(|g| g.0.clone());
        let same = match (&self.link, &link) {
            (Some(a), Some(b)) => a.same(b),
            (a, b) => a.is_none() && b.is_none(),
        };
        // An install in progress keeps its host until it's over.
        if same
            || self.draft.is_some()
            || self.busy
            || self.applying
            || self.path.has_staged()
            || self.path.applying
            || self.plugins.follow.is_some()
            || self.plugins.batch.is_some()
            || self.plugins.is_loading()
            // Machine values that still have to go to this host.
            || self.pending_machine.is_some()
        {
            return;
        }
        // Keep a pending plugin link only when picking up the first host on
        // startup (`None -> Some`); switching between real hosts drops it so a
        // link never hops hosts on its own.
        let pending_link = if self.link.is_none() && link.is_some() { self.plugins.pending_link.take() } else { None };
        self.link = link;
        let windows = self.host_is_windows();
        self.shell_path.update(cx, |input, cx| input.set_placeholder(shell_path_placeholder(windows), cx));
        self.path_entry.update(cx, |input, cx| input.set_placeholder(path_entry_placeholder(windows), cx));
        self.host = None;
        self.scope = None;
        self.link_settings = None;
        self.pending_machine = None;
        self.host_error = None;
        self.outcome = None;
        self.imported_plugins.clear();
        self.generations.clear();
        self.gen_open = None;
        self.gen_diff = None;
        self.plugins = plugins::PluginsPage::default();
        self.plugins.pending_link = pending_link;
        self.diag = troubleshooting::DiagPage::default();
        self.net.reset();
        self.path.reset();
        self.dotfiles.reset();
        self.everywhere.reset();
        self.agent_hooks.reset();
        self.editors = shell::EditorsState::default();
        self.load_host(cx);
        self.load_plugins(false, cx);
        match self.page {
            Page::Troubleshooting => self.load_diagnostics(cx),
            Page::Network => self.load_net(cx),
            Page::Environment => self.load_path_report(cx),
            Page::Dotfiles => self.load_dotfiles(false, cx),
            Page::Shell => {
                self.load_everywhere(cx);
                self.load_editors(cx);
            }
            Page::Tabs => self.load_agent_hooks(cx),
            _ => {}
        }
        cx.notify();
    }

    /// Show `page` from its top, with its sub-views closed.
    pub fn go(&mut self, page: Page, cx: &mut Context<'_, Self>) {
        if self.page != page {
            self.scroll.reset();
            self.plugins.detail = None;
            self.plugins.clear_review();
            self.plugins.pending_link = None;
            self.prompt.sub = prompt::Sub::Main;
            self.prompt.dialog = None;
            self.everywhere.dialog = false;
            self.close_path_edit_modal(cx);
        }
        self.page = page;
        self.menu = None;
        self.drawer = false;
        self.recording = None;
        match page {
            Page::Plugins => self.load_plugins(false, cx),
            Page::Aliases => {
                self.load_plugins(false, cx);
                // For the aliases the user's own shell defines.
                if self.dotfiles.status.is_none() {
                    self.load_dotfiles(false, cx);
                }
            }
            Page::Hosts => crate::hosts::refresh(cx),
            Page::Network => {
                self.load_net(cx);
                crate::hosts::refresh(cx);
            }
            Page::Snippets | Page::Expansions => {
                if let Some(link) = &self.link {
                    crate::snippets::ensure(link, cx);
                }
            }
            Page::Troubleshooting => self.load_diagnostics(cx),
            Page::Environment => self.load_path_report(cx),
            Page::Dotfiles => self.load_dotfiles(false, cx),
            // What the host's .zshenv has now (the user may have edited it).
            Page::Shell => {
                self.load_everywhere(cx);
                self.load_editors(cx);
            }
            // What the coding agents' configs have now.
            Page::Tabs => self.load_agent_hooks(cx),
            _ => {}
        }
        cx.notify();
    }

    /// Open (or close) the dropdown `id` with the mouse. `trigger` gets focus
    /// back when Esc closes the menu, even if it was reached with Tab.
    pub fn toggle_menu(&mut self, id: SharedString, trigger: gpui::FocusHandle, cx: &mut Context<'_, Self>) {
        let just_closed = self.menu_dismissed.take().is_some_and(|(d, at)| d == id && at.elapsed() < Duration::from_millis(300));
        let open = !(just_closed || self.menu.as_ref() == Some(&id));
        self.menu_scroll.reset();
        self.menu_opener = open.then_some(trigger);
        self.menu = open.then_some(id);
        cx.notify();
    }

    /// Open the dropdown `id` with the keyboard (Enter and Space close it
    /// again, Down only opens), and move focus into it.
    pub fn open_menu_from_key(&mut self, id: SharedString, toggle: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.menu.as_ref() == Some(&id) {
            if toggle {
                self.close_menu(window, cx);
            }
            return;
        }
        self.menu_scroll.reset();
        self.menu_opener = window.focused(cx);
        self.menu = Some(id.clone());
        if id == "font" {
            // The font list starts with its filter.
            let filter = self.font_filter.focus_handle(cx);
            window.focus(&filter, cx);
        } else if id == "ui-font" {
            let filter = self.ui_font_filter.focus_handle(cx);
            window.focus(&filter, cx);
        } else {
            self.menu_autofocus.set(true);
        }
        cx.notify();
    }

    /// Close the open menu, giving focus back to what opened it.
    pub fn close_menu(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.menu = None;
        self.menu_autofocus.set(false);
        let back = self.menu_opener.take().unwrap_or_else(|| self.focus.clone());
        window.focus(&back, cx);
        cx.notify();
    }

    /// A mouse-down outside the open menu closes it.
    pub fn dismiss_menu(&mut self, cx: &mut Context<'_, Self>) {
        self.menu_opener = None;
        if let Some(id) = self.menu.take() {
            self.menu_dismissed = Some((id, Instant::now()));
            cx.notify();
        }
    }

    // ---- Themes -----------------------------------------------------------------

    /// Point the current gallery target at theme `id`.
    pub fn choose_theme(&mut self, id: String, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        let target = self.theme_target;
        AppSettings::update(cx, |s| match target {
            ThemeTarget::Fixed => s.theme.name = id,
            ThemeTarget::Light => s.theme.light = id,
            ThemeTarget::Dark => s.theme.dark = id,
        });
        self.select_slot(self.edit_slot, cx);
    }

    /// Edit `slot`: open its current color in the picker.
    pub fn select_slot(&mut self, slot: ColorSlot, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        self.edit_slot = slot;
        let color = cx.global::<AppSettings>().colors.get(slot);
        let refs = contrast_refs(slot, &cx.global::<AppSettings>().colors);
        self.picker.update(cx, |p, cx| {
            p.open(color, cx);
            p.set_contrast(refs, cx);
        });
        cx.notify();
    }

    /// The colors changed under the picker: follow them.
    fn sync_picker(&mut self, cx: &mut Context<'_, Self>) {
        let color = cx.global::<AppSettings>().colors.get(self.edit_slot);
        let refs = contrast_refs(self.edit_slot, &cx.global::<AppSettings>().colors);
        self.picker.update(cx, |p, cx| {
            p.sync(color, cx);
            p.set_contrast(refs, cx);
        });
        cx.notify();
    }

    fn sync_remote_opener(&mut self, cx: &mut Context<'_, Self>) {
        let links = &cx.global::<AppSettings>().file.value.links;
        let off = matches!(links.remote_files, goatty_config::RemoteFileOpen::Fetch | goatty_config::RemoteFileOpen::Copy);
        let configured = links.remote_file_opener.clone();
        let changed = configured != self.last_remote_opener;
        self.remote_file_opener.update(cx, |i, cx| {
            i.set_disabled(off, cx);
            if changed {
                let next = configured.as_deref().unwrap_or("");
                if i.text() != next {
                    i.set_text(next.to_string(), cx);
                }
            }
        });
        self.last_remote_opener = configured;
    }

    /// The picker moved to `color`: show it live, and save it once the changes stop.
    fn color_changed(&mut self, color: Color, cx: &mut Context<'_, Self>) {
        let slot = self.edit_slot;
        let theme_id = active_theme_id(cx);
        self.pending_color = Some((theme_id.clone(), slot, color));
        AppSettings::preview(cx, |s| s.theme.set_override(&theme_id, slot, Some(color)));
        self.color_save_gen += 1;
        let generation = self.color_save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(COLOR_SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.color_save_gen == generation {
                    this.flush_color(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Write a live color change to settings.json.
    fn flush_color(&mut self, cx: &mut App) {
        if let Some((theme_id, slot, color)) = self.pending_color.take() {
            AppSettings::update(cx, |s| s.theme.set_override(&theme_id, slot, Some(color)));
        }
    }

    pub fn revert_color(&mut self, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        let slot = self.edit_slot;
        let theme_id = active_theme_id(cx);
        AppSettings::update(cx, |s| s.theme.set_override(&theme_id, slot, None));
        self.select_slot(slot, cx);
    }

    pub fn reset_colors(&mut self, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        let theme_id = active_theme_id(cx);
        AppSettings::update(cx, |s| s.theme.clear_overrides(&theme_id));
        self.select_slot(self.edit_slot, cx);
    }

    /// Write `app.colors` as a new user theme named `name`, clear the source
    /// theme's unsaved overrides, and switch the active theme slot to it.
    fn save_current_colors_as_theme(&mut self, name: &str, cx: &mut Context<'_, Self>) -> std::io::Result<std::path::PathBuf> {
        self.flush_color(cx);
        let app = cx.global::<AppSettings>();
        if app.env_overrides.contains(&"GOATTY_THEME") {
            return Err(std::io::Error::other("GOATTY_THEME is set for this run; unset it to switch to a new custom theme"));
        }
        let (lib, colors) = (app.themes.clone(), app.colors);
        let source_id = active_theme_id(cx);
        let system_dark = app.system_dark;
        let id = lib.unique_id(name);
        let path = lib.save(&id, name, &colors)?;
        AppSettings::reload_themes(cx);
        let mut target = ThemeTarget::Fixed;
        AppSettings::update(cx, |s| {
            s.theme.clear_overrides(&source_id);
            target =
                if s.theme.follow_system { if system_dark { ThemeTarget::Dark } else { ThemeTarget::Light } } else { ThemeTarget::Fixed };
            match target {
                ThemeTarget::Fixed => s.theme.name = id.clone(),
                ThemeTarget::Light => s.theme.light = id.clone(),
                ThemeTarget::Dark => s.theme.dark = id.clone(),
            }
        });
        self.theme_target = target;
        self.select_slot(self.edit_slot, cx);
        Ok(path)
    }

    /// Save the colors on screen as a new user theme and switch to it.
    pub fn save_theme_as(&mut self, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        if cx.global::<AppSettings>().env_overrides.contains(&"GOATTY_THEME") {
            toast::show(
                cx,
                Toast::info("Active theme is set by GOATTY_THEME")
                    .body("Unset GOATTY_THEME to switch to and edit a new custom theme.")
                    .key("theme.save"),
            );
            return;
        }
        let name = self.theme_name.read(cx).text().trim().to_string();
        if name.is_empty() {
            toast::show(cx, Toast::warning("Give the new theme a name first").key("theme.save"));
            return;
        }
        match self.save_current_colors_as_theme(&name, cx) {
            Ok(path) => {
                self.theme_name.update(cx, |i, cx| i.set_text("", cx));
                toast::show(
                    cx,
                    Toast::success(format!("Saved the theme \u{201c}{name}\u{201d}")).body(path.display().to_string()).key("theme.save"),
                );
            }
            Err(e) => {
                toast::show(cx, Toast::error("Couldn't save the theme").body(e.to_string()).key("theme.save"));
            }
        }
    }

    /// Open the dialog to create a new custom theme from the current colors.
    pub fn open_create_theme_modal(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        if cx.global::<AppSettings>().env_overrides.contains(&"GOATTY_THEME") {
            toast::show_in(
                window,
                cx,
                Toast::info("Active theme is set by GOATTY_THEME")
                    .body("Unset GOATTY_THEME to create and edit a custom theme.")
                    .key("theme.save"),
            );
            return;
        }
        self.create_theme_opener = window.focused(cx);
        self.create_theme_error = None;
        self.create_theme_name.update(cx, |i, cx| i.set_text("", cx));
        self.create_theme_open = true;
        window.focus(&self.create_theme_name.focus_handle(cx), cx);
        cx.notify();
    }

    pub fn close_create_theme_modal(&mut self, cx: &mut Context<'_, Self>) {
        self.create_theme_open = false;
        self.create_theme_error = None;
        self.create_theme_restore = self.create_theme_opener.take();
        cx.notify();
    }

    pub fn submit_create_theme(&mut self, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        let name = self.create_theme_name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.create_theme_error = Some("Give the new theme a name.".into());
            cx.notify();
            return;
        }
        match self.save_current_colors_as_theme(&name, cx) {
            Ok(path) => {
                self.colors_open = true;
                self.create_theme_open = false;
                self.create_theme_error = None;
                self.create_theme_name.update(cx, |i, cx| i.set_text("", cx));
                self.create_theme_restore = self.create_theme_opener.take();
                toast::show(
                    cx,
                    Toast::success(format!("Created the theme \u{201c}{name}\u{201d}")).body(path.display().to_string()).key("theme.save"),
                );
                cx.notify();
            }
            Err(e) => {
                self.create_theme_error = Some(e.to_string());
                cx.notify();
            }
        }
    }

    /// Write the colors on screen into the active user theme.
    pub fn update_theme(&mut self, id: String, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        let app = cx.global::<AppSettings>();
        let (lib, colors) = (app.themes.clone(), app.colors);
        let Some(entry) = lib.get(&id).filter(|t| t.user) else { return };
        match lib.save(&id, &entry.name, &colors) {
            Ok(_) => {
                AppSettings::reload_themes(cx);
                AppSettings::update(cx, |s| s.theme.clear_overrides(&id));
                toast::show(cx, Toast::success(format!("Updated the theme \u{201c}{}\u{201d}", entry.name)).key("theme.save"));
            }
            Err(e) => {
                toast::show(cx, Toast::error("Couldn't save the theme").body(e.to_string()).key("theme.save"));
            }
        }
    }

    /// Delete a user theme; settings pointing at it fall back to the defaults.
    pub fn delete_theme(&mut self, id: String, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        let lib = cx.global::<AppSettings>().themes.clone();
        match lib.delete(&id) {
            Ok(_) => {
                AppSettings::reload_themes(cx);
                let d = goatty_config::ThemeSettings::default();
                AppSettings::update(cx, |s| {
                    s.theme.clear_overrides(&id);
                    // A user theme may have replaced a built-in of the same id:
                    // then the built-in is back and the setting can stay.
                    if goatty_config::find_theme(&id).is_none() {
                        if s.theme.name == id {
                            s.theme.name = d.name.clone();
                        }
                        if s.theme.light == id {
                            s.theme.light = d.light.clone();
                        }
                        if s.theme.dark == id {
                            s.theme.dark = d.dark.clone();
                        }
                    }
                });
                self.select_slot(self.edit_slot, cx);
                toast::show(cx, Toast::success(format!("Deleted the theme \u{201c}{id}\u{201d}")).key("theme.delete"));
            }
            Err(e) => {
                toast::show(cx, Toast::error("Couldn't delete the theme").body(e.to_string()).key("theme.delete"));
            }
        }
    }

    /// Import color schemes (base16, iTerm2, Windows Terminal, goatty) as
    /// user themes and switch to the first.
    pub fn import_theme(&mut self, cx: &mut Context<'_, Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import color schemes".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = this.update(cx, |view, cx| {
                let (mut imported, mut failed) = (Vec::new(), Vec::new());
                let mut first = None;
                for path in paths {
                    match crate::commands::import_theme_file(&path) {
                        Ok(saved) => {
                            for (id, name, format) in saved {
                                imported.push(format!("\u{201c}{name}\u{201d} ({format})"));
                                first.get_or_insert(id);
                            }
                        }
                        Err(e) => failed.push(format!("{}: {e}", path.display())),
                    }
                }
                AppSettings::reload_themes(cx);
                if let Some(id) = first {
                    view.choose_theme(id, cx);
                }
                toast::show(cx, theme_import_toast(&imported, &failed));
                cx.notify();
            });
        })
        .detach();
    }

    pub fn open_themes_folder(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(dir) = goatty_config::themes::themes_dir() {
            let _ = std::fs::create_dir_all(&dir);
            cx.open_with_system(&dir);
        }
    }

    /// The host settings being shown: the draft, else what the host has.
    pub fn host_value(&self) -> Option<&HostSettings> {
        self.draft.as_ref().or(self.host.as_ref().map(|h| &h.loaded.value))
    }

    fn close(&mut self, _: &CloseSettings, window: &mut Window, _cx: &mut Context<'_, Self>) {
        window.remove_window();
    }

    fn dismiss_notifications(&mut self, _: &DismissNotifications, _: &mut Window, cx: &mut Context<'_, Self>) {
        toast::dismiss_all(cx);
    }

    fn press_notification_button(&mut self, _: &PressNotificationButton, window: &mut Window, cx: &mut Context<'_, Self>) {
        // Deferred: the button's code may open or update this window.
        window.defer(cx, |window, cx| {
            toast::press_primary(window, cx);
        });
    }

    fn focus_next_control(&mut self, _: &FocusNextControl, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_focus(true, window, cx);
    }

    fn focus_prev_control(&mut self, _: &FocusPrevControl, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.move_focus(false, window, cx);
    }

    /// Tab and Shift+Tab. A dialog, an open menu or the drawer keeps focus to itself.
    fn move_focus(&mut self, forward: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        let trap = if self.menu.is_some() {
            Some(self.menu_focus.clone())
        } else if self.create_theme_open {
            Some(self.create_theme_modal_focus.clone())
        } else if self.aliases_modal_open() {
            Some(self.aliases.modal_focus.clone())
        } else if self.snippets_modal_open() {
            Some(self.snippets.modal_focus.clone())
        } else if self.expansions_modal_open() {
            Some(self.expansions.modal_focus.clone())
        } else if self.prompt_modal_open() {
            Some(self.prompt.modal_focus.clone())
        } else if self.shortcuts_modal_open() {
            Some(self.shortcuts.modal_focus.clone())
        } else if self.everywhere_modal_open() {
            Some(self.everywhere.modal_focus.clone())
        } else if self.path_modal_open() {
            Some(self.path.modal_focus.clone())
        } else if self.drawer && f32::from(window.viewport_size().width) < chrome::RAIL_BELOW {
            Some(self.drawer_trap.clone())
        } else {
            None
        };
        let before = window.focused(cx);
        let step = |window: &mut Window, cx: &mut Context<'_, Self>| {
            if forward {
                window.focus_next(cx);
            } else {
                window.focus_prev(cx);
            }
        };
        step(window, cx);
        let Some(trap) = trap else { return };
        // Past the end: GPUI's tab order wraps around the whole window, so keep
        // going until it comes back in, at the other end of the trap.
        for _ in 0..TRAP_STEPS {
            if trap.contains_focused(window, cx) {
                return;
            }
            step(window, cx);
        }
        // Nothing in the trap can take focus: stay where we were.
        if let Some(before) = before {
            window.focus(&before, cx);
        }
    }

    /// A dialog is open: the page and sidebar behind it aren't reachable.
    fn dialog_open(&self) -> bool {
        self.create_theme_open
            || self.aliases_modal_open()
            || self.snippets_modal_open()
            || self.expansions_modal_open()
            || self.prompt_modal_open()
            || self.shortcuts_modal_open()
            || self.everywhere_modal_open()
            || self.path_modal_open()
    }

    /// `/` or Ctrl+F: focus the settings search, with its text selected so
    /// typing starts a new query. In a narrow window it opens the drawer.
    fn focus_search(&mut self, _: &FocusSearch, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.menu.is_some() || self.dialog_open() {
            return;
        }
        if f32::from(window.viewport_size().width) < chrome::RAIL_BELOW {
            self.drawer = true;
        }
        window.focus(&self.search.focus_handle(cx), cx);
        self.search.update(cx, |i, cx| i.select_all_text(cx));
        cx.notify();
    }

    /// Ctrl+PageDown / Ctrl+PageUp: the next or previous page.
    fn step_page(&mut self, delta: isize, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.dialog_open() {
            return;
        }
        let at = Page::ALL.iter().position(|p| *p == self.page).unwrap_or(0);
        let Some(next) = at.checked_add_signed(delta).and_then(|i| Page::ALL.get(i)).copied() else { return };
        self.search.update(cx, |i, cx| i.set_text("", cx));
        self.go(next, cx);
        window.focus(&self.focus, cx);
    }

    fn next_page(&mut self, _: &NextPage, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.step_page(1, window, cx);
    }

    fn prev_page(&mut self, _: &PrevPage, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.step_page(-1, window, cx);
    }

    /// (Re)load the host settings and generations off the UI thread.
    pub fn load_host(&mut self, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else {
            self.host_error = Some("No host to configure.".into());
            return;
        };
        self.busy = true;
        cx.spawn(async move |this, cx| {
            let result =
                cx.background_executor().spawn(async move { link.get().map(|s| (s, link.generations().unwrap_or_default())) }).await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                match result {
                    Ok((snap, gens)) => {
                        // The host's issues are about its file; re-parsing what it
                        // sent can only add "unknown key" ones (a newer daemon).
                        let loaded = store::parse::<HostSettings>(&snap.json);
                        let mut issues = snap.issues;
                        for i in loaded.issues.iter().map(ToString::to_string) {
                            if !issues.contains(&i) {
                                issues.push(i);
                            }
                        }
                        let program = loaded.value.shell.program.clone().unwrap_or_default();
                        view.shell_path.update(cx, |input, cx| input.set_text(program, cx));
                        let before = view.host.as_ref().map(|h| h.issues.clone());
                        view.link_settings = Some(loaded.value.clone());
                        if !view.scope_is_link(cx) {
                            // Another scope is shown: it only needed this host's machine values.
                            if let Some(v) = view.scoped_view(cx) {
                                view.host = Some(v);
                            }
                            view.generations = gens;
                            view.host_error = None;
                            view.sync_prompt_inputs(cx);
                            cx.notify();
                            return;
                        }
                        if view.draft.as_ref() == Some(&loaded.value) {
                            view.draft = None;
                        }
                        // Only the machine values that didn't make it are still to apply.
                        // Only for the host it was meant for, and not over a newer draft.
                        if let Some((for_link, patch)) = view.pending_machine.take()
                            && view.link.as_ref().is_some_and(|l| l.same(&for_link))
                            && view.draft.is_none()
                        {
                            let mut flat = goatty_config::shared::flatten(&goatty_config::shared::sparse(&loaded.value));
                            for (p, v) in patch {
                                match v {
                                    Some(v) => flat.insert(p, v),
                                    None => flat.remove(&p),
                                };
                            }
                            let draft = store::parse::<HostSettings>(&goatty_config::shared::unflatten(&flat).to_string()).value;
                            view.draft = (draft != loaded.value).then_some(draft);
                        }
                        view.host = Some(HostView { loaded, issues, env_overrides: snap.env_overrides, generation: snap.generation });
                        if view.pending_machine.is_none() && !view.busy {
                            view.applying = false;
                        }
                        if let Some(before) = before {
                            view.announce_host_issues(&before, cx);
                        }
                        view.generations = gens;
                        view.host_error = None;
                        view.sync_prompt_inputs(cx);
                        view.path_host_changed(cx);
                        view.dotfiles_host_changed(cx);
                        view.everywhere_host_changed(cx);
                        view.pick_scope(cx);
                    }
                    Err(e) => {
                        view.host_error = Some(format!("{e:#}"));
                        view.applying = false;
                        // Without the host's file there's nothing to put them back on: say which
                        // machine values didn't make it, rather than holding on to them.
                        if let Some((_, patch)) = view.pending_machine.take() {
                            let values: Vec<String> = patch
                                .iter()
                                .map(|(p, v)| match v {
                                    Some(v) => format!("{} = {v}", goatty_config::shared::display_path(p)),
                                    None => format!("{} back to its default", goatty_config::shared::display_path(p)),
                                })
                                .collect();
                            let line = format!("⚠ Not saved on this host: {}. Set them again once it answers.", values.join(", "));
                            match view.outcome.as_mut() {
                                Some(o) => o.lines.push(line),
                                None => {
                                    view.outcome =
                                        Some(Outcome { ok: false, lines: vec![line], diff: Vec::new(), reload: false, warn: false })
                                }
                            }
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Change the draft host settings (not while an apply is on its way:
    /// that change would be lost when it lands).
    pub fn edit_host(&mut self, cx: &mut Context<'_, Self>, f: impl FnOnce(&mut HostSettings)) {
        if self.applying {
            toast::show(cx, Toast::info("Applying the last change…").body("Change more once it's done.").key("settings.busy"));
            return;
        }
        let Some(base) = self.host_value().cloned() else { return };
        let mut draft = base;
        f(&mut draft);
        self.draft = match &self.host {
            Some(h) if h.loaded.value == draft => None,
            _ => Some(draft),
        };
        self.outcome = None;
        self.show_diff = false;
        cx.notify();
    }

    fn draft_json(&self) -> Option<String> {
        let unknown = self.host.as_ref().map(|h| h.loaded.unknown.clone()).unwrap_or_default();
        self.draft.as_ref().map(|d| store::to_json(d, &unknown))
    }

    /// Ask the host what applying the draft would change.
    pub fn preview(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(why) = self.preview_unavailable(cx) {
            self.outcome = Some(Outcome { ok: false, lines: vec![why], diff: Vec::new(), reload: false, warn: false });
            cx.notify();
            return;
        }
        self.send_draft(false, cx);
    }

    /// Validate, activate and save the draft on the host.
    pub fn apply(&mut self, cx: &mut Context<'_, Self>) {
        self.send_draft(true, cx);
    }

    fn send_draft(&mut self, apply: bool, cx: &mut Context<'_, Self>) {
        // One request at a time: a second would overwrite the first's outcome.
        if self.applying {
            toast::show(cx, Toast::info("Still working on the last request").body("Try again once it's done.").key("settings.busy"));
            return;
        }
        // Through the shared config, unless the scope is a host's own file.
        if apply && self.apply_scoped(cx) {
            return;
        }
        let (Some(link), Some(json)) = (self.link.clone(), self.draft_json()) else { return };
        self.busy = true;
        // Preview or Apply: either blocks a second request and edits until it's back.
        self.applying = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { link.set(json, apply) }).await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.applying = false;
                match result {
                    Ok(a) => {
                        let mut lines = Vec::new();
                        let changed = a.applied && !a.diff.is_empty();
                        if a.applied {
                            lines.push(match a.generation {
                                Some(g) if changed => {
                                    format!("Applied as generation {g}. New sessions use it; reload running shells to use it there too.")
                                }
                                Some(g) => format!("Applied. The shell configuration didn't change (generation {g})."),
                                None => "Applied.".into(),
                            });
                        } else if a.diff.is_empty() {
                            lines.push("No change to the generated shell configuration.".into());
                        } else {
                            lines.push(format!("{} generated file(s) would change.", a.diff.len()));
                        }
                        // A preview lists what the host couldn't use; after an apply the
                        // host's reload announces new problems in a toast (`announce_host_issues`).
                        if !a.applied {
                            lines.extend(a.issues.iter().map(|i| format!("⚠ {i}")));
                        }
                        view.show_diff = !apply;
                        view.outcome = Some(Outcome { ok: true, lines, diff: a.diff, reload: changed, warn: false });
                        if a.applied {
                            view.draft = None;
                            view.load_host(cx);
                            // A plugin switched on or off brings or takes its commands.
                            crate::plugin_commands::refresh(cx);
                            crate::snippets::refresh(cx);
                        }
                    }
                    Err(e) => {
                        view.outcome =
                            Some(Outcome { ok: false, lines: vec![format!("{e:#}")], diff: Vec::new(), reload: false, warn: false })
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub fn discard(&mut self, cx: &mut Context<'_, Self>) {
        self.draft = None;
        self.pending_machine = None;
        self.outcome = None;
        self.show_diff = false;
        self.imported_plugins.clear();
        if let Some(h) = &self.host {
            let program = h.loaded.value.shell.program.clone().unwrap_or_default();
            self.shell_path.update(cx, |input, cx| input.set_text(program, cx));
        }
        self.sync_prompt_inputs(cx);
        // Membership may have changed while the draft blocked reconciliation.
        self.leave_unavailable_scope(cx);
        cx.notify();
    }

    /// Ask the host's running managed shells to restart with the active
    /// generation. The result is a toast; the offer in the bar is answered.
    pub fn reload_shells(&mut self, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        if self.outcome.as_ref().is_some_and(|o| o.reload) {
            self.outcome = None;
            cx.notify();
        }
        crate::app::reload_shells_on(link, cx);
    }

    pub fn rollback(&mut self, generation: u32, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        let title = match self.generations.iter().find(|g| g.entry.number == generation).and_then(|g| g.entry.name.as_deref()) {
            Some(name) => format!("Generation {generation} (\u{201c}{name}\u{201d})"),
            None => format!("Generation {generation}"),
        };
        self.busy = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { link.rollback(Some(generation)) }).await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.outcome = Some(match result {
                    Ok(_) => Outcome {
                        ok: true,
                        lines: vec![format!(
                            "{title} is active again, with its settings. New sessions use it; reload running shells to use it there too."
                        )],
                        diff: Vec::new(),
                        reload: true,
                        warn: false,
                    },
                    Err(e) => Outcome { ok: false, lines: vec![format!("{e:#}")], diff: Vec::new(), reload: false, warn: false },
                });
                view.draft = None;
                view.load_host(cx);
                // A rollback can switch plugins on or off: their commands too.
                crate::plugin_commands::refresh(cx);
                crate::snippets::refresh(cx);
            });
        })
        .detach();
    }

    /// Export client + host settings to a file the user picks.
    pub fn export_profile(&mut self, cx: &mut Context<'_, Self>) {
        let client = cx.global::<AppSettings>().file.value.clone();
        let Some(host) = self.host.as_ref().map(|h| h.loaded.value.clone()) else { return };
        let dir = dirs_home();
        let rx = cx.prompt_for_new_path(&dir, Some("goatty-profile.json"));
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let text = goatty_config::profile::export(&client, &host);
            let result = std::fs::write(&path, text);
            cx.update(|cx| {
                let t = match result {
                    Ok(()) => Toast::success("Exported the profile").body(path.display().to_string()),
                    Err(e) => Toast::error(format!("Couldn't write {}", path.display())).body(e.to_string()),
                };
                toast::show(cx, t.key("profile.export"));
            });
        })
        .detach();
    }

    /// Import a profile: client settings apply now; host settings become a
    /// draft to preview and apply.
    pub fn import_profile(&mut self, cx: &mut Context<'_, Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: Some("Import goatty profile".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(path) = paths.into_iter().next() else { return };
            let parsed = std::fs::read_to_string(&path).map_err(|e| e.to_string()).and_then(|t| goatty_config::profile::import(&t));
            let _ = this.update(cx, |view, cx| {
                match parsed {
                    Ok((client, host)) => {
                        let mut lines = vec![format!("Imported {}.", path.display())];
                        if let Some(c) = client {
                            lines.extend(c.issues.iter().map(|i| format!("⚠ client: {i}")));
                            AppSettings::set(cx, c.value);
                            lines.push("Appearance, shortcuts and workspace settings are applied.".into());
                        }
                        if let Some(h) = host {
                            lines.extend(h.issues.iter().map(|i| format!("⚠ host: {i}")));
                            let imported_plugins: Vec<String> = if view.host_value().is_some() {
                                h.value.plugins.keys().filter(|id| goatty_shell::builtins::get(id).is_none()).cloned().collect()
                            } else {
                                Vec::new()
                            };
                            view.edit_host(cx, |d| *d = h.value);
                            view.sync_prompt_inputs(cx);
                            lines.push("Shell, prompt and history settings are staged: preview and apply them below.".into());
                            view.imported_plugins = imported_plugins;
                            if !view.imported_plugins.is_empty() {
                                let missing = view.missing_imported_plugins();
                                if !missing.is_empty() {
                                    if view.plugins.catalog.is_some() {
                                        lines.push(format!(
                                            "This profile uses {} plugin(s) not installed here ({}): review and install them below.",
                                            missing.len(),
                                            missing.join(", ")
                                        ));
                                    } else {
                                        lines.push(format!(
                                            "This profile uses {} plugin(s) ({}): checking which ones need installing.",
                                            missing.len(),
                                            missing.join(", ")
                                        ));
                                        view.load_plugins(false, cx);
                                    }
                                }
                            }
                        }
                        view.outcome = Some(Outcome { ok: true, lines, diff: Vec::new(), reload: false, warn: false });
                    }
                    Err(e) => {
                        view.outcome = Some(Outcome {
                            ok: false,
                            lines: vec![format!("Not imported: {e}")],
                            diff: Vec::new(),
                            reload: false,
                            warn: false,
                        })
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }
}

// ---- Callbacks for controls ------------------------------------------------------------

/// Callback editing the client settings (applied and saved immediately).
fn client(f: impl Fn(&mut goatty_config::ClientSettings) + 'static) -> impl Fn(&mut Window, &mut App) + 'static {
    move |_, cx| AppSettings::update(cx, &f)
}

/// A bool setting's default in a built-in plugin's manifest.
fn builtin_bool_default(id: &str, key: &str) -> bool {
    goatty_shell::builtins::get(id)
        .and_then(|b| b.manifest().setting(key))
        .and_then(|s| s.default.as_ref())
        .and_then(serde_json::Value::as_bool)
        .unwrap_or(false)
}

impl SettingsWindow {
    /// Callback acting on the window itself.
    /// [`act`](Self::act) for a button in the result card that closes it:
    /// focus first goes back to the page, so a keyboard user isn't left on a
    /// button that is gone.
    pub(super) fn act_closing_outcome(
        &self,
        cx: &Context<'_, Self>,
        f: impl Fn(&mut Self, &mut Context<'_, Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |window, cx| {
            let _ = this.update(cx, |view, cx| {
                crate::ui::focus::hand_over(&view.focus, crate::ui::focus::Handover::FirstOnPage, window, cx);
                f(view, cx);
            });
        }
    }

    pub(super) fn act(
        &self,
        cx: &Context<'_, Self>,
        f: impl Fn(&mut Self, &mut Context<'_, Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let _ = this.update(cx, |view, cx| f(view, cx));
        }
    }

    /// Click handler showing another page.
    pub(super) fn listener_go(&self, cx: &Context<'_, Self>, page: Page) -> impl Fn(&gpui::ClickEvent, &mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, _, cx| {
            let _ = this.update(cx, |v, cx| v.go(page, cx));
        }
    }

    /// Callback editing the draft host settings.
    fn host(&self, cx: &Context<'_, Self>, f: impl Fn(&mut HostSettings) + 'static) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let _ = this.update(cx, |view, cx| view.edit_host(cx, &f));
        }
    }

    /// Callback turning one of goatty's built-in plugins on or off.
    fn toggle_plugin(&self, cx: &Context<'_, Self>, id: &'static str) -> impl Fn(&mut Window, &mut App) + 'static {
        self.host(cx, move |h| {
            let on = h.plugin_enabled(id);
            h.edit_plugin(id, |p| p.enabled = !on);
        })
    }

    /// Callback flipping a bool setting of a built-in plugin.
    fn toggle_plugin_bool(&self, cx: &Context<'_, Self>, id: &'static str, key: &'static str) -> impl Fn(&mut Window, &mut App) + 'static {
        self.host(cx, move |h| {
            let on = h.plugin_bool(id, key, builtin_bool_default(id, key));
            h.edit_plugin(id, |p| {
                if on == builtin_bool_default(id, key) {
                    p.settings.insert(key.into(), (!on).into());
                } else {
                    p.settings.remove(key);
                }
            });
        })
    }
}

fn active_theme_id(cx: &App) -> String {
    let app = cx.global::<AppSettings>();
    app.client.theme.active_id(app.system_dark).to_string()
}

fn shell_path_placeholder(windows: bool) -> &'static str {
    if windows { r"C:\Program Files\nu\bin\nu.exe" } else { "/usr/bin/nu" }
}

fn path_entry_placeholder(windows: bool) -> &'static str {
    if windows { r"~\bin or C:\tools\bin" } else { "~/bin or /opt/tool/bin" }
}

fn dirs_home() -> std::path::PathBuf {
    goatty_shell::dirs::Dirs::home_dir().unwrap_or_else(|| if cfg!(windows) { r"C:\".into() } else { "/".into() })
}

/// Connection-or-local, for the window: set once by `app::run`.
pub fn set_host_link(cx: &mut App, link: Option<HostLink>) {
    cx.set_global(HostLinkGlobal(link));
}

/// What the picker compares `slot`'s color with, from the theme's colors.
fn contrast_refs(slot: ColorSlot, colors: &goatty_config::ThemeColors) -> Vec<ContrastRef> {
    slot.contrast_checks()
        .into_iter()
        .map(|c| ContrastRef {
            label: c.against.label().into(),
            color: colors.get(c.against),
            edited_is_text: c.edited_is_text,
            min: c.min,
        })
        .collect()
}

/// The toast after importing color schemes: what was imported, what wasn't.
fn theme_import_toast(imported: &[String], failed: &[String]) -> Toast {
    let n = imported.len();
    let themes = |n: usize| if n == 1 { "1 theme".to_string() } else { format!("{n} themes") };
    let body = imported.iter().chain(failed).cloned().collect::<Vec<_>>().join("\n");
    let t = match (n, failed.len()) {
        (0, 0) => Toast::warning("No color schemes found in the chosen files"),
        (_, 0) => Toast::success(format!("Imported {}", themes(n))),
        (0, 1) => Toast::error("Couldn't import the color scheme"),
        (0, f) => Toast::error(format!("Couldn't import {f} color schemes")),
        (_, f) => Toast::warning(format!("Imported {}, {f} failed", themes(n))),
    };
    t.body(body).key("theme.import")
}
