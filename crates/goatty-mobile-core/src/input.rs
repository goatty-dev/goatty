//! Keys and text from soft keyboards, the key bar and hardware keyboards,
//! encoded for the program in the terminal. The encoding itself is
//! `goatty_term::input`; this is what a phone needs on top.

use goatty_config::{CtrlBackspace, CtrlDelete};
use goatty_term::TermMode;
use goatty_term::input::{self, Key, KeyEvent, KeyKind, KeyOptions, Mods};

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum KeyCode {
    /// What the key types, with Shift applied.
    Text {
        text: String,
    },
    Enter,
    Backspace,
    Tab,
    Escape,
    Space,
    Up,
    Down,
    Left,
    Right,
    Home,
    End,
    PageUp,
    PageDown,
    Insert,
    Delete,
    F {
        number: u8,
    },
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Enum)]
pub enum KeyPhase {
    #[default]
    Press,
    Repeat,
    Release,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, uniffi::Record)]
pub struct KeyMods {
    #[uniffi(default = false)]
    pub ctrl: bool,
    #[uniffi(default = false)]
    pub alt: bool,
    #[uniffi(default = false)]
    pub shift: bool,
    #[uniffi(default = false)]
    pub logo: bool,
}

impl KeyMods {
    pub fn or(self, o: Self) -> Self {
        Self { ctrl: self.ctrl || o.ctrl, alt: self.alt || o.alt, shift: self.shift || o.shift, logo: self.logo || o.logo }
    }

    pub fn any(self) -> bool {
        self.ctrl || self.alt || self.shift || self.logo
    }
}

impl From<KeyMods> for Mods {
    fn from(m: KeyMods) -> Self {
        Mods { ctrl: m.ctrl, alt: m.alt, shift: m.shift, logo: m.logo }
    }
}

/// One key as a keyboard reports it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeyInput {
    pub code: KeyCode,
    pub mods: KeyMods,
    pub phase: KeyPhase,
    /// For text keys: the key's character without modifiers.
    #[uniffi(default = None)]
    pub base: Option<String>,
}

impl KeyInput {
    pub fn press(code: KeyCode, mods: KeyMods) -> Self {
        Self { code, mods, phase: KeyPhase::Press, base: None }
    }
}

pub fn options(ctrl_backspace: CtrlBackspace, ctrl_delete: CtrlDelete) -> KeyOptions {
    KeyOptions {
        ctrl_backspace: match ctrl_backspace {
            CtrlBackspace::EscBackspace => input::CtrlBackspace::EscBackspace,
            CtrlBackspace::CtrlW => input::CtrlBackspace::CtrlW,
            CtrlBackspace::CtrlH => input::CtrlBackspace::CtrlH,
        },
        ctrl_delete: match ctrl_delete {
            CtrlDelete::Standard => input::CtrlDelete::Standard,
            CtrlDelete::AltD => input::CtrlDelete::AltD,
        },
    }
}

fn single(s: &str) -> Option<char> {
    let mut chars = s.chars();
    chars.next().filter(|_| chars.next().is_none())
}

/// The bytes for one key, or `None` if the program doesn't get to see it.
pub fn encode_key(key: &KeyInput, mode: TermMode, opts: KeyOptions) -> Option<Vec<u8>> {
    let mods = Mods::from(key.mods);
    let kind = match key.phase {
        KeyPhase::Press => KeyKind::Press,
        KeyPhase::Repeat => KeyKind::Repeat,
        KeyPhase::Release => KeyKind::Release,
    };
    let shifted;
    let k = match &key.code {
        KeyCode::Text { text } => match text.as_str() {
            "" => return None,
            " " => Key::Space,
            t if key.mods.shift && key.mods.alt && !key.mods.ctrl => {
                // Shift from the key bar on a letter typed without it.
                shifted = t.to_uppercase();
                Key::Text(&shifted)
            }
            t if key.mods.shift && !key.mods.ctrl && single(t).is_some_and(char::is_lowercase) => {
                shifted = t.to_uppercase();
                Key::Text(&shifted)
            }
            t => Key::Text(t),
        },
        KeyCode::Enter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Tab => Key::Tab,
        KeyCode::Escape => Key::Escape,
        KeyCode::Space => Key::Space,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Insert => Key::Insert,
        KeyCode::Delete => Key::Delete,
        KeyCode::F { number } => Key::F(*number),
    };
    let base = match (&k, &key.base) {
        (Key::Text(_), Some(b)) => single(b),
        (Key::Text(t), None) => single(t).map(|c| c.to_lowercase().next().unwrap_or(c)),
        _ => None,
    };
    input::encode_key_event_with(&KeyEvent { key: k, mods, kind, base }, mode, opts)
}

/// Compact `u32` key identifier for v21 `InputV2::key_id` held-key tracking.
pub fn key_id(key: &KeyInput) -> Option<u32> {
    let mods = Mods::from(key.mods);
    let k = match &key.code {
        KeyCode::Text { text } => match text.as_str() {
            "" => return None,
            " " => Key::Space,
            t => Key::Text(t),
        },
        KeyCode::Enter => Key::Enter,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Tab => Key::Tab,
        KeyCode::Escape => Key::Escape,
        KeyCode::Space => Key::Space,
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Left => Key::Left,
        KeyCode::Right => Key::Right,
        KeyCode::Home => Key::Home,
        KeyCode::End => Key::End,
        KeyCode::PageUp => Key::PageUp,
        KeyCode::PageDown => Key::PageDown,
        KeyCode::Insert => Key::Insert,
        KeyCode::Delete => Key::Delete,
        KeyCode::F { number } => Key::F(*number),
    };
    let base = match (&k, &key.base) {
        (Key::Text(_), Some(b)) => single(b),
        (Key::Text(t), None) => single(t).map(|c| c.to_lowercase().next().unwrap_or(c)),
        _ => None,
    };
    input::encode_key_id(&k, mods, base)
}

