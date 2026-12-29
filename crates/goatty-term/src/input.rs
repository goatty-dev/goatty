//! Keyboard and mouse → byte encoding (xterm conventions).
//!
//! UI-agnostic: the GPUI layer maps its keystrokes into [`Key`] + [`Mods`]
//! (a [`KeyEvent`]). Keys are encoded the xterm way until the application
//! turns on kitty keyboard protocol flags (`CSI > flags u`, #22; the flags
//! are in [`TermMode::kitty_flags`]), then as the
//! [kitty protocol](https://sw.kovidgoyal.net/kitty/keyboard-protocol/) says.
//!
//! Not reported: modifier keys on their own (GPUI sends no key events for
//! them), Caps Lock and Num Lock, keypad keys as their own keys (they arrive
//! as the keys they type), and the base-layout key of alternate key reports.

use crate::TermMode;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub ctrl: bool,
    pub alt: bool,
    pub shift: bool,
    pub logo: bool,
}

impl Mods {
    /// xterm modifier parameter (1 + bitmask), or None when no modifiers.
    fn param(self) -> Option<u8> {
        let m = (self.shift as u8) | (self.alt as u8) << 1 | (self.ctrl as u8) << 2 | (self.logo as u8) << 3;
        (m != 0).then_some(m + 1)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Key<'a> {
    /// Printable text as produced by the keyboard layout (already shifted).
    /// Shift in the [`Mods`] is ignored except by the kitty protocol.
    Text(&'a str),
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
    F(u8),
}

/// Pressed, held down (auto-repeat), or let go.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum KeyKind {
    #[default]
    Press,
    Repeat,
    Release,
}

/// One key event, as the kitty protocol needs it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KeyEvent<'a> {
    pub key: Key<'a>,
    pub mods: Mods,
    pub kind: KeyKind,
    /// For [`Key::Text`]: the key's own character, unshifted (`a` for
    /// Shift+A), which the kitty protocol reports as the key. `None`: the
    /// text lowercased, if it is one character.
    pub base: Option<char>,
}

impl<'a> KeyEvent<'a> {
    pub fn press(key: Key<'a>, mods: Mods) -> Self {
        Self { key, mods, kind: KeyKind::Press, base: None }
    }
}

/// What `Ctrl+Backspace` sends in legacy (non-kitty) mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CtrlBackspace {
    /// Escape + DEL (`\x1b\x7f`): deletes a word backward in bash, zsh, fish,
    /// readline, and over SSH without host-side shell configuration.
    #[default]
    EscBackspace,
    /// `Ctrl+W` (`0x17`): deletes whitespace-delimited words in shells, vim
    /// insert mode, and raw TTY line input.
    CtrlW,
    /// `^H` (`0x08`): xterm default (deletes a word in goatty's managed zsh,
    /// one character in bash and plain zsh).
    CtrlH,
}

/// What `Ctrl+Delete` sends in legacy (non-kitty) mode.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum CtrlDelete {
    /// `CSI 3;5~` (`\x1b[3;5~`): xterm default (deletes a word forward in
    /// goatty's managed zsh, fish, and most TUIs).
    #[default]
    Standard,
    /// `Alt+D` (`\x1bd`): deletes a word forward in bash and plain zsh without
    /// extra keybindings.
    AltD,
}

/// Client-side options for legacy (non-kitty) key encoding.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct KeyOptions {
    pub ctrl_backspace: CtrlBackspace,
    pub ctrl_delete: CtrlDelete,
}

/// Encode a key press. `None` means "not something the terminal handles".
pub fn encode_key(key: &Key<'_>, mods: Mods, mode: TermMode) -> Option<Vec<u8>> {
    encode_key_event(&KeyEvent::press(key.clone(), mods), mode)
}

/// Encode a key event with default [`KeyOptions`]. `None` means "nothing to
/// send": not a key the terminal handles, or a repeat/release the application
/// didn't ask for.
pub fn encode_key_event(ev: &KeyEvent<'_>, mode: TermMode) -> Option<Vec<u8>> {
    encode_key_event_with(ev, mode, KeyOptions::default())
}

/// Encode a key event using `opts`. `None` means "nothing to send": not a key
/// the terminal handles, or a repeat/release the application didn't ask for.
pub fn encode_key_event_with(ev: &KeyEvent<'_>, mode: TermMode, opts: KeyOptions) -> Option<Vec<u8>> {
    if mode.kitty_flags() != 0 {
        return kitty::encode(ev, mode, opts);
    }
    if mode.contains(TermMode::WIN32_INPUT_MODE) {
        return win32::encode(ev);
    }
    // Legacy: a repeat is another press; releases aren't reported.
    match ev.kind {
        KeyKind::Release => None,
        KeyKind::Press | KeyKind::Repeat => encode_legacy(&ev.key, ev.mods, mode, opts),
    }
}

const KEY_ID_FUNC_BASE: u32 = 0x11_0000;

/// Pack a key press/release into a compact `u32` identifier (v21 `InputV2::key_id`)
/// so the daemon can track held Kitty/Win32 keys per connection and freshly
/// synthesize a `Release` against the session's live [`TermMode`] on disconnect
/// or eviction (never emitting raw escape bytes if the app already left
/// `KITTY_EVENT_TYPES` / `WIN32_INPUT_MODE`).
pub fn encode_key_id(key: &Key<'_>, mods: Mods, base: Option<char>) -> Option<u32> {
    let code = match key {
        Key::Text(s) => {
            let c = base.or_else(|| {
                let mut chars = s.chars();
                let first = chars.next()?;
                chars.next().is_none().then(|| first.to_lowercase().next().unwrap_or(first))
            })?;
            u32::from(c)
        }
        Key::Enter => KEY_ID_FUNC_BASE,
        Key::Backspace => KEY_ID_FUNC_BASE + 1,
        Key::Tab => KEY_ID_FUNC_BASE + 2,
        Key::Escape => KEY_ID_FUNC_BASE + 3,
        Key::Space => KEY_ID_FUNC_BASE + 4,
        Key::Up => KEY_ID_FUNC_BASE + 5,
        Key::Down => KEY_ID_FUNC_BASE + 6,
        Key::Left => KEY_ID_FUNC_BASE + 7,
        Key::Right => KEY_ID_FUNC_BASE + 8,
        Key::Home => KEY_ID_FUNC_BASE + 9,
        Key::End => KEY_ID_FUNC_BASE + 10,
        Key::PageUp => KEY_ID_FUNC_BASE + 11,
        Key::PageDown => KEY_ID_FUNC_BASE + 12,
        Key::Insert => KEY_ID_FUNC_BASE + 13,
        Key::Delete => KEY_ID_FUNC_BASE + 14,
        Key::F(n @ 1..=35) => KEY_ID_FUNC_BASE + 15 + u32::from(n - 1),
        Key::F(_) => return None,
    };
    let m = (mods.shift as u32) | ((mods.alt as u32) << 1) | ((mods.ctrl as u32) << 2) | ((mods.logo as u32) << 3);
    Some((m << 24) | (code & 0x00ff_ffff))
}

