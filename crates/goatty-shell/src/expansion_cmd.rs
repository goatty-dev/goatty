//! `goattyd expansion …`: list, add, switch and remove expansions on this
//! host (#380). Same data as the settings window's Expansions page: the
//! user's own are `expansions` in `host.json`; the plugins' can be
//! switched off and on (`plugins.<id>.disabled_expansions`). Every change
//! is applied like the window's Apply: a validated new generation, then the
//! save.

use anyhow::{Context, Result, bail};
use goatty_plugin::snippets::{self, Expansion, ExpansionInput, ExpansionKind, Position};

use crate::expansions::{PluginExpansions, Source, table};
use crate::plugins::Active;
use crate::service::{ApplyOutcome, HostService};

fn print_outcome(o: &ApplyOutcome) {
    match o.generation {
        Some(g) if !o.diff.is_empty() => {
            println!("Applied (generation {g}). Running shells: `goattyd shell reload`, or `goatty-reload` in this one.")
        }
        _ => println!("Saved; the shell configuration didn't change."),
    }
    for i in &o.issues {
        println!("\u{26a0} {i}");
    }
}

fn active(svc: &HostService) -> Result<Vec<Active>> {
    let dirs = svc.launcher.dirs().context("$HOME is not set")?;
    Ok(crate::plugins::active(dirs, &svc.settings().value).0)
}

/// `goattyd expansion list`: the user's by group, then each plugin's, with
/// where they expand and why one isn't used.
pub fn list(svc: &HostService) -> Result<()> {
    let settings = svc.settings().value;
    let active = active(svc)?;
    let plugins: Vec<PluginExpansions<'_>> = active.iter().map(PluginExpansions::of).collect();
    let groups = table(&settings, &plugins);
    if groups.is_empty() {
        println!("No expansions yet. Add one: goattyd expansion add gc 'git commit -m \"{{cursor}}\"'");
        return Ok(());
    }
    if !settings.shell.expansions {
        println!("Expansions are off on this host (shell.expansions): none of these expand.\n");
    }
    let width = groups.iter().flat_map(|g| &g.rows).map(|r| r.expansion.say.chars().count()).max().unwrap_or(0).max(4);
    for (i, g) in groups.iter().enumerate() {
        if i > 0 {
            println!();
        }
        match &g.source {
            Source::User { .. } => println!("{}", g.title()),
            Source::Plugin { id, .. } => println!("{} (plugin {id})", g.title()),
        }
        for r in &g.rows {
            let mark = if r.active { '+' } else { '-' };
            let at = if r.expansion.position == Position::Command { "  [start of a command]" } else { "" };
            let mut line = format!("  {mark} {:<width$}  → {}{at}", r.expansion.say, r.expansion.to);
            if g.plugin_id().is_some() || r.key != r.expansion.say {
                line.push_str(&format!("   ({})", r.key));
            }
            if let Some(n) = &r.note {
                line.push_str(&format!("   {n}"));
            }
            println!("{line}");
        }
    }
    Ok(())
}

/// What `goattyd expansion add` was given.
#[derive(Debug, Default, Clone)]
pub struct Add {
    pub say: String,
    pub to: String,
    /// `None`: guessed from the words (`Position::guess`).
    pub position: Option<Position>,
    /// Placeholders that take a whole number (default: guessed by name).
    pub numbers: Vec<String>,
    /// Placeholders that take any word, even with a number-like name.
    pub words: Vec<String>,
    pub group: Option<String>,
    pub description: Option<String>,
    pub id: Option<String>,
    pub disabled: bool,
    pub force: bool,
}

/// The expansion `a` describes.
pub fn expansion_of(a: &Add) -> Expansion {
    let mut e = Expansion::new(a.say.trim(), a.to.trim());
    e.position = a.position.unwrap_or_else(|| Position::guess(&e.say));
    for n in e.placeholders() {
        let kind = if a.numbers.contains(&n) {
            ExpansionKind::Integer
        } else if a.words.contains(&n) {
            ExpansionKind::Word
        } else {
            ExpansionKind::guess(&n)
        };
        if kind != ExpansionKind::Word {
            e.inputs.insert(n, ExpansionInput { kind });
        }
    }
    e.group = a.group.clone().unwrap_or_default().trim().to_owned();
    e.description = a.description.clone().unwrap_or_default().trim().to_owned();
    e
}

