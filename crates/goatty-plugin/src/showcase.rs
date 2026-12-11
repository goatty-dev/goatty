//! `plugins/<id>/showcase.toml`: how galleries (the website's, Settings →
//! Plugins → Browse) show a plugin. A gallery `group` and 1–4 examples:
//! what you type or press, what it does, and what the terminal prints back.
//!
//! It is presentation only: it never changes what goatty installs and
//! never appears in an install plan. It isn't versioned (it sits next to
//! the version directories), but the signed index pins its sha256 like
//! every other file ([`crate::index::Entry::showcase`]).
//!
//! Output is marked up with the 16 ANSI color names (`<red>…</red>`,
//! `<bright-blue>`, `<b> <dim> <i> <u>`, `&lt; &gt; &amp;`) so each gallery
//! maps them to its own theme. [`check`] is the strict check registries
//! run; [`parse`] and [`markup_lenient`] are what galleries use, so a
//! newer field, group or tag never breaks an older reader.

use serde::{Deserialize, Serialize};
use unicode_width::UnicodeWidthStr;

/// The file, in `plugins/<id>/`.
pub const FILE: &str = "showcase.toml";

/// The gallery groups: id and label, in the order galleries show them.
pub const GROUPS: &[(&str, &str)] = &[
    ("files", "Files & search"),
    ("git", "Git & projects"),
    ("languages", "Languages"),
    ("data", "Data, APIs & cloud"),
    ("shell", "Shell helpers"),
    ("system", "System & network"),
];

/// Where plugins without a showcase, or with a group this goatty doesn't
/// know, are listed (last).
pub const OTHER: &str = "More tools";

pub const MAX_EXAMPLES: usize = 4;
pub const MAX_TYPE_COLUMNS: usize = 60;
pub const MAX_DOES_CHARS: usize = 80;
pub const MAX_OUTPUT_LINES: usize = 8;
pub const MAX_OUTPUT_COLUMNS: usize = 80;

/// The label of group `id`; [`OTHER`] for none or one this goatty doesn't know.
pub fn group_label(id: Option<&str>) -> &'static str {
    id.and_then(|id| GROUPS.iter().find(|(g, _)| *g == id)).map_or(OTHER, |(_, label)| label)
}

/// Where group `id` sorts: [`GROUPS`] order, unknown and none last.
pub fn group_rank(id: Option<&str>) -> usize {
    id.and_then(|id| GROUPS.iter().position(|(g, _)| *g == id)).unwrap_or(GROUPS.len())
}

/// A parsed `showcase.toml`. Unknown fields are ignored here (a newer
/// format still reads); [`check`] rejects them.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Showcase {
    pub group: String,
    #[serde(rename = "example", default)]
    pub examples: Vec<Example>,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Example {
    /// What you type at the prompt.
    #[serde(rename = "type", default, skip_serializing_if = "Option::is_none")]
    pub typed: Option<String>,
    /// A key combination (`Ctrl+R`), instead of `type`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub keys: Option<String>,
    /// What it does, in a few plain words.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub does: Option<String>,
    /// What the terminal prints back, as markup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
    /// The typed command is shown as an unknown command.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub fails: bool,
}

impl Example {
    /// What a gallery row shows as the plugin's trigger: the first word
    /// typed, or the keys.
    pub fn trigger(&self) -> Option<&str> {
        match (&self.typed, &self.keys) {
            (Some(t), _) => t.split_whitespace().next(),
            (None, Some(k)) => Some(k.trim()),
            (None, None) => None,
        }
    }

    /// The output as lines of styled spans; markup this reader doesn't
    /// understand shows as text.
    pub fn output_lines(&self) -> Vec<Line> {
        self.output.as_deref().map(markup_lenient).unwrap_or_default()
    }
}

impl Showcase {
    /// The first example's trigger.
    pub fn trigger(&self) -> Option<&str> {
        self.examples.first().and_then(Example::trigger)
    }
}

/// Parse leniently: TOML structure only, no rules. For readers.
pub fn parse(text: &str) -> Result<Showcase, String> {
    toml::from_str(text).map_err(|e| e.message().to_owned())
}

/// The strict check registries run: every problem, not just the first.
pub fn check(text: &str) -> Result<Showcase, Vec<String>> {
    let table: toml::Table = toml::from_str(text).map_err(|e| vec![e.message().to_owned()])?;
    let mut problems = Vec::new();
    for key in table.keys() {
        if !matches!(key.as_str(), "group" | "example") {
            problems.push(format!("unknown field {key:?} (use group and [[example]])"));
        }
    }
    if let Some(toml::Value::Array(examples)) = table.get("example") {
        for (i, e) in examples.iter().enumerate() {
            if let toml::Value::Table(t) = e {
                for key in t.keys() {
                    if !matches!(key.as_str(), "type" | "keys" | "does" | "output" | "fails") {
                        problems.push(format!("example {}: unknown field {key:?}", i + 1));
                    }
                }
            }
        }
    }
    let s: Showcase = match toml::from_str(text) {
        Ok(s) => s,
        Err(e) => {
            problems.push(e.message().to_owned());
            return Err(problems);
        }
    };
    problems.extend(validate(&s));
    if problems.is_empty() { Ok(s) } else { Err(problems) }
}

