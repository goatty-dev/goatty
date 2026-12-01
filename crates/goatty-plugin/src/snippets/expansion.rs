//! Expansions (#89, #380): words you type that turn into a command while
//! you type, like fish's abbreviations.
//!
//! ```toml
//! [[expansion]]
//! id          = "top"                  # stable key (plugins); default: the words of `say`
//! say         = "| top {n}"            # what you type: words and {name} placeholders
//! to          = "| head -n {n}"        # what it becomes; {cursor}: where the cursor goes
//! position    = "anywhere"             # anywhere (default) | command: only where a command starts
//! description = "Keep only the first lines"
//! input.n.type = "integer"             # word (default) | integer
//! ```
//!
//! [`compile`] turns a rule into data: a POSIX extended regular expression
//! for the end of the text left of the cursor and the replacement with
//! numbered groups. [`render_table`] and [`render_table_powershell`] write
//! those as quoted strings for the static widgets (`goatty-shell/zsh/
//! expand.zsh`, `pwsh/expand.ps1`); no author-written regex or code
//! reaches a shell.

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;

use serde::{Deserialize, Serialize};

use crate::commands::{is_command_id, is_input_id};
use crate::manifest::Problem;
use crate::template::{Part, parts};

/// Words you type that turn into a command while you type (on Space).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Expansion {
    /// A stable key for a plugin's rule: what `plugins.<id>.disabled_expansions`
    /// names. Without it the key is the words of `say` ([`Expansion::key`]).
    /// The user's own are keyed by their id in `host.json` instead.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// What you type: words and `{name}` placeholders (`| top {n}`, `gc`).
    pub say: String,
    /// What it becomes, with the placeholders' text (`| head -n {n}`), and
    /// at most one `{cursor}`: where the cursor goes (`git commit -m "{cursor}"`).
    pub to: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Where it expands: anywhere on the line (the default) or only where
    /// a command starts.
    #[serde(default, skip_serializing_if = "Position::is_anywhere")]
    pub position: Position,
    /// The placeholders' types (default `word`).
    #[serde(default, rename = "input", skip_serializing_if = "BTreeMap::is_empty")]
    pub inputs: BTreeMap<String, ExpansionInput>,
    /// The heading it's listed under in the settings window (the user's
    /// own; "" = no group). Plugins are listed under their name.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// Only on these systems / in these shells (empty: everywhere), like a
    /// snippet's.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub os: Vec<String>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shells: Vec<String>,
}

/// Where an expansion's words may stand on the command line.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Position {
    /// After the start of the line or a space: pipe helpers (`| top {n}`),
    /// redirections (`2null`), flags.
    #[default]
    Anywhere,
    /// Only where a command starts: at the start of the line, after `|`,
    /// `;`, `&&`, `||`, `(` or `{`, and after `sudo`, `env`, `time` and the
    /// like. `gc` expands in `gc` and `sudo gc`, never in `vim gc`.
    Command,
}

impl Position {
    pub fn is_anywhere(&self) -> bool {
        *self == Position::Anywhere
    }

