//! The row of keys above the soft keyboard: its layout, and modifiers that
//! stay down for the next key.

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

use crate::input::KeyMods;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum Modifier {
    Ctrl,
    Alt,
    Shift,
    /// Super, Windows or Command.
    Logo,
}

/// What a key on the bar does.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Enum)]
#[serde(tag = "do", rename_all = "snake_case")]
pub enum KeyAction {
    /// A key or chord as goatty's shortcuts are written: `escape`, `ctrl-c`,
    /// `shift-tab`, `f5`, `|`.
    Key { key: String },
    /// Text, typed as it is; a line break is Enter.
    Text { text: String },
    /// Holds a modifier for the next key.
    Modifier { modifier: Modifier },
    /// The arrow stick: tap a side, or hold and drag.
    Arrows,
    /// Something the app does ([`APP_ACTIONS`]), by goatty's action names
    /// where goatty has the action too.
    App { action: String },
}

/// Another action a long press offers.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct KeyVariant {
    pub label: String,
    pub action: KeyAction,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct BarKey {
    pub label: String,
    pub action: KeyAction,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub variants: Vec<KeyVariant>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize, uniffi::Record)]
pub struct KeyRow {
    pub keys: Vec<BarKey>,
}

/// An extra row while one of these programs is in the foreground.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct ProgramRow {
    pub programs: Vec<String>,
    pub keys: Vec<BarKey>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct KeyLayout {
    /// Always there.
    pub rows: Vec<KeyRow>,
    /// Shown after swiping up.
    pub more: Vec<KeyRow>,
    pub programs: Vec<ProgramRow>,
}

/// The actions [`KeyAction::App`] knows, with what they say in the editor.
pub const APP_ACTIONS: &[(&str, &str)] = &[
    ("paste", "Paste"),
    ("copy", "Copy the selection"),
    ("toggle_keyboard", "Show or hide the keyboard"),
    ("composer", "Write in the composer"),
    ("find", "Find in the output"),
    ("view_last_output", "Read the last output"),
    ("copy_last_output", "Copy the last output"),
    ("previous_prompt", "Previous command"),
    ("next_prompt", "Next command"),
    ("scroll_to_bottom", "Scroll to the bottom"),
    ("clear_screen", "Clear the terminal"),
    ("snippets", "Snippets"),
    ("reload_shells", "Reload the shells"),
    ("save_command_line", "Save the typed command as a snippet"),
    ("copy_command_line", "Copy the typed command"),
    ("clear_command_line", "Clear the typed command"),
    ("toggle_sudo", "Put sudo in front of the command"),
    ("edit_command_line", "Edit the command in $EDITOR"),
    ("context_menu", "Terminal menu"),
    ("command_palette", "Search everything"),
    ("new_tab", "New tab"),
    ("close_tab", "Close the tab"),
    ("detach_tab", "Detach the tab"),
    ("next_tab", "Next tab"),
    ("previous_tab", "Previous tab"),
    ("select_last_tab", "Last tab"),
    ("rename_tab", "Rename the tab"),
    ("duplicate_tab", "New tab in the same folder"),
    ("reattach_detached", "Bring back a detached tab"),
    ("split_right", "Split to the right"),
    ("split_down", "Split downwards"),
    ("focus_pane_left", "Pane to the left"),
    ("focus_pane_right", "Pane to the right"),
    ("focus_pane_up", "Pane above"),
    ("focus_pane_down", "Pane below"),
    ("toggle_pane_zoom", "Zoom the pane"),
    ("close_pane", "Close the pane"),
    ("detach_pane", "Detach the pane"),
    ("toggle_floating_panes", "Show or hide floating panes"),
    ("new_floating_pane", "New floating pane"),
    ("switch_workspace", "Switch workspace"),
    ("next_workspace", "Next workspace"),
    ("previous_workspace", "Previous workspace"),
    ("connect_to_host", "New tab on another host"),
    ("take_session_size", "Fit to this screen"),
    ("show_recent_notifications", "Recent notifications"),
    ("list_sessions", "Tabs"),
    ("increase_font_size", "Bigger text"),
    ("decrease_font_size", "Smaller text"),
];