/// The rules (see `docs/plugins.md`), as messages.
pub fn validate(s: &Showcase) -> Vec<String> {
    let mut p = Vec::new();
    if !GROUPS.iter().any(|(g, _)| *g == s.group) {
        let ids: Vec<&str> = GROUPS.iter().map(|(g, _)| *g).collect();
        p.push(format!("group {:?} isn't one of {}", s.group, ids.join(", ")));
    }
    if s.examples.is_empty() || s.examples.len() > MAX_EXAMPLES {
        p.push(format!("has {} examples; give 1 to {MAX_EXAMPLES} [[example]]", s.examples.len()));
    }
    for (i, e) in s.examples.iter().enumerate() {
        let at = format!("example {}", i + 1);
        match (&e.typed, &e.keys) {
            (Some(_), Some(_)) => p.push(format!("{at}: give type or keys, not both")),
            (None, None) => p.push(format!("{at}: needs type (what you type) or keys (what you press)")),
            _ => {}
        }
        if let Some(t) = &e.typed {
            text_rules(&format!("{at}: type"), t, &mut p);
            if t.trim().is_empty() {
                p.push(format!("{at}: type is empty"));
            } else if t.contains('\n') {
                p.push(format!("{at}: type must be one line"));
            } else if t.width() > MAX_TYPE_COLUMNS {
                p.push(format!("{at}: type is {} columns; at most {MAX_TYPE_COLUMNS}", t.width()));
            }
        }
        if let Some(k) = &e.keys {
            text_rules(&format!("{at}: keys"), k, &mut p);
            if let Err(why) = check_keys(k) {
                p.push(format!("{at}: keys {k:?}: {why}"));
            }
        }
        if e.fails && e.typed.is_none() {
            p.push(format!("{at}: fails needs type (it shows the typed command as unknown)"));
        }
        if let Some(d) = &e.does {
            text_rules(&format!("{at}: does"), d, &mut p);
            if d.trim().is_empty() {
                p.push(format!("{at}: does is empty; leave it out instead"));
            } else if d.contains('\n') {
                p.push(format!("{at}: does must be one line"));
            } else if d.chars().count() > MAX_DOES_CHARS {
                p.push(format!("{at}: does is {} characters; at most {MAX_DOES_CHARS}", d.chars().count()));
            }
        }
        if let Some(o) = &e.output {
            text_rules(&format!("{at}: output"), o, &mut p);
            match markup(o) {
                Err(why) => p.push(format!("{at}: output: {why}")),
                Ok(lines) => {
                    if lines.len() > MAX_OUTPUT_LINES {
                        p.push(format!("{at}: output has {} lines; at most {MAX_OUTPUT_LINES}", lines.len()));
                    }
                    for (n, l) in lines.iter().enumerate() {
                        let w = line_width(l);
                        if w > MAX_OUTPUT_COLUMNS {
                            p.push(format!("{at}: output line {} is {w} columns; at most {MAX_OUTPUT_COLUMNS}", n + 1));
                        }
                    }
                }
            }
        }
    }
    p
}

/// Printable text only: no tabs, control characters or raw escapes.
fn text_rules(at: &str, s: &str, p: &mut Vec<String>) {
    if let Some(c) = s.chars().find(|c| *c != '\n' && (c.is_control() || matches!(*c, '\u{2028}' | '\u{2029}'))) {
        let what = match c {
            '\t' => "a tab (use spaces)".to_owned(),
            '\u{1b}' => "a raw escape code (use the color markup)".to_owned(),
            c => format!("the control character U+{:04X}", c as u32),
        };
        p.push(format!("{at} contains {what}"));
    }
}

const KEY_MODIFIERS: &[&str] = &["Ctrl", "Alt", "Shift", "Super", "Cmd"];
const NAMED_KEYS: &[&str] =
    &["Enter", "Tab", "Esc", "Space", "Backspace", "Delete", "Insert", "Home", "End", "PageUp", "PageDown", "Up", "Down", "Left", "Right"];