    /// For the settings window.
    pub fn label(self) -> &'static str {
        match self {
            Position::Anywhere => "Anywhere",
            Position::Command => "Start of a command",
        }
    }

    /// A sensible position for words being typed: operators, flags and
    /// paths (`| top`, `--json`, `2>…`, `..`) go anywhere, words where a
    /// command starts.
    pub fn guess(say: &str) -> Position {
        let s = say.trim_start();
        if s.starts_with(['|', '-', '>', '<', '&', ';', '.', '/', '~']) || s.starts_with(|c: char| c.is_ascii_digit()) {
            Position::Anywhere
        } else {
            Position::Command
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExpansionInput {
    #[serde(default, rename = "type")]
    pub kind: ExpansionKind,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ExpansionKind {
    /// Anything without spaces, as typed (quotes included).
    #[default]
    Word,
    /// Digits.
    Integer,
}

impl ExpansionKind {
    /// A good guess for a placeholder's name: `{n}`, `{count}`, `{port}` … take digits.
    pub fn guess(name: &str) -> ExpansionKind {
        const NUMBERS: &[&str] = &["n", "count", "num", "number", "lines", "port", "days", "hours", "minutes", "seconds", "depth", "size"];
        if NUMBERS.contains(&name) { ExpansionKind::Integer } else { ExpansionKind::Word }
    }
}

/// The placeholder that marks where the cursor goes in `to`.
pub const CURSOR: &str = "cursor";

impl Expansion {
    pub fn new(say: impl Into<String>, to: impl Into<String>) -> Self {
        Expansion { say: say.into(), to: to.into(), ..Default::default() }
    }

    /// The stable key of a plugin's rule: its `id`, else the words of `say`.
    pub fn key(&self) -> String {
        if self.id.is_empty() { self.say.split_whitespace().collect::<Vec<_>>().join(" ") } else { self.id.clone() }
    }

    /// The `{name}`s of `say`, in order.
    pub fn placeholders(&self) -> Vec<String> {
        placeholders_of(&self.say)
    }

    /// What older clients can read: the fields they know (`say`, `to`,
    /// `description`, `input`), for [`crate::api::HostExpansion::expansion`].
    pub fn legacy(&self) -> Expansion {
        Expansion {
            say: self.say.clone(),
            to: self.to.clone(),
            description: self.description.clone(),
            inputs: self.inputs.clone(),
            ..Default::default()
        }
    }
}

/// The `{name}` words of an expansion's `say`, in order.
pub fn placeholders_of(say: &str) -> Vec<String> {
    say.split_whitespace()
        .filter(|w| !w.starts_with("{{"))
        .filter_map(|w| w.strip_prefix('{').and_then(|w| w.strip_suffix('}')))
        .map(str::to_string)
        .collect()
}

/// Which of an expansion's fields a problem is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Field {
    /// `say`: "You type" in the settings window.
    Say,
    /// `to`: "Expands to".
    To,
    /// A placeholder's type (`input.<name>`).
    Input(String),
    Id,
}

/// What's wrong with an expansion, and in which field. Shown under that
/// field in the settings window; `Display` names the field as the file
/// format does (`say: …`), for manifests and the CLI.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExpansionError {
    pub field: Field,
    pub message: String,
}

impl ExpansionError {
    fn say(message: impl Into<String>) -> Self {
        ExpansionError { field: Field::Say, message: message.into() }
    }

    fn to(message: impl Into<String>) -> Self {
        ExpansionError { field: Field::To, message: message.into() }
    }
}

impl fmt::Display for ExpansionError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match &self.field {
            Field::Say => write!(f, "say: {}", self.message),
            Field::To => write!(f, "to: {}", self.message),
            Field::Input(n) => write!(f, "input.{n}: {}", self.message),
            Field::Id => write!(f, "id: {}", self.message),
        }
    }
}

impl std::error::Error for ExpansionError {}

/// An expansion as the widgets use it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Compiled {
    /// A POSIX extended regular expression matching the end of the text
    /// left of the cursor: the part before the words (group 1, kept as it
    /// is), then the words.
    pub re: String,
    /// `to` with each placeholder as `\x01N\x01` (N: its group) and the
    /// cursor as [`CURSOR_MARK`].
    pub to: String,
    /// The last plain word of `say`: the widget only tries rules whose
    /// last word (or, with `trailing`, the word before it) was just typed.
    pub last: String,
    /// `say` ends with one placeholder after `last` (`| top {n}`).
    pub trailing: bool,
    /// `say`, for the message under the prompt.
    pub say: String,
    /// `say` with its placeholders as `{}`: two rules with the same key
    /// match the same words, and only the first is used.
    pub key: String,
    /// Space expands without adding a space: `to` has a `{cursor}` or ends
    /// where you go on typing (an open quote, `=`, `/`).
    pub no_space: bool,
}

/// Separates `to`'s literal text from group numbers in [`Compiled::to`].
pub const GROUP_MARK: char = '\u{1}';
/// Where the cursor goes in [`Compiled::to`].
pub const CURSOR_MARK: char = '\u{2}';

/// Words after which a command starts (`sudo gc`).
const COMMAND_PREFIXES: &[&str] =
    &["sudo", "doas", "env", "time", "nohup", "nice", "command", "exec", "builtin", "noglob", "xargs", "watch"];

fn ere_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if "\\^$.|?*+()[]{}".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

/// The end of `s` is inside quotes (`'`, `"`; a backslash escapes outside
/// single quotes).
fn ends_quoted(s: &str) -> bool {
    let mut q: Option<char> = None;
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        match (q, c) {
            (None, '\\') | (Some('"'), '\\') => {
                chars.next();
            }
            (None, '\'' | '"') => q = Some(c),
            (Some(open), c) if c == open => q = None,
            _ => {}
        }
    }
    q.is_some()
}

