//! GPUI keystrokes → terminal keys. Pure mapping, no I/O; the byte encoding
//! itself lives in `goatty_term::input`.

use goatty_term::input::{Key, KeyEvent, KeyKind, Mods};
use gpui::{Keystroke, Modifiers};

pub fn mods(m: &Modifiers) -> Mods {
    Mods { ctrl: m.control, alt: m.alt, shift: m.shift, logo: m.platform }
}

/// Whether `ks` types a character of the keyboard layout although a
/// modifier is held: a Windows AltGr character (Windows reports `AltGr` as
/// `Ctrl+Alt` with a printable `key_char`: `@`, `{`, `[`, `\`, `|`, `~`), or
/// a Mac Option character (`@` is Option+L on a German layout). Text fields
/// take these as typing, not as shortcuts.
pub fn is_layout_character(ks: &Keystroke) -> bool {
    is_altgr_chord(ks, cfg!(target_os = "windows")) || is_option_character(ks, cfg!(target_os = "macos"))
}

fn is_option_character(ks: &Keystroke, mac: bool) -> bool {
    let m = ks.modifiers;
    mac && m.alt && !m.control && !m.platform && ks.key_char.as_deref().is_some_and(|t| !t.is_empty() && !t.chars().any(char::is_control))
}

fn is_altgr_chord(ks: &Keystroke, windows: bool) -> bool {
    windows
        && ks.modifiers.control
        && ks.modifiers.alt
        && !ks.modifiers.platform
        && ks.key_char.as_deref().is_some_and(|t| !t.is_empty() && !t.chars().any(char::is_control))
}

/// Which platform's keyboard rules apply.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum KeyOs {
    /// AltGr arrives as Ctrl+Alt with the character.
    Windows,
    /// Option types characters (`ƒ`, and `@`, `[`, `|` on many layouts),
    /// unless it acts as Meta.
    Mac {
        option_as_meta: bool,
    },
    Other,
}

impl KeyOs {
    /// This platform; `option_as_meta` is the `keyboard.option_as_meta` setting
    /// (only macOS has an Option key that types).
    pub fn current(option_as_meta: bool) -> Self {
        if cfg!(target_os = "windows") {
            KeyOs::Windows
        } else if cfg!(target_os = "macos") {
            KeyOs::Mac { option_as_meta }
        } else {
            KeyOs::Other
        }
    }
}

/// The terminal key event for `ks`, or `None` for modifier-only and
/// unknown keys and for Super combinations (those belong to the compositor).
pub fn terminal_key(ks: &Keystroke, kind: KeyKind, os: KeyOs) -> Option<KeyEvent<'_>> {
    let m = ks.modifiers;
    if m.platform {
        return None;
    }
    if is_altgr_chord(ks, os == KeyOs::Windows)
        && let Some(t) = ks.key_char.as_deref()
    {
        return Some(KeyEvent { key: Key::Text(t), mods: Mods { shift: m.shift, ..Mods::default() }, kind, base: single_char(t) });
    }
    if let KeyOs::Mac { option_as_meta } = os
        && m.alt
        && !m.control
        && let Some(ev) = mac_option_key(ks, kind, option_as_meta)
    {
        return Some(ev);
    }
    let key = match ks.key.as_str() {
        "enter" => Key::Enter,
        "backspace" => Key::Backspace,
        "tab" => Key::Tab,
        "escape" => Key::Escape,
        "space" => Key::Space,
        "up" => Key::Up,
        "down" => Key::Down,
        "left" => Key::Left,
        "right" => Key::Right,
        "home" => Key::Home,
        "end" => Key::End,
        "pageup" => Key::PageUp,
        "pagedown" => Key::PageDown,
        "insert" => Key::Insert,
        "delete" => Key::Delete,
        k if k.len() >= 2 && k.starts_with('f') && k[1..].parse::<u8>().is_ok() => Key::F(k[1..].parse().ok()?),
        k => match &ks.key_char {
            // Typed text from the layout (already shifted). With ctrl the
            // layout often gives nothing; fall back to the key name. A
            // plain key without text is part of a dead-key or compose
            // sequence: the composed character comes as its own key.
            Some(t) if !m.control => Key::Text(t.as_str()),
            _ if (m.control || m.alt) && k.chars().count() == 1 => Key::Text(k),
            _ => return None,
        },
    };
    // GPUI names a letter key by its lowercase letter (keeping Shift) and
    // other keys by what they type (dropping Shift): the kitty protocol
    // reports that as the key.
    let base = match key {
        Key::Text(_) => single_char(&ks.key),
        _ => None,
    };
    Some(KeyEvent { key, mods: mods(&m), kind, base })
}

