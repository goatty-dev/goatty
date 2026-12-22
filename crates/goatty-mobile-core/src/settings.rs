//! Settings: the parts of goatty's own `settings.json` that mean something on
//! a phone, in the same format, and `mobile.json` for what only a phone has.

use std::path::{Path, PathBuf};

use goatty_config::{
    ClientSettings, CtrlBackspace, CtrlDelete, CursorShape, LinkClick, LocalEcho, MiddleClick, Padding, PasteConfirm, ProgramCopy,
    Renderer, RightClick, ThemeColors, ThemeLibrary,
};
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
}

pub const MIN_FONT_SIZE: f32 = 6.0;
pub const MAX_FONT_SIZE: f32 = 48.0;

/// `mobile.json`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Mobile {
    pub font_size: f32,
    pub input_mode: InputMode,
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
    pub keys: KeyLayout,
}

impl Default for Mobile {
    fn default() -> Self {
        Self {
            font_size: 12.0,
            input_mode: InputMode::default(),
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
}

pub struct Store {
    dir: PathBuf,
    client: ClientSettings,
    unknown: Vec<goatty_config::store::Unknown>,
    pub mobile: Mobile,
    themes: ThemeLibrary,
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

    fn colors(&self) -> ThemeColors {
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
        for issue in c.validate() {
            log::info!("settings: {issue:?}");
        }
        let m = &mut self.mobile;
        m.font_size = s.font_size.clamp(MIN_FONT_SIZE, MAX_FONT_SIZE);
        m.input_mode = s.input_mode;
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
            haptics: false,
            menu_click: MenuClick::Paste,
            middle_click_pastes: false,
            link_mouse: LinkMouse::Click,
            link_tap: LinkTap::Open,
            font_fallbacks: vec!["Noto Sans JP".into()],
            padding: 10.0,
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