/// Something [`KeyAction::App`] can do: the app's own, a command
/// (`custom.<id>`, `plugin.<plugin>.<id>`) or a snippet
/// (`snippet.<plugin>.<id>`, without the plugin for the user's own).
fn known(action: &str) -> bool {
    APP_ACTIONS.iter().any(|(a, _)| *a == action)
        || goatty_config::keys::parse_custom_action(action).is_some()
        || goatty_config::keys::parse_plugin_action(action).is_some()
        || action.strip_prefix("snippet.").is_some_and(|s| s.split_once('.').is_some_and(|(_, id)| !id.is_empty()))
}

fn key(label: &str, key: &str, variants: &[(&str, &str)]) -> BarKey {
    BarKey {
        label: label.into(),
        action: KeyAction::Key { key: key.into() },
        variants: variants.iter().map(|(l, k)| KeyVariant { label: (*l).into(), action: KeyAction::Key { key: (*k).into() } }).collect(),
    }
}

fn modifier(label: &str, modifier: Modifier) -> BarKey {
    BarKey { label: label.into(), action: KeyAction::Modifier { modifier }, variants: vec![] }
}

fn app(label: &str, action: &str) -> BarKey {
    BarKey { label: label.into(), action: KeyAction::App { action: action.into() }, variants: vec![] }
}

fn text(label: &str, text: &str) -> BarKey {
    BarKey { label: label.into(), action: KeyAction::Text { text: text.into() }, variants: vec![] }
}

impl Default for KeyLayout {
    fn default() -> Self {
        let row = |keys: Vec<BarKey>| KeyRow { keys };
        Self {
            rows: vec![row(vec![
                key("Esc", "escape", &[("`", "`"), ("Shift Esc", "shift-escape")]),
                key("Tab", "tab", &[("Shift+Tab", "shift-tab")]),
                modifier("Ctrl", Modifier::Ctrl),
                modifier("Alt", Modifier::Alt),
                BarKey { label: "Arrows".into(), action: KeyAction::Arrows, variants: vec![] },
                app("Snippets", "snippets"),
                key("/", "/", &[("\\", "\\"), ("?", "?")]),
                key("-", "-", &[("_", "_"), ("+", "+"), ("=", "=")]),
                key("|", "|", &[("&", "&"), (">", ">"), ("<", "<"), (";", ";")]),
                key("~", "~", &[("$", "$"), ("*", "*"), ("!", "!"), ("#", "#")]),
                key("^C", "ctrl-c", &[("^D", "ctrl-d"), ("^Z", "ctrl-z"), ("^R", "ctrl-r"), ("^L", "ctrl-l")]),
                app("Paste", "paste"),
                app("Compose", "composer"),
                app("Keyboard", "toggle_keyboard"),
            ])],
            more: vec![
                row(vec![
                    key("Home", "home", &[]),
                    key("End", "end", &[]),
                    key("PgUp", "pageup", &[]),
                    key("PgDn", "pagedown", &[]),
                    key("Ins", "insert", &[]),
                    key("Del", "delete", &[]),
                    modifier("Shift", Modifier::Shift),
                    app("Prev", "previous_prompt"),
                    app("Next", "next_prompt"),
                    app("Find", "find"),
                    app("Output", "view_last_output"),
                ]),
                row((1..=12).map(|n| key(&format!("F{n}"), &format!("f{n}"), &[])).collect()),
            ],
            programs: vec![
                ProgramRow {
                    programs: vec!["vim".into(), "nvim".into(), "vi".into()],
                    keys: vec![
                        text(":w", "\u{1b}:w\n"),
                        text(":q", "\u{1b}:q\n"),
                        text(":wq", "\u{1b}:wq\n"),
                        key("u", "u", &[("^R", "ctrl-r")]),
                        key("^W", "ctrl-w", &[]),
                        key("^U", "ctrl-u", &[]),
                        key("^D", "ctrl-d", &[]),
                        BarKey {
                            variants: vec![KeyVariant { label: "G".into(), action: KeyAction::Key { key: "shift-g".into() } }],
                            ..text("gg", "gg")
                        },
                        key("/", "/", &[("n", "n"), ("N", "shift-n")]),
                    ],
                },
                ProgramRow {
                    programs: vec!["less".into(), "man".into()],
                    keys: vec![
                        key("q", "q", &[]),
                        key("Space", "space", &[]),
                        key("b", "b", &[]),
                        key("/", "/", &[]),
                        key("n", "n", &[("N", "shift-n")]),
                        key("g", "g", &[]),
                        key("G", "shift-g", &[]),
                    ],
                },
            ],
        }
    }
}