/// Freshly encode a synthetic `KeyKind::Release` for `key_id` against the
/// terminal's *current* `mode`. Returns `None` if the terminal is no longer
/// asking for release events (`KITTY_EVENT_TYPES` or `WIN32_INPUT_MODE`).
pub fn encode_release_from_key_id(key_id: u32, mode: TermMode) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::KITTY_EVENT_TYPES | TermMode::WIN32_INPUT_MODE) {
        return None;
    }
    let m = (key_id >> 24) & 0x0f;
    let mods = Mods { shift: m & 1 != 0, alt: m & 2 != 0, ctrl: m & 4 != 0, logo: m & 8 != 0 };
    let code = key_id & 0x00ff_ffff;
    let mut text_buf = [0u8; 4];
    let (key, base) = if code < KEY_ID_FUNC_BASE {
        let ch = char::from_u32(code)?;
        let s = ch.encode_utf8(&mut text_buf);
        (Key::Text(s), Some(ch))
    } else {
        let key = match code - KEY_ID_FUNC_BASE {
            0 => Key::Enter,
            1 => Key::Backspace,
            2 => Key::Tab,
            3 => Key::Escape,
            4 => Key::Space,
            5 => Key::Up,
            6 => Key::Down,
            7 => Key::Left,
            8 => Key::Right,
            9 => Key::Home,
            10 => Key::End,
            11 => Key::PageUp,
            12 => Key::PageDown,
            13 => Key::Insert,
            14 => Key::Delete,
            n @ 15..=49 => Key::F((n - 15 + 1) as u8),
            _ => return None,
        };
        (key, None)
    };
    encode_key_event(&KeyEvent { key, mods, kind: KeyKind::Release, base }, mode)
}

/// The xterm encoding.
fn encode_legacy(key: &Key<'_>, mods: Mods, mode: TermMode, opts: KeyOptions) -> Option<Vec<u8>> {
    let app_cursor = mode.contains(TermMode::APP_CURSOR);
    let esc = |mut v: Vec<u8>| {
        if mods.alt {
            v.insert(0, 0x1b);
        }
        v
    };
    let csi_letter = |letter: u8| -> Vec<u8> {
        match mods.param() {
            Some(m) => format!("\x1b[1;{m}{}", letter as char).into_bytes(),
            None if app_cursor => vec![0x1b, b'O', letter],
            None => vec![0x1b, b'[', letter],
        }
    };
    let csi_tilde = |n: u8| -> Vec<u8> {
        match mods.param() {
            Some(m) => format!("\x1b[{n};{m}~").into_bytes(),
            None => format!("\x1b[{n}~").into_bytes(),
        }
    };
    let ss3_f = |letter: u8| -> Vec<u8> {
        match mods.param() {
            Some(m) => format!("\x1b[1;{m}{}", letter as char).into_bytes(),
            None => vec![0x1b, b'O', letter],
        }
    };

    Some(match key {
        Key::Enter => esc(vec![b'\r']),
        Key::Backspace => {
            if mods.ctrl && !mods.alt && !mods.shift && !mods.logo {
                match opts.ctrl_backspace {
                    CtrlBackspace::EscBackspace => vec![0x1b, 0x7f],
                    CtrlBackspace::CtrlW => vec![0x17],
                    CtrlBackspace::CtrlH => vec![0x08],
                }
            } else if mods.ctrl {
                esc(vec![0x08])
            } else {
                esc(vec![0x7f])
            }
        }
        Key::Tab => {
            if mods.shift {
                b"\x1b[Z".to_vec()
            } else {
                esc(vec![b'\t'])
            }
        }
        Key::Escape => esc(vec![0x1b]),
        Key::Space => {
            if mods.ctrl {
                esc(vec![0])
            } else {
                esc(vec![b' '])
            }
        }
        Key::Up => csi_letter(b'A'),
        Key::Down => csi_letter(b'B'),
        Key::Right => csi_letter(b'C'),
        Key::Left => csi_letter(b'D'),
        Key::Home => csi_letter(b'H'),
        Key::End => csi_letter(b'F'),
        Key::PageUp => csi_tilde(5),
        Key::PageDown => csi_tilde(6),
        Key::Insert => csi_tilde(2),
        Key::Delete => {
            if mods.ctrl && !mods.alt && !mods.shift && !mods.logo && opts.ctrl_delete == CtrlDelete::AltD {
                vec![0x1b, b'd']
            } else {
                csi_tilde(3)
            }
        }
        Key::F(n) => match n {
            1 => ss3_f(b'P'),
            2 => ss3_f(b'Q'),
            3 => ss3_f(b'R'),
            4 => ss3_f(b'S'),
            5 => csi_tilde(15),
            6 => csi_tilde(17),
            7 => csi_tilde(18),
            8 => csi_tilde(19),
            9 => csi_tilde(20),
            10 => csi_tilde(21),
            11 => csi_tilde(23),
            12 => csi_tilde(24),
            _ => return None,
        },
        Key::Text(s) => {
            if s.is_empty() {
                return None;
            }
            if mods.ctrl {
                let mut chars = s.chars();
                let c = chars.next()?;
                if chars.next().is_none() {
                    // C0 bytes cannot distinguish Ctrl+Shift+<letter> from
                    // Ctrl+<letter> (both map to 0x01..=0x1a). Emit CSI u (same
                    // as kitty disambiguate) so shells and TUIs can bind keys
                    // like Ctrl+Shift+Z (redo) separately from Ctrl+Z (#478).
                    if mods.shift
                        && c.is_ascii_alphabetic()
                        && let Some(m) = mods.param()
                    {
                        return Some(format!("\x1b[{};{}u", c.to_ascii_lowercase() as u8, m).into_bytes());
                    }
                    if let Some(b) = ctrl_byte(c) {
                        return Some(esc(vec![b]));
                    }
                }
            }
            esc(s.as_bytes().to_vec())
        }
    })
}

