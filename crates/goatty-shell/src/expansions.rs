//! Expansions on a host (#89, #380): the user's own (`expansions` in
//! `host.json`) and the ones enabled plugins bring, as one table for the
//! settings window's Expansions page and `goattyd expansion list`
//! ([`table`]), and the generated `expansions.zsh` / `expansions.ps1`
//! ([`render`], [`render_powershell`]).
//!
//! The user's enabled expansions come first, then the plugins' in load
//! order; when two match the same words (`Compiled::key`), the first wins
//! and both rows say so. A plugin's expansion the user switched off
//! (`plugins.<id>.disabled_expansions`, by `Expansion::key`) stays out of
//! the shell, and so does everything when `shell.expansions` is off.

use std::collections::BTreeMap;

use goatty_config::HostSettings;
use goatty_plugin::manifest::Platform;
use goatty_plugin::snippets::{self, Compiled, Expansion, ExpansionError, Field};

use crate::plugins::Active;

/// A plugin's expansions, for [`table`].
#[derive(Debug, Clone, Copy)]
pub struct PluginExpansions<'a> {
    pub id: &'a str,
    pub name: &'a str,
    /// Installed but switched off (`plugins.<id>.enabled = false`).
    pub enabled: bool,
    pub expansions: &'a [Expansion],
}

impl<'a> PluginExpansions<'a> {
    pub fn of(a: &'a Active) -> Self {
        PluginExpansions { id: &a.manifest.id, name: &a.manifest.name, enabled: true, expansions: &a.manifest.expansions }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The user's: `group` is the heading ("" = no group).
    User {
        group: String,
    },
    Plugin {
        id: String,
        name: String,
        enabled: bool,
    },
}

/// A heading in the list and its expansions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Group {
    pub source: Source,
    pub rows: Vec<Row>,
}

impl Group {
    /// The heading: the group's name, "Ungrouped", or the plugin's name.
    pub fn title(&self) -> &str {
        match &self.source {
            Source::User { group } if group.is_empty() => "Ungrouped",
            Source::User { group } => group,
            Source::Plugin { name, .. } => name,
        }
    }

