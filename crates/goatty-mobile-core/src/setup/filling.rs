//! Filling in the blanks of a snippet or a command, and what happens with it
//! then: snippets go to the prompt, commands run where they say.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use goatty_config::{CommandOpenIn, UserCommand};
use goatty_plugin::api::{Reply, Request};
use goatty_plugin::commands::{self, CommandInput, InputKind, KeyName, OpenIn, PaletteCommand, Param, Stroke};
use goatty_plugin::snippets::{Safety, Seg, Snippet, SnippetInput};
use goatty_plugin::zsh;

use super::lists::{self, BlankKind, sentence};
use super::{Setup, ask};
use crate::input::{KeyCode, KeyInput, KeyMods};
use crate::pane::{Pane, PasteWarning, Pasted, by_id};
use crate::workspace::act::Side;
use crate::workspace::desk::Shared;
use crate::{CoreError, chord};

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PartKind {
    Text,
    /// Something that was filled in.
    Value,
    Blank,
    /// The blank being filled in.
    Current,
}

/// A piece of a command line with blanks.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PreviewPart {
    pub text: String,
    pub kind: PartKind,
    /// For everything but text.
    pub blank: Option<String>,
}

impl PreviewPart {
    fn text(text: &str) -> Self {
        Self { text: text.into(), kind: PartKind::Text, blank: None }
    }
}

pub(crate) fn parts_of(segs: &[Seg]) -> Vec<PreviewPart> {
    let part = |s: &Seg| match s {
        Seg::Text(t) => PreviewPart::text(t),
        Seg::Value { id, text } => PreviewPart { text: text.clone(), kind: PartKind::Value, blank: Some(id.clone()) },
        Seg::Blank { id, label, current } => {
            PreviewPart { text: label.clone(), kind: if *current { PartKind::Current } else { PartKind::Blank }, blank: Some(id.clone()) }
        }
    };
    segs.iter().map(part).collect()
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Suggestion {
    pub value: String,
    /// Shown instead of the value.
    pub label: Option<String>,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct Suggested {
    pub items: Vec<Suggestion>,
    pub note: Option<String>,
    /// There are more than these.
    pub more: bool,
    /// It isn't ready yet: ask again in a moment.
    pub pending: bool,
}

/// Something to fill in.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FillField {
    pub id: String,
    pub label: String,
    pub placeholder: String,
    pub help: String,
    pub kind: BlankKind,
    pub default: String,
    pub optional: bool,
    /// Several values, one per line.
    pub multiple: bool,
    /// Only what's offered fits.
    pub strict: bool,
    pub choices: Vec<Suggestion>,
    /// The host has suggestions ([`Filling::suggest`]).
    pub suggests: bool,
}

/// What became of it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum Placed {
    Done,
    /// Another program runs in the terminal; the line could be copied.
    Busy {
        program: String,
        line: String,
    },
    /// Ask first, then paste `line`.
    Confirm {
        line: String,
        warnings: Vec<PasteWarning>,
    },
}

enum What {
    Snippet { owner: String, snippet: Box<Snippet> },
    Plugin { plugin: String, command: Box<PaletteCommand>, open_in: CommandOpenIn },
    Custom { command: UserCommand },
}

#[derive(uniffi::Object)]
pub struct Filling {
    setup: Arc<Setup>,
    core: Arc<Shared>,
    what: What,
}

pub(crate) fn place_of(o: OpenIn) -> CommandOpenIn {
    match o {
        OpenIn::Current => CommandOpenIn::Current,
        OpenIn::SplitRight => CommandOpenIn::SplitRight,
        OpenIn::SplitDown => CommandOpenIn::SplitDown,
        OpenIn::SplitLeft => CommandOpenIn::SplitLeft,
        OpenIn::SplitUp => CommandOpenIn::SplitUp,
        OpenIn::Tab => CommandOpenIn::Tab,
    }
}

/// A parameter of a value (a `just` recipe's) as a field of its own.
fn param_id(input: &str, param: &str) -> String {
    format!("{input}/{param}")
}

/// The parameters to ask for once `input` has a value that names some.
fn params_of<'a>(input: &CommandInput, answers: &'a BTreeMap<String, String>) -> Option<(&'a str, Vec<Param>)> {
    if !input.source.as_ref().is_some_and(|s| s.params) {
        return None;
    }
    let (name, params) = commands::split_params(answers.get(&input.id)?);
    Some((name, params.into_iter().filter(Param::needed).collect()))
}