/// Option+key on a Mac. As Meta: Esc and the key itself (Option+F → Esc f,
/// Option+Shift+F → Esc F). Otherwise the character the layout types with
/// Option, as plain text (Option+L on a German layout is `@`). `None` for
/// keys without text (arrows, Enter), which keep Alt.
fn mac_option_key(ks: &Keystroke, kind: KeyKind, option_as_meta: bool) -> Option<KeyEvent<'_>> {
    let m = ks.modifiers;
    if !option_as_meta {
        // Before the key's name: Option+Space types a no-break space.
        let t = ks.key_char.as_deref().filter(|t| !t.is_empty() && !t.chars().any(char::is_control))?;
        return Some(KeyEvent { key: Key::Text(t), mods: Mods { shift: m.shift, ..Mods::default() }, kind, base: single_char(&ks.key) });
    }
    let key = single_char(&ks.key)?;
    let text = if m.shift && key.is_ascii_lowercase() { UPPER[(key as u8 - b'a') as usize] } else { ks.key.as_str() };
    // Shift stays for the kitty protocol, which tells Option+F and Option+Shift+F apart.
    Some(KeyEvent { key: Key::Text(text), mods: Mods { alt: true, shift: m.shift, ..Mods::default() }, kind, base: Some(key) })
}

const UPPER: [&str; 26] =
    ["A", "B", "C", "D", "E", "F", "G", "H", "I", "J", "K", "L", "M", "N", "O", "P", "Q", "R", "S", "T", "U", "V", "W", "X", "Y", "Z"];

/// Whether a Mac key should go to the input method instead of being sent
/// here: typed text without Ctrl or Cmd (and Option only when it types).
/// macOS composes dead keys there (´ then e is é) and hands the text back
/// through the view's input handler. Held keys repeat here instead, since
/// the input method would show the accent picker. Programs that asked for
/// the kitty keyboard protocol (`raw`) get every key encoded here.
pub fn mac_input_method_key(ks: &Keystroke, is_held: bool, raw: bool, option_as_meta: bool) -> bool {
    let m = ks.modifiers;
    let typed = ks.key_char.as_deref().is_some_and(|t| !t.is_empty() && !t.chars().any(char::is_control));
    typed && !raw && !is_held && !m.control && !m.platform && !m.function && !(m.alt && option_as_meta)
}

/// Mac line editing the way Terminal.app and iTerm2 do it, for programs
/// that didn't ask for the kitty keyboard protocol: Option+Left/Right move
/// a word (Esc b / Esc f), Cmd+Left/Right go to the start or end of the
/// line (Ctrl+A / Ctrl+E), Cmd+Backspace deletes to the start (Ctrl+U).
pub fn mac_line_edit(ks: &Keystroke) -> Option<&'static [u8]> {
    let m = ks.modifiers;
    if m.control || m.shift || m.function {
        return None;
    }
    match (m.alt, m.platform, ks.key.as_str()) {
        (true, false, "left") => Some(b"\x1bb"),
        (true, false, "right") => Some(b"\x1bf"),
        (false, true, "left") => Some(b"\x01"),
        (false, true, "right") => Some(b"\x05"),
        (false, true, "backspace") => Some(b"\x15"),
        _ => None,
    }
}