/// Compile an expansion, or say what's wrong with it.
pub fn compile(e: &Expansion) -> Result<Compiled, ExpansionError> {
    let bad = |s: &str| s.chars().any(|c| c.is_control()) || s.contains(['\'', '"', '\\', '`']);
    if !e.id.is_empty() && !is_command_id(&e.id) {
        return Err(ExpansionError { field: Field::Id, message: "lowercase letters, digits and -".into() });
    }
    let words: Vec<&str> = e.say.split_whitespace().collect();
    if words.is_empty() {
        return Err(ExpansionError::say("type the words that expand"));
    }
    if e.say.len() > 200 {
        return Err(ExpansionError::say("too long (200 characters at most)"));
    }
    if e.to.len() > 500 {
        return Err(ExpansionError::to("too long (500 characters at most)"));
    }
    let (mut re, group) = match e.position {
        Position::Anywhere => (String::from("(^|[[:space:]])"), 2),
        Position::Command => {
            if words[0].starts_with(['|', ';', '&', '(', ')', '<', '>']) {
                return Err(ExpansionError::say("a command doesn't start with an operator: choose “Anywhere”"));
            }
            // 1: all of it, 2: the start, 3/4: sudo and the like.
            (format!("((^|[;&|({{])[[:space:]]*(({})[[:space:]]+)*)", COMMAND_PREFIXES.join("|")), 5)
        }
    };
    let mut names: Vec<&str> = Vec::new();
    let mut key: Vec<String> = Vec::new();
    let mut last = String::new();
    for (i, w) in words.iter().enumerate() {
        if i > 0 {
            re.push_str("[[:space:]]+");
        }
        let ps = parts(w).map_err(ExpansionError::say)?;
        match ps.as_slice() {
            [Part::Var(v)] => {
                if *v == CURSOR {
                    return Err(ExpansionError::say("{cursor} goes in what it expands to"));
                }
                if !is_input_id(v) {
                    return Err(ExpansionError::say(format!("{{{v}}} is not a placeholder name (lowercase letters, digits, _)")));
                }
                if names.contains(v) {
                    return Err(ExpansionError::say(format!("{{{v}}} appears twice")));
                }
                if i == 0 {
                    return Err(ExpansionError::say("start with a word, not a placeholder"));
                }
                names.push(v);
                let kind = e.inputs.get(*v).map(|i| i.kind).unwrap_or_default();
                re.push_str(match kind {
                    ExpansionKind::Word => "([^[:space:]]+)",
                    ExpansionKind::Integer => "([0-9]+)",
                });
                key.push("{}".into());
                last.clear();
            }
            ps if ps.iter().any(|p| matches!(p, Part::Var(_))) => {
                return Err(ExpansionError::say(format!("{w:?}: a placeholder is a word of its own")));
            }
            _ => {
                let text: String = ps.iter().map(|p| if let Part::Text(t) = p { t.as_str() } else { "" }).collect();
                if bad(&text) {
                    return Err(ExpansionError::say("no quotes, backslashes or control characters"));
                }
                re.push_str(&ere_escape(&text));
                key.push(text.clone());
                last = text;
            }
        }
    }
    let trailing = last.is_empty();
    if trailing {
        // One placeholder may come last; the word before it is the key.
        last = match words.len().checked_sub(2).map(|i| words[i]) {
            Some(w) if !(w.starts_with('{') && w.ends_with('}')) => w.replace("{{", "{").replace("}}", "}"),
            _ => return Err(ExpansionError::say("end with a word, or with one placeholder after a word")),
        };
    }
    re.push('$');
    for k in e.inputs.keys() {
        if !names.contains(&k.as_str()) {
            return Err(ExpansionError { field: Field::Input(k.clone()), message: format!("{{{k}}} isn't in what you type") });
        }
    }
    if e.to.trim().is_empty() {
        return Err(ExpansionError::to("what should it expand to?"));
    }
    if e.to.chars().any(|c| c.is_control()) {
        return Err(ExpansionError::to("no control characters"));
    }
    let mut to = String::new();
    let mut cursor = false;
    for p in parts(&e.to).map_err(ExpansionError::to)? {
        match p {
            Part::Text(t) => to.push_str(&t),
            Part::Var(CURSOR) => {
                if cursor {
                    return Err(ExpansionError::to("{cursor} goes in one place"));
                }
                cursor = true;
                to.push(CURSOR_MARK);
            }
            Part::Var(v) => {
                let k = names.iter().position(|n| *n == v).ok_or_else(|| ExpansionError::to(format!("{{{v}}} isn't in what you type")))?;
                to.push(GROUP_MARK);
                to.push_str(&(k + group).to_string());
                to.push(GROUP_MARK);
            }
        }
    }
    // Where you go on typing: no space after it.
    let plain: String = to.split(GROUP_MARK).step_by(2).collect();
    let no_space = cursor || plain.ends_with(['=', '/']) || ends_quoted(&plain);
    Ok(Compiled { re, to, last, trailing, say: words.join(" "), key: key.join(" "), no_space })
}