impl KeyLayout {
    /// The extra row for `program`, if there is one.
    pub fn program_row(&self, program: Option<&str>) -> Option<&ProgramRow> {
        let program = program?;
        self.programs.iter().find(|r| r.programs.iter().any(|p| p.eq_ignore_ascii_case(program)))
    }

    /// Whether every key on it can be sent.
    pub fn check(&self) -> Result<(), String> {
        let keys = self.rows.iter().chain(&self.more).flat_map(|r| &r.keys).chain(self.programs.iter().flat_map(|p| &p.keys));
        for k in keys {
            for action in std::iter::once(&k.action).chain(k.variants.iter().map(|v| &v.action)) {
                match action {
                    KeyAction::Key { key } if crate::chord::parse(key).is_none() => return Err(format!("{key} isn't a key")),
                    KeyAction::App { action } if !known(action) => {
                        return Err(format!("{action} isn't something the app can do"));
                    }
                    _ => {}
                }
            }
        }
        Ok(())
    }
}

impl KeyLayout {
    pub(crate) fn untouched(&self) -> bool {
        *self == Self::default()
    }

    /// The one every phone had before there were snippets.
    pub(crate) fn was_ours(&self) -> bool {
        let mut old = Self::default();
        old.forget("snippets");
        *self == old
    }

    /// Take the keys for `action` away: it's gone.
    pub fn forget(&mut self, action: &str) {
        let gone = |a: &KeyAction| matches!(a, KeyAction::App { action: b } if b == action);
        let rows = self.rows.iter_mut().chain(&mut self.more).map(|r| &mut r.keys).chain(self.programs.iter_mut().map(|p| &mut p.keys));
        for keys in rows {
            keys.retain(|k| !gone(&k.action));
            keys.iter_mut().for_each(|k| k.variants.retain(|v| !gone(&v.action)));
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Enum)]
pub enum ModifierState {
    #[default]
    Off,
    /// For the next key.
    Once,
    /// Until it's tapped again.
    Locked,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, uniffi::Record)]
pub struct ModifierStates {
    pub ctrl: ModifierState,
    pub alt: ModifierState,
    pub shift: ModifierState,
    pub logo: ModifierState,
}

/// Two taps this close lock a modifier.
const DOUBLE_TAP: Duration = Duration::from_millis(350);

#[derive(Debug, Clone, Copy, Default)]
struct Sticky {
    state: ModifierState,
    tapped: Option<Instant>,
    /// A finger is on it.
    held: bool,
    /// Another key was pressed meanwhile: it was a chord, not a tap.
    used: bool,
}

/// The modifiers on the key bar.
#[derive(Debug, Clone, Copy, Default)]
pub struct Modifiers([Sticky; 4]);

impl Modifiers {
    fn slot(&mut self, m: Modifier) -> &mut Sticky {
        &mut self.0[m as usize]
    }

    pub fn press(&mut self, m: Modifier) {
        let s = self.slot(m);
        s.held = true;
        s.used = false;
    }

    /// The finger left the key: off → next key → (a quick second tap) locked
    /// → off.
    pub fn release(&mut self, m: Modifier, now: Instant) {
        let s = self.slot(m);
        s.held = false;
        if std::mem::take(&mut s.used) {
            return;
        }
        let quick = s.tapped.is_some_and(|t| now.saturating_duration_since(t) < DOUBLE_TAP);
        s.state = match s.state {
            ModifierState::Off => ModifierState::Once,
            ModifierState::Once if quick => ModifierState::Locked,
            ModifierState::Once | ModifierState::Locked => ModifierState::Off,
        };
        s.tapped = Some(now);
    }

