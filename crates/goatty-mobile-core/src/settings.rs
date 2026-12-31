//! Settings: the parts of goatty's own `settings.json` that mean something on
//! a phone, in the same format, and `mobile.json` for what only a phone has.

use std::path::{Path, PathBuf};

use goatty_config::{
    ClientSettings, CtrlBackspace, CtrlDelete, CursorShape, LinkClick, LocalEcho, MiddleClick, Padding, PasteConfirm, ProgramCopy,
    Renderer, RightClick, ThemeColors, ThemeLibrary,
};
use goatty_config::{CloseRunning, HostColor, NotifyWhen, PaneSettings, TabActivity, TabBarShow, TabSettings, TabStyle};
use goatty_term::input::KeyOptions;
use goatty_term::{CursorKind, Palette};
use serde::{Deserialize, Serialize};

use crate::files;
use crate::keybar::KeyLayout;
use crate::theme::UiColors;

/// How the soft keyboard's text gets to the terminal.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum InputMode {
    /// Every key at once, without suggestions.
    #[default]
    Direct,
    /// The keyboard composes at the cursor; finished words are sent.
    Composing,
    /// A text field of its own, sent as a whole.
    Composer,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum Cursor {
    #[default]
    Block,
    Bar,
    Underline,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum ConfirmPaste {
    Never,
    /// Hidden characters, commands that run at once, `curl … | sh`.
    #[default]
    Suspicious,
    /// Those, and everything with more than one line.
    Multiline,
}

/// What programs may do with the clipboard (OSC 52).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum ProgramClipboard {
    /// Copy, and say so.
    #[default]
    Notify,
    Quiet,
    Deny,
}

/// Show typed characters before the host echoes them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum Prediction {
    /// On slow links.
    #[default]
    Auto,
    Always,
    Never,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum CtrlBackspaceSends {
    #[default]
    EscBackspace,
    CtrlW,
    CtrlH,
}

/// What a two-finger tap does, and a mouse's right button.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum MenuClick {
    /// The terminal's menu; programs that use the mouse get the click.
    #[default]
    Menu,
    /// The menu, in programs that use the mouse too.
    Always,
    /// Copy the selection, or paste without one.
    Paste,
    Off,
}

/// How a mouse opens links.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum LinkMouse {
    #[default]
    CtrlClick,
    Click,
    Off,
}

/// What a tap on a link does.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum LinkTap {
    /// Show where it goes, with buttons.
    #[default]
    Ask,
    Open,
    Off,
}

/// How the tabs look.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum TabLook {
    #[default]
    Modern,
    Compact,
    /// A list at the side. Only in wide windows; elsewhere it's `Modern`.
    Sidebar,
}

/// What marks a tab that isn't on screen.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum TabMark {
    /// A command finished.
    #[default]
    Finished,
    Output,
    Off,
}

/// Closing a pane or a tab with a program in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum CloseBusy {
    #[default]
    Ask,
    Detach,
    Close,
}

/// When a notification comes.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum NotifyRule {
    Never,
    /// While another app is in front.
    #[default]
    Unfocused,
    /// While the pane isn't on screen.
    Background,
    Always,
}

/// How old a session may be for the app to open right in it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum ResumeWithin {
    Never,
    Hour,
    #[default]
    HalfDay,
    Day,
    Always,
}

impl ResumeWithin {
    pub fn seconds(self) -> u64 {
        match self {
            Self::Never => 0,
            Self::Hour => 3600,
            Self::HalfDay => 12 * 3600,
            Self::Day => 24 * 3600,
            Self::Always => u64::MAX,
        }
    }
}

/// Opening a session that another window has the size of.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum SizeOnOpen {
    #[default]
    Watch,
    Take,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum DataSaver {
    /// On metered networks.
    #[default]
    Auto,
    On,
    Off,
}

/// How long connections stay open after leaving the app.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum KeepAlive {
    QuarterHour,
    #[default]
    Hour,
    FourHours,
    /// Until the user disconnects.
    Always,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum AppLock {
    #[default]
    Off,
    OnOpen,
    AfterMinute,
    AfterFive,
    AfterFifteen,
}

