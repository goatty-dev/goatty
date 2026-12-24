//! What a shared entry is about, in words a person knows.

use goatty_config::shared::{Key, split_path};
use serde_json::Value;

use crate::setup::lists::sentence;

/// `Prompt: two line`, `Alias gs`.
pub fn name(key: &str) -> String {
    match Key::parse(key) {
        Some(Key::Setting(path) | Key::Override { path, .. }) => path_name(&path),
        Some(Key::Plugin(id) | Key::Personal(id)) => format!("Plugin {id}"),
        _ => key.to_string(),
    }
}

/// Those that have a row of their own, by its title (`ShellModel.kt`).
const TITLES: [(&str, &str); 21] = [
    ("shell.managed", "Use goatty's setup"),
    ("shell.correct_commands", "Suggest fixes for typos"),
    ("shell.zsh.integration", "Shell integration"),
    ("shell.powershell.integration", "Shell integration in PowerShell"),
    ("shell.zsh.highlight_paste", "Highlight pasted text"),
    ("shell.expansions", "Expansions"),
    ("shell.expansion_hint", "Hint for expansions"),
    ("shell.program", "Shell"),
    ("shell.editor", "Editor"),
    ("shell.path", "Your folders"),
    ("shell.zsh.user_env", "Run my .zshenv and .zprofile"),
    ("shell.zsh.user_rc", "Also run my .zshrc"),
    ("history.size", "History: commands to keep"),
    ("history.ignore_duplicates", "History: skip duplicates"),
    ("history.ignore_space", "History: skip commands after a space"),
    ("history.share_between_sessions", "History: share between running shells"),
    ("restore.sessions", "After a reboot: open shells again"),
    ("restore.agents", "After a reboot: continue coding agents"),
    ("restore.programs", "After a reboot: start again"),
    ("wsl.release_when_idle", "Let WSL stop when idle"),
    ("wsl.idle_minutes", "WSL stops after minutes"),
];

pub fn path_name(path: &str) -> String {
    if let Some((_, title)) = TITLES.iter().find(|(p, _)| *p == path) {
        return (*title).into();
    }
    let all = split_path(path);
    let (area, rest) = all.split_first().map_or(("", &[][..]), |(a, r)| (a.as_str(), r));
    let plain = |t: &str| t.replace('_', " ");
    let rest_words =
        rest.iter().filter(|s| *s != "modules" && *s != "zsh" && *s != "settings").map(|s| plain(s)).collect::<Vec<_>>().join(" ");
    let entry = rest.first().map(String::as_str).unwrap_or_default();
    let area = match area {
        "aliases" => return format!("Alias {entry}"),
        "suffix_aliases" => return format!("Ending .{entry}"),
        "snippets" => return format!("Snippet {entry}"),
        "expansions" => return format!("Expansion {entry}"),
        "plugins" => {
            let what: Vec<String> = rest.iter().skip(1).filter(|s| *s != "settings").map(|s| plain(s)).collect();
            return if what.is_empty() || what == ["enabled"] { format!("Plugin {entry}") } else { format!("{entry}: {}", what.join(" ")) };
        }
        a => sentence(&plain(a)).trim_end_matches('.').to_string(),
    };
    if rest_words.is_empty() { area } else { format!("{area}: {rest_words}") }
}

/// A value on one line. `None`: it isn't set.
pub fn value(key: &str, v: Option<&Value>) -> String {
    let Some(v) = v.filter(|v| !v.is_null()) else { return "Not set".into() };
    let field = |k: &str| v[k].as_str().filter(|t| !t.is_empty()).map(str::to_string);
    let text = match v {
        Value::Bool(true) => "On".into(),
        Value::Bool(false) => "Off".into(),
        Value::String(s) if s.is_empty() => "Empty".into(),
        Value::String(s) => s.replace('_', " "),
        Value::Array(a) if a.is_empty() => "Empty".into(),
        Value::Array(a) => a.iter().map(|i| i.as_str().map_or_else(|| i.to_string(), str::to_string)).collect::<Vec<_>>().join(", "),
        Value::Object(_) if key.starts_with("plugin/") || key.starts_with("personal/") => {
            field("version").map_or_else(|| "Installed".into(), |v| format!("Version {v}"))
        }
        Value::Object(_) if v["enabled"] == false => "Off".into(),
        Value::Object(o) => ["command", "line", "to"].iter().find_map(|k| field(k)).unwrap_or_else(|| format!("{} settings", o.len())),
        Value::Number(n) => grouped(&n.to_string()),
        Value::Null => "Not set".into(),
    };
    let line = text.lines().next().unwrap_or_default();
    if line.chars().count() > 80 { line.chars().take(77).chain("...".chars()).collect() } else { line.to_string() }
}

/// `20,000`, as the settings write it.
fn grouped(n: &str) -> String {
    if n.len() < 4 || !n.bytes().all(|b| b.is_ascii_digit()) {
        return n.into();
    }
    let split =
        n.bytes().enumerate().flat_map(|(i, b)| (i > 0 && (n.len() - i).is_multiple_of(3)).then_some(',').into_iter().chain([b as char]));
    split.collect()
}

/// `Prompt: style, 2 aliases`: where settings differ, briefly.
pub fn summary<'a>(paths: impl Iterator<Item = &'a str>) -> Vec<String> {
    let mut out: Vec<(String, String, usize)> = Vec::new();
    for p in paths {
        let area = split_path(p).into_iter().next().unwrap_or_default();
        match out.iter_mut().find(|(a, ..)| *a == area) {
            Some((.., n)) => *n += 1,
            None => out.push((area, path_name(p), 1)),
        }
    }
    let many = |area: &str, n: usize| match area {
        "aliases" => format!("{n} aliases"),
        "suffix_aliases" => format!("{n} endings"),
        "snippets" => format!("{n} snippets"),
        "expansions" => format!("{n} expansions"),
        "plugins" => format!("{n} plugin settings"),
        a => format!("{} ({n})", sentence(&a.replace('_', " ")).trim_end_matches('.')),
    };
    out.into_iter().map(|(area, one, n)| if n == 1 { one } else { many(&area, n) }).collect()
}