/// What a command's words are made from.
fn values_of(c: &PaletteCommand, answers: &BTreeMap<String, String>) -> BTreeMap<String, String> {
    let mut out = answers.clone();
    for i in &c.inputs {
        if let Some((name, params)) = params_of(i, answers) {
            let given = params.iter().filter_map(|p| Some((p.name.clone(), answers.get(&param_id(&i.id, &p.name))?.clone()))).collect();
            out.insert(i.id.clone(), commands::join_params(name, &params, &given));
        }
    }
    out
}

/// The words with `~` as the host's home, which only a shell there knows.
fn with_home(argv: Vec<String>, windows: bool) -> Vec<String> {
    let home = |w: &String| w == "~" || w.starts_with("~/");
    if windows || !argv.iter().skip(1).any(home) {
        return argv;
    }
    let word = |w: &String| match w.strip_prefix("~/") {
        Some("") => "~/".into(),
        Some(rest) => format!("~/{}", zsh::quote(rest)),
        None if w == "~" => w.clone(),
        None => zsh::quote(w),
    };
    vec!["sh".into(), "-c".into(), format!("exec {}", argv.iter().map(word).collect::<Vec<_>>().join(" "))]
}

impl Filling {
    pub(crate) fn snippet(setup: Arc<Setup>, core: Arc<Shared>, owner: &str, id: &str) -> Result<Arc<Self>, CoreError> {
        let s = setup.snippet(owner, id).ok_or_else(|| CoreError::from("This snippet isn't there anymore.".to_string()))?;
        let what = What::Snippet { owner: owner.into(), snippet: Box::new(s.snippet) };
        Ok(Arc::new(Self { setup, core, what }))
    }

    pub(crate) fn plugin(setup: Arc<Setup>, core: Arc<Shared>, plugin: &str, id: &str) -> Result<Arc<Self>, CoreError> {
        let gone = || CoreError::from("This host doesn't have the plugin for this command.".to_string());
        let p = setup.installed().into_iter().find(|p| p.id == plugin && p.enabled).ok_or_else(gone)?;
        let command = p.manifest.commands.iter().find(|c| c.id == id).ok_or_else(gone)?.clone();
        let key = format!("plugin.{plugin}.{id}");
        let chosen = core.ctx.settings.read().client().commands.open_in.get(&key).copied();
        let open_in = chosen.unwrap_or_else(|| place_of(p.command_open_in_for(&command)));
        Ok(Arc::new(Self { setup, core, what: What::Plugin { plugin: plugin.into(), command: Box::new(command), open_in } }))
    }

    pub(crate) fn custom(setup: Arc<Setup>, core: Arc<Shared>, id: &str) -> Result<Arc<Self>, CoreError> {
        let command = core.ctx.settings.read().client().commands.custom.get(id).cloned();
        let command = command.ok_or_else(|| CoreError::from("This command isn't there anymore.".to_string()))?;
        Ok(Arc::new(Self { setup, core, what: What::Custom { command } }))
    }

    fn line_for(&self, answers: &BTreeMap<String, String>, powershell: bool) -> String {
        match &self.what {
            What::Snippet { snippet, .. } if powershell => snippet.render_powershell(answers),
            What::Snippet { snippet, .. } => snippet.render(answers),
            What::Plugin { command, .. } if powershell => commands::command_line_powershell(command, &values_of(command, answers)),
            What::Plugin { command, .. } => commands::command_line(command, &values_of(command, answers)),
            What::Custom { command } => command.run.clone().unwrap_or_default(),
        }
    }

    /// The input a field is for, and whether it takes several values.
    fn input(&self, field: &str) -> Option<(CommandInput, bool)> {
        match &self.what {
            What::Snippet { snippet, .. } => snippet.input(field).map(|i| (i.spec(), i.multiple)),
            What::Plugin { command, .. } => command.inputs.iter().find(|i| i.id == field).map(|i| (i.clone(), false)),
            What::Custom { .. } => None,
        }
    }