/// Everything the settings screen shows. Read and written as a whole.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct Settings {
    // goatty's own
    pub theme: String,
    pub follow_system: bool,
    pub theme_light: String,
    pub theme_dark: String,
    /// The name of an imported font; `None`: the bundled one.
    pub font: Option<String>,
    /// Imported fonts to look in for what the font doesn't have.
    pub font_fallbacks: Vec<String>,
    pub line_height: f32,
    /// Around the terminal, in density-independent pixels.
    pub padding: f32,
    pub ligatures: bool,
    pub cursor: Cursor,
    pub cursor_blink: bool,
    pub confirm_paste: ConfirmPaste,
    /// Copy as soon as a selection is made.
    pub auto_copy: bool,
    pub clear_after_copy: bool,
    pub program_clipboard: ProgramClipboard,
    pub prediction: Prediction,
    pub ctrl_backspace: CtrlBackspaceSends,
    pub ctrl_delete_alt_d: bool,
    /// Lines per wheel step.
    pub scroll_lines: u32,
    /// Percent.
    pub touchpad_speed: u32,
    pub menu_click: MenuClick,
    /// The middle mouse button pastes.
    pub middle_click_pastes: bool,
    pub link_mouse: LinkMouse,
    // the phone's
    pub font_size: f32,
    pub input_mode: InputMode,
    /// Android: ask the keyboard app to learn nothing. It then also keeps its
    /// clipboard to itself.
    pub incognito_keyboard: bool,
    pub link_tap: LinkTap,
    /// Open the composer when a coding agent comes to the front.
    pub composer_for_agents: bool,
    /// Between two repeats of a held key.
    pub key_repeat_ms: u32,
    pub haptics: bool,
    pub key_height: f32,
    /// Hide the key bar while a hardware keyboard is attached.
    pub hide_bar_with_keyboard: bool,
    pub keep_screen_on: bool,
    pub pinch_zoom: bool,
    /// Swipe left or right in the terminal for the next session.
    pub swipe_sessions: bool,
    pub volume_keys_resize: bool,
    /// The composer adds an Enter when it sends.
    pub composer_enter: bool,
    /// Drawing times and link numbers over the terminal.
    pub show_stats: bool,
    // tabs and panes (goatty's own)
    pub tab_look: TabLook,
    /// The tab bar hides with a single tab.
    pub hide_single_tab: bool,
    pub tab_icons: bool,
    pub mark_bell: bool,
    pub mark_activity: TabMark,
    pub sidebar_width: f32,
    pub sidebar_collapsed: bool,
    /// How much panes without focus fade, in percent.
    pub dim_inactive: u32,
    pub close_busy: CloseBusy,
    /// A new floating pane's size, in percent of the tab.
    pub floating_width: u32,
    pub floating_height: u32,
    // notifications (goatty's own)
    pub notify_in_app: NotifyRule,
    pub notify_system: NotifyRule,
    pub notify_waiting: bool,
    pub notify_done: bool,
    pub notify_programs: bool,
    // start, size, network and privacy: the phone's
    pub resume: ResumeWithin,
    /// The workspace to open instead of the start screen, by its id.
    pub pinned: Option<String>,
    pub swipe_panes: bool,
    pub size_on_open: SizeOnOpen,
    /// 0: as many as fit.
    pub min_columns: u32,
    pub data_saver: DataSaver,
    /// Saved hosts that lead to the same goattyd are shown as one.
    pub merge_ways: bool,
    pub keep_alive: KeepAlive,
    pub app_lock: AppLock,
    pub hide_in_switcher: bool,
    pub block_screenshots: bool,
    /// Notifications say on the lock screen what they're about.
    pub lock_screen_text: bool,
}

impl From<NotifyWhen> for NotifyRule {
    fn from(w: NotifyWhen) -> Self {
        match w {
            NotifyWhen::Never => Self::Never,
            NotifyWhen::Unfocused => Self::Unfocused,
            NotifyWhen::Background => Self::Background,
            NotifyWhen::Always => Self::Always,
        }
    }
}

impl From<NotifyRule> for NotifyWhen {
    fn from(w: NotifyRule) -> Self {
        match w {
            NotifyRule::Never => Self::Never,
            NotifyRule::Unfocused => Self::Unfocused,
            NotifyRule::Background => Self::Background,
            NotifyRule::Always => Self::Always,
        }
    }
}

fn percent(share: f32) -> u32 {
    (share * 100.0).round() as u32
}

/// Only when it's another percentage, so a finer value from a file stays.
fn set_percent(share: &mut f32, to: u32, least: f32, most: f32) {
    if percent(*share) != to {
        *share = (to as f32 / 100.0).clamp(least, most);
    }
}

