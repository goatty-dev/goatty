//! Aliases, expansions and snippets: the user's own and those that plugins
//! bring, each as rows of one list.

use std::collections::BTreeMap;

use goatty_config::{CommandHistory, HostSettings, UserAlias, alias_name_problem, suffix_name_problem};
use goatty_plugin::api::{HostSnippet, Installed, SnippetList};
use goatty_plugin::commands::{InputChoice, InputKind};
use goatty_plugin::snippets::{
    self, Expansion, ExpansionInput, ExpansionKind, Field, Owner, Piece, Position, Safety, Snippet, SnippetInput, Source,
};
use goatty_plugin::{alias, schema};

use crate::Ctx;
use crate::setup::filling::{PreviewPart, parts_of};

/// What the user's own things don't need to say.
fn source(owner: &str, name: &str) -> Option<String> {
    (!owner.is_empty()).then(|| name.to_string())
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AliasRow {
    pub name: String,
    pub command: String,
    pub description: String,
    pub group: String,
    pub enabled: bool,
    /// The plugin it's from; empty: the user's own.
    pub plugin: String,
    pub source: Option<String>,
    /// One of the user's own with the same name is used instead.
    pub replaced: bool,
}

fn mine(all: &BTreeMap<String, UserAlias>) -> impl Iterator<Item = AliasRow> {
    all.iter().map(|(name, a)| AliasRow {
        name: name.clone(),
        command: a.command.clone(),
        description: a.description.clone(),
        group: a.group.clone(),
        enabled: a.enabled,
        plugin: String::new(),
        source: None,
        replaced: false,
    })
}

fn theirs(s: &HostSettings, installed: &[Installed], suffix: bool) -> Vec<AliasRow> {
    let mut out = Vec::new();
    for p in installed.iter().filter(|p| s.plugin_enabled(&p.id)) {
        let config = s.plugins.get(&p.id).cloned().unwrap_or_default();
        let (values, _) = schema::resolve(&p.manifest, &config.settings);
        let views = if suffix { alias::suffix_views(&p.manifest, p.suffix_aliases(), &values) } else { alias::views(&p.manifest, &values) };
        let (own, off) = if suffix { (&s.suffix_aliases, &config.disabled_suffix_aliases) } else { (&s.aliases, &config.disabled_aliases) };
        // One whose setting is off isn't there; the plugin's page has it.
        out.extend(views.into_iter().filter(|v| v.on).map(|v| AliasRow {
            enabled: !off.contains(&v.name),
            replaced: own.get(&v.name).is_some_and(|a| a.enabled),
            name: v.name,
            command: v.expansion,
            description: v.description,
            group: String::new(),
            plugin: p.id.clone(),
            source: Some(p.manifest.name.clone()),
        }));
    }
    out
}

pub(crate) fn aliases(s: &HostSettings, installed: &[Installed]) -> Vec<AliasRow> {
    mine(&s.aliases).chain(theirs(s, installed, false)).collect()
}

pub(crate) fn suffix_aliases(s: &HostSettings, installed: &[Installed]) -> Vec<AliasRow> {
    mine(&s.suffix_aliases).chain(theirs(s, installed, true)).collect()
}

/// Why it can't be saved like that. `old`: the name it had.
pub(crate) fn alias_problem(s: &HostSettings, suffix: bool, old: Option<&str>, name: &str) -> Option<String> {
    let (all, why) = if suffix { (&s.suffix_aliases, suffix_name_problem(name)) } else { (&s.aliases, alias_name_problem(name)) };
    if let Some(why) = why {
        return Some(sentence(&why));
    }
    (old != Some(name) && all.contains_key(name)).then(|| "You have one with this name already.".into())
}

/// goatty's half sentences as one.
pub(crate) fn sentence(text: &str) -> String {
    let mut chars = text.trim().chars();
    let mut out: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
    if !out.is_empty() && !out.ends_with(['.', '!', '?']) {
        out.push('.');
    }
    out
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExpansionRow {
    /// In the host's settings, or the plugin's name for it.
    pub id: String,
    pub say: String,
    pub to: String,
    pub description: String,
    pub enabled: bool,
    /// Only where a command starts.
    pub at_start: bool,
    pub plugin: String,
    pub source: Option<String>,
}

pub(crate) fn expansions(s: &HostSettings, lists: &SnippetList) -> Vec<ExpansionRow> {
    let row = |id: String, e: &Expansion, enabled, plugin: &str, name: &str| ExpansionRow {
        id,
        say: e.say.clone(),
        to: e.to.replace("{cursor}", ""),
        description: e.description.clone(),
        enabled,
        at_start: e.position == Position::Command,
        plugin: plugin.into(),
        source: source(plugin, name),
    };
    let mine = s.expansions.iter().filter_map(|(id, v)| {
        let (e, on) = own_expansion(v)?;
        Some(row(id.clone(), &e, on, "", ""))
    });
    let theirs = lists.expansions.iter().filter(|e| !e.origin.mine() && s.plugin_enabled(&e.origin.owner)).map(|e| {
        let key = e.rule().key();
        let off = s.plugins.get(&e.origin.owner).is_some_and(|p| p.disabled_expansions.contains(&key));
        row(key, e.rule(), !off, &e.origin.owner, &e.origin.name)
    });
    mine.chain(theirs).collect()
}

fn own_expansion(v: &serde_json::Value) -> Option<(Expansion, bool)> {
    let mut v = v.clone();
    let on = v.as_object_mut()?.remove("enabled").and_then(|e| e.as_bool()).unwrap_or(true);
    Some((serde_json::from_value(v).ok()?, on))
}

/// One of the user's expansions, to change it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ExpansionDraft {
    /// Empty: a new one.
    pub id: String,
    pub say: String,
    pub to: String,
    pub description: String,
    /// Only where a command starts; `None`: as fits the words.
    pub at_start: Option<bool>,
    pub enabled: bool,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct ExpansionCheck {
    pub say_problem: Option<String>,
    pub to_problem: Option<String>,
    /// It works, but may surprise.
    pub advice: Option<String>,
    /// What a line with it becomes: before and after.
    pub example: Vec<String>,
}

impl ExpansionDraft {
    pub(crate) fn of(s: &HostSettings, lists: &SnippetList, plugin: &str, id: &str) -> Option<Self> {
        let (e, on, own) = if plugin.is_empty() {
            let (e, on) = own_expansion(s.expansions.get(id)?)?;
            (e, on, id.to_string())
        } else {
            let e = lists.expansions.iter().find(|e| e.origin.owner == plugin && e.rule().key() == id)?;
            // A copy is the user's.
            (e.rule().clone(), true, String::new())
        };
        Some(Self {
            id: own,
            say: e.say,
            to: e.to,
            description: e.description,
            at_start: Some(e.position == Position::Command),
            enabled: on,
        })
    }

    pub(crate) fn rule(&self, old: Option<Expansion>) -> Expansion {
        let mut e = old.unwrap_or_default();
        e.id.clear();
        e.say = self.say.split_whitespace().collect::<Vec<_>>().join(" ");
        e.to = self.to.trim().into();
        e.description = self.description.trim().into();
        e.position = match self.at_start {
            Some(true) => Position::Command,
            Some(false) => Position::Anywhere,
            None => Position::guess(&e.say),
        };
        let names = e.placeholders();
        e.inputs.retain(|k, _| names.contains(k));
        for n in names {
            let kind = ExpansionKind::guess(&n);
            e.inputs.entry(n).or_insert(ExpansionInput { kind });
        }
        e
    }

    pub(crate) fn check(&self) -> ExpansionCheck {
        let e = self.rule(None);
        let mut out = ExpansionCheck { advice: snippets::advice(&e).map(|a| sentence(&a)), ..ExpansionCheck::default() };
        match snippets::compile(&e) {
            Ok(_) => {
                // Numbers and words that say what they stand for.
                let fill = |t: &str| {
                    e.placeholders().iter().fold(t.to_string(), |t, n| {
                        let number = e.inputs.get(n).is_some_and(|i| i.kind == ExpansionKind::Integer);
                        t.replace(&format!("{{{n}}}"), if number { "20" } else { n })
                    })
                };
                out.example = vec![fill(&e.say), fill(&e.to.replace("{cursor}", ""))];
            }
            // An empty field explains itself.
            Err(err) => match err.field {
                Field::To if self.to.trim().is_empty() => {}
                Field::Say | Field::Input(_) | Field::Id if self.say.trim().is_empty() => {}
                Field::To => out.to_problem = Some(sentence(&err.message)),
                _ => out.say_problem = Some(sentence(&err.message)),
            },
        }
        out
    }
}

/// Keep the user's expansion. Returns its id.
pub(crate) fn save_expansion(s: &mut HostSettings, d: &ExpansionDraft) -> Result<String, String> {
    let old = s.expansions.get(&d.id).and_then(own_expansion).map(|(e, _)| e);
    let e = d.rule(old);
    snippets::compile(&e).map_err(|e| sentence(&e.message))?;
    let id = if d.id.is_empty() { snippets::id_from(&e.say, &|i| s.expansions.contains_key(i)) } else { d.id.clone() };
    let mut v = serde_json::to_value(&e).map_err(|e| e.to_string())?;
    if !d.enabled
        && let Some(o) = v.as_object_mut()
    {
        o.insert("enabled".into(), false.into());
    }
    s.expansions.insert(id.clone(), v);
    Ok(id)
}

// ---- snippets ----

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SnippetRow {
    /// The plugin it's from; empty: the user's own.
    pub plugin: String,
    pub id: String,
    pub title: String,
    pub description: String,
    /// The command with its blanks.
    pub line: Vec<PreviewPart>,
    pub tags: Vec<String>,
    /// Found by these too.
    pub words: Vec<String>,
    /// `None` for the user's own.
    pub source: Option<String>,
    pub enabled: bool,
    /// Programs it needs and the host doesn't have.
    pub missing: Vec<String>,
    pub deletes: bool,
    pub blanks: u32,
    /// 0: used last.
    pub recent: Option<u32>,
}

/// The name of a snippet among those used last.
pub(crate) fn recent_id(host: &str, owner: &str, id: &str) -> String {
    format!("{host}/{owner}.{id}")
}

fn recent_file(ctx: &Ctx) -> std::path::PathBuf {
    ctx.dir.join("recent-snippets.json")
}

pub(crate) fn used(ctx: &Ctx, host: &str, owner: &str, id: &str) {
    let mut h = CommandHistory::load(&recent_file(ctx));
    if h.push(&recent_id(host, owner, id))
        && let Err(e) = h.save(&recent_file(ctx))
    {
        log::info!("keeping what was used last: {e}");
    }
}

pub(crate) fn snippet_rows(ctx: &Ctx, host: &str, all: Vec<(HostSnippet, bool)>) -> Vec<SnippetRow> {
    let recent = CommandHistory::load(&recent_file(ctx));
    let row = |(h, enabled): (HostSnippet, bool)| {
        let s = h.snippet;
        SnippetRow {
            line: parts_of(&s.preview(&Default::default(), None)),
            deletes: s.safety() == Safety::Destructive,
            blanks: s.inputs.len() as u32,
            recent: recent.rank(&recent_id(host, &h.origin.owner, &s.id)).map(|r| r as u32),
            source: source(&h.origin.owner, &h.origin.name),
            words: s.keywords.into_iter().chain([s.line]).collect(),
            plugin: h.origin.owner,
            id: s.id,
            title: s.title,
            description: s.description,
            tags: s.tags,
            enabled,
            missing: h.missing,
        }
    };
    all.into_iter().map(row).collect()
}

/// What goes into a blank.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum BlankKind {
    Text,
    Integer,
    Number,
    Path,
    Folder,
    /// One of a list.
    Choice,
    /// Yes or no: yes puts a text there.
    Flag,
}

impl From<InputKind> for BlankKind {
    fn from(k: InputKind) -> Self {
        match k {
            InputKind::Text => Self::Text,
            InputKind::Integer => Self::Integer,
            InputKind::Number => Self::Number,
            InputKind::Path => Self::Path,
            InputKind::Folder => Self::Folder,
            InputKind::Choice => Self::Choice,
            InputKind::Flag => Self::Flag,
        }
    }
}

impl From<BlankKind> for InputKind {
    fn from(k: BlankKind) -> Self {
        match k {
            BlankKind::Text => Self::Text,
            BlankKind::Integer => Self::Integer,
            BlankKind::Number => Self::Number,
            BlankKind::Path => Self::Path,
            BlankKind::Folder => Self::Folder,
            BlankKind::Choice => Self::Choice,
            BlankKind::Flag => Self::Flag,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct BlankDraft {
    /// `{id}` in the command.
    pub id: String,
    pub label: String,
    pub kind: BlankKind,
    pub default: String,
    pub optional: bool,
    pub choices: Vec<String>,
    /// What yes puts there.
    pub on: String,
    /// A command whose lines are offered.
    pub suggest: String,
}

/// One of the user's snippets, to change it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SnippetDraft {
    /// The user's own that it replaces; empty: a new one.
    pub id: String,
    /// What it was made from: a plugin's, or the user's own.
    pub from_plugin: String,
    pub from_id: String,
    pub title: String,
    pub description: String,
    pub line: String,
    pub tags: Vec<String>,
    pub blanks: Vec<BlankDraft>,
    pub enabled: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SnippetCheck {
    /// With a blank for every `{name}` in the command.
    pub blanks: Vec<BlankDraft>,
    pub line_problem: Option<String>,
    /// By the blank's id.
    pub blank_problems: std::collections::HashMap<String, String>,
    pub other_problem: Option<String>,
    pub preview: Vec<PreviewPart>,
    /// It can be saved.
    pub fine: bool,
}

fn words(text: &str) -> String {
    sentence(&text.replace('_', " ")).trim_end_matches('.').to_string()
}

impl BlankDraft {
    fn of(i: &SnippetInput) -> Self {
        Self {
            id: i.id.clone(),
            label: i.label.clone(),
            kind: i.kind.into(),
            default: i.default.clone().unwrap_or_default(),
            optional: i.optional,
            choices: i.choices.iter().map(|c| c.value.clone()).collect(),
            on: i.on.clone().unwrap_or_default(),
            suggest: i.source.as_ref().map(|s| s.sh.clone().unwrap_or_else(|| s.describe())).unwrap_or_default(),
        }
    }

    /// `old`: the blank it was; what isn't in a draft stays as it is there.
    fn input(&self, old: Option<&SnippetInput>) -> SnippetInput {
        let mut i = old.cloned().unwrap_or_else(|| SnippetInput::text(&self.id, &self.label));
        let kind = InputKind::from(self.kind);
        if i.kind != kind {
            (i.min, i.max, i.pattern, i.pattern_help, i.must_exist, i.multiple) = (None, None, None, None, false, false);
        }
        let text = |t: &str| (!t.trim().is_empty()).then(|| t.trim().to_string());
        let flag = kind == InputKind::Flag;
        let listed = kind == InputKind::Choice;
        i.label = text(&self.label).unwrap_or_else(|| words(&self.id));
        i.kind = kind;
        i.default = if flag { None } else { text(&self.default) };
        i.optional = self.optional && !flag;
        let known = std::mem::take(&mut i.choices);
        if listed {
            let choice = |v: &String| {
                known.iter().find(|c| c.value == *v).cloned().unwrap_or(InputChoice { value: v.clone(), label: None, help: String::new() })
            };
            i.choices = self.choices.iter().filter(|c| !c.trim().is_empty()).map(choice).collect();
        }
        i.on = if flag { text(&self.on) } else { None };
        let same = old.is_some_and(|o| BlankDraft::of(o).suggest == self.suggest);
        i.source = match (text(&self.suggest), listed || flag) {
            (Some(_), false) if same => i.source,
            (Some(sh), false) => Some(Source {
                run: vec![],
                sh: Some(sh),
                split: None,
                column: None,
                detail: None,
                label: None,
                skip: 0,
                cwd: Default::default(),
                on_fail: None,
                timeout: None,
                params: false,
            }),
            _ => None,
        };
        if i.source.is_none() {
            i.strict = false;
            i.multiple &= matches!(kind, InputKind::Choice | InputKind::Path | InputKind::Folder);
        }
        i
    }
}

impl SnippetDraft {
    /// A new one with this command.
    pub(crate) fn new(line: &str) -> Self {
        let line = strip_prompt(line);
        Self {
            id: String::new(),
            from_plugin: String::new(),
            from_id: String::new(),
            title: String::new(),
            description: String::new(),
            // Braces of the shell aren't blanks.
            line: line.replace('{', "{{").replace('}', "}}").replace("${{", "${"),
            tags: vec![],
            blanks: vec![],
            enabled: true,
        }
    }

    pub(crate) fn of(s: &HostSnippet, enabled: bool) -> Self {
        let own = s.origin.mine();
        Self {
            id: if own { s.snippet.id.clone() } else { String::new() },
            from_plugin: s.origin.owner.clone(),
            from_id: s.snippet.id.clone(),
            title: s.snippet.title.clone(),
            description: s.snippet.description.clone(),
            line: s.snippet.line.clone(),
            tags: s.snippet.tags.clone(),
            blanks: s.snippet.inputs.iter().map(BlankDraft::of).collect(),
            enabled,
        }
    }

    /// `old`: what it was made from.
    pub(crate) fn snippet(&self, old: Option<&Snippet>) -> Snippet {
        let mut s = old.cloned().unwrap_or(Snippet {
            id: String::new(),
            title: String::new(),
            description: String::new(),
            tags: vec![],
            keywords: vec![],
            safety: None,
            line: String::new(),
            inputs: vec![],
            os: vec![],
            shells: vec![],
        });
        let before = std::mem::take(&mut s.inputs);
        if s.line.trim() != self.line.trim() {
            // What it does may be something else now.
            s.safety = None;
        }
        // The user's own runs where they wrote it.
        (s.os, s.shells) = (vec![], vec![]);
        s.id = if self.id.is_empty() { "new".into() } else { self.id.clone() };
        s.line = self.line.trim().into();
        s.title = self.title.trim().into();
        s.description = self.description.trim().into();
        let tag = |t: &String| t.trim().to_lowercase().split_whitespace().collect::<Vec<_>>().join("-");
        s.tags = self.tags.iter().map(tag).filter(|t| !t.is_empty()).collect();
        s.inputs = self.synced().iter().map(|b| b.input(before.iter().find(|i| i.id == b.id))).collect();
        s
    }

    /// A blank for every name in the command, in their order.
    fn synced(&self) -> Vec<BlankDraft> {
        let Ok(pieces) = snippets::parse_line(self.line.trim(), |_| true) else { return self.blanks.clone() };
        let mut names: Vec<String> = Vec::new();
        for p in pieces {
            if let Piece::Var { name, .. } = p
                && !names.contains(&name)
            {
                names.push(name);
            }
        }
        let new = |id: String| BlankDraft {
            label: words(&id),
            kind: guess_kind(&id),
            id,
            default: String::new(),
            optional: false,
            choices: vec![],
            on: String::new(),
            suggest: String::new(),
        };
        // A blank whose name was changed in the command is still the same.
        let unused: Vec<&BlankDraft> = self.blanks.iter().filter(|b| !names.contains(&b.id)).collect();
        let fresh = names.iter().filter(|n| self.blanks.iter().all(|b| b.id != **n)).count();
        let renamed = (unused.len() == 1 && fresh == 1).then(|| unused[0].clone());
        names
            .into_iter()
            .map(|n| match (self.blanks.iter().find(|b| b.id == n), &renamed) {
                (Some(b), _) => b.clone(),
                (None, Some(b)) => {
                    let label = if b.label == words(&b.id) { words(&n) } else { b.label.clone() };
                    BlankDraft { id: n, label, ..b.clone() }
                }
                (None, None) => new(n),
            })
            .collect()
    }

    pub(crate) fn check(&self, old: Option<&Snippet>) -> SnippetCheck {
        let mut s = self.snippet(old);
        let blanks = self.synced();
        let titled = !s.title.is_empty();
        if !titled {
            s.title = "x".into();
        }
        let mut out = SnippetCheck {
            preview: parts_of(&s.preview(&Default::default(), None)),
            line_problem: None,
            blank_problems: Default::default(),
            other_problem: None,
            fine: false,
            blanks,
        };
        let problems = if s.line.is_empty() { vec![] } else { snippets::check_snippet(&s, "", Owner::User) };
        out.fine = problems.is_empty() && titled && !s.line.is_empty();
        for p in problems {
            let text = sentence(&p.message);
            let path = p.path.trim_start_matches('.');
            let blank = path
                .strip_prefix("input[")
                .and_then(|r| r.split_once(']'))
                .and_then(|(n, _)| n.parse::<usize>().ok())
                .and_then(|n| s.inputs.get(n));
            match blank {
                Some(b) => drop(out.blank_problems.entry(b.id.clone()).or_insert(text)),
                None if path.starts_with("line") => drop(out.line_problem.get_or_insert(text)),
                None => drop(out.other_problem.get_or_insert(text)),
            }
        }
        out
    }
}

fn guess_kind(name: &str) -> BlankKind {
    match name {
        "n" | "count" | "number" | "lines" | "port" | "days" | "hours" | "minutes" | "seconds" | "depth" => BlankKind::Integer,
        "dir" | "folder" | "directory" => BlankKind::Folder,
        "file" | "path" | "archive" => BlankKind::Path,
        _ => BlankKind::Text,
    }
}

/// `line` without the prompt that's often copied along.
fn strip_prompt(line: &str) -> String {
    let line = line.trim();
    let marks = ["❯ ", "➜ ", "λ ", "$ ", "% ", "# ", "> "]; // ui-text: what other shells print
    match marks.iter().find_map(|m| line.strip_prefix(m)) {
        Some(rest) => rest.trim().into(),
        None => line.into(),
    }
}

/// Keep the user's snippet. Returns its id.
pub(crate) fn save_snippet(s: &mut HostSettings, d: &SnippetDraft, old: Option<&Snippet>) -> Result<String, String> {
    let mut made = d.snippet(old);
    if d.id.is_empty() {
        made.id = snippets::id_from(&made.title, &|i| s.snippets.contains_key(i));
    }
    if let Some(p) = snippets::check_snippet(&made, "", Owner::User).first() {
        return Err(sentence(&p.message));
    }
    s.snippets.insert(made.id.clone(), made.to_user_with_enabled(d.enabled));
    Ok(made.id)
}

/// Add shared snippets and expansions, all under new names. Returns how many.
pub(crate) fn add_pack(s: &mut HostSettings, pack: snippets::Pack) -> u32 {
    let mut n = 0;
    for mut one in pack.snippets {
        if !snippets::check_snippet(&one, "", Owner::User).is_empty() {
            continue;
        }
        one.id = snippets::id_from(&one.title, &|i| s.snippets.contains_key(i));
        s.snippets.insert(one.id.clone(), one.to_user_with_enabled(true));
        n += 1;
    }
    for mut e in pack.expansions {
        e.id.clear();
        let Ok(v) = serde_json::to_value(&e) else { continue };
        if snippets::compile(&e).is_ok() {
            let id = snippets::id_from(&e.say, &|i| s.expansions.contains_key(i));
            s.expansions.insert(id, v);
            n += 1;
        }
    }
    n
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft(line: &str) -> SnippetDraft {
        SnippetDraft { title: "Test".into(), line: line.into(), ..SnippetDraft::new("") }
    }

    #[test]
    fn names_in_the_command_become_blanks() {
        let mut d = draft("tail -n {lines} {file}");
        let c = d.check(None);
        assert!(c.fine, "{c:?}");
        assert_eq!(
            c.blanks.iter().map(|b| (b.id.as_str(), b.kind)).collect::<Vec<_>>(),
            [("lines", BlankKind::Integer), ("file", BlankKind::Path)]
        );
        assert_eq!(c.blanks[0].label, "Lines");
        // Renamed in the command: what was set for it stays.
        d.blanks = c.blanks;
        d.blanks[0].default = "20".into();
        d.line = "tail -n {count} {file}".into();
        let c = d.check(None);
        assert_eq!((c.blanks[0].id.as_str(), c.blanks[0].default.as_str(), c.blanks[0].label.as_str()), ("count", "20", "Count"));
        // Gone from the command: gone.
        d.line = "tail {file}".into();
        assert_eq!(d.check(None).blanks.len(), 1);
    }

    #[test]
    fn problems_are_told_where_they_are() {
        let c = draft("echo '{name}").check(None);
        assert!(c.line_problem.is_some() && !c.fine);
        let mut d = draft("ls {all}");
        d.blanks = d.check(None).blanks;
        d.blanks[0].kind = BlankKind::Flag;
        let c = d.check(None);
        assert!(c.blank_problems.contains_key("all"), "{c:?}");
        d.blanks[0].on = "-a".into();
        assert!(d.check(None).fine, "{:?}", d.check(None));
        // Without a title there's nothing to complain about yet.
        let c = SnippetDraft { title: String::new(), ..draft("ls") }.check(None);
        assert!(!c.fine && c.other_problem.is_none());
    }

    #[test]
    fn a_copied_command_keeps_its_braces() {
        assert_eq!(SnippetDraft::new("$ echo {a,b} ${HOME}").line, "echo {{a,b}} ${HOME}}");
        let d = SnippetDraft { title: "x".into(), ..SnippetDraft::new("awk '{print $1}' f") };
        assert!(d.check(None).fine, "{:?}", d.check(None));
        assert_eq!(d.snippet(None).render(&Default::default()), "awk '{print $1}' f");
    }

    #[test]
    fn a_plugins_snippet_becomes_the_users() {
        let m = crate::setup::basics_manifest();
        let s = m.snippets.iter().find(|s| s.id == "biggest-files").unwrap();
        let origin = goatty_plugin::api::Origin { owner: "basics".into(), name: "Basics".into() };
        let mut d = SnippetDraft::of(&HostSnippet { origin, snippet: s.clone(), missing: vec![] }, true);
        assert!(d.check(Some(s)).fine);
        d.blanks[1].default = "5".into();
        let mut host = HostSettings::default();
        let id = save_snippet(&mut host, &d, Some(s)).unwrap();
        let (kept, on) = Snippet::from_user_with_enabled(&id, &host.snippets[&id]);
        let kept = kept.unwrap();
        assert!(on);
        // What the editor doesn't show is still there.
        assert_eq!((kept.inputs[1].max, kept.inputs[1].default.as_deref()), (Some(10000.0), Some("5")));
        // Saved again under the same name.
        let again = SnippetDraft { id: id.clone(), title: "Other".into(), ..d };
        assert_eq!(save_snippet(&mut host, &again, Some(&kept)).unwrap(), id);
        assert_eq!(host.snippets.len(), 1);
    }

    #[test]
    fn expansions_explain_themselves() {
        let d = ExpansionDraft {
            id: String::new(),
            say: "| top {n}".into(),
            to: "| head -n {n}".into(),
            description: String::new(),
            at_start: None,
            enabled: true,
        };
        let c = d.check();
        assert_eq!(c.example, ["| top 20", "| head -n 20"]);
        assert_eq!((c.say_problem, c.to_problem), (None, None));
        let bad = ExpansionDraft { to: "| head -n {m}".into(), ..d.clone() }.check();
        assert!(bad.to_problem.is_some(), "{bad:?}");
        let mut host = HostSettings::default();
        let id = save_expansion(&mut host, &ExpansionDraft { enabled: false, ..d }).unwrap();
        let rows = expansions(&host, &SnippetList::default());
        assert_eq!((rows[0].id.as_str(), rows[0].enabled), (id.as_str(), false));
    }
}
