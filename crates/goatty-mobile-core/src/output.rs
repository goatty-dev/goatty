//! The output viewer: a terminal's whole output as text, by command, with
//! search. A copy taken when it's opened, so nothing moves while reading.

use std::borrow::Cow;
use std::sync::Arc;

use goatty_term::{CellFlags, Transcript};
use regex::{Regex, RegexBuilder};
use unicode_width::UnicodeWidthChar;

use crate::render::{STYLE_BOLD, STYLE_ITALIC, STYLE_STRIKE, STYLE_UNDERCURL, STYLE_UNDERLINE};

/// A stretch of a line in one look; positions count UTF-16 units.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OutputSpan {
    pub start: u32,
    pub end: u32,
    pub fg: u32,
    pub bg: Option<u32>,
    /// The display list's style bits.
    pub style: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OutputLine {
    pub text: String,
    pub spans: Vec<OutputSpan>,
    /// Part of a prompt or a command line.
    pub prompt: bool,
}

/// One command and what it printed, as line numbers (ends excluded).
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OutputCommand {
    pub command: Option<String>,
    pub prompt_start: u32,
    pub output_start: u32,
    pub output_end: u32,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OutputQuery {
    pub text: String,
    #[uniffi(default = false)]
    pub case_sensitive: bool,
    #[uniffi(default = false)]
    pub regex: bool,
}

/// Positions count UTF-16 units.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct OutputMatch {
    pub line: u32,
    pub start: u32,
    pub end: u32,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct OutputMatches {
    pub matches: Vec<OutputMatch>,
    /// There are more than these.
    pub more: bool,
    /// Why the regular expression doesn't work.
    pub error: Option<String>,
}

/// Stop collecting past this many.
const MAX_MATCHES: usize = 10_000;

#[derive(uniffi::Object)]
pub struct Output(Transcript);

/// Byte offset → UTF-16 offset for offsets that only grow.
struct Utf16<'a> {
    text: &'a str,
    byte: usize,
    units: usize,
}

impl<'a> Utf16<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, byte: 0, units: 0 }
    }

    fn at(&mut self, byte: usize) -> u32 {
        let byte = byte.min(self.text.len());
        if byte > self.byte {
            self.units += self.text[self.byte..byte].encode_utf16().count();
            self.byte = byte;
        }
        self.units as u32
    }
}

fn style(flags: CellFlags) -> u32 {
    let mut s = 0;
    for (flag, bit) in [
        (CellFlags::BOLD, STYLE_BOLD),
        (CellFlags::ITALIC, STYLE_ITALIC),
        (CellFlags::STRIKE, STYLE_STRIKE),
        (CellFlags::UNDERLINE, STYLE_UNDERLINE),
        (CellFlags::UNDERCURL, STYLE_UNDERCURL),
    ] {
        if flags.contains(flag) {
            s |= bit as u32;
        }
    }
    s
}

/// A line as it looks. The terminal keeps a tab as the character and the
/// blank cells up to the next stop: shown as they are, the tab would count
/// twice. A space in its place keeps every position.
fn shown(line: &str) -> Cow<'_, str> {
    if line.contains('\t') { line.replace('\t', " ").into() } else { line.into() }
}

/// A line to copy: with its tabs, without the blanks they stand for, as when
/// copying from the terminal.
fn copied(line: &str) -> Cow<'_, str> {
    const STOP: usize = 8;
    if !line.contains('\t') {
        return line.into();
    }
    let mut out = String::with_capacity(line.len());
    let mut column = 0;
    let mut chars = line.chars().peekable();
    while let Some(c) = chars.next() {
        out.push(c);
        column += c.width().unwrap_or(1);
        if c == '\t' {
            while !column.is_multiple_of(STOP) && chars.next_if_eq(&' ').is_some() {
                column += 1;
            }
        }
    }
    out.into()
}

impl Output {
    pub fn new(transcript: Transcript) -> Arc<Self> {
        Arc::new(Self(transcript))
    }
}

#[uniffi::export]
impl Output {
    pub fn line_count(&self) -> u32 {
        self.0.lines.len() as u32
    }

    /// Up to `count` lines from `start`.
    pub fn lines(&self, start: u32, count: u32) -> Vec<OutputLine> {
        let all = &self.0.lines;
        let start = (start as usize).min(all.len());
        let end = start.saturating_add(count as usize).min(all.len());
        all[start..end]
            .iter()
            .map(|l| {
                let mut pos = Utf16::new(&l.text);
                let ends = l.spans.iter().skip(1).map(|s| s.start).chain([l.text.len()]);
                let spans = l.spans.iter().zip(ends).map(|(s, end)| OutputSpan {
                    start: pos.at(s.start),
                    end: pos.at(end),
                    fg: 0xff00_0000 | s.fg.to_u32(),
                    bg: s.bg.map(|c| 0xff00_0000 | c.to_u32()),
                    style: style(s.flags),
                });
                OutputLine { spans: spans.collect(), text: shown(&l.text).into_owned(), prompt: l.prompt }
            })
            .collect()
    }

    /// Every command the shell marked, oldest first. Empty without shell
    /// integration.
    pub fn commands(&self) -> Vec<OutputCommand> {
        if !self.0.has_marks() {
            return vec![];
        }
        let block = |(i, c): (usize, &goatty_term::CommandBlock)| OutputCommand {
            command: self.0.command_line(i).filter(|l| !l.is_empty()).map(str::to_string),
            prompt_start: c.prompt.start as u32,
            output_start: c.output.start as u32,
            output_end: c.output.end as u32,
        };
        self.0.commands.iter().enumerate().map(block).collect()
    }

