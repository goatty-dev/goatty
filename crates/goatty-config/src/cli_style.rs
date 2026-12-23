//! Colors for what goatty's command-line tools print (`goatty`, `goattyd`):
//! their `--help` and the multi-line reports people read (`net pair`,
//! `shell status`, …).
//!
//! Print through this module's [`println!`]/[`eprintln!`] (re-exported from
//! `anstream`), never `std`'s, wherever styled text goes out: they drop the
//! escape codes when the stream isn't a terminal, and honor `NO_COLOR`,
//! `CLICOLOR=0` and `CLICOLOR_FORCE`. So scripts that read the output and
//! tests see plain text, the same words, and the styling only marks them up.
//!
//! One palette, the one cargo and clap use, so goatty's help and its reports
//! look alike: section headings bold green, things to type bold cyan,
//! placeholders cyan, warnings bold yellow, errors bold red, asides dimmed.

use std::fmt;

pub use anstream::{eprint, eprintln, print, println};
use anstyle::{AnsiColor, Color, Style};

const fn fg(c: AnsiColor) -> Style {
    Style::new().fg_color(Some(Color::Ansi(c)))
}

/// Print `text` on stdout with its escape codes, also when it's piped or
/// under `NO_COLOR`: for output that is wrong without them (a QR code).
pub fn print_always(text: &str) -> std::io::Result<()> {
    use std::io::Write;
    let mut out = anstream::AutoStream::always(std::io::stdout().lock());
    out.write_all(text.as_bytes())?;
    out.flush()
}

/// Section headings ("Paired devices:", "Usage:").
pub const HEADING: Style = fg(AnsiColor::Green).bold();
/// Something to type or copy: a command, a pairing code, a flag.
pub const LITERAL: Style = fg(AnsiColor::Cyan).bold();
/// A placeholder or a name the user picked (a host, a device, a key).
pub const PLACEHOLDER: Style = fg(AnsiColor::Cyan);
/// Something that worked or is on.
pub const GOOD: Style = fg(AnsiColor::Green);
/// Something that needs attention.
pub const WARN: Style = fg(AnsiColor::Yellow).bold();
/// Something that failed.
pub const ERROR: Style = fg(AnsiColor::Red).bold();
/// Asides: hints, explanations in parentheses, timestamps.
pub const DIM: Style = Style::new().dimmed();
/// The left column of a `label  value` report.
pub const LABEL: Style = Style::new().bold();

/// `text` in `style`; displays as the text wrapped in the style's escapes.
pub struct Paint<T>(pub Style, pub T);

impl<T: fmt::Display> fmt::Display for Paint<T> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}{}{:#}", self.0, self.1, self.0)
    }
}

pub fn heading<T: fmt::Display>(t: T) -> Paint<T> {
    Paint(HEADING, t)
}
pub fn literal<T: fmt::Display>(t: T) -> Paint<T> {
    Paint(LITERAL, t)
}
pub fn name<T: fmt::Display>(t: T) -> Paint<T> {
    Paint(PLACEHOLDER, t)
}
pub fn good<T: fmt::Display>(t: T) -> Paint<T> {
    Paint(GOOD, t)
}
pub fn warn<T: fmt::Display>(t: T) -> Paint<T> {
    Paint(WARN, t)
}
pub fn error<T: fmt::Display>(t: T) -> Paint<T> {
    Paint(ERROR, t)
}
pub fn dim<T: fmt::Display>(t: T) -> Paint<T> {
    Paint(DIM, t)
}
pub fn bold<T: fmt::Display>(t: T) -> Paint<T> {
    Paint(Style::new().bold(), t)
}

/// A report's left column, padded to `width` before it is styled (escape
/// codes would otherwise count toward the padding).
pub fn label(text: &str, width: usize) -> Paint<String> {
    Paint(LABEL, format!("{text:<width$}"))
}

/// The yellow `⚠` in front of a warning line.
pub fn warn_mark() -> Paint<&'static str> {
    warn("⚠")
}

/// Commands goatty's prose names without backticks ("run goattyd shell
/// update"): a span from one of these to the end of the clause is a command.
/// `true`: the command is this one word.
const COMMANDS: &[(&str, bool)] = &[
    ("goattyd ", false),
    ("goatty-plugin ", false),
    ("goatty net ", false),
    ("goatty --", false),
    ("goatty theme ", false),
    ("goatty settings ", false),
    ("goatty sync ", false),
    ("goatty keybind ", false),
    ("goatty command ", false),
    ("goatty-setup", true),
    ("goatty-reload", true),
];

/// Where a bare command starting at `rest` ends: the end of its clause.
fn command_len(rest: &str, one_word: bool) -> usize {
    let stops: &[&str] = if one_word { &[" ", ",", ";", ")", ":"] } else { &["; ", " (", ")", ", ", ". ", ": ", " or ", " and "] };
    let mut end = stops.iter().filter_map(|s| rest.find(s)).min().unwrap_or(rest.len());
    let span = &rest[..end];
    // A sentence's final period isn't part of the command.
    if end == rest.len() && span.ends_with('.') {
        end -= 1;
    }
    end
}

/// Ends every style (anstyle renders nothing for a plain style's reset).
const RESET: &str = "\x1b[0m";

fn painted(style: Style, text: &str) -> String {
    format!("{}{text}{:#}", style, style)
}