    /// The finger slid off the key.
    pub fn cancel(&mut self, m: Modifier) {
        let s = self.slot(m);
        (s.held, s.used) = (false, false);
    }

    pub fn clear(&mut self) {
        *self = Self::default();
    }

    pub fn states(&self) -> ModifierStates {
        let of = |m: Modifier| {
            let s = self.0[m as usize];
            if s.held && s.state == ModifierState::Off { ModifierState::Once } else { s.state }
        };
        ModifierStates { ctrl: of(Modifier::Ctrl), alt: of(Modifier::Alt), shift: of(Modifier::Shift), logo: of(Modifier::Logo) }
    }

    /// The modifiers for a key pressed now, and for ones after it in the same
    /// text. Those tapped once are used up.
    pub fn take(&mut self) -> (KeyMods, KeyMods) {
        let mut on = [false; 4];
        let mut stay = [false; 4];
        for (i, s) in self.0.iter_mut().enumerate() {
            on[i] = s.held || s.state != ModifierState::Off;
            stay[i] = s.held || s.state == ModifierState::Locked;
            s.used |= s.held;
            if s.state == ModifierState::Once {
                s.state = ModifierState::Off;
                s.tapped = None;
            }
        }
        let mods = |v: [bool; 4]| KeyMods { ctrl: v[0], alt: v[1], shift: v[2], logo: v[3] };
        (mods(on), mods(stay))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tap(m: &mut Modifiers, at: Instant) {
        m.press(Modifier::Ctrl);
        m.release(Modifier::Ctrl, at);
    }

    #[test]
    fn one_tap_lasts_for_one_key() {
        let (mut m, t) = (Modifiers::default(), Instant::now());
        tap(&mut m, t);
        assert_eq!(m.states().ctrl, ModifierState::Once);
        assert_eq!(m.take(), (KeyMods { ctrl: true, ..Default::default() }, KeyMods::default()));
        assert_eq!(m.take(), Default::default());
        tap(&mut m, t);
        tap(&mut m, t + Duration::from_secs(2));
        assert_eq!(m.states().ctrl, ModifierState::Off, "a slow second tap takes it back");
    }

    #[test]
    fn a_double_tap_locks() {
        let (mut m, t) = (Modifiers::default(), Instant::now());
        tap(&mut m, t);
        tap(&mut m, t + Duration::from_millis(200));
        assert_eq!(m.states().ctrl, ModifierState::Locked);
        for _ in 0..3 {
            assert!(m.take().0.ctrl && m.take().1.ctrl);
        }
        tap(&mut m, t + Duration::from_secs(3));
        assert_eq!(m.states().ctrl, ModifierState::Off);
    }

    #[test]
    fn holding_it_with_another_finger_is_a_chord() {
        let (mut m, t) = (Modifiers::default(), Instant::now());
        m.press(Modifier::Ctrl);
        assert!(m.take().0.ctrl);
        assert!(m.take().0.ctrl, "still held");
        m.release(Modifier::Ctrl, t);
        assert_eq!(m.states().ctrl, ModifierState::Off);
        m.press(Modifier::Alt);
        m.cancel(Modifier::Alt);
        assert_eq!(m.take(), Default::default());
    }

    #[test]
    fn the_default_layout_is_valid_and_survives_json() {
        let l = KeyLayout::default();
        l.check().unwrap();
        let json = serde_json::to_string(&l).unwrap();
        assert_eq!(serde_json::from_str::<KeyLayout>(&json).unwrap(), l);
        assert!(l.program_row(Some("nvim")).is_some() && l.program_row(Some("zsh")).is_none());
    }

    #[test]
    fn mistakes_in_a_layout_are_named() {
        let mut l = KeyLayout::default();
        l.rows[0].keys.push(key("?", "hyper-q", &[]));
        assert!(l.check().unwrap_err().contains("hyper-q"));
    }
}