/// Map ctrl+<char> to its C0 control byte.
fn ctrl_byte(c: char) -> Option<u8> {
    let c = c.to_ascii_lowercase();
    Some(match c {
        'a'..='z' => c as u8 - b'a' + 1,
        '@' | '2' | ' ' => 0,
        '[' | '3' => 0x1b,
        '\\' | '4' => 0x1c,
        ']' | '5' => 0x1d,
        '^' | '6' => 0x1e,
        '_' | '7' | '-' | '/' => 0x1f,
        '8' | '?' => 0x7f,
        _ => return None,
    })
}

mod kitty {
    //! The kitty keyboard protocol (`CSI key[:shifted] ; mods[:event] ;
    //! text u` and the legacy-compatible `~` and letter forms), following
    //! kitty's own encoder.

    use std::fmt::Write as _;

    use super::{Key, KeyEvent, KeyKind, KeyOptions, Mods, encode_legacy};
    use crate::TermMode;

    const DISAMBIGUATE: u8 = 1;
    const EVENT_TYPES: u8 = 2;
    const ALTERNATE_KEYS: u8 = 4;
    const ALL_KEYS: u8 = 8;
    const ASSOCIATED_TEXT: u8 = 16;

    /// The code a functional key is reported with, and the final byte.
    fn functional(key: &Key<'_>) -> Option<(u32, char)> {
        Some(match key {
            Key::Escape => (27, 'u'),
            Key::Enter => (13, 'u'),
            Key::Tab => (9, 'u'),
            Key::Backspace => (127, 'u'),
            Key::Up => (1, 'A'),
            Key::Down => (1, 'B'),
            Key::Right => (1, 'C'),
            Key::Left => (1, 'D'),
            Key::Home => (1, 'H'),
            Key::End => (1, 'F'),
            Key::Insert => (2, '~'),
            Key::Delete => (3, '~'),
            Key::PageUp => (5, '~'),
            Key::PageDown => (6, '~'),
            Key::F(n) => match n {
                1 => (1, 'P'),
                2 => (1, 'Q'),
                3 => (13, '~'),
                4 => (1, 'S'),
                5 => (15, '~'),
                6 => (17, '~'),
                7 => (18, '~'),
                8 => (19, '~'),
                9 => (20, '~'),
                10 => (21, '~'),
                11 => (23, '~'),
                12 => (24, '~'),
                13..=35 => (57376 + u32::from(n - 13), 'u'),
                _ => return None,
            },
            Key::Text(_) | Key::Space => return None,
        })
    }

    pub(super) fn encode(ev: &KeyEvent<'_>, mode: TermMode, opts: KeyOptions) -> Option<Vec<u8>> {
        let flags = mode.kitty_flags();
        let all_keys = flags & ALL_KEYS != 0;
        let disambiguate = flags & DISAMBIGUATE != 0 || all_keys;
        let events = flags & EVENT_TYPES != 0;
        // Without event types a repeat is another press, and releases
        // aren't reported.
        let kind = match ev.kind {
            KeyKind::Release if !events => return None,
            KeyKind::Repeat if !events => KeyKind::Press,
            k => k,
        };
        let mods = ev.mods;
        let release = kind == KeyKind::Release;
        // Shift alone still types text: keys with ctrl, alt or super don't.
        let typing = !(mods.ctrl || mods.alt || mods.logo);

        let text = match &ev.key {
            Key::Text(t) => Some(*t),
            Key::Space => Some(" "),
            _ => None,
        };
        if let Some(text) = text {
            if text.is_empty() {
                return None;
            }
            if !all_keys && !release {
                if typing {
                    return Some(text.as_bytes().to_vec());
                }
                if !disambiguate && kind == KeyKind::Press {
                    // No disambiguation: presses stay legacy (a repeat
                    // carries its event type, so it can't).
                    return encode_legacy(&ev.key, mods, TermMode::empty(), opts);
                }
            }
            let base = match ev.base {
                Some(c) => c,
                None => {
                    let mut chars = text.chars();
                    let c = chars.next()?;
                    if chars.next().is_some() {
                        // Composed text with no key: only text can carry it.
                        return (!release).then(|| text.as_bytes().to_vec());
                    }
                    c.to_lowercase().next().unwrap_or(c)
                }
            };
            let shifted = (flags & ALTERNATE_KEYS != 0 && mods.shift).then(|| single(text)).flatten().filter(|&c| c != base);
            let assoc = (flags & ASSOCIATED_TEXT != 0 && all_keys && typing && !release)
                .then_some(text)
                .filter(|t| !t.chars().any(char::is_control));
            return Some(csi(u32::from(base), shifted, 'u', mods, kind, events, assoc));
        }

        let (code, end) = functional(&ev.key)?;
        if !disambiguate && !events {
            // Only alternate keys or associated text, which change nothing
            // here: the legacy forms (SS3 arrows in DECCKM, SS3 F1-F4).
            // F13 and up have none.
            if let Some(b) = encode_legacy(&ev.key, mods, mode & TermMode::APP_CURSOR, opts) {
                return Some(b);
            }
        }
        let legacy_ok = !all_keys && mods == Mods::default();
        match ev.key {
            // These keep their legacy bytes so a shell stays usable after a
            // program that set the flags dies (kitty does the same).
            Key::Enter | Key::Tab | Key::Backspace if legacy_ok => {
                return (!release).then(|| encode_legacy(&ev.key, mods, TermMode::empty(), opts)).flatten();
            }
            Key::Escape if legacy_ok && !disambiguate => {
                return (!release).then(|| vec![0x1b]);
            }
            _ => {}
        }
        Some(csi(code, None, end, mods, kind, events, None))
    }

    fn single(s: &str) -> Option<char> {
        let mut chars = s.chars();
        let c = chars.next()?;
        chars.next().is_none().then_some(c)
    }