/// A key without a release of its own (soft keyboards, the key bar): the
/// press, and the release right after it for programs that wait for one.
pub fn encode_tap(key: &KeyInput, mode: TermMode, opts: KeyOptions) -> Vec<u8> {
    let mut out = encode_key(key, mode, opts).unwrap_or_default();
    if key.phase == KeyPhase::Press && mode.intersects(TermMode::KITTY_EVENT_TYPES | TermMode::WIN32_INPUT_MODE) && !out.is_empty() {
        out.extend(encode_key(&KeyInput { phase: KeyPhase::Release, ..key.clone() }, mode, opts).unwrap_or_default());
    }
    out
}

/// Text from the input method. `first` applies to its first character (a
/// modifier tapped once on the key bar), `rest` to the others (a locked one).
pub fn encode_text(text: &str, first: KeyMods, rest: KeyMods, mode: TermMode, opts: KeyOptions) -> Vec<u8> {
    // These programs want every key as an escape sequence.
    let as_keys = mode.intersects(TermMode::KITTY_ALL_KEYS | TermMode::WIN32_INPUT_MODE);
    let mut out = Vec::with_capacity(text.len());
    let mut mods = first;
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        let code = match c {
            '\r' => {
                chars.next_if_eq(&'\n');
                KeyCode::Enter
            }
            '\n' => KeyCode::Enter,
            '\t' => KeyCode::Tab,
            // What a keyboard can't type, a keyboard doesn't send.
            c if c.is_control() => continue,
            c if as_keys || mods.any() => KeyCode::Text { text: c.to_string() },
            c => {
                out.extend_from_slice(c.encode_utf8(&mut [0; 4]).as_bytes());
                continue;
            }
        };
        out.extend(encode_tap(&KeyInput::press(code, mods), mode, opts));
        mods = rest;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAIN: TermMode = TermMode::empty();
    const CTRL: KeyMods = KeyMods { ctrl: true, alt: false, shift: false, logo: false };
    const ALT: KeyMods = KeyMods { ctrl: false, alt: true, shift: false, logo: false };
    const NONE: KeyMods = KeyMods { ctrl: false, alt: false, shift: false, logo: false };

    fn text(t: &str, first: KeyMods, rest: KeyMods, mode: TermMode) -> String {
        String::from_utf8(encode_text(t, first, rest, mode, KeyOptions::default())).unwrap()
    }

    #[test]
    fn typed_text_goes_out_as_it_is() {
        assert_eq!(text("héllo 漢字 🦀", NONE, NONE, PLAIN), "héllo 漢字 🦀");
        assert_eq!(text("ls\n", NONE, NONE, PLAIN), "ls\r");
        assert_eq!(text("a\r\nb", NONE, NONE, PLAIN), "a\rb", "one Enter");
        assert_eq!(text("a\u{1b}[31mb", NONE, NONE, PLAIN), "a[31mb", "no escape sequences from a keyboard");
    }

    #[test]
    fn sticky_modifiers_apply_to_the_first_character() {
        assert_eq!(text("c", CTRL, NONE, PLAIN), "\x03");
        assert_eq!(text("C", CTRL, NONE, PLAIN), "\x03", "auto-capitalized");
        assert_eq!(text("cd", CTRL, NONE, PLAIN), "\x03d");
        assert_eq!(text("cd", CTRL, CTRL, PLAIN), "\x03\x04", "locked");
        assert_eq!(text("b", ALT, NONE, PLAIN), "\x1bb");
        assert_eq!(text(" ", CTRL, NONE, PLAIN), "\0", "Ctrl+Space");
    }

    #[test]
    fn programs_that_want_keys_get_keys() {
        let kitty = TermMode::KITTY_DISAMBIGUATE | TermMode::KITTY_ALL_KEYS;
        assert_eq!(text("a", NONE, NONE, kitty), "\x1b[97u");
        assert_eq!(text("a", NONE, NONE, kitty | TermMode::KITTY_EVENT_TYPES), "\x1b[97u\x1b[97;1:3u", "and its release");
        assert_eq!(text("a", CTRL, NONE, TermMode::KITTY_DISAMBIGUATE), "\x1b[97;5u");
    }

    #[test]
    fn named_keys() {
        let key = |code, mods, mode| String::from_utf8(encode_tap(&KeyInput::press(code, mods), mode, KeyOptions::default())).unwrap();
        assert_eq!(key(KeyCode::Up, NONE, PLAIN), "\x1b[A");
        assert_eq!(key(KeyCode::Up, NONE, TermMode::APP_CURSOR), "\x1bOA");
        assert_eq!(key(KeyCode::Tab, KeyMods { shift: true, ..NONE }, PLAIN), "\x1b[Z");
        assert_eq!(key(KeyCode::F { number: 5 }, NONE, PLAIN), "\x1b[15~");
        assert_eq!(key(KeyCode::Text { text: "f".into() }, KeyMods { shift: true, ..ALT }, PLAIN), "\x1bF");
    }
}
