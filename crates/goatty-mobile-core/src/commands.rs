//! The user's own commands and those of plugins, and which keys do what.

use goatty_config::keys::{self, ACTIONS, GROUPS};
use goatty_config::{ClientSettings, CommandOpenIn, UserCommand};
use goatty_plugin::api::Installed;

use crate::chord;
use crate::pane::PaneView;
use crate::setup::filling::place_of;
use crate::setup::lists::sentence;

/// Where a command opens.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum OpensIn {
    /// Typed into the terminal's prompt.
    Current,
    Tab,
    SplitRight,
    SplitDown,
    SplitLeft,
    SplitUp,
    Floating,
}

impl From<CommandOpenIn> for OpensIn {
    fn from(o: CommandOpenIn) -> Self {
        match o {
            CommandOpenIn::Current => Self::Current,
            CommandOpenIn::Tab => Self::Tab,
            CommandOpenIn::SplitRight => Self::SplitRight,
            CommandOpenIn::SplitDown => Self::SplitDown,
            CommandOpenIn::SplitLeft => Self::SplitLeft,
            CommandOpenIn::SplitUp => Self::SplitUp,
            CommandOpenIn::Floating => Self::Floating,
        }
    }
}

impl From<OpensIn> for CommandOpenIn {
    fn from(o: OpensIn) -> Self {
        match o {
            OpensIn::Current => Self::Current,
            OpensIn::Tab => Self::Tab,
            OpensIn::SplitRight => Self::SplitRight,
            OpensIn::SplitDown => Self::SplitDown,
            OpensIn::SplitLeft => Self::SplitLeft,
            OpensIn::SplitUp => Self::SplitUp,
            OpensIn::Floating => Self::Floating,
        }
    }
}

/// A command to run by its name.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CommandRow {
    /// goatty's name for shortcuts: `custom.<id>` or `plugin.<plugin>.<id>`.
    pub action: String,
    pub title: String,
    /// What it runs, or the keys it sends.
    pub detail: String,
    /// The plugin's name; `None`: the user's own.
    pub source: Option<String>,
    pub words: Vec<String>,
    pub opens_in: OpensIn,
    /// It has something to fill in.
    pub asks: bool,
    /// Its shortcuts.
    pub keys: Vec<String>,
}

pub(crate) fn custom(c: &ClientSettings, pane: Option<&PaneView>) -> Vec<CommandRow> {
    let fits = |u: &UserCommand| pane.is_none_or(|p| u.matches_program(p.process.as_deref()));
    let row = |(id, u): (&String, &UserCommand)| {
        let action = keys::custom_command_action(id);
        CommandRow {
            keys: keys::keys_for(&action, &c.keybindings),
            title: u.title.clone(),
            detail: if u.is_send_keys() { u.send_keys.join(" ") } else { u.run.clone().unwrap_or_default() },
            source: None,
            words: u.keywords.clone(),
            opens_in: u.open_in.into(),
            asks: false,
            action,
        }
    };
    c.commands.custom.iter().filter(|(_, u)| fits(u)).map(row).collect()
}

pub(crate) fn of_plugins(c: &ClientSettings, installed: &[Installed], pane: Option<&PaneView>) -> Vec<CommandRow> {
    let mut out = Vec::new();
    for p in installed.iter().filter(|p| p.enabled) {
        for cmd in p.manifest.commands.iter().filter(|k| !p.unavailable_commands.contains(&k.id)) {
            let fits = |v: &PaneView| cmd.pane.as_ref().is_none_or(|at| at.matches(v.process.as_deref(), !v.busy));
            if !pane.is_none_or(fits) {
                continue;
            }
            let action = format!("plugin.{}.{}", p.id, cmd.id);
            let place = c.commands.open_in.get(&action).copied().unwrap_or_else(|| place_of(p.command_open_in_for(cmd)));
            out.push(CommandRow {
                keys: keys::keys_for(&action, &c.keybindings),
                title: cmd.title.clone(),
                detail: if cmd.keys.is_empty() { cmd.run.join(" ") } else { cmd.keys.join(" ") },
                source: Some(p.manifest.name.clone()),
                words: cmd.keywords.clone(),
                opens_in: place.into(),
                asks: !cmd.inputs.is_empty(),
                action,
            });
        }
    }
    out
}