/// `text` marked up for a terminal, keeping every character:
/// `` `command` `` spans and bare `goattyd …` commands in [`LITERAL`],
/// parenthesized asides dimmed, and the marks `✓` green, `⚠` yellow, `✗`
/// red. For prose; data (paths, values) goes out as it is.
pub fn rich(text: &str) -> String {
    let mut out = String::with_capacity(text.len() + 32);
    // The style in effect outside a span, restored after it.
    let mut depth = 0usize;
    let resume = |out: &mut String, depth: usize| {
        if depth > 0 {
            out.push_str(&DIM.render().to_string());
        }
    };
    let mut i = 0;
    let at_word_start = |i: usize| i == 0 || !text[..i].ends_with(|c: char| c.is_alphanumeric() || c == '-' || c == '/');
    while i < text.len() {
        let rest = &text[i..];
        if rest.starts_with('`')
            && let Some(close) = rest[1..].find('`')
        {
            // Dim and bold share one "normal intensity" reset: end the aside first.
            if depth > 0 {
                out.push_str(RESET);
            }
            out.push('`');
            out.push_str(&painted(LITERAL, &rest[1..1 + close]));
            out.push('`');
            resume(&mut out, depth);
            i += close + 2;
            continue;
        }
        if at_word_start(i)
            && let Some(&(_, one_word)) = COMMANDS.iter().find(|(p, _)| rest.starts_with(p))
        {
            let n = command_len(rest, one_word);
            if depth > 0 {
                out.push_str(RESET);
            }
            out.push_str(&painted(LITERAL, &rest[..n]));
            resume(&mut out, depth);
            i += n;
            continue;
        }
        let c = rest.chars().next().unwrap_or_default();
        match c {
            '(' => {
                if depth == 0 {
                    out.push_str(&DIM.render().to_string());
                }
                depth += 1;
                out.push('(');
            }
            ')' if depth > 0 => {
                out.push(')');
                depth -= 1;
                if depth == 0 {
                    out.push_str(&DIM.render_reset().to_string());
                }
            }
            '✓' => {
                out.push_str(&painted(GOOD.bold(), "✓"));
                resume(&mut out, depth);
            }
            '✗' => {
                out.push_str(&painted(ERROR, "✗"));
                resume(&mut out, depth);
            }
            '⚠' => {
                out.push_str(&painted(WARN, "⚠"));
                resume(&mut out, depth);
            }
            c => out.push(c),
        }
        i += c.len_utf8();
    }
    if depth > 0 {
        out.push_str(RESET);
    }
    out
}

/// `println!` with its text through [`rich`]: for prose lines.
#[macro_export]
macro_rules! say {
    ($($arg:tt)*) => {
        $crate::cli_style::println!("{}", $crate::cli_style::rich(&format!($($arg)*)))
    };
}

/// `eprintln!` with its text through [`rich`].
#[macro_export]
macro_rules! esay {
    ($($arg:tt)*) => {
        $crate::cli_style::eprintln!("{}", $crate::cli_style::rich(&format!($($arg)*)))
    };
}

/// clap's help and error colors in the same palette (`#[command(styles = …)]`).
pub fn clap_styles() -> clap::builder::Styles {
    clap::builder::Styles::styled()
        .header(HEADING)
        .usage(HEADING)
        .literal(LITERAL)
        .placeholder(PLACEHOLDER)
        .error(ERROR)
        .valid(GOOD.bold())
        .invalid(WARN)
        .context(DIM)
}

/// Text without escape codes (for tests and for widths).
pub fn plain(text: &str) -> String {
    anstream::adapter::strip_str(text).to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rich_keeps_the_words() {
        let s = "Run `goattyd net pair` there (or Settings → Network (later)).";
        let styled = rich(s);
        assert!(styled.contains('\x1b'));
        assert_eq!(plain(&styled), s);
        // Unbalanced input still ends reset, and still keeps its words.
        let odd = "a `b (c";
        assert_eq!(plain(&rich(odd)), odd);
        assert!(rich(odd).ends_with("\x1b[0m"));
        assert_eq!(rich("no markup"), "no markup");
        assert_eq!(rich("goatty will download"), "goatty will download", "prose about goatty isn't a command");
        let marks = "✓ managed ⚠ ✗ é";
        assert_eq!(plain(&rich(marks)), marks);
    }

    #[test]
    fn bare_commands() {
        let lit = |s: &str| painted(LITERAL, s);
        let line = "⚠ managed fzf 1 → 2: goattyd shell update fzf";
        assert!(rich(line).ends_with(&lit("goattyd shell update fzf")), "{:?}", rich(line));
        let line = "Install with goattyd shell install (or goatty-setup in a goatty shell).";
        let r = rich(line);
        assert!(r.contains(&lit("goattyd shell install")), "{r:?}");
        assert!(r.contains(&lit("goatty-setup")), "{r:?}");
        assert_eq!(plain(&r), line);
        // The sentence's period stays outside.
        assert!(rich("Run goattyd net pair.").ends_with(&format!("{}.", lit("goattyd net pair"))));
        // Not inside another word.
        assert_eq!(rich("my-goattyd x"), "my-goattyd x");
    }

    #[test]
    fn label_pads_before_styling() {
        assert_eq!(plain(&label("key", 6).to_string()), "key   ");
    }
}