pub const MIN_FONT_SIZE: f32 = 6.0;
pub const MAX_FONT_SIZE: f32 = 48.0;

/// `mobile.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mobile {
    pub font_size: f32,
    pub input_mode: InputMode,
    /// Android: ask the keyboard app to learn nothing. It then also keeps its
    /// clipboard to itself.
    pub incognito_keyboard: bool,
    pub link_tap: LinkTap,
    /// Open the composer when a coding agent comes to the front.
    pub composer_for_agents: bool,
    /// Between two repeats of a held key.
    pub key_repeat_ms: u32,
    pub haptics: bool,
    pub key_height: f32,
    pub hide_bar_with_keyboard: bool,
    pub keep_screen_on: bool,
    pub pinch_zoom: bool,
    pub swipe_sessions: bool,
    pub volume_keys_resize: bool,
    pub composer_enter: bool,
    pub show_stats: bool,
    pub resume: ResumeWithin,
    pub pinned: Option<String>,
    pub swipe_panes: bool,
    pub size_on_open: SizeOnOpen,
    pub min_columns: u32,
    pub data_saver: DataSaver,
    pub merge_ways: bool,
    /// The saved hosts to try first, one for a computer at most.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub first_ways: Vec<String>,
    pub keep_alive: KeepAlive,
    pub app_lock: AppLock,
    pub hide_in_switcher: bool,
    pub block_screenshots: bool,
    pub lock_screen_text: bool,
    /// Only kept once it was changed, or a better one of ours would never arrive.
    #[serde(rename = "key_bar", skip_serializing_if = "KeyLayout::untouched")]
    pub keys: KeyLayout,
}

/// Where the key bar was kept at first, changed or not.
#[derive(Default, Deserialize)]
#[serde(default)]
struct Before {
    keys: Option<KeyLayout>,
}

impl Default for Mobile {
    fn default() -> Self {
        Self {
            font_size: 12.0,
            input_mode: InputMode::default(),
            incognito_keyboard: false,
            link_tap: LinkTap::default(),
            composer_for_agents: false,
            key_repeat_ms: 50,
            haptics: true,
            key_height: 44.0,
            hide_bar_with_keyboard: true,
            keep_screen_on: false,
            pinch_zoom: true,
            swipe_sessions: true,
            volume_keys_resize: false,
            composer_enter: true,
            show_stats: false,
            resume: ResumeWithin::default(),
            pinned: None,
            swipe_panes: true,
            size_on_open: SizeOnOpen::default(),
            min_columns: 0,
            data_saver: DataSaver::default(),
            merge_ways: true,
            first_ways: vec![],
            keep_alive: KeepAlive::default(),
            app_lock: AppLock::default(),
            hide_in_switcher: true,
            block_screenshots: false,
            lock_screen_text: false,
            keys: KeyLayout::default(),
        }
    }
}

/// A theme to pick from.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ThemeChoice {
    pub id: String,
    pub name: String,
    pub dark: bool,
    pub background: u32,
    pub foreground: u32,
    pub accent: u32,
    /// The 16 ANSI colors.
    pub ansi: Vec<u32>,
    /// The user's own, to change or delete.
    pub own: bool,
}

pub struct Store {
    pub(crate) dir: PathBuf,
    pub(crate) client: ClientSettings,
    pub(crate) unknown: Vec<goatty_config::store::Unknown>,
    pub mobile: Mobile,
    pub(crate) themes: ThemeLibrary,
    system_dark: bool,
}

impl Store {
    pub fn load(dir: &Path) -> Self {
        let file = dir.join("settings.json");
        let mut loaded = goatty_config::store::load::<ClientSettings>(&file);
        if !file.exists() {
            // More lines on a small screen than the desktop's 1.25 gives.
            loaded.value.font.line_height = 1.15;
        }
        let mut mobile: Mobile = files::load(&dir.join("mobile.json"));
        if let Some(keys) = files::load::<Before>(&dir.join("mobile.json")).keys
            && !keys.was_ours()
        {
            mobile.keys = keys;
        }
        if let Err(e) = mobile.keys.check() {
            log::warn!("key bar: {e}; using the default");
            mobile.keys = KeyLayout::default();
        }
        Self {
            client: loaded.value,
            unknown: loaded.unknown,
            mobile,
            themes: ThemeLibrary::load(&dir.join("themes")),
            system_dark: true,
            dir: dir.to_path_buf(),
        }
    }