/// One of the user's commands, to change it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct CommandDraft {
    /// Empty: a new one.
    pub id: String,
    pub title: String,
    pub run: String,
    pub opens_in: OpensIn,
    /// Keys and texts to send instead of running something.
    pub sends: Vec<String>,
    /// Only while one of these programs runs.
    pub programs: Vec<String>,
    pub words: Vec<String>,
}

impl CommandDraft {
    pub(crate) fn of(id: &str, u: &UserCommand) -> Self {
        Self {
            id: id.into(),
            title: u.title.clone(),
            run: u.run.clone().unwrap_or_default(),
            opens_in: u.open_in.into(),
            sends: u.send_keys.clone(),
            programs: u.when_program.clone(),
            words: u.keywords.clone(),
        }
    }

    fn command(&self) -> UserCommand {
        let clean = |v: &[String]| v.iter().map(|t| t.trim().to_string()).filter(|t| !t.is_empty()).collect::<Vec<_>>();
        let run = self.run.trim();
        let sends: Vec<String> = self.sends.iter().filter(|s| !s.is_empty()).cloned().collect();
        UserCommand {
            title: self.title.trim().into(),
            run: (sends.is_empty() && !run.is_empty()).then(|| run.into()),
            open_in: if sends.is_empty() { self.opens_in.into() } else { CommandOpenIn::Current },
            send_keys: sends,
            when_program: clean(&self.programs),
            keywords: clean(&self.words),
        }
    }
}

/// Why a command can't be saved. `None` for one that isn't finished: that
/// shows by itself.
pub(crate) fn problem(d: &CommandDraft) -> Option<String> {
    let c = d.command();
    (c.open_in != CommandOpenIn::Current && c.run.is_some() && c.argv().is_none()).then(|| "A quote isn't closed.".into())
}

/// Returns its id.
pub(crate) fn save(c: &mut ClientSettings, d: &CommandDraft) -> Result<String, String> {
    let made = d.command();
    if made.title.is_empty() {
        return Err("It needs a name.".into());
    }
    if made.run.is_none() && made.send_keys.is_empty() {
        return Err("It needs something to run.".into());
    }
    if let Some(p) = problem(d) {
        return Err(p);
    }
    let all = &mut c.commands.custom;
    let id = if d.id.is_empty() {
        let base = keys::slugify_command_id(&made.title);
        let nth = |n: u32| if n == 1 { base.clone() } else { format!("{}-{n}", &base[..base.len().min(36)]) };
        (1..).map(nth).find(|id| !all.contains_key(id)).unwrap_or(base.clone())
    } else {
        d.id.clone()
    };
    all.insert(id.clone(), made);
    Ok(id)
}

pub(crate) fn delete(c: &mut ClientSettings, id: &str) {
    c.commands.custom.remove(id);
    keys::reset_action(&mut c.keybindings, &keys::custom_command_action(id));
}

/// A step of what a command sends, to show it.
#[uniffi::export]
pub fn sends_key(step: &str) -> bool {
    !step.starts_with("text:") && chord::parse(step).is_some()
}

// ---- shortcuts ----

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ShortcutRow {
    pub action: String,
    pub label: String,
    /// As goatty spells them: `ctrl-shift-t`.
    pub keys: Vec<String>,
    pub changed: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ShortcutGroup {
    pub title: String,
    pub rows: Vec<ShortcutRow>,
}

/// What pressing `key` for something else would mean.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ShortcutCheck {
    /// It can't be one: that's typing.
    pub problem: Option<String>,
    /// What it does now, by the action's label.
    pub taken_by: Option<String>,
    /// What a program in the terminal won't get anymore.
    pub warning: Option<String>,
}

/// Those that need a desktop.
const NOT_HERE: &[&str] = &["move_tab_to_new_window", "new_window", "open_folder"];

fn label(l: &str) -> String {
    l.split(" (").next().unwrap_or(l).to_string()
}

pub(crate) fn shortcuts(c: &ClientSettings, commands: Vec<CommandRow>) -> Vec<ShortcutGroup> {
    let changed = |action: &str, now: &[String]| {
        let mut usual: Vec<&str> = keys::default_bindings().iter().filter(|(_, a)| *a == action).map(|(k, _)| *k).collect();
        let mut now: Vec<&str> = now.iter().map(String::as_str).collect();
        usual.sort_unstable();
        now.sort_unstable();
        usual != now
    };
    let row = |action: &str, label: String| {
        let keys = keys::keys_for(action, &c.keybindings);
        ShortcutRow { changed: changed(action, &keys), action: action.into(), label, keys }
    };
    let known = GROUPS.iter().map(|g| ShortcutGroup {
        title: if *g == "goatty" { "App".into() } else { (*g).into() },
        rows: ACTIONS.iter().filter(|a| a.group == *g && !NOT_HERE.contains(&a.name)).map(|a| row(a.name, label(a.label))).collect(),
    });
    let own = ShortcutGroup { title: "Commands".into(), rows: commands.iter().map(|r| row(&r.action, r.title.clone())).collect() };
    known.chain([own]).filter(|g| !g.rows.is_empty()).collect()
}