/// `Ctrl+Shift+P`: modifiers (Ctrl, Alt, Shift, Super, Cmd) and one key (a
/// character, F1–F24 or a named key), joined by `+`, as Settings →
/// Shortcuts writes them.
pub fn check_keys(k: &str) -> Result<(), String> {
    let parts: Vec<&str> =
        if let Some(mods) = k.strip_suffix("++") { mods.split('+').chain(["+"]).collect() } else { k.split('+').collect() };
    let (key, mods) = parts.split_last().ok_or("empty")?;
    for m in mods {
        if !KEY_MODIFIERS.contains(m) {
            return Err(format!("unknown modifier {m:?} (use {})", KEY_MODIFIERS.join(", ")));
        }
    }
    let mut chars = key.chars();
    let single = matches!((chars.next(), chars.next()), (Some(c), None) if !c.is_whitespace() && !c.is_control());
    let function = key.strip_prefix('F').and_then(|n| n.parse::<u8>().ok()).is_some_and(|n| (1..=24).contains(&n));
    if single || function || NAMED_KEYS.contains(key) {
        Ok(())
    } else {
        Err(format!("unknown key {key:?} (a character, F1–F24, or one of {})", NAMED_KEYS.join(", ")))
    }
}

// ---- Markup --------------------------------------------------------------