    pub fn save(&self) -> Result<(), String> {
        goatty_config::store::save(&self.dir.join("settings.json"), &self.client, &self.unknown)
            .and_then(|_| files::save(&self.dir.join("mobile.json"), &self.mobile))
            .map_err(|e| format!("Couldn't save the settings: {e}"))
    }

    /// True if that changes the colors.
    pub fn set_system_dark(&mut self, dark: bool) -> bool {
        std::mem::replace(&mut self.system_dark, dark) != dark && self.client.theme.follow_system
    }

    pub(crate) fn colors(&self) -> ThemeColors {
        self.themes.resolve(&self.client.theme, self.system_dark).0
    }

    pub fn ui_colors(&self) -> UiColors {
        UiColors::from_theme(&self.colors())
    }

    pub fn palette(&self) -> Palette {
        Palette::from_rgb_list(&self.colors().to_vec(), true).unwrap_or_default()
    }

    pub fn themes(&self) -> Vec<ThemeChoice> {
        let color = |c: goatty_config::Color| 0xff00_0000 | c.0;
        let choice = |t: goatty_config::ThemeEntry| ThemeChoice {
            dark: t.colors.is_dark(),
            background: color(t.colors.background),
            foreground: color(t.colors.foreground),
            accent: color(t.colors.accent()),
            ansi: t.colors.ansi.iter().map(|&c| color(c)).collect(),
            own: t.user,
            id: t.id,
            name: t.name,
        };
        self.themes.all().into_iter().map(choice).collect()
    }

    pub fn cursor(&self) -> CursorKind {
        match self.client.terminal.cursor_shape {
            CursorShape::Block => CursorKind::Block,
            CursorShape::Bar => CursorKind::Beam,
            CursorShape::Underline => CursorKind::Underline,
        }
    }

    pub fn local_echo(&self) -> LocalEcho {
        self.client.ssh.local_echo
    }

    pub fn key_options(&self) -> KeyOptions {
        crate::input::options(self.client.keyboard.ctrl_backspace, self.client.keyboard.ctrl_delete)
    }

    pub fn confirm_paste(&self) -> PasteConfirm {
        self.client.paste.confirm
    }

    pub fn program_copy(&self) -> ProgramCopy {
        self.client.clipboard.programs
    }

    /// Whether tabs mark the bell, and what else they mark.
    pub fn view_marks(&self) -> (bool, TabMark) {
        let view = self.view();
        (view.mark_bell, view.mark_activity)
    }

    pub fn client(&self) -> &ClientSettings {
        &self.client
    }

    /// A host's color: the one chosen for it, else from its name.
    pub fn host_color(&self, name: &str) -> u32 {
        self.host_color_or(None, name)
    }

    /// The same, unless the host keeps a color for every goatty.
    pub fn host_color_or(&self, shared: Option<HostColor>, name: &str) -> u32 {
        match shared.or_else(|| self.client.tabs.host_color(name)).unwrap_or_else(|| HostColor::automatic(name)) {
            HostColor::Ansi(n) => 0xff00_0000 | self.colors().ansi[usize::from(n) % 16].0,
            HostColor::Custom(c) => 0xff00_0000 | c.0,
        }
    }

    /// `ansi`: one of the theme's colors; `None`: from its name again.
    pub fn set_host_color(&mut self, name: &str, ansi: Option<u8>) {
        self.client.tabs.set_host_color(name, ansi.map(HostColor::Ansi));
    }

    /// `names` are one computer: those without a color of their own get the
    /// one it has already. True if that changes anything.
    pub fn match_host_colors(&mut self, names: &[String]) -> bool {
        let tabs = &mut self.client.tabs;
        let Some(first) = names.first() else { return false };
        let color = names.iter().find_map(|n| tabs.host_color(n)).unwrap_or_else(|| HostColor::automatic(first));
        let mut changed = false;
        for name in names {
            if tabs.host_color(name).is_none() && HostColor::automatic(name) != color {
                tabs.set_host_color(name, Some(color));
                changed = true;
            }
        }
        changed
    }

    pub fn max_download(&self) -> u64 {
        self.client.links.remote_max_bytes()
    }

    pub fn scroll_lines(&self) -> u32 {
        self.client.mouse.scroll_lines.max(1)
    }