/// `goattyd expansion add SAY TO [--command|--anywhere] [--number N]… [--group G] …`.
pub fn add(svc: &HostService, a: Add) -> Result<()> {
    let e = expansion_of(&a);
    snippets::compile(&e)?;
    if let Some(why) = snippets::advice(&e) {
        println!("Note: {why}");
    }
    let settings = svc.settings().value;
    let id = match &a.id {
        Some(id) => id.clone(),
        None => match settings.expansions.iter().find(|(_, v)| v.get("say").and_then(|s| s.as_str()) == Some(e.say.as_str())) {
            Some((id, _)) => id.clone(),
            None => snippets::id_from(e.say.trim_start_matches(['|', ' ']), &|c| settings.expansions.contains_key(c)),
        },
    };
    if settings.expansions.contains_key(&id) && !a.force {
        bail!("you have an expansion {id:?} already; pass --force to replace it, or --id to pick another id");
    }
    let mut value = serde_json::to_value(&e)?;
    if a.disabled
        && let Some(o) = value.as_object_mut()
    {
        o.insert("enabled".into(), false.into());
    }
    println!("{}  →  {}   ({}, id {id})", e.say, e.to, e.position.label().to_lowercase());
    print_outcome(&svc.edit(move |h| {
        h.expansions.insert(id, value);
    })?);
    Ok(())
}

/// `goattyd expansion remove ID…` (the user's).
pub fn remove(svc: &HostService, ids: &[String]) -> Result<()> {
    let settings = svc.settings().value;
    if let Some(missing) = ids.iter().find(|n| !settings.expansions.contains_key(*n)) {
        bail!("you have no expansion {missing:?} (a plugin's can only be switched off: `goattyd expansion disable --plugin ID KEY`)");
    }
    let ids = ids.to_vec();
    print_outcome(&svc.edit(move |h| {
        for id in &ids {
            h.expansions.remove(id);
        }
    })?);
    Ok(())
}

/// `goattyd expansion enable|disable [KEY…] [--plugin ID]`: a bare key is
/// yours when you have one with that id, else every plugin expansion with
/// that key (its id, or its words).
pub fn set_enabled(svc: &HostService, keys: &[String], plugin: Option<&str>, enabled: bool) -> Result<()> {
    let settings = svc.settings().value;
    let active = active(svc)?;
    let mut user: Vec<String> = Vec::new();
    let mut theirs: Vec<(String, String)> = Vec::new(); // (plugin id, key)
    if let Some(id) = plugin {
        let Some(a) = active.iter().find(|a| a.manifest.id == id) else { bail!("{id} isn't installed or isn't on") };
        let all: Vec<String> = a.manifest.expansions.iter().map(Expansion::key).collect();
        if all.is_empty() {
            bail!("{} has no expansions", a.manifest.name);
        }
        let picked = if keys.is_empty() { all.clone() } else { keys.to_vec() };
        for k in picked {
            if !all.contains(&k) {
                bail!("{} has no expansion {k:?}; it has: {}", a.manifest.name, all.join(", "));
            }
            theirs.push((id.to_owned(), k));
        }
    } else {
        if keys.is_empty() {
            bail!("which expansions? Pass ids (`goattyd expansion list` shows them) or --plugin ID");
        }
        for k in keys {
            if settings.expansions.contains_key(k) {
                user.push(k.clone());
                continue;
            }
            let from: Vec<&Active> = active.iter().filter(|a| a.manifest.expansions.iter().any(|e| e.key() == *k)).collect();
            if from.is_empty() {
                bail!("no expansion {k:?} (see `goattyd expansion list`)");
            }
            theirs.extend(from.into_iter().map(|a| (a.manifest.id.clone(), k.clone())));
        }
    }
    print_outcome(&svc.edit(move |h| {
        for id in &user {
            if let Some(o) = h.expansions.get_mut(id).and_then(|v| v.as_object_mut()) {
                if enabled {
                    o.remove("enabled");
                } else {
                    o.insert("enabled".into(), false.into());
                }
            }
        }
        for (id, k) in theirs {
            let off = &mut h.plugins.entry(id).or_default().disabled_expansions;
            if enabled {
                off.remove(&k);
            } else {
                off.insert(k);
            }
        }
    })?);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn add_guesses_where_and_what() {
        let e = expansion_of(&Add { say: "gc".into(), to: "git commit -m \"{cursor}\"".into(), ..Default::default() });
        assert_eq!(e.position, Position::Command);
        let e = expansion_of(&Add { say: "| top {n}".into(), to: "| head -n {n}".into(), ..Default::default() });
        assert_eq!(e.position, Position::Anywhere);
        assert_eq!(e.inputs["n"].kind, ExpansionKind::Integer);
        let e = expansion_of(&Add {
            say: "| keep {n} {x}".into(),
            to: "y".into(),
            words: vec!["n".into()],
            numbers: vec!["x".into()],
            position: Some(Position::Command),
            ..Default::default()
        });
        assert_eq!(e.position, Position::Command);
        assert!(!e.inputs.contains_key("n"));
        assert_eq!(e.inputs["x"].kind, ExpansionKind::Integer);
    }
}