/// A rule that's allowed but likely to surprise: a single plain word that
/// expands anywhere also expands inside arguments and file names. Plugins
/// may not ship one ([`check`]); the settings window shows it as advice.
pub fn advice(e: &Expansion) -> Option<String> {
    let words: Vec<&str> = e.say.split_whitespace().collect();
    let plain = |w: &str| w.len() > 1 && w.bytes().all(|b| b.is_ascii_lowercase() || b == b'-');
    (e.position == Position::Anywhere && words.len() == 1 && plain(words[0])).then(|| {
        format!(
            "A single word that expands anywhere also expands inside arguments (echo {0}, vim {0}.txt). “Start of a command” avoids that.",
            words[0]
        )
    })
}

/// What a widget did to the line.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Expanded {
    /// The text left of the cursor afterwards.
    pub left: String,
    /// Text put right of the cursor (after a `{cursor}`).
    pub right: String,
    /// Space adds a space after it ([`Compiled::no_space`] is false).
    pub space: bool,
}

impl Expanded {
    /// The whole line (without the space).
    pub fn text(&self) -> String {
        format!("{}{}", self.left, self.right)
    }
}

impl Compiled {
    /// What the widget does to `left` (the text left of the cursor), done
    /// in Rust: the same regular expression and replacement. `None` when
    /// it doesn't match. For tests and the settings window's previews.
    pub fn apply(&self, left: &str) -> Option<Expanded> {
        let re = regex::Regex::new(&self.re).ok()?;
        let caps = re.captures(left)?;
        let whole = caps.get(0)?;
        let mut out = left[..whole.start()].to_string();
        out.push_str(caps.get(1).map_or("", |m| m.as_str()));
        for (i, chunk) in self.to.split(GROUP_MARK).enumerate() {
            if i % 2 == 0 {
                out.push_str(chunk);
            } else {
                let n: usize = chunk.parse().ok()?;
                out.push_str(caps.get(n).map_or("", |m| m.as_str()));
            }
        }
        let (left, right) = match out.split_once(CURSOR_MARK) {
            Some((l, r)) => (l.to_string(), r.to_string()),
            None => (out, String::new()),
        };
        Some(Expanded { left, right, space: !self.no_space })
    }
}

/// zsh's `$'…'` quoting: control characters as `\xNN`.
fn ansi_c(s: &str) -> String {
    let mut out = String::from("$'");
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            c if c.is_control() => out.push_str(&format!("\\x{:02x}", c as u32)),
            c => out.push(c),
        }
    }
    out.push('\'');
    out
}

/// `expansions.zsh`: the table the widget (`goatty-shell/zsh/expand.zsh`)
/// reads, in priority order (the first matching rule wins). Data only:
/// every string is quoted.
pub fn render_table(rules: &[Compiled]) -> String {
    let mut out = String::from(
        "# goatty expansions: generated from the plugins' [[expansion]] and host.json's expansions.\n# Change them in goatty's settings window (Expansions).\n",
    );
    let list = |f: &dyn Fn(&Compiled) -> String| rules.iter().map(f).collect::<Vec<_>>().join(" ");
    out.push_str(&format!("typeset -ga _goatty_exp_re=({})\n", list(&|r| crate::zsh::quote(&r.re))));
    out.push_str(&format!("typeset -ga _goatty_exp_to=({})\n", list(&|r| ansi_c(&r.to))));
    out.push_str(&format!("typeset -ga _goatty_exp_say=({})\n", list(&|r| crate::zsh::quote(&r.say))));
    out.push_str(&format!("typeset -ga _goatty_exp_nospace=({})\n", list(&|r| if r.no_space { "1".into() } else { "0".into() })));
    // Rules by their last word, and (ending in a placeholder) by the word before.
    for (name, trailing) in [("_goatty_exp_last", false), ("_goatty_exp_last2", true)] {
        let mut by: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (i, r) in rules.iter().enumerate().filter(|(_, r)| r.trailing == trailing) {
            by.entry(r.last.as_str()).or_default().push((i + 1).to_string());
        }
        let pairs: Vec<String> = by.iter().map(|(k, v)| format!("{} {}", crate::zsh::quote(k), crate::zsh::quote(&v.join(" ")))).collect();
        out.push_str(&format!("typeset -gA {name}=({})\n", pairs.join(" ")));
    }
    out
}