    /// The command "the last command" means, as an index into
    /// [`Self::commands`].
    pub fn last_command(&self) -> Option<u32> {
        self.0.last_command().map(|i| i as u32)
    }

    /// The text of the lines from `start` up to `end`.
    pub fn text(&self, start: u32, end: u32) -> String {
        let n = self.0.lines.len();
        let end = (end as usize).min(n);
        let lines: Vec<_> = self.0.lines[(start as usize).min(end)..end].iter().map(|l| copied(&l.text)).collect();
        lines.join("\n")
    }

    /// Everything that matches, in lines `start` up to `end`.
    pub fn search(&self, query: OutputQuery, start: u32, end: u32) -> OutputMatches {
        let regex = match matcher(&query) {
            Ok(Some(r)) => r,
            Ok(None) => return OutputMatches::default(),
            Err(e) => return OutputMatches { error: Some(e), ..Default::default() },
        };
        let end = (end as usize).min(self.0.lines.len());
        let mut out = OutputMatches::default();
        for (i, line) in self.0.lines.iter().enumerate().take(end).skip(start as usize) {
            let text = shown(&line.text);
            let mut pos = Utf16::new(&text);
            for m in regex.find_iter(&text).filter(|m| !m.is_empty()) {
                if out.matches.len() == MAX_MATCHES {
                    out.more = true;
                    return out;
                }
                out.matches.push(OutputMatch { line: i as u32, start: pos.at(m.start()), end: pos.at(m.end()) });
            }
        }
        out
    }
}

/// `Ok(None)` for an empty query, `Err` with a short reason for an invalid
/// regular expression.
fn matcher(q: &OutputQuery) -> Result<Option<Regex>, String> {
    if q.text.is_empty() {
        return Ok(None);
    }
    let pattern = if q.regex { q.text.clone() } else { regex::escape(&q.text) };
    RegexBuilder::new(&pattern).case_insensitive(!q.case_sensitive).size_limit(1 << 22).build().map(Some).map_err(|e| match e {
        regex::Error::Syntax(s) => s.lines().rev().find_map(|l| l.strip_prefix("error: ")).unwrap_or("invalid pattern").to_string(),
        regex::Error::CompiledTooBig(_) => "pattern too large".into(),
        _ => "invalid pattern".into(),
    })
}

#[cfg(test)]
mod tests {
    use goatty_term::{Palette, TermSize, Terminal};

    use super::*;

    fn output(bytes: &[u8]) -> Arc<Output> {
        let (term, _) = Terminal::new(TermSize::new(60, 10), false, Arc::new(Palette::default()));
        term.feed(bytes);
        Output::new(term.transcript())
    }

    fn query(text: &str, regex: bool) -> OutputQuery {
        OutputQuery { text: text.into(), case_sensitive: false, regex }
    }

    #[test]
    fn positions_count_utf16_units() {
        let o = output("🦀 a \x1b[31mröd\x1b[0m end".as_bytes());
        let line = &o.lines(0, 1)[0];
        assert_eq!(line.text, "🦀 a röd end");
        let units: Vec<u16> = line.text.encode_utf16().collect();
        let red = line.spans.iter().find(|s| s.fg == 0xffd6655c).expect("the red one");
        assert_eq!(String::from_utf16_lossy(&units[red.start as usize..red.end as usize]), "röd");
        let m = o.search(query("END", false), 0, u32::MAX).matches;
        assert_eq!(String::from_utf16_lossy(&units[m[0].start as usize..m[0].end as usize]), "end");
    }

    #[test]
    fn commands_and_their_output() {
        let o = output(b"\x1b]133;A\x07$ \x1b]133;B\x07ls\r\n\x1b]133;C\x07one\r\ntwo\r\n\x1b]133;D;0\x07\x1b]133;A\x07$ \x1b]133;B\x07");
        let commands = o.commands();
        let last = &commands[o.last_command().unwrap() as usize];
        assert_eq!(last.command.as_deref(), Some("$ ls"));
        assert_eq!(o.text(last.output_start, last.output_end), "one\ntwo");
        assert!(output(b"plain").commands().is_empty());
    }

    #[test]
    fn tabs_keep_their_columns() {
        // As `ls` prints them: tabs, spaces and names of all lengths.
        let o = output("a\tbb\t日本\tend\r\n12345678\t  x\r\n".as_bytes());
        let lines = o.lines(0, 2);
        assert_eq!(lines[0].text, "a       bb      日本    end");
        assert_eq!(lines[1].text, "12345678          x");
        let m = &o.search(query("end", false), 0, 1).matches[0];
        assert_eq!((m.start, m.end), (22, 25));
        assert_eq!(o.text(0, 2), "a\tbb\t日本\tend\n12345678\t  x");
    }

    #[test]
    fn search_plain_and_regex() {
        let o = output(b"a.b axb\r\nA.B");
        let count = |q| o.search(q, 0, u32::MAX).matches.len();
        assert_eq!(count(query("a.b", false)), 2, "plain text is taken literally");
        assert_eq!(count(query("a.b", true)), 3);
        assert_eq!(count(query("", false)), 0);
        assert_eq!(count(query("x*", true)), 1, "empty matches don't count");
        assert!(o.search(query("(", true), 0, 9).error.is_some());
        assert_eq!(o.search(query("a.b", false), 1, 2).matches.len(), 1, "only the lines asked for");
    }
}