/// "Ctrl+Y is paste what was cut in the shell", said better.
fn used(conflict: &str) -> String {
    match conflict.strip_suffix(" in the shell").and_then(|c| c.split_once(" is ")) {
        Some((_, what)) => format!("In the shell: {what}"),
        None => sentence(conflict),
    }
}

pub(crate) fn check_shortcut(c: &ClientSettings, action: &str, key: &str) -> ShortcutCheck {
    let taken = keys::action_for(key, &c.keybindings).filter(|a| a != action);
    let by = |a: String| {
        keys::find_action(&a)
            .map(|i| label(i.label))
            .or_else(|| c.commands.custom.get(keys::parse_custom_action(&a)?).map(|u| u.title.clone()))
            .unwrap_or(a)
    };
    ShortcutCheck {
        problem: keys::typing_key(key).then(|| "This key is needed for typing. Hold Ctrl or Alt too.".into()),
        taken_by: taken.map(by),
        warning: keys::shell_conflict(key).map(|w| used(&w)),
    }
}

/// Every key a shortcut has here, `change`d. Keeps the settings sparse.
pub(crate) fn set_shortcut(c: &mut ClientSettings, action: &str, key: &str, on: bool) {
    keys::set_binding(&mut c.keybindings, key, on.then_some(action));
}

#[cfg(test)]
mod tests {
    use super::*;

    fn draft() -> CommandDraft {
        CommandDraft {
            id: String::new(),
            title: "Git UI".into(),
            run: "lazygit".into(),
            opens_in: OpensIn::Tab,
            sends: vec![],
            programs: vec![],
            words: vec![],
        }
    }

    #[test]
    fn commands_are_kept_like_on_the_desktop() {
        let mut c = ClientSettings::default();
        let id = save(&mut c, &draft()).unwrap();
        assert_eq!(id, "git-ui");
        assert_eq!(save(&mut c, &draft()).unwrap(), "git-ui-2");
        assert_eq!(c.commands.custom["git-ui"].open_in, CommandOpenIn::Tab);
        let sends = CommandDraft { id, sends: vec!["escape".into(), ":wq".into()], programs: vec!["vim ".into()], ..draft() };
        save(&mut c, &sends).unwrap();
        let kept = &c.commands.custom["git-ui"];
        assert!(kept.run.is_none() && kept.is_send_keys() && kept.when_program == ["vim"]);
        assert!(save(&mut c, &CommandDraft { run: "a 'b".into(), ..draft() }).is_err());

        set_shortcut(&mut c, "custom.git-ui", "ctrl-alt-g", true);
        assert_eq!(custom(&c, None)[0].keys, ["ctrl-alt-g"]);
        delete(&mut c, "git-ui");
        assert!(c.keybindings.is_empty() && !c.commands.custom.contains_key("git-ui"));
    }

    #[test]
    fn shortcuts_say_what_they_take() {
        let mut c = ClientSettings::default();
        assert!(check_shortcut(&c, "find", "x").problem.is_some());
        let key = keys::keys_for("snippets", &c.keybindings)[0].clone();
        assert!(check_shortcut(&c, "find", &key).taken_by.is_some());
        assert_eq!(check_shortcut(&c, "find", "ctrl-r").warning.as_deref(), Some("In the shell: history search"));
        assert!(check_shortcut(&c, "find", "alt-f").warning.is_some());
        set_shortcut(&mut c, "find", &key, true);
        let rows: Vec<_> = shortcuts(&c, vec![]).into_iter().flat_map(|g| g.rows).collect();
        let of = |a: &str| rows.iter().find(|r| r.action == a).unwrap();
        assert!(of("find").keys.contains(&key) && of("find").changed);
        assert!(!of("snippets").keys.contains(&key) && of("snippets").changed);
        assert!(!of("copy").changed);
    }
}