    /// `CSI code[:shifted] [; mods[:event] [; text]] end`. A code of 1 with
    /// nothing after it is left out (`CSI A`), as in the legacy forms.
    fn csi(code: u32, shifted: Option<char>, end: char, mods: Mods, kind: KeyKind, events: bool, text: Option<&str>) -> Vec<u8> {
        let event = match kind {
            KeyKind::Press => None,
            _ if !events => None,
            KeyKind::Repeat => Some(2),
            KeyKind::Release => Some(3),
        };
        let m = mods.param();
        let mut out = String::from("\x1b[");
        let params = m.is_some() || event.is_some() || text.is_some();
        if code != 1 || params || shifted.is_some() {
            let _ = write!(out, "{code}");
        }
        if let Some(s) = shifted {
            let _ = write!(out, ":{}", u32::from(s));
        }
        if params {
            let _ = write!(out, ";{}", m.unwrap_or(1));
            if let Some(e) = event {
                let _ = write!(out, ":{e}");
            }
        }
        if let Some(t) = text {
            out.push(';');
            for (i, c) in t.chars().enumerate() {
                if i > 0 {
                    out.push(':');
                }
                let _ = write!(out, "{}", u32::from(c));
            }
        }
        out.push(end);
        out.into_bytes()
    }
}

mod win32 {
    //! Microsoft `win32-input-mode` (`CSI ? 9001 h`): encodes each key event as
    //! `CSI Vk ; Sc ; Uc ; Kd ; Cs ; Rc _` so ConPTY and Windows TUIs receive
    //! lossless modified keys, functional keys, and releases.

    use std::fmt::Write as _;

    use super::{Key, KeyEvent, KeyKind, Mods, ctrl_byte};

    const LEFT_ALT_PRESSED: u32 = 0x0002;
    const LEFT_CTRL_PRESSED: u32 = 0x0008;
    const SHIFT_PRESSED: u32 = 0x0010;

    fn control_state(m: Mods) -> u32 {
        let mut cs = 0;
        if m.alt {
            cs |= LEFT_ALT_PRESSED;
        }
        if m.ctrl {
            cs |= LEFT_CTRL_PRESSED;
        }
        if m.shift {
            cs |= SHIFT_PRESSED;
        }
        cs
    }

    fn functional(key: &Key<'_>) -> Option<(u16, u16)> {
        Some(match key {
            Key::Enter => (0x0D, 0x0D),
            Key::Backspace => (0x08, 0x08),
            Key::Tab => (0x09, 0x09),
            Key::Escape => (0x1B, 0x1B),
            Key::Space => (0x20, 0x20),
            Key::PageUp => (0x21, 0),
            Key::PageDown => (0x22, 0),
            Key::End => (0x23, 0),
            Key::Home => (0x24, 0),
            Key::Left => (0x25, 0),
            Key::Up => (0x26, 0),
            Key::Right => (0x27, 0),
            Key::Down => (0x28, 0),
            Key::Insert => (0x2D, 0),
            Key::Delete => (0x2E, 0),
            Key::F(n @ 1..=24) => (0x70 + u16::from(n - 1), 0),
            Key::F(_) | Key::Text(_) => return None,
        })
    }

    fn char_vk(c: char) -> u16 {
        match c {
            'a'..='z' => c.to_ascii_uppercase() as u16,
            'A'..='Z' | '0'..='9' => c as u16,
            ';' | ':' => 0xBA,
            '=' | '+' => 0xBB,
            ',' | '<' => 0xBC,
            '-' | '_' => 0xBD,
            '.' | '>' => 0xBE,
            '/' | '?' => 0xBF,
            '`' | '~' => 0xC0,
            '[' | '{' => 0xDB,
            '\\' | '|' => 0xDC,
            ']' | '}' => 0xDD,
            '\'' | '"' => 0xDE,
            _ => 0,
        }
    }

    pub(super) fn encode(ev: &KeyEvent<'_>) -> Option<Vec<u8>> {
        let kd: u8 = match ev.kind {
            KeyKind::Press | KeyKind::Repeat => 1,
            KeyKind::Release => 0,
        };
        let cs = control_state(ev.mods);
        if let Some((vk, mut uc)) = functional(&ev.key) {
            if matches!(ev.key, Key::Space) && ev.mods.ctrl {
                uc = 0;
            }
            return Some(format!("\x1b[{vk};0;{uc};{kd};{cs};1_").into_bytes());
        }
        let Key::Text(s) = ev.key else { return None };
        if s.is_empty() {
            return None;
        }
        let mut chars = s.chars();
        if let (Some(c), None) = (chars.next(), chars.next()) {
            let vk = ev.base.map(char_vk).filter(|&v| v != 0).unwrap_or_else(|| char_vk(c));
            if ev.mods.ctrl
                && let Some(ctrl) = ctrl_byte(c)
            {
                return Some(format!("\x1b[{vk};0;{ctrl};{kd};{cs};1_").into_bytes());
            }
            let mut units = [0u16; 2];
            let encoded: &[u16] = c.encode_utf16(&mut units);
            let mut out = String::new();
            for &unit in encoded {
                // Non-BMP characters travel as UTF-16 surrogate pairs with Vk=0.
                let unit_vk = if encoded.len() == 1 { vk } else { 0 };
                let _ = write!(out, "\x1b[{unit_vk};0;{unit};{kd};{cs};1_");
            }
            return Some(out.into_bytes());
        }
        let mut out = String::new();
        for unit in s.encode_utf16() {
            let _ = write!(out, "\x1b[0;0;{unit};{kd};{cs};1_");
        }
        Some(out.into_bytes())
    }
}

