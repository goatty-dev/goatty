//! Keys by name, spelled as in goatty's shortcuts: `escape`, `ctrl-c`,
//! `shift-tab`, `f5`, `|`.

use goatty_config::keys::canonical_keystroke;

use crate::input::{KeyCode, KeyInput, KeyMods};

/// The key a chord names, or `None` if there's no such key.
pub fn parse(chord: &str) -> Option<KeyInput> {
    // "-" separates: a lone "-" and "ctrl--" are the minus key.
    let chord = canonical_keystroke(chord).ok()?;
    let (mods, key) = match chord.strip_suffix("--") {
        Some(rest) => (rest, "-"),
        None if chord == "-" => ("", "-"),
        None => chord.rsplit_once('-').unwrap_or(("", &chord)),
    };
    let has = |m: &str| mods.split('-').any(|x| x == m);
    let mods = KeyMods { ctrl: has("ctrl"), alt: has("alt"), shift: has("shift"), logo: has("super") };
    Some(KeyInput::press(code(key)?, mods))
}

fn code(name: &str) -> Option<KeyCode> {
    Some(match name {
        "enter" => KeyCode::Enter,
        "backspace" => KeyCode::Backspace,
        "tab" => KeyCode::Tab,
        "escape" => KeyCode::Escape,
        "space" => KeyCode::Space,
        "up" => KeyCode::Up,
        "down" => KeyCode::Down,
        "left" => KeyCode::Left,
        "right" => KeyCode::Right,
        "home" => KeyCode::Home,
        "end" => KeyCode::End,
        "pageup" => KeyCode::PageUp,
        "pagedown" => KeyCode::PageDown,
        "insert" => KeyCode::Insert,
        "delete" => KeyCode::Delete,
        _ if name.chars().count() == 1 => KeyCode::Text { text: name.into() },
        _ => KeyCode::F { number: name.strip_prefix('f')?.parse().ok().filter(|n| (1..=24).contains(n))? },
    })
}

/// How goatty's shortcuts spell a key press; `None` for keys they can't name.
pub fn spell(key: &KeyInput) -> Option<String> {
    let name = match &key.code {
        // Shift is in the character already, except for letters.
        KeyCode::Text { text } => key.base.as_deref().filter(|b| b.chars().all(char::is_alphabetic)).unwrap_or(text).to_lowercase(),
        KeyCode::Enter => "enter".into(),
        KeyCode::Backspace => "backspace".into(),
        KeyCode::Tab => "tab".into(),
        KeyCode::Escape => "escape".into(),
        KeyCode::Space => "space".into(),
        KeyCode::Up => "up".into(),
        KeyCode::Down => "down".into(),
        KeyCode::Left => "left".into(),
        KeyCode::Right => "right".into(),
        KeyCode::Home => "home".into(),
        KeyCode::End => "end".into(),
        KeyCode::PageUp => "pageup".into(),
        KeyCode::PageDown => "pagedown".into(),
        KeyCode::Insert => "insert".into(),
        KeyCode::Delete => "delete".into(),
        KeyCode::F { number } => format!("f{number}"),
    };
    let m = key.mods;
    let mods = [(m.ctrl, "ctrl-"), (m.alt, "alt-"), (m.shift, "shift-"), (m.logo, "super-")];
    let chord: String = mods.iter().filter(|(on, _)| *on).map(|(_, n)| *n).chain([name.as_str()]).collect();
    canonical_keystroke(&chord).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn chords_become_keys() {
        assert_eq!(parse("escape").unwrap().code, KeyCode::Escape);
        assert_eq!(parse("F12").unwrap().code, KeyCode::F { number: 12 });
        let k = parse("ctrl-shift-c").unwrap();
        assert_eq!((k.code, k.mods.ctrl, k.mods.shift, k.mods.alt), (KeyCode::Text { text: "c".into() }, true, true, false));
        assert_eq!(parse("-").unwrap().code, KeyCode::Text { text: "-".into() });
        assert_eq!(parse("ctrl--").unwrap().code, KeyCode::Text { text: "-".into() });
        assert_eq!(parse("|").unwrap().code, KeyCode::Text { text: "|".into() });
        for bad in ["", "hyper-q", "ctrl", "f99", "banana"] {
            assert_eq!(parse(bad), None, "{bad}");
        }
    }

    #[test]
    fn keys_are_spelled_like_shortcuts() {
        let ctrl_shift = KeyMods { ctrl: true, shift: true, ..Default::default() };
        let mut k = KeyInput::press(KeyCode::Text { text: "V".into() }, ctrl_shift);
        k.base = Some("v".into());
        assert_eq!(spell(&k).as_deref(), Some("ctrl-shift-v"));
        let plus = KeyInput::press(KeyCode::Text { text: "+".into() }, ctrl_shift);
        assert_eq!(spell(&plus).as_deref(), Some("ctrl-+"));
        for chord in ["ctrl-c", "shift-pageup", "alt-1", "ctrl--", "ctrl-alt-shift-f"] {
            assert_eq!(spell(&parse(chord).unwrap()).as_deref(), Some(chord));
        }
    }
}