    fn launch(&self, pane: &Pane, argv: Vec<String>, open_in: CommandOpenIn) -> Result<Placed, CoreError> {
        let argv = with_home(argv, self.setup.windows());
        let side = match open_in {
            CommandOpenIn::SplitRight => Some(Side::Right),
            CommandOpenIn::SplitDown => Some(Side::Down),
            CommandOpenIn::SplitLeft => Some(Side::Left),
            CommandOpenIn::SplitUp => Some(Side::Up),
            CommandOpenIn::Tab | CommandOpenIn::Floating | CommandOpenIn::Current => None,
        };
        self.core.start_program(&self.setup.conn.id, pane.view().cwd, argv, side, open_in == CommandOpenIn::Floating)?;
        Ok(Placed::Done)
    }
}

fn field(i: &SnippetInput) -> FillField {
    let choice = |c: &commands::InputChoice| Suggestion {
        value: c.value.clone(),
        label: c.label.clone(),
        detail: Some(c.help.clone()).filter(|h| !h.is_empty()),
    };
    FillField {
        id: i.id.clone(),
        label: i.label.clone(),
        placeholder: i.placeholder.clone(),
        help: i.help.clone(),
        kind: i.kind.into(),
        default: i.default.clone().unwrap_or_else(|| if i.kind == InputKind::Flag { "no".into() } else { String::new() }),
        optional: i.optional,
        multiple: i.multiple,
        strict: i.strict || i.kind == InputKind::Choice,
        choices: i.choices.iter().map(choice).collect(),
        suggests: i.source.is_some() || matches!(i.kind, InputKind::Path | InputKind::Folder),
    }
}

fn field_of(i: &CommandInput) -> FillField {
    let mut s = SnippetInput::text(&i.id, &i.label);
    (s.placeholder, s.help, s.kind) = (i.placeholder.clone(), i.help.clone(), i.kind);
    (s.default, s.optional, s.choices) = (i.default.clone(), i.optional, i.choices.clone());
    (s.source, s.strict) = (i.source.clone(), i.strict);
    field(&s)
}

#[uniffi::export]
impl Filling {
    pub fn title(&self) -> String {
        match &self.what {
            What::Snippet { snippet, .. } => snippet.title.clone(),
            What::Plugin { command, .. } => command.title.clone(),
            What::Custom { command } => command.title.clone(),
        }
    }

    pub fn is_snippet(&self) -> bool {
        matches!(self.what, What::Snippet { .. })
    }

    /// It deletes something or stops something that runs.
    pub fn deletes(&self) -> bool {
        matches!(&self.what, What::Snippet { snippet, .. } if snippet.safety() == Safety::Destructive)
    }

    /// What to ask, in this order. An answer can bring more to ask.
    pub fn fields(&self, answers: HashMap<String, String>) -> Vec<FillField> {
        match &self.what {
            What::Snippet { snippet, .. } => snippet.inputs.iter().map(field).collect(),
            What::Plugin { command, .. } => {
                let answers: BTreeMap<_, _> = answers.into_iter().collect();
                let mut out = Vec::new();
                for i in &command.inputs {
                    out.push(field_of(i));
                    for p in params_of(i, &answers).map(|(_, p)| p).unwrap_or_default() {
                        let several = if p.variadic() { "Several words are several arguments." } else { "" };
                        let mut f =
                            SnippetInput::text(&param_id(&i.id, &p.name), &sentence(&p.name.replace(['_', '-'], " ")).replace('.', ""));
                        f.help = several.into();
                        out.push(field(&f));
                    }
                }
                out
            }
            What::Custom { .. } => vec![],
        }
    }

    /// Why `text` can't go into `field`.
    pub fn check(&self, field: String, text: String) -> Option<String> {
        let Some((input, multiple)) = self.input(&field) else {
            return text.trim().is_empty().then(|| "Needed.".into());
        };
        let check = |t: &str| commands::check_value(&input, t).err().map(|e| if e == "Required" { "Needed.".into() } else { sentence(&e) });
        if multiple { text.split('\n').find_map(check) } else { check(&text) }
    }