    pub fn plugin_id(&self) -> Option<&str> {
        match &self.source {
            Source::Plugin { id, .. } => Some(id),
            Source::User { .. } => None,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// What the switch acts on: the id in `host.json` (the user's), or
    /// `Expansion::key` (a plugin's, in `disabled_expansions`).
    pub key: String,
    pub expansion: Expansion,
    /// Why it can't be used (the user's own; a plugin's were checked when
    /// it was installed).
    pub error: Option<ExpansionError>,
    /// The user's switch for it.
    pub enabled: bool,
    /// New shells expand it.
    pub active: bool,
    /// Why it isn't active, or what it replaces.
    pub note: Option<String>,
}

/// The user's expansions from `host.json`: (id, expansion or why it isn't
/// one, enabled), in id order.
pub fn user_expansions(settings: &HostSettings) -> Vec<(String, Result<Expansion, ExpansionError>, bool)> {
    settings
        .expansions
        .iter()
        .map(|(id, v)| {
            let mut v = v.clone();
            let enabled = v.as_object_mut().and_then(|o| o.remove("enabled")).and_then(|e| e.as_bool()).unwrap_or(true);
            let e = serde_json::from_value::<Expansion>(v)
                .map_err(|e| ExpansionError { field: Field::Say, message: e.to_string() })
                .and_then(|e| snippets::compile(&e).map(|_| e));
            (id.clone(), e, enabled)
        })
        .collect()
}

/// The user's group names, sorted, compared without case (no empty one).
pub fn user_groups(settings: &HostSettings) -> Vec<String> {
    let mut groups: BTreeMap<String, String> = BTreeMap::new();
    for (_, e, _) in user_expansions(settings) {
        if let Ok(e) = e
            && !e.group.is_empty()
        {
            groups.entry(e.group.to_lowercase()).or_insert(e.group);
        }
    }
    groups.into_values().collect()
}

/// Who has the words that several rules share.
enum Winner {
    /// The user's rule, by its words.
    User(String),
    /// A plugin's, by the plugin's name.
    Plugin(String),
}

/// Whether `settings` switched off plugin `id`'s expansion `key`.
pub fn plugin_disabled(settings: &HostSettings, id: &str, key: &str) -> bool {
    settings.plugins.get(id).is_some_and(|c| c.disabled_expansions.contains(key))
}

/// Every expansion for `settings`: the user's groups (ungrouped first, then
/// by name, compared without case), then each plugin's (in the order
/// given: load order).
pub fn table(settings: &HostSettings, plugins: &[PluginExpansions<'_>]) -> Vec<Group> {
    let on = settings.shell.expansions;
    // Words (`Compiled::key`) → the rule used for them.
    let mut by_key: BTreeMap<String, Winner> = BTreeMap::new();
    let mut out: Vec<Group> = Vec::new();

    let mut user: BTreeMap<String, (String, Vec<Row>)> = BTreeMap::new();
    for (id, e, enabled) in user_expansions(settings) {
        let (expansion, error) = match e {
            Ok(e) => (e, None),
            Err(err) => {
                let raw = settings.expansions.get(&id);
                let field = |k: &str| raw.and_then(|v| v.get(k)).and_then(|v| v.as_str()).unwrap_or_default().to_owned();
                let e = Expansion { say: field("say"), to: field("to"), group: field("group"), ..Default::default() };
                (e, Some(err))
            }
        };
        let note = if let Some(err) = &error {
            Some(format!("Left out: {}", err.message))
        } else if !enabled {
            Some("Switched off".to_owned())
        } else {
            None
        };
        let row = Row { key: id, active: on && enabled && error.is_none(), expansion, error, enabled, note };
        user.entry(row.expansion.group.to_lowercase()).or_insert_with(|| (row.expansion.group.clone(), Vec::new())).1.push(row);
    }
    // Priority among the user's: id order, as `host.json` keeps them.
    let mut order: Vec<(usize, usize, String)> = Vec::new();
    for (g, (group, rows)) in user.into_values().enumerate() {
        out.push(Group { source: Source::User { group }, rows });
        for (r, row) in out[g].rows.iter().enumerate() {
            order.push((g, r, row.key.clone()));
        }
    }
    order.sort_by(|a, b| a.2.cmp(&b.2));
    for (g, r, _) in order {
        let row = &mut out[g].rows[r];
        if !row.active {
            continue;
        }
        let Ok(c) = snippets::compile(&row.expansion) else { continue };
        match by_key.get(&c.key) {
            Some(Winner::User(say)) => {
                row.active = false;
                row.note = Some(format!("Same words as your {say}, which is used"));
            }
            Some(Winner::Plugin(_)) => {}
            None => {
                by_key.insert(c.key, Winner::User(row.expansion.say.clone()));
            }
        }
    }

    for p in plugins.iter().filter(|p| !p.expansions.is_empty()) {
        let rows = p
            .expansions
            .iter()
            .map(|e| {
                let key = e.key();
                let enabled = !plugin_disabled(settings, p.id, &key);
                let mut active = on && p.enabled && enabled;
                let mut note = if !p.enabled {
                    Some("The plugin is off".to_owned())
                } else if !enabled {
                    Some("Switched off".to_owned())
                } else {
                    None
                };
                if active && let Ok(c) = snippets::compile(e) {
                    match by_key.get(&c.key) {
                        Some(Winner::User(_)) => {
                            active = false;
                            note = Some("Replaced by yours".to_owned());
                        }
                        Some(Winner::Plugin(name)) => {
                            active = false;
                            note = Some(format!("Replaced by the one from {name}"));
                        }
                        None => {
                            by_key.insert(c.key, Winner::Plugin(p.name.to_owned()));
                        }
                    }
                }
                Row { key, expansion: e.clone(), error: None, enabled, active, note }
            })
            .collect();
        out.push(Group { source: Source::Plugin { id: p.id.to_owned(), name: p.name.to_owned(), enabled: p.enabled }, rows });
    }

    // The user's rows that win over a plugin's say so.
    let replaced: Vec<(String, String)> = out
        .iter()
        .filter_map(|g| g.plugin_id().map(|_| g))
        .flat_map(|g| {
            g.rows
                .iter()
                .filter(|r| r.note.as_deref() == Some("Replaced by yours"))
                .map(move |r| (g.title().to_owned(), r.expansion.clone()))
        })
        .filter_map(|(name, e)| snippets::compile(&e).ok().map(|c| (c.key, name)))
        .collect();
    for g in out.iter_mut().filter(|g| g.plugin_id().is_none()) {
        for r in g.rows.iter_mut().filter(|r| r.active) {
            let Ok(c) = snippets::compile(&r.expansion) else { continue };
            if let Some((_, name)) = replaced.iter().find(|(k, _)| *k == c.key) {
                r.note = Some(format!("Replaces the one from {name}"));
            }
        }
    }
    out
}

/// The rules new shells get, in priority order, and the problems found.
fn collect(settings: &HostSettings, active: &[Active]) -> (Vec<Compiled>, Vec<String>) {
    let issues: Vec<String> = user_expansions(settings)
        .into_iter()
        .filter_map(|(id, e, _)| e.err().map(|err| format!("expansions.{id}: {err}; left out")))
        .collect();
    if !settings.shell.expansions {
        return (Vec::new(), issues);
    }
    let plugins: Vec<PluginExpansions<'_>> = active.iter().map(PluginExpansions::of).collect();
    let groups = table(settings, &plugins);
    let platform = Platform::host();
    // The user's in id order (their priority), then the plugins'.
    let mut mine: Vec<&Row> = groups.iter().filter(|g| g.plugin_id().is_none()).flat_map(|g| &g.rows).collect();
    mine.sort_by(|a, b| a.key.cmp(&b.key));
    let theirs = groups.iter().filter(|g| g.plugin_id().is_some()).flat_map(|g| &g.rows);
    let rules = mine
        .into_iter()
        .chain(theirs)
        .filter(|r| r.active && platform.allows(&r.expansion.os, &r.expansion.shells))
        .filter_map(|r| snippets::compile(&r.expansion).ok())
        .collect();
    (rules, issues)
}

/// `expansions.zsh` for `settings` and the active plugins. Empty when
/// `shell.expansions` is off. Returns the problems too.
pub fn render(settings: &HostSettings, active: &[Active]) -> (String, Vec<String>) {
    let (rules, issues) = collect(settings, active);
    (snippets::render_table(&rules), issues)
}

/// `expansions.ps1` for `settings` and the active plugins (#278).
pub fn render_powershell(settings: &HostSettings, active: &[Active]) -> (String, Vec<String>) {
    let (rules, issues) = collect(settings, active);
    (snippets::render_table_powershell(&rules), issues)
}

#[cfg(test)]
mod tests {
    use goatty_config::PluginConfig;
    use serde_json::json;

    use super::*;
    use crate::dirs::Dirs;

    fn settings(expansions: serde_json::Value) -> HostSettings {
        HostSettings { expansions: serde_json::from_value(expansions).unwrap(), ..HostSettings::default() }
    }

    #[test]
    fn the_users_come_first_and_win() {
        let mut h = settings(json!({
            "top": {"say": "| top {n}", "to": "| head -{n}"},
            "off": {"say": "| quietly please", "to": "> /dev/null", "enabled": false},
            "bad": {"say": "{x}", "to": "y"},
            "gc": {"say": "gc", "to": "git commit -m \"{cursor}\"", "position": "command", "group": "Git"}
        }));
        let tmp = tempfile::tempdir().unwrap();
        let (active, _) = crate::plugins::active(&Dirs::under(tmp.path()), &h);
        let (out, issues) = render(&h, &active);
        assert!(issues.iter().any(|i| i.starts_with("expansions.bad")), "{issues:?}");
        let to = out.lines().find(|l| l.starts_with("typeset -ga _goatty_exp_to=")).unwrap();
        assert!(to.contains("$'| head -\\x012\\x01'"), "the user's version of the same words wins: {to}");
        assert_eq!(to.matches("| head -").count(), 1, "{to}");
        assert!(to.contains("git commit -m \"\\x02\""), "{to}");
        assert!(!out.contains("quietly"), "switched off");
        assert!(out.contains("'2null'"), "Basics comes along: {out}");

        // A plugin's rule switched off stays out.
        h.plugins.insert("basics".into(), PluginConfig { disabled_expansions: ["noerr".to_owned()].into(), ..Default::default() });
        let (out, _) = render(&h, &active);
        assert!(!out.contains("2null"), "{out}");

        h.shell.expansions = false;
        let (out, _) = render(&h, &active);
        assert!(out.contains("_goatty_exp_re=()"), "{out}");
    }

    #[test]
    fn the_table_explains_each_row() {
        let mut h = settings(json!({
            "top": {"say": "| top   {count}", "to": "| head -{count}"},
            "gc": {"say": "gc", "to": "git commit", "position": "command", "group": "Git"},
            "gc2": {"say": "gc", "to": "git clean", "group": "git"},
            "nope": {"say": "{x}", "to": "y"}
        }));
        h.plugins.insert("basics".into(), PluginConfig { disabled_expansions: ["json".to_owned()].into(), ..Default::default() });
        let basics = [
            Expansion { id: "top".into(), ..Expansion::new("| top {n}", "| head -n {n}") },
            Expansion { id: "json".into(), ..Expansion::new("| json", "| jq .") },
        ];
        let other = [Expansion::new("| json", "| python -m json.tool"), Expansion::new("| top {n}", "x")];
        let plugins = [
            PluginExpansions { id: "basics", name: "Basics", enabled: true, expansions: &basics },
            PluginExpansions { id: "other", name: "Other", enabled: true, expansions: &other },
        ];
        let t = table(&h, &plugins);
        let titles: Vec<&str> = t.iter().map(Group::title).collect();
        assert_eq!(titles, ["Ungrouped", "Git", "Basics", "Other"], "groups compare without case");
        let row = |g: usize, key: &str| t[g].rows.iter().find(|r| r.key == key).unwrap().clone();
        assert_eq!(row(0, "top").note.as_deref(), Some("Replaces the one from Basics"));
        assert!(row(0, "nope").error.is_some() && !row(0, "nope").active);
        assert_eq!(row(1, "gc").note, None);
        assert_eq!(row(1, "gc2").note.as_deref(), Some("Same words as your gc, which is used"));
        assert_eq!(row(2, "top").note.as_deref(), Some("Replaced by yours"));
        assert!(!row(2, "json").enabled && row(2, "json").note.as_deref() == Some("Switched off"));
        // Basics' json is off, so Other's is used.
        assert!(row(3, "| json").active, "{:?}", row(3, "| json"));
        assert_eq!(row(3, "| top {n}").note.as_deref(), Some("Replaced by yours"));
        assert_eq!(user_groups(&h), ["Git"]);

        let off = [PluginExpansions { id: "basics", name: "Basics", enabled: false, expansions: &basics }];
        assert_eq!(table(&h, &off)[2].rows[1].note.as_deref(), Some("The plugin is off"));
    }
}