fn single_char(s: &str) -> Option<char> {
    let mut chars = s.chars();
    let c = chars.next()?;
    chars.next().is_none().then_some(c)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// `(Debug of the key, mods)` for a keystroke spec plus layout text.
    fn map(src: &'static str, key_char: Option<&str>) -> Option<(String, Mods)> {
        let mut ks = Keystroke::parse(src).unwrap();
        ks.key_char = key_char.map(String::from);
        terminal_key(&ks, KeyKind::Press, KeyOs::Other).map(|e| (format!("{:?}", e.key), e.mods))
    }

    #[test]
    fn named_and_function_keys() {
        assert_eq!(map("enter", None).unwrap().0, "Enter");
        assert_eq!(map("f5", None).unwrap().0, "F(5)");
        let (key, m) = map("shift-up", None).unwrap();
        assert_eq!((key.as_str(), m.shift), ("Up", true));
    }

    #[test]
    fn text_uses_layout_char_and_keeps_the_key() {
        let mut ks = Keystroke::parse("shift-a").unwrap();
        ks.key_char = Some("A".into());
        let ev = terminal_key(&ks, KeyKind::Repeat, KeyOs::Other).unwrap();
        assert_eq!(ev.key, Key::Text("A"));
        // Shift stays for the kitty protocol (legacy encoding ignores it
        // for text), and the key is `a`.
        assert!(ev.mods.shift);
        assert_eq!(ev.base, Some('a'));
        assert_eq!(ev.kind, KeyKind::Repeat);
        // Ctrl combos often have no key_char: fall back to the key name.
        let (key, m) = map("ctrl-r", None).unwrap();
        assert_eq!((key.as_str(), m.ctrl), (r#"Text("r")"#, true));
    }

    #[test]
    fn unfinished_compose_keys_send_nothing() {
        // Compose, ', e: the ' comes without text while composing.
        assert!(map("'", None).is_none());
        assert!(map("shift-'", None).is_none());
        assert_eq!(map("alt-x", None).unwrap().0, r#"Text("x")"#);
    }

    #[test]
    fn super_and_modifier_only_are_ignored() {
        assert!(map("super-t", None).is_none());
        assert!(map("shift", None).is_none());
    }

    #[test]
    fn windows_altgr_emits_plain_text_without_ctrl_alt() {
        use goatty_term::TermMode;
        use goatty_term::input::encode_key_event;

        // German, French, and ABNT2 AltGr chords: Ctrl+Alt + printable key_char.
        let cases = [
            ("ctrl-alt-q", "@"),
            ("ctrl-alt-7", "{"),
            ("ctrl-alt-8", "["),
            ("ctrl-alt-9", "]"),
            ("ctrl-alt-0", "}"),
            ("ctrl-alt-ß", "\\"),
            ("ctrl-alt-<", "|"),
            ("ctrl-alt-+", "~"),
            ("ctrl-alt-e", "€"),
            ("ctrl-alt-w", "?"),
        ];
        for (spec, ch) in cases {
            let mut ks = Keystroke::parse(spec).unwrap();
            ks.key_char = Some(ch.into());
            let ev = terminal_key(&ks, KeyKind::Press, KeyOs::Windows).unwrap();
            assert_eq!(ev.key, Key::Text(ch), "{spec} -> {ch}");
            assert!(!ev.mods.ctrl && !ev.mods.alt, "{spec} should not keep Ctrl/Alt");
            assert_eq!(encode_key_event(&ev, TermMode::empty()).unwrap(), ch.as_bytes());
        }

        // Ctrl+Alt without printable text (or with a control char) stays Ctrl+Alt.
        let mut ks = Keystroke::parse("ctrl-alt-a").unwrap();
        ks.key_char = None;
        let ev = terminal_key(&ks, KeyKind::Press, KeyOs::Windows).unwrap();
        assert_eq!(ev.key, Key::Text("a"));
        assert!(ev.mods.ctrl && ev.mods.alt);

        let mut ks_ctrl = Keystroke::parse("ctrl-alt-c").unwrap();
        ks_ctrl.key_char = Some("\x03".into());
        let ev = terminal_key(&ks_ctrl, KeyKind::Press, KeyOs::Windows).unwrap();
        assert_eq!(ev.key, Key::Text("c"));
        assert!(ev.mods.ctrl && ev.mods.alt);

        // Non-Windows keeps Ctrl+Alt modifiers untouched even if key_char is set.
        let mut ks_non_win = Keystroke::parse("ctrl-alt-7").unwrap();
        ks_non_win.key_char = Some("7".into());
        let ev = terminal_key(&ks_non_win, KeyKind::Press, KeyOs::Other).unwrap();
        assert!(ev.mods.ctrl && ev.mods.alt);
    }

    fn mac_key(src: &'static str, key_char: Option<&str>, option_as_meta: bool) -> Option<(String, Mods)> {
        let mut ks = Keystroke::parse(src).unwrap();
        ks.key_char = key_char.map(String::from);
        terminal_key(&ks, KeyKind::Press, KeyOs::Mac { option_as_meta }).map(|e| (format!("{:?}", e.key), e.mods))
    }

    #[test]
    fn mac_option_types_characters_or_acts_as_meta() {
        use goatty_term::TermMode;
        use goatty_term::input::encode_key_event;
        // Option types: Option+L on a German layout is "@", sent as is.
        let (key, m) = mac_key("alt-l", Some("@"), false).unwrap();
        assert_eq!((key.as_str(), m.alt), (r#"Text("@")"#, false));
        // As Meta: Esc and the key, whatever the layout types.
        let mut ks = Keystroke::parse("alt-f").unwrap();
        ks.key_char = Some("ƒ".into());
        let ev = terminal_key(&ks, KeyKind::Press, KeyOs::Mac { option_as_meta: true }).unwrap();
        assert_eq!(encode_key_event(&ev, TermMode::empty()).unwrap(), b"\x1bf");
        let mut ks = Keystroke::parse("alt-shift-f").unwrap();
        ks.key_char = Some("Ï".into());
        let ev = terminal_key(&ks, KeyKind::Press, KeyOs::Mac { option_as_meta: true }).unwrap();
        assert_eq!(encode_key_event(&ev, TermMode::empty()).unwrap(), b"\x1bF");
        // Shift stays, for the kitty protocol.
        assert!(ev.mods.alt && ev.mods.shift);
        // Option+Space types a no-break space.
        let mut ks = Keystroke::parse("alt-space").unwrap();
        ks.key_char = Some("\u{a0}".into());
        let ev = terminal_key(&ks, KeyKind::Press, KeyOs::Mac { option_as_meta: false }).unwrap();
        assert!(matches!(ev.key, goatty_term::input::Key::Text("\u{a0}")) && !ev.mods.alt);
        // Keys without text keep Alt either way.
        let (key, m) = mac_key("alt-left", None, false).unwrap();
        assert_eq!((key.as_str(), m.alt), ("Left", true));
        // Ctrl+Option isn't Option typing.
        let (key, m) = mac_key("ctrl-alt-a", None, false).unwrap();
        assert_eq!((key.as_str(), m.ctrl, m.alt), (r#"Text("a")"#, true, true));
    }

    #[test]
    fn mac_text_goes_through_the_input_method() {
        let ks = |src: &'static str, text: Option<&str>| {
            let mut k = Keystroke::parse(src).unwrap();
            k.key_char = text.map(String::from);
            k
        };
        // Plain letters, dead keys (´) and Option characters compose there.
        assert!(mac_input_method_key(&ks("a", Some("a")), false, false, false));
        assert!(mac_input_method_key(&ks("´", Some("´")), false, false, false));
        assert!(mac_input_method_key(&ks("alt-e", Some("´")), false, false, false));
        // Not: held keys (they repeat), kitty protocol, Ctrl, Cmd, Option as Meta, Enter.
        assert!(!mac_input_method_key(&ks("a", Some("a")), true, false, false));
        assert!(!mac_input_method_key(&ks("a", Some("a")), false, true, false));
        assert!(!mac_input_method_key(&ks("ctrl-c", None), false, false, false));
        assert!(!mac_input_method_key(&ks("cmd-c", None), false, false, false));
        assert!(!mac_input_method_key(&ks("alt-f", Some("ƒ")), false, false, true));
        assert!(!mac_input_method_key(&ks("enter", Some("\n")), false, false, false));
    }

    #[test]
    fn layout_characters() {
        let mut ks = Keystroke::parse("alt-l").unwrap();
        ks.key_char = Some("@".into());
        assert!(is_option_character(&ks, true));
        assert!(!is_option_character(&ks, false));
        ks.modifiers.platform = true;
        assert!(!is_option_character(&ks, true));
    }

    #[test]
    fn mac_line_editing_keys() {
        let k = |src: &'static str| mac_line_edit(&Keystroke::parse(src).unwrap());
        assert_eq!(k("alt-left"), Some(&b"\x1bb"[..]));
        assert_eq!(k("alt-right"), Some(&b"\x1bf"[..]));
        assert_eq!(k("cmd-left"), Some(&b"\x01"[..]));
        assert_eq!(k("cmd-right"), Some(&b"\x05"[..]));
        assert_eq!(k("cmd-backspace"), Some(&b"\x15"[..]));
        assert_eq!(k("alt-shift-left"), None);
        assert_eq!(k("left"), None);
        assert_eq!(k("cmd-alt-left"), None);
    }
}