    /// What `field` could be, from the host. Blocks.
    pub fn suggest(&self, field: String, answers: HashMap<String, String>, cwd: Option<String>) -> Suggested {
        let sourced = match &self.what {
            What::Snippet { snippet, .. } => snippet.input(&field).is_some_and(|i| i.source.is_some()),
            What::Plugin { command, .. } => command.inputs.iter().any(|i| i.id == field && i.source.is_some()),
            What::Custom { .. } => false,
        };
        if !sourced {
            // The host lists no folders; where the terminal is helps most.
            let place = self.fields(answers).iter().any(|f| f.id == field && matches!(f.kind, BlankKind::Path | BlankKind::Folder));
            let here = cwd.filter(|_| place).into_iter().map(|c| Suggestion { value: c, label: None, detail: Some("This folder".into()) });
            return Suggested { items: here.collect(), ..Suggested::default() };
        }
        let values = answers.into_iter().collect();
        let request = match &self.what {
            What::Snippet { owner, snippet } => {
                Request::Suggest { owner: owner.clone(), snippet: snippet.id.clone(), input: field, values, cwd }
            }
            What::Plugin { plugin, command, .. } => Request::CommandSuggest {
                plugin: plugin.clone(),
                command: command.id.clone(),
                input: field,
                values: values_of(command, &values),
                cwd,
            },
            What::Custom { .. } => return Suggested::default(),
        };
        match self.setup.link().and_then(|c| ask(&c, &request)) {
            Ok(Reply::Suggestions(s)) => Suggested {
                items: s.items.into_iter().map(|i| Suggestion { value: i.value, label: i.label, detail: i.detail }).collect(),
                note: s.note.map(|n| sentence(&n)),
                more: s.truncated,
                pending: s.pending,
            },
            Ok(_) => Suggested::default(),
            Err(e) => Suggested { note: Some(e.to_string()), ..Suggested::default() },
        }
    }

    /// The line as it is so far.
    pub fn preview(&self, answers: HashMap<String, String>, current: Option<String>) -> Vec<PreviewPart> {
        let answers: BTreeMap<_, _> = answers.into_iter().collect();
        match &self.what {
            What::Snippet { snippet, .. } => parts_of(&snippet.preview(&answers, current.as_deref())),
            What::Plugin { command, .. } => {
                // A word no shell quotes stands for each blank.
                let mark = |n: usize| format!("goattyblank{n}x");
                let mut with = answers.clone();
                for (n, i) in command.inputs.iter().enumerate() {
                    if answers.get(&i.id).is_none_or(|a| a.is_empty() && !i.optional) {
                        with.insert(i.id.clone(), mark(n));
                    }
                }
                let line = if command.keys.is_empty() {
                    commands::command_line(command, &values_of(command, &with))
                } else {
                    let text = |s| match s {
                        Stroke::Text(t) => t,
                        Stroke::Press(p) => format!("<{:?}>", p.key),
                    };
                    commands::strokes(command, &with).into_iter().map(text).collect()
                };
                let mut out = vec![PreviewPart::text(&line)];
                for (n, i) in command.inputs.iter().enumerate() {
                    let kind = if current.as_deref() == Some(&i.id) { PartKind::Current } else { PartKind::Blank };
                    let blank = PreviewPart { text: i.label.clone(), kind, blank: Some(i.id.clone()) };
                    out = out
                        .into_iter()
                        .flat_map(|p| {
                            if p.kind != PartKind::Text || !p.text.contains(&mark(n)) {
                                return vec![p];
                            }
                            let pieces: Vec<_> = p.text.split(&mark(n)).map(PreviewPart::text).collect();
                            pieces.into_iter().flat_map(|t| [blank.clone(), t]).skip(1).filter(|p| !p.text.is_empty()).collect()
                        })
                        .collect();
                }
                out
            }
            What::Custom { command } => vec![PreviewPart::text(command.run.as_deref().unwrap_or_default())],
        }
    }

    /// The finished line, to copy it.
    pub fn line(&self, answers: HashMap<String, String>) -> String {
        self.line_for(&answers.into_iter().collect(), self.setup.windows())
    }