/// The 8 color names; `bright-<name>` adds 8.
pub const COLORS: &[&str] = &["black", "red", "green", "yellow", "blue", "magenta", "cyan", "white"];

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Style {
    /// An ANSI color, 0–15; `None`: the theme's foreground.
    pub color: Option<u8>,
    pub bold: bool,
    pub dim: bool,
    pub italic: bool,
    pub underline: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Span {
    pub text: String,
    pub style: Style,
}

pub type Line = Vec<Span>;

/// The display width of a line.
pub fn line_width(l: &Line) -> usize {
    l.iter().map(|s| s.text.width()).sum()
}

/// The color index of a tag name (`red` 1, `bright-red` 9).
pub fn color_index(name: &str) -> Option<u8> {
    let (bright, base) = match name.strip_prefix("bright-") {
        Some(b) => (8, b),
        None => (0, name),
    };
    COLORS.iter().position(|c| *c == base).map(|i| i as u8 + bright)
}

/// The tag name of color `i` (0–15).
pub fn color_name(i: u8) -> String {
    let base = COLORS[usize::from(i % 8)];
    if i >= 8 { format!("bright-{base}") } else { base.to_owned() }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Tag {
    Color(u8),
    Bold,
    Dim,
    Italic,
    Underline,
}

impl Tag {
    fn parse(name: &str) -> Option<Tag> {
        Some(match name {
            "b" => Tag::Bold,
            "dim" => Tag::Dim,
            "i" => Tag::Italic,
            "u" => Tag::Underline,
            n => Tag::Color(color_index(n)?),
        })
    }
}

fn style_of(stack: &[(Tag, &str)]) -> Style {
    let mut s = Style::default();
    for (t, _) in stack {
        match t {
            Tag::Color(c) => s.color = Some(*c),
            Tag::Bold => s.bold = true,
            Tag::Dim => s.dim = true,
            Tag::Italic => s.italic = true,
            Tag::Underline => s.underline = true,
        }
    }
    s
}

/// Parse output markup strictly: tags must be known, nest and close;
/// `&` only starts `&lt;`, `&gt;` or `&amp;`. One trailing newline (TOML's
/// `"""` puts one before the closing quotes) is dropped.
pub fn markup(s: &str) -> Result<Vec<Line>, String> {
    parse_markup(s, true)
}

/// Parse output markup for display: anything [`markup`] would reject shows
/// as the text it is, and open tags close at the end.
pub fn markup_lenient(s: &str) -> Vec<Line> {
    parse_markup(s, false).unwrap_or_default()
}

fn parse_markup(s: &str, strict: bool) -> Result<Vec<Line>, String> {
    let s = s.strip_suffix('\n').unwrap_or(s);
    let mut lines: Vec<Line> = vec![Vec::new()];
    let mut stack: Vec<(Tag, &str)> = Vec::new();
    let mut text = String::new();
    let flush = |text: &mut String, lines: &mut Vec<Line>, style: Style| {
        if text.is_empty() {
            return;
        }
        let line = lines.last_mut().expect("a line");
        match line.last_mut() {
            Some(last) if last.style == style => last.text.push_str(text),
            _ => line.push(Span { text: text.clone(), style }),
        }
        text.clear();
    };
    let mut rest = s;
    while let Some(c) = rest.chars().next() {
        match c {
            '\n' => {
                flush(&mut text, &mut lines, style_of(&stack));
                lines.push(Vec::new());
                rest = &rest[1..];
            }
            '<' => {
                let tag = rest[1..].find('>').map(|end| &rest[1..=end]);
                let parsed = tag.and_then(|t| match t.strip_prefix('/') {
                    Some(name) => Tag::parse(name).map(|tag| (true, name, tag)),
                    None => Tag::parse(t).map(|tag| (false, t, tag)),
                });
                match (tag, parsed) {
                    (Some(t), Some((closing, name, tag))) => {
                        if closing {
                            match stack.last() {
                                Some((_, open)) if *open == name => {
                                    flush(&mut text, &mut lines, style_of(&stack));
                                    stack.pop();
                                }
                                Some((_, open)) if strict => return Err(format!("</{name}> closes <{open}>")),
                                None if strict => return Err(format!("</{name}> closes nothing")),
                                _ => {
                                    // Lenient: close up to the matching tag, if open.
                                    if let Some(i) = stack.iter().rposition(|(_, open)| *open == name) {
                                        flush(&mut text, &mut lines, style_of(&stack));
                                        stack.truncate(i);
                                    }
                                }
                            }
                        } else {
                            flush(&mut text, &mut lines, style_of(&stack));
                            stack.push((tag, name));
                        }
                        rest = &rest[t.len() + 2..];
                    }
                    (t, _) => {
                        if strict {
                            return Err(match t {
                                Some(t) => format!("unknown tag <{t}> (colors, bright-colors, b, dim, i, u; write &lt; for <)"),
                                None => "a < without > (write &lt; for <)".to_owned(),
                            });
                        }
                        text.push('<');
                        rest = &rest[1..];
                    }
                }
            }
            '>' if strict => return Err("a bare > (write &gt;)".to_owned()),
            '&' => {
                let entity = [("&lt;", '<'), ("&gt;", '>'), ("&amp;", '&')].into_iter().find(|(e, _)| rest.starts_with(e));
                match entity {
                    Some((e, ch)) => {
                        text.push(ch);
                        rest = &rest[e.len()..];
                    }
                    None if strict => return Err("a bare & (write &amp;)".to_owned()),
                    None => {
                        text.push('&');
                        rest = &rest[1..];
                    }
                }
            }
            c => {
                text.push(c);
                rest = &rest[c.len_utf8()..];
            }
        }
    }
    flush(&mut text, &mut lines, style_of(&stack));
    if strict && let Some((_, open)) = stack.last() {
        return Err(format!("<{open}> is never closed"));
    }
    Ok(lines)
}

/// Escape text for markup.
pub fn escape(s: &str) -> String {
    s.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;")
}

/// Lines back to markup: each span's color outermost, then `b`, `dim`,
/// `i`, `u`.
pub fn to_markup(lines: &[Line]) -> String {
    let mut out = String::new();
    for (n, line) in lines.iter().enumerate() {
        if n > 0 {
            out.push('\n');
        }
        for span in line {
            let st = span.style;
            let mut tags: Vec<String> = Vec::new();
            if let Some(c) = st.color {
                tags.push(color_name(c));
            }
            for (on, t) in [(st.bold, "b"), (st.dim, "dim"), (st.italic, "i"), (st.underline, "u")] {
                if on {
                    tags.push(t.to_owned());
                }
            }
            // Whitespace needs no style.
            if span.text.trim().is_empty() {
                tags.clear();
            }
            for t in &tags {
                out.push_str(&format!("<{t}>"));
            }
            out.push_str(&escape(&span.text));
            for t in tags.iter().rev() {
                out.push_str(&format!("</{t}>"));
            }
        }
    }
    out
}

/// Lines as ANSI escape codes, for a terminal.
pub fn to_ansi(lines: &[Line]) -> String {
    let mut out = String::new();
    for (n, line) in lines.iter().enumerate() {
        if n > 0 {
            out.push('\n');
        }
        for span in line {
            out.push_str(&sgr(span.style));
            out.push_str(&span.text);
            out.push_str("\x1b[0m");
        }
    }
    out
}

/// The SGR sequence that sets `style` from a reset.
pub fn sgr(style: Style) -> String {
    let mut codes: Vec<String> = vec!["0".into()];
    if style.bold {
        codes.push("1".into());
    }
    if style.dim {
        codes.push("2".into());
    }
    if style.italic {
        codes.push("3".into());
    }
    if style.underline {
        codes.push("4".into());
    }
    if let Some(c) = style.color {
        codes.push(if c < 8 { (30 + c).to_string() } else { (90 + c - 8).to_string() });
    }
    format!("\x1b[{}m", codes.join(";"))
}

// ---- Captured output -----------------------------------------------------

/// xterm's default 16 colors, to map 256-color and true-color output onto
/// the nearest one.
const XTERM16: [(u8, u8, u8); 16] = [
    (0, 0, 0),
    (205, 0, 0),
    (0, 205, 0),
    (205, 205, 0),
    (0, 0, 238),
    (205, 0, 205),
    (0, 205, 205),
    (229, 229, 229),
    (127, 127, 127),
    (255, 0, 0),
    (0, 255, 0),
    (255, 255, 0),
    (92, 92, 255),
    (255, 0, 255),
    (0, 255, 255),
    (255, 255, 255),
];

fn nearest16(r: u8, g: u8, b: u8) -> u8 {
    let d = |(cr, cg, cb): (u8, u8, u8)| {
        let (dr, dg, db) = (i32::from(cr) - i32::from(r), i32::from(cg) - i32::from(g), i32::from(cb) - i32::from(b));
        dr * dr + dg * dg + db * db
    };
    (0..16u8).min_by_key(|i| d(XTERM16[usize::from(*i)])).unwrap_or(7)
}

fn color256(n: u16) -> Option<u8> {
    match n {
        0..=15 => Some(n as u8),
        16..=231 => {
            let n = n - 16;
            let level = |v: u16| if v == 0 { 0 } else { (55 + v * 40) as u8 };
            Some(nearest16(level(n / 36), level((n / 6) % 6), level(n % 6)))
        }
        232..=255 => {
            let v = (8 + (n - 232) * 10) as u8;
            Some(nearest16(v, v, v))
        }
        _ => None,
    }
}

/// Apply one SGR sequence's parameters (`1;31`, `38;5;208`, `38:2::1:2:3`).
fn apply_sgr(style: &mut Style, params: &str) {
    // Colon sub-parameters belong to their parameter.
    let groups: Vec<Vec<u16>> = params.split(';').map(|g| g.split(':').map(|n| n.parse().unwrap_or(0)).collect::<Vec<u16>>()).collect();
    let mut flat: Vec<u16> = Vec::new();
    let mut i = 0;
    while i < groups.len() {
        let g = &groups[i];
        let first = g.first().copied().unwrap_or(0);
        if g.len() > 1 && matches!(first, 38 | 48 | 58) {
            // `38:5:n`, `38:2:r:g:b` or `38:2::r:g:b` (with a color space id).
            let target = first == 38;
            match g.get(1) {
                Some(5) => {
                    if target {
                        style.color = g.get(2).and_then(|n| color256(*n)).or(style.color);
                    }
                }
                Some(2) => {
                    let rgb: Vec<u16> = if g.len() >= 6 { g[3..6].to_vec() } else { g[2..].to_vec() };
                    if target && rgb.len() == 3 {
                        style.color = Some(nearest16(rgb[0] as u8, rgb[1] as u8, rgb[2] as u8));
                    }
                }
                _ => {}
            }
            i += 1;
            continue;
        }
        if first == 4 && g.len() > 1 {
            style.underline = g[1] != 0;
            i += 1;
            continue;
        }
        flat.push(first);
        i += 1;
    }
    let mut i = 0;
    while i < flat.len() {
        match flat[i] {
            0 => *style = Style::default(),
            1 => style.bold = true,
            2 => style.dim = true,
            3 => style.italic = true,
            4 => style.underline = true,
            22 => {
                style.bold = false;
                style.dim = false;
            }
            23 => style.italic = false,
            24 => style.underline = false,
            n @ 30..=37 => style.color = Some((n - 30) as u8),
            n @ 90..=97 => style.color = Some((n - 90 + 8) as u8),
            39 => style.color = None,
            n @ (38 | 48 | 58) => {
                // `38;5;n` or `38;2;r;g;b`: consume the arguments.
                match flat.get(i + 1) {
                    Some(5) => {
                        if n == 38 {
                            style.color = flat.get(i + 2).and_then(|c| color256(*c)).or(style.color);
                        }
                        i += 2;
                    }
                    Some(2) => {
                        if n == 38
                            && let (Some(r), Some(g), Some(b)) = (flat.get(i + 2), flat.get(i + 3), flat.get(i + 4))
                        {
                            style.color = Some(nearest16(*r as u8, *g as u8, *b as u8));
                        }
                        i += 4;
                    }
                    _ => {}
                }
            }
            _ => {} // backgrounds, inverse, blink…: not shown
        }
        i += 1;
    }
}

/// Turn a program's output (ANSI escape codes, `\r\n`) into styled lines:
/// SGR colors become the 16 named colors (256 and true colors the nearest
/// one), every other escape code is dropped, tabs expand to 8 columns, a
/// carriage return starts its line over, and other control characters go.
pub fn from_ansi(bytes: &[u8]) -> Vec<Line> {
    let text = String::from_utf8_lossy(bytes);
    let mut lines: Vec<Line> = vec![Vec::new()];
    let mut style = Style::default();
    let push = |lines: &mut Vec<Line>, style: Style, c: char| {
        let line = lines.last_mut().expect("a line");
        match line.last_mut() {
            Some(last) if last.style == style => last.text.push(c),
            _ => line.push(Span { text: c.to_string(), style }),
        }
    };
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\x1b' => match chars.next() {
                Some('[') => {
                    let mut params = String::new();
                    let mut fin = None;
                    for c in chars.by_ref() {
                        if ('\x40'..='\x7e').contains(&c) {
                            fin = Some(c);
                            break;
                        }
                        params.push(c);
                    }
                    if fin == Some('m') && !params.starts_with(['<', '=', '>', '?']) {
                        apply_sgr(&mut style, if params.is_empty() { "0" } else { &params });
                    }
                }
                // OSC, DCS, SOS, PM, APC: up to BEL or ST.
                Some(']' | 'P' | 'X' | '^' | '_') => {
                    while let Some(c) = chars.next() {
                        if c == '\x07' || (c == '\x1b' && chars.next_if_eq(&'\\').is_some()) {
                            break;
                        }
                    }
                }
                // Character set designations take one more character.
                Some('(' | ')' | '*' | '+' | '#' | '%') => {
                    chars.next();
                }
                _ => {}
            },
            '\r' => {
                if chars.peek() != Some(&'\n') {
                    lines.last_mut().expect("a line").clear();
                }
            }
            '\n' => lines.push(Vec::new()),
            '\t' => {
                let w = line_width(lines.last().expect("a line"));
                for _ in 0..(8 - w % 8) {
                    push(&mut lines, style, ' ');
                }
            }
            '\x08' => {
                let line = lines.last_mut().expect("a line");
                if let Some(last) = line.last_mut() {
                    last.text.pop();
                    if last.text.is_empty() {
                        line.pop();
                    }
                }
            }
            c if c.is_control() => {}
            c => push(&mut lines, style, c),
        }
    }
    lines
}