    /// The goatty action a hardware keyboard's chord runs.
    pub fn action_for(&self, chord: &str) -> Option<String> {
        goatty_config::keys::action_for(chord, &self.client.keybindings)
    }

    pub fn view(&self) -> Settings {
        let (c, m) = (&self.client, &self.mobile);
        Settings {
            theme: c.theme.name.clone(),
            follow_system: c.theme.follow_system,
            theme_light: c.theme.light.clone(),
            theme_dark: c.theme.dark.clone(),
            font: c.font.family.clone(),
            font_fallbacks: c.font.fallbacks.clone(),
            line_height: c.font.line_height,
            padding: c.terminal.padding.left,
            ligatures: c.terminal.renderer == Renderer::Shaped,
            cursor: match c.terminal.cursor_shape {
                CursorShape::Block => Cursor::Block,
                CursorShape::Bar => Cursor::Bar,
                CursorShape::Underline => Cursor::Underline,
            },
            cursor_blink: c.terminal.cursor_blink,
            confirm_paste: match c.paste.confirm {
                PasteConfirm::Never => ConfirmPaste::Never,
                PasteConfirm::Suspicious => ConfirmPaste::Suspicious,
                PasteConfirm::Multiline => ConfirmPaste::Multiline,
            },
            auto_copy: c.selection.auto_copy,
            clear_after_copy: c.selection.clear_after_copy,
            program_clipboard: match c.clipboard.programs {
                ProgramCopy::Notify => ProgramClipboard::Notify,
                ProgramCopy::Quiet => ProgramClipboard::Quiet,
                ProgramCopy::Deny => ProgramClipboard::Deny,
            },
            prediction: match c.ssh.local_echo {
                LocalEcho::Auto => Prediction::Auto,
                LocalEcho::Always => Prediction::Always,
                LocalEcho::Never => Prediction::Never,
            },
            ctrl_backspace: match c.keyboard.ctrl_backspace {
                CtrlBackspace::EscBackspace => CtrlBackspaceSends::EscBackspace,
                CtrlBackspace::CtrlW => CtrlBackspaceSends::CtrlW,
                CtrlBackspace::CtrlH => CtrlBackspaceSends::CtrlH,
            },
            ctrl_delete_alt_d: c.keyboard.ctrl_delete == CtrlDelete::AltD,
            scroll_lines: c.mouse.scroll_lines,
            touchpad_speed: c.mouse.touchpad_speed.into(),
            menu_click: match c.mouse.right_click {
                RightClick::Menu => MenuClick::Menu,
                RightClick::Always => MenuClick::Always,
                RightClick::Paste => MenuClick::Paste,
                RightClick::Off => MenuClick::Off,
            },
            middle_click_pastes: c.paste.middle_click != MiddleClick::Off,
            link_mouse: match c.links.open_on {
                LinkClick::CtrlClick => LinkMouse::CtrlClick,
                LinkClick::Click => LinkMouse::Click,
                LinkClick::Off => LinkMouse::Off,
            },
            font_size: m.font_size,
            input_mode: m.input_mode,
            incognito_keyboard: m.incognito_keyboard,
            link_tap: m.link_tap,
            composer_for_agents: m.composer_for_agents,
            key_repeat_ms: m.key_repeat_ms,
            haptics: m.haptics,
            key_height: m.key_height,
            hide_bar_with_keyboard: m.hide_bar_with_keyboard,
            keep_screen_on: m.keep_screen_on,
            pinch_zoom: m.pinch_zoom,
            swipe_sessions: m.swipe_sessions,
            volume_keys_resize: m.volume_keys_resize,
            composer_enter: m.composer_enter,
            show_stats: m.show_stats,
            tab_look: match c.tabs.style {
                TabStyle::Modern => TabLook::Modern,
                TabStyle::Compact => TabLook::Compact,
                TabStyle::Vertical => TabLook::Sidebar,
            },
            hide_single_tab: c.tabs.show == TabBarShow::Multiple,
            tab_icons: c.tabs.icons,
            mark_bell: c.tabs.mark_bell,
            mark_activity: match c.tabs.mark_activity {
                TabActivity::Finished => TabMark::Finished,
                TabActivity::Output => TabMark::Output,
                TabActivity::Off => TabMark::Off,
            },
            sidebar_width: c.tabs.sidebar_width,
            sidebar_collapsed: c.tabs.sidebar_collapsed,
            dim_inactive: percent(c.panes.dim_inactive),
            close_busy: match c.panes.close_running {
                CloseRunning::Ask => CloseBusy::Ask,
                CloseRunning::Detach => CloseBusy::Detach,
                CloseRunning::Close => CloseBusy::Close,
            },
            floating_width: percent(c.panes.floating_width),
            floating_height: percent(c.panes.floating_height),
            notify_in_app: c.notifications.in_app.into(),
            notify_system: c.notifications.system.into(),
            notify_waiting: c.notifications.agent_waiting,
            notify_done: c.notifications.agent_done,
            notify_programs: c.notifications.programs,
            resume: m.resume,
            pinned: m.pinned.clone(),
            swipe_panes: m.swipe_panes,
            size_on_open: m.size_on_open,
            min_columns: m.min_columns,
            data_saver: m.data_saver,
            merge_ways: m.merge_ways,
            keep_alive: m.keep_alive,
            app_lock: m.app_lock,
            hide_in_switcher: m.hide_in_switcher,
            block_screenshots: m.block_screenshots,
            lock_screen_text: m.lock_screen_text,
        }
    }