/// Wrap pasted text, honoring bracketed paste and neutralizing an embedded
/// end-marker (a classic paste-injection trick).
pub fn encode_paste(text: &str, mode: TermMode) -> Vec<u8> {
    if mode.contains(TermMode::BRACKETED_PASTE) {
        let clean = text.replace("\x1b[201~", "");
        let mut v = b"\x1b[200~".to_vec();
        v.extend_from_slice(clean.as_bytes());
        v.extend_from_slice(b"\x1b[201~");
        v
    } else {
        // Without bracketed paste, newlines would execute immediately; xterm
        // converts LF to CR.
        text.replace("\r\n", "\r").replace('\n', "\r").into_bytes()
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseButton {
    Left,
    Middle,
    Right,
    WheelUp,
    WheelDown,
    /// Motion with no button held.
    None,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MouseAction {
    Press,
    Release,
    Motion,
}

/// Encode a mouse event for applications that enabled mouse reporting.
/// `col`/`row` are 0-based viewport cells.
pub fn encode_mouse(button: MouseButton, action: MouseAction, col: usize, row: usize, mods: Mods, mode: TermMode) -> Option<Vec<u8>> {
    if !mode.intersects(TermMode::MOUSE_MODE) {
        return None;
    }
    if action == MouseAction::Motion {
        let dragging = button != MouseButton::None;
        let ok = mode.contains(TermMode::MOUSE_MOTION) || (dragging && mode.contains(TermMode::MOUSE_DRAG));
        if !ok {
            return None;
        }
    }
    let mut code: u32 = match button {
        MouseButton::Left => 0,
        MouseButton::Middle => 1,
        MouseButton::Right => 2,
        MouseButton::None => 3,
        MouseButton::WheelUp => 64,
        MouseButton::WheelDown => 65,
    };
    if action == MouseAction::Motion {
        code += 32;
    }
    if mods.shift {
        code += 4;
    }
    if mods.alt {
        code += 8;
    }
    if mods.ctrl {
        code += 16;
    }
    let (x, y) = (col + 1, row + 1);
    if mode.contains(TermMode::SGR_MOUSE) {
        let suffix = if action == MouseAction::Release { 'm' } else { 'M' };
        return Some(format!("\x1b[<{code};{x};{y}{suffix}").into_bytes());
    }
    // Legacy X10 encoding: release is button 3, coordinates capped at 223.
    if action == MouseAction::Release {
        code = 3 + (code & !3);
    }
    if x > 223 || y > 223 {
        return None;
    }
    Some(vec![0x1b, b'[', b'M', 32 + code as u8, 32 + x as u8, 32 + y as u8])
}

/// What goatty can do to the command line typed at a managed zsh's prompt
/// (#186). Each is a private key sequence that goatty's shell integration
/// binds to a zle widget (`goatty-shell/zsh/integration.zsh`); send it only
/// while `Terminal::line_editing` says the widgets are there, since another
/// shell or program would take it as typing.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LineEdit {
    /// Report the line (`OSC 7337;line=`, arriving as `UiEvent::CommandLine`).
    Report,
    /// Put `sudo ` in front of the line, or take it away; on an empty line,
    /// the previous command with `sudo`.
    ToggleSudo,
    /// Edit the line in `$VISUAL`/`$EDITOR` (zsh's `edit-command-line`).
    OpenEditor,
    /// Empty the line (it goes to the kill ring: Ctrl+Y brings it back).
    Clear,
    /// Clear the screen and the scrollback, and draw the prompt again at the
    /// top with the typed line as it was (#486).
    ClearScreen,
    /// [`ClearScreen`](Self::ClearScreen) with the line emptied too (#486).
    ClearAll,
}

impl LineEdit {
    pub const ALL: [LineEdit; 6] =
        [LineEdit::Report, LineEdit::ToggleSudo, LineEdit::OpenEditor, LineEdit::Clear, LineEdit::ClearScreen, LineEdit::ClearAll];

    /// The key sequence for goatty's zsh (a CSI no keyboard sends).
    pub fn keys(self) -> &'static [u8] {
        match self {
            LineEdit::Report => b"\x1b[7337;1~",
            LineEdit::ToggleSudo => b"\x1b[7337;2~",
            LineEdit::OpenEditor => b"\x1b[7337;3~",
            LineEdit::Clear => b"\x1b[7337;4~",
            LineEdit::ClearScreen => b"\x1b[7337;5~",
            LineEdit::ClearAll => b"\x1b[7337;6~",
        }
    }

    /// The key for goatty's PowerShell: Ctrl+Alt+Shift+F7 to F12. PSReadLine
    /// binds chords of at most two keys, and ConPTY drops a CSI it doesn't
    /// know (like [`keys`](Self::keys)), so it gets a real modified function
    /// key, which ConPTY passes on as one key event (#455).
    pub fn powershell_keys(self) -> &'static [u8] {
        match self {
            LineEdit::Report => b"\x1b[20;8~",
            LineEdit::ToggleSudo => b"\x1b[21;8~",
            LineEdit::OpenEditor => b"\x1b[23;8~",
            LineEdit::Clear => b"\x1b[24;8~",
            LineEdit::ClearScreen => b"\x1b[18;8~",
            LineEdit::ClearAll => b"\x1b[19;8~",
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ctrl_c_is_etx() {
        let m = Mods { ctrl: true, ..Default::default() };
        assert_eq!(encode_key(&Key::Text("c"), m, TermMode::empty()).unwrap(), vec![3]);
    }

    #[test]
    fn arrows_respect_decckm() {
        let none = Mods::default();
        assert_eq!(encode_key(&Key::Up, none, TermMode::empty()).unwrap(), b"\x1b[A");
        assert_eq!(encode_key(&Key::Up, none, TermMode::APP_CURSOR).unwrap(), b"\x1bOA");
        let ctrl = Mods { ctrl: true, ..Default::default() };
        assert_eq!(encode_key(&Key::Right, ctrl, TermMode::APP_CURSOR).unwrap(), b"\x1b[1;5C");
    }

    #[test]
    fn alt_prefixes_escape() {
        let m = Mods { alt: true, ..Default::default() };
        assert_eq!(encode_key(&Key::Text("b"), m, TermMode::empty()).unwrap(), b"\x1bb");
    }

    /// The kitty flags `flags` (`CSI > flags u`) as a mode.
    fn kitty(flags: u8) -> TermMode {
        let (term, _ch) = crate::Terminal::new(crate::TermSize::new(20, 5), false, std::sync::Arc::new(crate::Palette::default()));
        term.feed(format!("\x1b[>{flags}u").as_bytes());
        let mode = term.mode();
        assert_eq!(mode.kitty_flags(), flags);
        mode
    }

    fn ev(key: Key<'_>, mods: Mods, kind: KeyKind) -> KeyEvent<'_> {
        KeyEvent { key, mods, kind, base: None }
    }

    fn enc(key: Key<'_>, mods: Mods, mode: TermMode) -> String {
        String::from_utf8(encode_key(&key, mods, mode).unwrap_or_default()).unwrap()
    }

    const NONE: Mods = Mods { ctrl: false, alt: false, shift: false, logo: false };
    const CTRL: Mods = Mods { ctrl: true, alt: false, shift: false, logo: false };
    const ALT: Mods = Mods { ctrl: false, alt: true, shift: false, logo: false };
    const SHIFT: Mods = Mods { ctrl: false, alt: false, shift: true, logo: false };

    #[test]
    fn legacy_ignores_shift_on_text_and_drops_releases() {
        assert_eq!(enc(Key::Text("A"), SHIFT, TermMode::empty()), "A");
        assert_eq!(encode_key_event(&ev(Key::Text("a"), NONE, KeyKind::Release), TermMode::empty()), None);
        assert_eq!(encode_key_event(&ev(Key::Text("a"), NONE, KeyKind::Repeat), TermMode::empty()).unwrap(), b"a");
    }

    #[test]
    fn ctrl_z_and_ctrl_shift_z_encoding() {
        let ctrl_shift = Mods { ctrl: true, shift: true, ..NONE };
        let ctrl_alt_shift = Mods { ctrl: true, alt: true, shift: true, ..NONE };
        // Legacy mode: Ctrl+Z sends ^Z (0x1a), Caps Lock Ctrl+Z (no Shift) still
        // sends ^Z, Ctrl+Shift+Z emits CSI u so shells can bind redo (#478).
        assert_eq!(enc(Key::Text("z"), CTRL, TermMode::empty()), "\x1a");
        assert_eq!(enc(Key::Text("Z"), CTRL, TermMode::empty()), "\x1a");
        assert_eq!(enc(Key::Text("z"), ctrl_shift, TermMode::empty()), "\x1b[122;6u");
        assert_eq!(enc(Key::Text("Z"), ctrl_shift, TermMode::empty()), "\x1b[122;6u");
        assert_eq!(enc(Key::Text("z"), ctrl_alt_shift, TermMode::empty()), "\x1b[122;8u");
        // Non-alphabetic shifted Ctrl symbols keep their C0 bytes (e.g. Ctrl+_ = 0x1f).
        assert_eq!(enc(Key::Text("_"), ctrl_shift, TermMode::empty()), "\x1f");
        // Kitty disambiguate uses the same CSI u sequence for Ctrl+Shift+Z.
        let km = kitty(1);
        assert_eq!(enc(Key::Text("z"), CTRL, km), "\x1b[122;5u");
        assert_eq!(enc(Key::Text("z"), ctrl_shift, km), "\x1b[122;6u");
        // Win32 input mode carries Shift in dwControlKeyState (8 vs 24).
        let (term, _ch) = crate::Terminal::new(crate::TermSize::new(20, 5), false, std::sync::Arc::new(crate::Palette::default()));
        term.feed(b"\x1b[?9001h");
        let wm = term.mode();
        assert_eq!(enc(Key::Text("z"), CTRL, wm), "\x1b[90;0;26;1;8;1_");
        assert_eq!(enc(Key::Text("z"), ctrl_shift, wm), "\x1b[90;0;26;1;24;1_");
    }

    #[test]
    fn kitty_disambiguate() {
        let m = kitty(1);
        // Text and the keys a shell needs stay as they were.
        assert_eq!(enc(Key::Text("a"), NONE, m), "a");
        assert_eq!(enc(Key::Text("A"), SHIFT, m), "A");
        assert_eq!(enc(Key::Enter, NONE, m), "\r");
        assert_eq!(enc(Key::Tab, NONE, m), "\t");
        assert_eq!(enc(Key::Backspace, NONE, m), "\x7f");
        // What legacy can't tell apart gets CSI u.
        assert_eq!(enc(Key::Escape, NONE, m), "\x1b[27u");
        assert_eq!(enc(Key::Text("c"), CTRL, m), "\x1b[99;5u");
        assert_eq!(enc(Key::Text("i"), CTRL, m), "\x1b[105;5u");
        assert_eq!(enc(Key::Text("b"), ALT, m), "\x1b[98;3u");
        assert_eq!(enc(Key::Space, CTRL, m), "\x1b[32;5u");
        assert_eq!(enc(Key::Enter, CTRL, m), "\x1b[13;5u");
        assert_eq!(enc(Key::Tab, SHIFT, m), "\x1b[9;2u");
        let ctrl_shift = Mods { ctrl: true, shift: true, ..NONE };
        let e = KeyEvent { key: Key::Text("A"), mods: ctrl_shift, kind: KeyKind::Press, base: Some('a') };
        assert_eq!(encode_key_event(&e, m).unwrap(), b"\x1b[97;6u");
        // Functional keys: CSI forms, never SS3.
        assert_eq!(enc(Key::Up, NONE, m), "\x1b[A");
        assert_eq!(enc(Key::Up, CTRL, m), "\x1b[1;5A");
        assert_eq!(enc(Key::F(1), NONE, m), "\x1b[P");
        assert_eq!(enc(Key::F(3), NONE, m), "\x1b[13~");
        assert_eq!(enc(Key::F(5), SHIFT, m), "\x1b[15;2~");
        assert_eq!(enc(Key::F(13), NONE, m), "\x1b[57376u");
        assert_eq!(enc(Key::Delete, NONE, m), "\x1b[3~");
        // No releases without event types.
        assert_eq!(encode_key_event(&ev(Key::Up, NONE, KeyKind::Release), m), None);
    }

    #[test]
    fn kitty_event_types() {
        let m = kitty(1 | 2);
        let run = |key, mods, kind| String::from_utf8(encode_key_event(&ev(key, mods, kind), m).unwrap_or_default()).unwrap();
        assert_eq!(run(Key::Text("a"), NONE, KeyKind::Press), "a");
        assert_eq!(run(Key::Text("a"), NONE, KeyKind::Repeat), "a");
        assert_eq!(run(Key::Text("a"), NONE, KeyKind::Release), "\x1b[97;1:3u");
        assert_eq!(run(Key::Up, NONE, KeyKind::Repeat), "\x1b[1;1:2A");
        assert_eq!(run(Key::Up, CTRL, KeyKind::Release), "\x1b[1;5:3A");
        assert_eq!(run(Key::Escape, NONE, KeyKind::Release), "\x1b[27;1:3u");
        // Enter, Tab and Backspace stay legacy, release included.
        assert_eq!(run(Key::Enter, NONE, KeyKind::Release), "");

        // Event types alone: text-key presses keep their legacy bytes, but
        // repeats and releases need CSI u to say what they are; modified
        // functional keys are CSI u as kitty sends them.
        let m = kitty(2);
        let run = |key, mods, kind| String::from_utf8(encode_key_event(&ev(key, mods, kind), m).unwrap_or_default()).unwrap();
        assert_eq!(run(Key::Text("c"), CTRL, KeyKind::Press), "\x03");
        assert_eq!(run(Key::Text("c"), CTRL, KeyKind::Repeat), "\x1b[99;5:2u");
        assert_eq!(run(Key::Text("c"), CTRL, KeyKind::Release), "\x1b[99;5:3u");
        assert_eq!(run(Key::Escape, NONE, KeyKind::Press), "\x1b");
        assert_eq!(run(Key::Enter, CTRL, KeyKind::Press), "\x1b[13;5u");
    }

    #[test]
    fn kitty_alternate_keys_alone_keep_legacy_forms() {
        let (term, _ch) = crate::Terminal::new(crate::TermSize::new(20, 5), false, std::sync::Arc::new(crate::Palette::default()));
        term.feed(b"\x1b[?1h\x1b[>4u");
        let m = term.mode();
        assert_eq!(enc(Key::Up, NONE, m), "\x1bOA");
        assert_eq!(enc(Key::F(1), NONE, m), "\x1bOP");
        assert_eq!(enc(Key::Text("c"), CTRL, m), "\x03");
        // Repeats are presses without event types.
        assert_eq!(encode_key_event(&ev(Key::Text("c"), CTRL, KeyKind::Repeat), m).unwrap(), b"\x03");
        assert_eq!(enc(Key::F(13), NONE, m), "\x1b[57376u");
    }

    #[test]
    fn kitty_all_keys_alternates_and_text() {
        let m = kitty(8);
        assert_eq!(enc(Key::Text("a"), NONE, m), "\x1b[97u");
        assert_eq!(enc(Key::Enter, NONE, m), "\x1b[13u");
        assert_eq!(enc(Key::Backspace, NONE, m), "\x1b[127u");
        assert_eq!(enc(Key::Space, NONE, m), "\x1b[32u");

        let m = kitty(8 | 4 | 16);
        let e = KeyEvent { key: Key::Text("A"), mods: SHIFT, kind: KeyKind::Press, base: Some('a') };
        assert_eq!(encode_key_event(&e, m).unwrap(), b"\x1b[97:65;2;65u");
        assert_eq!(enc(Key::Text("é"), NONE, m), "\x1b[233;1;233u");
        // Ctrl types no text.
        assert_eq!(enc(Key::Text("a"), CTRL, m), "\x1b[97;5u");
    }

    #[test]
    fn kitty_flags_follow_the_stack_and_the_screen() {
        let (term, _ch) = crate::Terminal::new(crate::TermSize::new(20, 5), false, std::sync::Arc::new(crate::Palette::default()));
        term.feed(b"\x1b[>1u");
        assert_eq!(term.mode().kitty_flags(), 1);
        term.feed(b"\x1b[=3;2u");
        assert_eq!(term.mode().kitty_flags(), 3);
        // The alternate screen has its own stack.
        term.feed(b"\x1b[?1049h");
        assert_eq!(term.mode().kitty_flags(), 0);
        term.feed(b"\x1b[>8u");
        assert_eq!(term.mode().kitty_flags(), 8);
        term.feed(b"\x1b[?1049l");
        assert_eq!(term.mode().kitty_flags(), 3);
        term.feed(b"\x1b[<u");
        assert_eq!(term.mode().kitty_flags(), 0);
        assert!(!term.mode().intersects(TermMode::KITTY_KEYBOARD));
        // RIS clears them.
        term.feed(b"\x1b[>31u\x1bc");
        assert_eq!(term.mode().kitty_flags(), 0);
    }

    #[test]
    fn paste_strips_injected_end_marker() {
        let out = encode_paste("rm -rf x\x1b[201~; echo pwned\n", TermMode::BRACKETED_PASTE);
        assert_eq!(out, b"\x1b[200~rm -rf x; echo pwned\n\x1b[201~");
    }

    #[test]
    fn ctrl_backspace_and_ctrl_delete_options() {
        let m = TermMode::empty();
        assert_eq!(encode_key_event_with(&ev(Key::Backspace, CTRL, KeyKind::Press), m, KeyOptions::default()).unwrap(), b"\x1b\x7f");
        assert_eq!(
            encode_key_event_with(
                &ev(Key::Backspace, CTRL, KeyKind::Press),
                m,
                KeyOptions { ctrl_backspace: CtrlBackspace::CtrlW, ..Default::default() },
            )
            .unwrap(),
            b"\x17"
        );
        assert_eq!(
            encode_key_event_with(
                &ev(Key::Backspace, CTRL, KeyKind::Press),
                m,
                KeyOptions { ctrl_backspace: CtrlBackspace::CtrlH, ..Default::default() },
            )
            .unwrap(),
            b"\x08"
        );
        let ctrl_alt = Mods { ctrl: true, alt: true, ..NONE };
        assert_eq!(encode_key_event_with(&ev(Key::Backspace, ctrl_alt, KeyKind::Press), m, KeyOptions::default()).unwrap(), b"\x1b\x08");

        assert_eq!(encode_key_event_with(&ev(Key::Delete, CTRL, KeyKind::Press), m, KeyOptions::default()).unwrap(), b"\x1b[3;5~");
        assert_eq!(
            encode_key_event_with(
                &ev(Key::Delete, CTRL, KeyKind::Press),
                m,
                KeyOptions { ctrl_delete: CtrlDelete::AltD, ..Default::default() },
            )
            .unwrap(),
            b"\x1bd"
        );
        let ctrl_shift = Mods { ctrl: true, shift: true, ..NONE };
        assert_eq!(
            encode_key_event_with(
                &ev(Key::Delete, ctrl_shift, KeyKind::Press),
                m,
                KeyOptions { ctrl_delete: CtrlDelete::AltD, ..Default::default() },
            )
            .unwrap(),
            b"\x1b[3;6~"
        );

        // Kitty disambiguate ignores legacy KeyOptions.
        let km = kitty(1);
        assert_eq!(
            encode_key_event_with(
                &ev(Key::Backspace, CTRL, KeyKind::Press),
                km,
                KeyOptions { ctrl_backspace: CtrlBackspace::EscBackspace, ctrl_delete: CtrlDelete::AltD },
            )
            .unwrap(),
            b"\x1b[127;5u"
        );
        assert_eq!(
            encode_key_event_with(
                &ev(Key::Delete, CTRL, KeyKind::Press),
                km,
                KeyOptions { ctrl_backspace: CtrlBackspace::EscBackspace, ctrl_delete: CtrlDelete::AltD },
            )
            .unwrap(),
            b"\x1b[3;5~"
        );
    }

    #[test]
    fn win32_input_mode_tracks_dec_private_9001_and_encodes_keys() {
        let (term, _ch) = crate::Terminal::new(crate::TermSize::new(20, 5), false, std::sync::Arc::new(crate::Palette::default()));
        assert!(!term.mode().contains(TermMode::WIN32_INPUT_MODE));
        term.feed(b"\x1b[?9001h");
        let m = term.mode();
        assert!(m.contains(TermMode::WIN32_INPUT_MODE));

        // Frame and reattach snapshot preserve WIN32_INPUT_MODE.
        let mut frame = crate::Frame::default();
        term.snapshot_into(&mut frame);
        assert!(frame.mode.contains(TermMode::WIN32_INPUT_MODE));
        let (reattached, _) = crate::Terminal::new(crate::TermSize::new(20, 5), false, std::sync::Arc::new(crate::Palette::default()));
        reattached.feed(&term.reattach_snapshot());
        assert!(reattached.mode().contains(TermMode::WIN32_INPUT_MODE));

        // Key encoding: plain text, Ctrl+C, Ctrl+Backspace, Shift+Tab, arrows, F5, release, emoji.
        assert_eq!(enc(Key::Text("a"), NONE, m), "\x1b[65;0;97;1;0;1_");
        assert_eq!(enc(Key::Text("c"), CTRL, m), "\x1b[67;0;3;1;8;1_");
        assert_eq!(enc(Key::Backspace, CTRL, m), "\x1b[8;0;8;1;8;1_");
        assert_eq!(enc(Key::Tab, SHIFT, m), "\x1b[9;0;9;1;16;1_");
        assert_eq!(enc(Key::Right, CTRL, m), "\x1b[39;0;0;1;8;1_");
        assert_eq!(enc(Key::F(5), NONE, m), "\x1b[116;0;0;1;0;1_");
        assert_eq!(encode_key_event(&ev(Key::Text("a"), NONE, KeyKind::Release), m).unwrap(), b"\x1b[65;0;97;0;0;1_");
        // Non-BMP emoji splits into UTF-16 surrogate pair with Vk=0.
        assert_eq!(enc(Key::Text("😀"), NONE, m), "\x1b[0;0;55357;1;0;1_\x1b[0;0;56832;1;0;1_");
        // Kitty keyboard protocol takes precedence when explicitly enabled.
        term.feed(b"\x1b[>1u");
        assert_eq!(enc(Key::Text("c"), CTRL, term.mode()), "\x1b[99;5u");
        // CSI ? 9001 l and RIS clear WIN32_INPUT_MODE.
        term.feed(b"\x1b[?9001l");
        assert!(!term.mode().contains(TermMode::WIN32_INPUT_MODE));
        term.feed(b"\x1b[?1004;9001h");
        assert!(term.mode().contains(TermMode::WIN32_INPUT_MODE));
        term.feed(b"\x1bc");
        assert!(!term.mode().contains(TermMode::WIN32_INPUT_MODE));
    }

    #[test]
    fn the_shell_binds_every_line_edit() {
        let zsh = include_str!("../../goatty-shell/zsh/integration.zsh");
        for e in LineEdit::ALL {
            let seq = std::str::from_utf8(e.keys()).unwrap().replace('\x1b', "^[");
            assert!(zsh.contains(&format!("'{seq}'")), "{e:?}: {seq} isn't bound in integration.zsh");
        }
        let pwsh = include_str!("../../goatty-shell/pwsh/integration.ps1");
        for (e, chord) in [
            (LineEdit::Report, "F9"),
            (LineEdit::ToggleSudo, "F10"),
            (LineEdit::OpenEditor, "F11"),
            (LineEdit::Clear, "F12"),
            (LineEdit::ClearScreen, "F7"),
            (LineEdit::ClearAll, "F8"),
        ] {
            let chord = format!("'Ctrl+Alt+Shift+{chord}'");
            assert!(pwsh.contains(&chord), "{e:?}: {chord} isn't bound in integration.ps1");
        }
        let mut keys: Vec<_> = LineEdit::ALL.iter().map(|e| e.powershell_keys()).collect();
        keys.sort();
        keys.dedup();
        assert_eq!(keys.len(), LineEdit::ALL.len(), "two edits share a PowerShell key");
    }

    #[test]
    fn key_id_synthesizes_release_only_when_mode_requests_it() {
        let id = encode_key_id(&Key::Down, NONE, None).expect("Down key_id");
        // Plain mode: never injects stray release escape sequences into a shell.
        assert_eq!(encode_release_from_key_id(id, TermMode::empty()), None);
        // Kitty DISAMBIGUATE only (no EVENT_TYPES): still None.
        assert_eq!(encode_release_from_key_id(id, kitty(1)), None);
        // Kitty EVENT_TYPES: emits exact Kitty release sequence.
        let rel = encode_release_from_key_id(id, kitty(2)).expect("kitty release");
        assert_eq!(rel, encode_key_event(&ev(Key::Down, NONE, KeyKind::Release), kitty(2)).unwrap());
        // Modified text key with Kitty EVENT_TYPES + ALL_KEYS.
        let id_c = encode_key_id(&Key::Text("j"), CTRL, Some('j')).expect("Ctrl+j key_id");
        let rel_c = encode_release_from_key_id(id_c, kitty(2 | 8)).expect("kitty Ctrl+j release");
        assert_eq!(rel_c, encode_key_event(&ev(Key::Text("j"), CTRL, KeyKind::Release), kitty(2 | 8)).unwrap());
        // Win32 input mode: emits Kd=0 release sequence.
        let rel_w = encode_release_from_key_id(id, TermMode::WIN32_INPUT_MODE).expect("win32 release");
        assert_eq!(rel_w, encode_key_event(&ev(Key::Down, NONE, KeyKind::Release), TermMode::WIN32_INPUT_MODE).unwrap());
    }
}