/// What [`trim`] cut.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Trimmed {
    /// Lines dropped past [`MAX_OUTPUT_LINES`].
    pub lines: usize,
    /// Lines cut at [`MAX_OUTPUT_COLUMNS`].
    pub cut: usize,
}

/// Fit captured lines to the limits: trailing spaces and blank lines at
/// both ends go, then the first [`MAX_OUTPUT_LINES`] lines stay, each cut
/// at [`MAX_OUTPUT_COLUMNS`] columns.
pub fn trim(mut lines: Vec<Line>) -> (Vec<Line>, Trimmed) {
    for l in &mut lines {
        while let Some(last) = l.last_mut() {
            let kept = last.text.trim_end().len();
            last.text.truncate(kept);
            if last.text.is_empty() {
                l.pop();
            } else {
                break;
            }
        }
    }
    while lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    let lead = lines.iter().take_while(|l| l.is_empty()).count();
    lines.drain(..lead);
    let mut t = Trimmed::default();
    if lines.len() > MAX_OUTPUT_LINES {
        t.lines = lines.len() - MAX_OUTPUT_LINES;
        lines.truncate(MAX_OUTPUT_LINES);
        while lines.last().is_some_and(Vec::is_empty) {
            lines.pop();
        }
    }
    for l in &mut lines {
        if line_width(l) <= MAX_OUTPUT_COLUMNS {
            continue;
        }
        t.cut += 1;
        let mut left = MAX_OUTPUT_COLUMNS;
        let mut out: Line = Vec::new();
        for span in l.drain(..) {
            if left == 0 {
                break;
            }
            let mut text = String::new();
            for c in span.text.chars() {
                let w = unicode_width::UnicodeWidthChar::width(c).unwrap_or(0);
                if w > left {
                    left = 0;
                    break;
                }
                left -= w;
                text.push(c);
            }
            if !text.is_empty() {
                out.push(Span { text, style: span.style });
            }
        }
        *l = out;
    }
    (lines, t)
}