    /// Put a snippet at the prompt of `pane`, with `run` also run it. A
    /// command always runs, wherever it's meant to. Blocks.
    pub fn place(&self, pane: u64, answers: HashMap<String, String>, run: bool) -> Result<Placed, CoreError> {
        let pane = by_id(pane).ok_or_else(|| CoreError::from("This terminal is closed.".to_string()))?;
        let answers: BTreeMap<_, _> = answers.into_iter().collect();
        let line = self.line_for(&answers, pane.is_powershell() || self.setup.windows());
        match &self.what {
            What::Snippet { owner, snippet } => {
                if let Some(program) = pane.program_in_front() {
                    return Ok(Placed::Busy { program, line });
                }
                if run {
                    pane.run_line(&line);
                } else if let Pasted::Confirm { warnings } = pane.paste(line.clone(), false) {
                    return Ok(Placed::Confirm { line, warnings });
                }
                lists::used(&self.core.ctx, &self.setup.conn.id, owner, &snippet.id);
                self.setup.changed();
                return Ok(Placed::Done);
            }
            What::Plugin { command, open_in, .. } => {
                if !command.keys.is_empty() {
                    for s in commands::strokes(command, &values_of(command, &answers)) {
                        match s {
                            Stroke::Text(t) => pane.type_text(&t),
                            Stroke::Press(p) => pane.press(&key_input(p)),
                        }
                    }
                    return Ok(Placed::Done);
                }
                if *open_in != CommandOpenIn::Current {
                    return self.launch(&pane, commands::command_argv(command, &values_of(command, &answers), None), *open_in);
                }
            }
            What::Custom { command } if command.is_send_keys() => {
                for k in &command.send_keys {
                    match k.strip_prefix("text:").map_or_else(|| chord::parse(k).ok_or(k.as_str()), Err) {
                        Ok(key) => pane.press(&key),
                        Err(text) => pane.type_text(text),
                    }
                }
                return Ok(Placed::Done);
            }
            What::Custom { command } => {
                if command.open_in != CommandOpenIn::Current {
                    let argv = command.argv().ok_or_else(|| CoreError::from("A quote in this command isn't closed.".to_string()))?;
                    return self.launch(&pane, argv, command.open_in);
                }
            }
        }
        if let Some(program) = pane.program_in_front() {
            return Ok(Placed::Busy { program, line });
        }
        pane.run_line(&line);
        Ok(Placed::Done)
    }
}

fn key_input(p: commands::KeyPress) -> KeyInput {
    let code = match p.key {
        KeyName::Char(c) => KeyCode::Text { text: c.to_string() },
        KeyName::Enter => KeyCode::Enter,
        KeyName::Escape => KeyCode::Escape,
        KeyName::Tab => KeyCode::Tab,
        KeyName::Backspace => KeyCode::Backspace,
        KeyName::Space => KeyCode::Space,
        KeyName::Up => KeyCode::Up,
        KeyName::Down => KeyCode::Down,
        KeyName::Left => KeyCode::Left,
        KeyName::Right => KeyCode::Right,
        KeyName::Home => KeyCode::Home,
        KeyName::End => KeyCode::End,
        KeyName::PageUp => KeyCode::PageUp,
        KeyName::PageDown => KeyCode::PageDown,
        KeyName::Insert => KeyCode::Insert,
        KeyName::Delete => KeyCode::Delete,
        KeyName::F(number) => KeyCode::F { number },
    };
    KeyInput::press(code, KeyMods { ctrl: p.ctrl, alt: p.alt, shift: p.shift, logo: false })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn home_is_the_hosts() {
        let argv = |w: &[&str]| w.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        assert_eq!(with_home(argv(&["btop"]), false), ["btop"]);
        assert_eq!(with_home(argv(&["ls", "~/my files", "a b"]), false), ["sh", "-c", "exec 'ls' ~/'my files' 'a b'"]);
        assert_eq!(with_home(argv(&["ls", "~/x"]), true), ["ls", "~/x"]);
    }

    #[test]
    fn a_recipes_parameters_are_asked_too() {
        let c: PaletteCommand = serde_json::from_value(serde_json::json!({
            "id": "run", "title": "Run a recipe", "run": ["just", "{recipe}"],
            "input": [{"id": "recipe", "label": "Recipe", "source": {"run": ["just", "--list"], "params": true}}]
        }))
        .unwrap();
        let mut a = BTreeMap::from([("recipe".to_string(), "bump version *rest".to_string())]);
        let (name, params) = params_of(&c.inputs[0], &a).unwrap();
        assert_eq!((name, params.len()), ("bump", 1));
        a.insert("recipe/version".into(), "1.2".into());
        assert_eq!(commands::command_line(&c, &values_of(&c, &a)), "just bump 1.2");
    }
}