/// Convert a [`Compiled::re`] POSIX ERE into an equivalent .NET regex for PowerShell.
fn dotnet_regex(re: &str) -> String {
    re.replace("[^[:space:]]", r"\S").replace("[[:space:]]", r"\s")
}

/// `expansions.ps1`: the table goatty's PowerShell expansion handlers
/// (`goatty-shell/pwsh/expand.ps1`) read, in priority order. Data only:
/// every string is quoted with [`crate::powershell::quote`].
pub fn render_table_powershell(rules: &[Compiled]) -> String {
    let mut out = String::from(
        "# goatty expansions: generated from the plugins' [[expansion]] and host.json's expansions.\n# Change them in goatty's settings window (Expansions).\n",
    );
    let list = |f: &dyn Fn(&Compiled) -> String| rules.iter().map(f).collect::<Vec<_>>().join(", ");
    out.push_str(&format!("$global:_goatty_exp_re = @({})\n", list(&|r| crate::powershell::quote(&dotnet_regex(&r.re)))));
    out.push_str(&format!("$global:_goatty_exp_to = @({})\n", list(&|r| crate::powershell::quote(&r.to))));
    out.push_str(&format!("$global:_goatty_exp_say = @({})\n", list(&|r| crate::powershell::quote(&r.say))));
    out.push_str(&format!("$global:_goatty_exp_nospace = @({})\n", list(&|r| if r.no_space { "1".into() } else { "0".into() })));
    // 0-based indices for PowerShell arrays. Use Ordinal (case-sensitive)
    // Hashtables so rules differing only by case (e.g. `done` vs `DONE`)
    // never collide as duplicate literal hashtable keys.
    for (name, trailing) in [("_goatty_exp_last", false), ("_goatty_exp_last2", true)] {
        let mut by: BTreeMap<&str, Vec<String>> = BTreeMap::new();
        for (i, r) in rules.iter().enumerate().filter(|(_, r)| r.trailing == trailing) {
            by.entry(r.last.as_str()).or_default().push(i.to_string());
        }
        out.push_str(&format!("$global:{name} = New-Object System.Collections.Hashtable([System.StringComparer]::Ordinal)\n"));
        for (k, v) in by {
            out.push_str(&format!("$global:{name}[{}] = @({})\n", crate::powershell::quote(k), v.join(", ")));
        }
    }
    out
}

/// Problems with a plugin's `[[expansion]]`s.
pub(crate) fn check(m: &crate::manifest::Manifest, out: &mut Vec<Problem>) {
    let mut keys = BTreeSet::new();
    let mut words = BTreeSet::new();
    for (i, e) in m.expansions.iter().enumerate() {
        let at = format!("expansion[{i}]");
        match compile(e) {
            Err(err) => out.push(Problem { path: at, message: err.to_string() }),
            Ok(c) => {
                // The same words in different shells or systems are different rules.
                if !words.insert((c.key, e.os.clone(), e.shells.clone())) {
                    out.push(Problem { path: format!("{at}.say"), message: "the same words twice".into() });
                }
                if !keys.insert((e.key(), e.os.clone(), e.shells.clone())) {
                    out.push(Problem { path: format!("{at}.id"), message: format!("{:?} is used twice", e.key()) });
                }
                if advice(e).is_some() {
                    out.push(Problem {
                        path: format!("{at}.say"),
                        message: "a single plain word would expand inside arguments too: use position = \"command\", or more words".into(),
                    });
                }
                if !e.group.is_empty() {
                    out.push(Problem {
                        path: format!("{at}.group"),
                        message: "only for your own expansions; a plugin's are listed under its name".into(),
                    });
                }
            }
        }
    }
}