    pub fn apply(&mut self, s: Settings) {
        use goatty_config::store::Document;
        let c = &mut self.client;
        c.theme.name = s.theme;
        c.theme.follow_system = s.follow_system;
        c.theme.light = s.theme_light;
        c.theme.dark = s.theme_dark;
        c.font.family = s.font;
        c.font.fallbacks = s.font_fallbacks;
        c.font.line_height = s.line_height;
        if c.terminal.padding.left != s.padding {
            c.terminal.padding = Padding::all(s.padding);
        }
        c.terminal.renderer = if s.ligatures { Renderer::Shaped } else { Renderer::Glyphs };
        c.terminal.cursor_shape = match s.cursor {
            Cursor::Block => CursorShape::Block,
            Cursor::Bar => CursorShape::Bar,
            Cursor::Underline => CursorShape::Underline,
        };
        c.terminal.cursor_blink = s.cursor_blink;
        c.paste.confirm = match s.confirm_paste {
            ConfirmPaste::Never => PasteConfirm::Never,
            ConfirmPaste::Suspicious => PasteConfirm::Suspicious,
            ConfirmPaste::Multiline => PasteConfirm::Multiline,
        };
        c.selection.auto_copy = s.auto_copy;
        c.selection.clear_after_copy = s.clear_after_copy;
        c.clipboard.programs = match s.program_clipboard {
            ProgramClipboard::Notify => ProgramCopy::Notify,
            ProgramClipboard::Quiet => ProgramCopy::Quiet,
            ProgramClipboard::Deny => ProgramCopy::Deny,
        };
        c.ssh.local_echo = match s.prediction {
            Prediction::Auto => LocalEcho::Auto,
            Prediction::Always => LocalEcho::Always,
            Prediction::Never => LocalEcho::Never,
        };
        c.keyboard.ctrl_backspace = match s.ctrl_backspace {
            CtrlBackspaceSends::EscBackspace => CtrlBackspace::EscBackspace,
            CtrlBackspaceSends::CtrlW => CtrlBackspace::CtrlW,
            CtrlBackspaceSends::CtrlH => CtrlBackspace::CtrlH,
        };
        c.keyboard.ctrl_delete = if s.ctrl_delete_alt_d { CtrlDelete::AltD } else { CtrlDelete::Standard };
        c.mouse.scroll_lines = s.scroll_lines;
        c.mouse.touchpad_speed = s.touchpad_speed.min(1000) as u16;
        c.mouse.right_click = match s.menu_click {
            MenuClick::Menu => RightClick::Menu,
            MenuClick::Always => RightClick::Always,
            MenuClick::Paste => RightClick::Paste,
            MenuClick::Off => RightClick::Off,
        };
        // There's no primary selection on a phone: both mean the clipboard.
        if s.middle_click_pastes != (c.paste.middle_click != MiddleClick::Off) {
            c.paste.middle_click = if s.middle_click_pastes { MiddleClick::Primary } else { MiddleClick::Off };
        }
        c.links.open_on = match s.link_mouse {
            LinkMouse::CtrlClick => LinkClick::CtrlClick,
            LinkMouse::Click => LinkClick::Click,
            LinkMouse::Off => LinkClick::Off,
        };
        c.tabs.style = match s.tab_look {
            TabLook::Modern => TabStyle::Modern,
            TabLook::Compact => TabStyle::Compact,
            TabLook::Sidebar => TabStyle::Vertical,
        };
        c.tabs.show = if s.hide_single_tab { TabBarShow::Multiple } else { TabBarShow::Always };
        (c.tabs.icons, c.tabs.mark_bell) = (s.tab_icons, s.mark_bell);
        c.tabs.mark_activity = match s.mark_activity {
            TabMark::Finished => TabActivity::Finished,
            TabMark::Output => TabActivity::Output,
            TabMark::Off => TabActivity::Off,
        };
        c.tabs.sidebar_width = s.sidebar_width.clamp(TabSettings::MIN_SIDEBAR_WIDTH, TabSettings::MAX_SIDEBAR_WIDTH);
        c.tabs.sidebar_collapsed = s.sidebar_collapsed;
        set_percent(&mut c.panes.dim_inactive, s.dim_inactive, 0.0, PaneSettings::MAX_DIM);
        c.panes.close_running = match s.close_busy {
            CloseBusy::Ask => CloseRunning::Ask,
            CloseBusy::Detach => CloseRunning::Detach,
            CloseBusy::Close => CloseRunning::Close,
        };
        let (least, most) = (PaneSettings::MIN_FLOATING_SIZE, PaneSettings::MAX_FLOATING_SIZE);
        set_percent(&mut c.panes.floating_width, s.floating_width, least, most);
        set_percent(&mut c.panes.floating_height, s.floating_height, least, most);
        c.notifications.in_app = s.notify_in_app.into();
        c.notifications.system = s.notify_system.into();
        c.notifications.agent_waiting = s.notify_waiting;
        c.notifications.agent_done = s.notify_done;
        c.notifications.programs = s.notify_programs;
        for issue in c.validate() {
            log::info!("settings: {issue:?}");
        }
        let m = &mut self.mobile;
        m.font_size = s.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        m.input_mode = s.input_mode;
        m.incognito_keyboard = s.incognito_keyboard;
        m.link_tap = s.link_tap;
        m.composer_for_agents = s.composer_for_agents;
        m.key_repeat_ms = s.key_repeat_ms.clamp(20, 200);
        m.haptics = s.haptics;
        m.key_height = s.key_height.clamp(32.0, 72.0);
        m.hide_bar_with_keyboard = s.hide_bar_with_keyboard;
        m.keep_screen_on = s.keep_screen_on;
        m.pinch_zoom = s.pinch_zoom;
        m.swipe_sessions = s.swipe_sessions;
        m.volume_keys_resize = s.volume_keys_resize;
        m.composer_enter = s.composer_enter;
        m.show_stats = s.show_stats;
        m.resume = s.resume;
        m.pinned = s.pinned;
        m.swipe_panes = s.swipe_panes;
        m.size_on_open = s.size_on_open;
        m.min_columns = s.min_columns.min(400);
        m.data_saver = s.data_saver;
        m.merge_ways = s.merge_ways;
        m.keep_alive = s.keep_alive;
        m.app_lock = s.app_lock;
        m.hide_in_switcher = s.hide_in_switcher;
        m.block_screenshots = s.block_screenshots;
        m.lock_screen_text = s.lock_screen_text;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn settings_survive_a_restart() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path());
        let first = store.view();
        store.apply(first.clone());
        assert_eq!(store.view(), first, "reading and writing back changes nothing");
        let changed = Settings {
            theme: "nord".into(),
            ligatures: !first.ligatures,
            cursor: Cursor::Underline,
            confirm_paste: ConfirmPaste::Never,
            program_clipboard: ProgramClipboard::Deny,
            prediction: Prediction::Always,
            ctrl_backspace: CtrlBackspaceSends::CtrlW,
            ctrl_delete_alt_d: true,
            font_size: 99.0,
            input_mode: InputMode::Composer,
            incognito_keyboard: true,
            haptics: false,
            menu_click: MenuClick::Paste,
            middle_click_pastes: false,
            link_mouse: LinkMouse::Click,
            link_tap: LinkTap::Open,
            font_fallbacks: vec!["Noto Sans JP".into()],
            padding: 10.0,
            tab_look: TabLook::Sidebar,
            hide_single_tab: true,
            tab_icons: false,
            mark_bell: false,
            mark_activity: TabMark::Output,
            sidebar_width: 300.0,
            sidebar_collapsed: true,
            dim_inactive: 35,
            close_busy: CloseBusy::Detach,
            floating_width: 60,
            floating_height: 55,
            notify_in_app: NotifyRule::Never,
            notify_system: NotifyRule::Always,
            notify_waiting: false,
            notify_done: false,
            notify_programs: false,
            resume: ResumeWithin::Day,
            pinned: Some("main".into()),
            swipe_panes: false,
            size_on_open: SizeOnOpen::Take,
            min_columns: 100,
            data_saver: DataSaver::On,
            merge_ways: false,
            keep_alive: KeepAlive::Always,
            app_lock: AppLock::AfterFive,
            hide_in_switcher: false,
            block_screenshots: true,
            lock_screen_text: true,
            ..first
        };
        store.apply(changed.clone());
        store.save().unwrap();
        assert_eq!(Store::load(dir.path()).view(), Settings { font_size: MAX_FONT_SIZE, ..changed });
    }

    #[test]
    fn a_theme_colors_terminal_and_app() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path());
        assert!(store.themes().len() > 5);
        for theme in store.themes() {
            store.apply(Settings { theme: theme.id.clone(), follow_system: false, ..store.view() });
            let ui = store.ui_colors();
            assert_eq!(ui.dark, theme.dark, "{}", theme.id);
            assert_eq!(0xff00_0000 | store.palette().background.to_u32(), theme.background);
            assert_eq!(ui.terminal.len(), 21);
        }
    }

    #[test]
    fn hosts_have_colors() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path());
        let own = store.host_color("prod");
        assert_eq!(own, store.host_color("prod"));
        store.set_host_color("prod", Some(1));
        assert_eq!(store.host_color("prod"), 0xff00_0000 | store.colors().ansi[1].0);
        store.set_host_color("prod", None);
        assert_eq!(store.host_color("prod"), own);
    }

    #[test]
    fn one_computer_has_one_color() {
        let dir = tempfile::tempdir().unwrap();
        let mut store = Store::load(dir.path());
        let own = store.host_color("dev");
        let other = (0..).map(|i| format!("host{i}")).find(|n| store.host_color(n) != own).unwrap();
        let both = ["dev".to_string(), other.clone()];
        assert!(store.match_host_colors(&both));
        assert_eq!((store.host_color("dev"), store.host_color(&other)), (own, own));
        assert!(!store.match_host_colors(&both), "nothing left to do");
        // The second one's was picked before they were known to be the same.
        store.set_host_color("dev", None);
        store.set_host_color(&other, Some(9));
        assert!(store.match_host_colors(&both));
        assert_eq!(store.host_color("dev"), store.host_color(&other));
        // Two that were picked stay.
        store.set_host_color("dev", Some(1));
        assert!(!store.match_host_colors(&both));
        assert_ne!(store.host_color("dev"), store.host_color(&other));
    }

    #[test]
    fn only_a_changed_key_bar_is_kept() {
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("mobile.json");
        let mut old = KeyLayout::default();
        old.forget("snippets");
        let write = |keys: &KeyLayout| std::fs::write(&file, serde_json::json!({ "keys": keys, "font_size": 20 }).to_string()).unwrap();
        write(&old);
        let store = Store::load(dir.path());
        assert_eq!(store.mobile.keys, KeyLayout::default(), "it never was changed");
        store.save().unwrap();
        assert!(!std::fs::read_to_string(&file).unwrap().contains("key_bar"));
        // One the user made comes along, and ours without a key stays that way.
        old.rows[0].keys.truncate(3);
        write(&old);
        let store = Store::load(dir.path());
        assert_eq!(store.mobile.keys, old);
        store.save().unwrap();
        assert_eq!(Store::load(dir.path()).mobile.keys, old);
        let mut store = Store::load(dir.path());
        store.mobile.keys = KeyLayout::default();
        store.mobile.keys.forget("snippets");
        store.save().unwrap();
        assert_ne!(Store::load(dir.path()).mobile.keys, KeyLayout::default());
    }

    #[test]
    fn a_broken_key_bar_falls_back() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("mobile.json"),
            r#"{"keys":{"rows":[{"keys":[{"label":"x","action":{"do":"key","key":"nope-x"}}]}]},"font_size":20}"#,
        )
        .unwrap();
        let store = Store::load(dir.path());
        assert_eq!(store.mobile.keys, KeyLayout::default());
        assert_eq!(store.mobile.font_size, 20.0, "the rest is kept");
    }
}