/// A TOML string for `s`: a basic string, or for multi-line text a
/// multi-line string that needs as little escaping as possible.
pub fn toml_string(s: &str, multiline: bool) -> String {
    if !multiline {
        return toml::Value::String(s.to_owned()).to_string();
    }
    if !s.contains('\\') && !s.contains("\"\"") {
        format!("\"\"\"\n{s}\n\"\"\"")
    } else if !s.contains("'''") {
        format!("'''\n{s}\n'''")
    } else {
        format!("\"\"\"\n{}\n\"\"\"", s.replace('\\', "\\\\").replace('"', "\\\""))
    }
}

/// One `[[example]]` table, ready to paste.
pub fn example_toml(e: &Example) -> String {
    let mut out = String::from("[[example]]\n");
    if let Some(t) = &e.typed {
        out.push_str(&format!("type = {}\n", toml_string(t, false)));
    }
    if let Some(k) = &e.keys {
        out.push_str(&format!("keys = {}\n", toml_string(k, false)));
    }
    match &e.does {
        Some(d) => out.push_str(&format!("does = {}\n", toml_string(d, false))),
        None => out.push_str("# does = \"what it does, in a few plain words\"\n"),
    }
    if e.fails {
        out.push_str("fails = true\n");
    }
    if let Some(o) = &e.output {
        out.push_str(&format!("output = {}\n", toml_string(o, true)));
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    const EZA: &str = r#"
group = "files"

[[example]]
type = "ll"
does = "long listing with each file's git status"
output = """
<blue><b>d</b></blue><yellow>r</yellow><red>w</red>  <dim>-</dim> <yellow>leon</yellow> <blue><b> src</b></blue>
<dim>.</dim><yellow>r</yellow>  Cargo.toml &lt;3 &amp; more
"""

[[example]]
keys = "Ctrl+R"
does = "search your history"
"#;

    #[test]
    fn parses_and_checks_the_example() {
        let s = check(EZA).unwrap();
        assert_eq!(s.group, "files");
        assert_eq!(s.trigger(), Some("ll"));
        assert_eq!(s.examples[1].trigger(), Some("Ctrl+R"));
        let lines = s.examples[0].output_lines();
        assert_eq!(lines.len(), 2, "the trailing newline isn't a line");
        assert_eq!(lines[0][0], Span { text: "d".into(), style: Style { color: Some(4), bold: true, ..Style::default() } });
        assert_eq!(lines[1].last().unwrap().text, "  Cargo.toml <3 & more");
        assert_eq!(group_label(Some("files")), "Files & search");
        assert_eq!(group_label(Some("games")), OTHER);
        assert_eq!(group_label(None), OTHER);
        assert!(group_rank(Some("system")) < group_rank(Some("nope")));
    }

    #[test]
    fn markup_round_trips() {
        let src = "<red><b>error</b></red>: &lt;none&gt;\n  <bright-cyan>ok</bright-cyan> <dim>&amp;</dim>";
        let lines = markup(src).unwrap();
        assert_eq!(lines[1][1].style.color, Some(14));
        assert_eq!(to_markup(&lines), src);
        assert_eq!(markup(&to_markup(&lines)).unwrap(), lines);
    }

    #[test]
    fn strict_markup_rejects_what_lenient_shows() {
        for (bad, why) in [
            ("<red>x", "never closed"),
            ("<red><b>x</red></b>", "closes <b>"),
            ("x</b>", "closes nothing"),
            ("<orange>x</orange>", "unknown tag"),
            ("a < b", "without >"),
            ("a <b c> d", "unknown tag"),
            ("a & b", "bare &"),
            ("a > b", "bare >"),
            ("<b", "without >"),
        ] {
            assert!(markup(bad).unwrap_err().contains(why), "{bad}: {:?}", markup(bad));
        }
        let lines = markup_lenient("<orange>x</orange> <red>open & a < b");
        let text: String = lines[0].iter().map(|s| s.text.as_str()).collect();
        assert_eq!(text, "<orange>x</orange> open & a < b");
        assert_eq!(lines[0].last().unwrap().style.color, Some(1));
        // A misnested close in lenient mode closes up to its tag.
        let lines = markup_lenient("<red><b>x</red>y");
        assert_eq!(lines[0][1], Span { text: "y".into(), style: Style::default() });
    }

    #[test]
    fn rules() {
        let problems = |t: &str| check(t).unwrap_err().join("\n");
        assert!(problems("group = \"games\"\n[[example]]\ntype = \"x\"").contains("isn't one of"));
        assert!(problems("group = \"git\"").contains("0 examples"));
        assert!(problems(&format!("group = \"git\"\n{}", "[[example]]\ntype = \"x\"\n".repeat(5))).contains("5 examples"));
        assert!(problems("group = \"git\"\n[[example]]\ndoes = \"x\"").contains("needs type"));
        assert!(problems("group = \"git\"\n[[example]]\ntype = \"x\"\nkeys = \"Ctrl+R\"").contains("not both"));
        assert!(problems("group = \"git\"\n[[example]]\nkeys = \"Ctrl+R\"\nfails = true").contains("fails needs type"));
        assert!(problems(&format!("group = \"git\"\n[[example]]\ntype = \"{}\"", "x".repeat(61))).contains("61 columns"));
        assert!(problems(&format!("group = \"git\"\n[[example]]\ntype = \"x\"\ndoes = \"{}\"", "x".repeat(81))).contains("81 characters"));
        assert!(problems("group = \"git\"\n[[example]]\ntype = \"x\"\noutput = \"a\\tb\"").contains("a tab"));
        assert!(problems("group = \"git\"\n[[example]]\ntype = \"x\"\noutput = \"\\u001b[31mred\"").contains("raw escape"));
        assert!(problems("group = \"git\"\n[[example]]\ntype = \"x\"\noutput = \"<red>x\"").contains("never closed"));
        let nine = "x\n".repeat(9);
        assert!(problems(&format!("group = \"git\"\n[[example]]\ntype = \"x\"\noutput = \"\"\"\n{nine}\"\"\"")).contains("9 lines"));
        let wide = "─".repeat(81);
        assert!(problems(&format!("group = \"git\"\n[[example]]\ntype = \"x\"\noutput = \"{wide}\"")).contains("81 columns"));
        assert!(problems("group = \"git\"\ncolor = 1\n[[example]]\ntype = \"x\"\nimage = \"a.png\"").contains("unknown field \"image\""));
        assert!(problems("group = \"git\"\n[[example]]\nkeys = \"Control+R\"").contains("unknown modifier"));
        assert!(problems("group = \"git\"\n[[example]]\nkeys = \"Ctrl+Return\"").contains("unknown key"));
        // Readers ignore what they don't know.
        assert_eq!(parse("group = \"games\"\nnew = 1\n[[example]]\ntype = \"x\"\nimage = \"a\"").unwrap().group, "games");
    }

    #[test]
    fn keys() {
        for ok in ["Ctrl+R", "Alt+T", "Ctrl+Shift+P", "Cmd+K", "F5", "Ctrl+F12", "Ctrl+Space", "Ctrl++", "Alt+.", "q"] {
            check_keys(ok).unwrap_or_else(|e| panic!("{ok}: {e}"));
        }
        for bad in ["", "Ctrl+", "ctrl+r", "Ctrl+Shift", "Ctrl+F25", "Hyper+X"] {
            assert!(check_keys(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn ansi_becomes_markup() {
        let raw = b"\x1b[1;34mdir\x1b[0m  \x1b[38;5;208mfile\x1b[m\r\n\x1b]8;;https://x\x07link\x1b]8;;\x1b\\\tend\x1b[K\r\nloading 10%\rdone\r\n";
        let lines = from_ansi(raw);
        assert_eq!(to_markup(&lines[..3]), "<blue><b>dir</b></blue>  <yellow>file</yellow>\nlink    end\ndone");
        let rgb = from_ansi(b"\x1b[38;2;0;200;0mok\x1b[39m \x1b[38:2::250:250:250mwhite");
        assert_eq!(to_markup(&rgb), "<green>ok</green> <bright-white>white</bright-white>");
        assert_eq!(to_markup(&from_ansi(b"\x1b[2;3mfaint\x1b[22m it\x1b[0m &")), "<dim><i>faint</i></dim><i> it</i> &amp;");
        assert_eq!(to_markup(&from_ansi(b"\x1b(Bab\x08c\x1b[?25l")), "ac");
    }

    #[test]
    fn trim_fits_the_limits() {
        let mut raw = String::from("\n\n");
        for i in 0..12 {
            raw.push_str(&format!("line {i}   \n"));
        }
        raw.push_str(&"y".repeat(100));
        // A blank line where the cut falls doesn't end the output.
        let (cut, _) = trim(from_ansi(b"1\n2\n3\n4\n5\n6\n7\n\n9\n"));
        assert_eq!(cut.len(), 7);
        let (lines, t) = trim(from_ansi(raw.as_bytes()));
        assert_eq!(lines.len(), MAX_OUTPUT_LINES);
        assert_eq!(lines[0][0].text, "line 0");
        assert_eq!(t, Trimmed { lines: 5, cut: 0 });
        let (lines, t) = trim(from_ansi(format!("\x1b[31m{}\x1b[32m{}", "r".repeat(70), "g".repeat(30)).as_bytes()));
        assert_eq!(line_width(&lines[0]), MAX_OUTPUT_COLUMNS);
        assert_eq!(lines[0][1].text, "g".repeat(10));
        assert_eq!(t.cut, 1);
    }

    #[test]
    fn examples_print_as_toml_that_checks() {
        let (lines, _) = trim(from_ansi(b"\x1b[32m\"name\"\x1b[0m: 1\nC:\\path"));
        let e = Example {
            typed: Some("jq '.name' \"x\"".into()),
            does: Some("pick a field".into()),
            output: Some(to_markup(&lines)),
            ..Example::default()
        };
        let text = format!("group = \"data\"\n\n{}", example_toml(&e));
        let s = check(&text).unwrap_or_else(|p| panic!("{p:?}\n{text}"));
        // TOML's """ leaves a newline before the closing quotes; the markup drops it.
        let got = Example { output: s.examples[0].output.as_deref().map(|o| o.trim_end_matches('\n').to_owned()), ..s.examples[0].clone() };
        assert_eq!(got, e);
        assert_eq!(toml_string("a \"b\"", true), "\"\"\"\na \"b\"\n\"\"\"");
        assert!(toml_string("a\\b", true).starts_with("'''"));
    }
}
