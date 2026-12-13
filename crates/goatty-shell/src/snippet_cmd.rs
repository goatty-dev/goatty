//! `goattyd snippet …`: list, show, add, remove, export and import the
//! snippets and expansions on this host. Same data as the settings
//! window's Snippets page: the user's own are `snippets` and `expansions`
//! in `host.json`; the plugins' are listed, not changed. Every change is
//! applied like the window's Apply: a validated new generation, then the
//! save.

use std::io::Read;

use anyhow::{Context, Result, bail};
use goatty_plugin::snippets::{self, Owner, Pack, Snippet, SnippetInput};

use crate::service::{EditScope, HostService};

fn list_of(svc: &HostService) -> Result<goatty_plugin::api::SnippetList> {
    let dirs = svc.launcher.dirs().context("$HOME is not set")?;
    Ok(crate::snippets::list(dirs, &svc.settings().value))
}

/// `goattyd snippet list`: yours (including switched-off ones), then each plugin's.
pub fn list(svc: &HostService) -> Result<()> {
    let settings = svc.settings().value;
    let l = list_of(svc)?;
    let mine = crate::snippets::user_snippets_all(&settings);
    let mut printed_any = false;
    if !mine.is_empty() {
        goatty_config::say!("Yours");
        printed_any = true;
        for (id, res, enabled) in &mine {
            let mark = if *enabled { '+' } else { '-' };
            match res {
                Ok(s) => {
                    let off = if *enabled { "" } else { "   (off)" };
                    println!("  {mark} {:<24} {}{off}", s.id, s.title);
                    println!("    {:<24} {}", "", s.line);
                }
                Err(e) => {
                    goatty_config::say!("  ! {id:<24} (invalid: {e})");
                }
            }
        }
    }
    let mut owner = None;
    for s in l.snippets.iter().filter(|s| !s.origin.mine()) {
        if owner != Some(&s.origin.owner) {
            goatty_config::say!("{}{} (plugin {})", if printed_any || owner.is_some() { "\n" } else { "" }, s.origin.name, s.origin.owner);
            owner = Some(&s.origin.owner);
            printed_any = true;
        }
        let missing = if s.missing.is_empty() { String::new() } else { format!("   (needs {})", s.missing.join(", ")) };
        println!("  + {:<24} {}{missing}", s.snippet.id, s.snippet.title);
        println!("    {:<24} {}", "", s.snippet.line);
    }
    if !printed_any {
        goatty_config::say!("No snippets yet. Add one: goattyd snippet add \"Find big files\" 'du -ah {{dir}} | sort -rh | head'");
    }
    if !l.expansions.is_empty() {
        goatty_config::say!(
            "\n{} expansions{}: goattyd expansion list",
            l.expansions.len(),
            if l.expansions_on { "" } else { " (off: shell.expansions)" }
        );
    }
    for i in &l.issues {
        println!("\u{26a0} {i}");
    }
    Ok(())
}

/// `goattyd snippet show ID [--plugin P]`: everything about one snippet.
pub fn show(svc: &HostService, id: &str, plugin: Option<&str>) -> Result<()> {
    let settings = svc.settings().value;
    if plugin.is_none()
        && let Some((_, Ok(sn), enabled)) = crate::snippets::user_snippets_all(&settings).into_iter().find(|(k, _, _)| k == id)
    {
        let off = if enabled { "" } else { " · off" };
        println!("{}  [{}{off}]", sn.title, sn.safety().label());
        if !sn.description.is_empty() {
            println!("{}", sn.description);
        }
        println!("\n  {}\n", sn.line);
        for i in &sn.inputs {
            let mut what = vec![i.kind.label().to_string()];
            if i.optional {
                what.push("optional".into());
            }
            if let Some(d) = &i.default {
                what.push(format!("default {d}"));
            }
            if let Some(src) = &i.source {
                what.push(format!("suggestions: {}", src.describe()));
            }
            println!("  {{{}}}  {} ({})", i.id, i.label, what.join(", "));
        }
        goatty_config::say!("\nFrom: Yours{}", if sn.tags.is_empty() { String::new() } else { format!(" · tags: {}", sn.tags.join(", ")) });
        return Ok(());
    }
    let l = list_of(svc)?;
    let s = l
        .snippets
        .iter()
        .find(|s| s.snippet.id == id && plugin.is_none_or(|p| s.origin.owner == p))
        .with_context(|| format!("no snippet {id:?} here (goattyd snippet list)"))?;
    let sn = &s.snippet;
    println!("{}  [{}]", sn.title, sn.safety().label());
    if !sn.description.is_empty() {
        println!("{}", sn.description);
    }
    println!("\n  {}\n", sn.line);
    for i in &sn.inputs {
        let mut what = vec![i.kind.label().to_string()];
        if i.optional {
            what.push("optional".into());
        }
        if let Some(d) = &i.default {
            what.push(format!("default {d}"));
        }
        if let Some(src) = &i.source {
            what.push(format!("suggestions: {}", src.describe()));
        }
        println!("  {{{}}}  {} ({})", i.id, i.label, what.join(", "));
    }
    goatty_config::say!(
        "\nFrom: {}{}",
        s.origin.name,
        if sn.tags.is_empty() { String::new() } else { format!(" · tags: {}", sn.tags.join(", ")) }
    );
    Ok(())
}

/// `goattyd snippet add TITLE LINE [--description D] [--tag T]… [--disabled] [--shared|--host]`:
/// every `{name}` in LINE becomes a text input.
#[allow(clippy::too_many_arguments)]
pub fn add(
    svc: &HostService,
    title: &str,
    line: &str,
    description: Option<&str>,
    tags: &[String],
    disabled: bool,
    scope: EditScope,
) -> Result<()> {
    let settings = svc.settings().value;
    let id = snippets::id_from(title, &|c| settings.snippets.contains_key(c));
    let mut names: Vec<String> = Vec::new();
    for p in snippets::parse_line(line, |_| true).map_err(anyhow::Error::msg)? {
        if let snippets::Piece::Var { name, .. } = p
            && !names.contains(&name)
        {
            names.push(name);
        }
    }
    let s = Snippet {
        id: id.clone(),
        title: title.trim().to_owned(),
        description: description.unwrap_or_default().trim().to_owned(),
        tags: tags.to_vec(),
        keywords: Vec::new(),
        safety: None,
        line: line.trim().to_owned(),
        inputs: names
            .iter()
            .map(|n| {
                let label = n.replace('_', " ");
                let mut c = label.chars();
                let label = c.next().map(|f| f.to_uppercase().collect::<String>() + c.as_str()).unwrap_or_default();
                SnippetInput::text(n, &label)
            })
            .collect(),
        os: Vec::new(),
        shells: Vec::new(),
    };
    if let Some(p) = snippets::check_snippet(&s, &format!("snippets.{id}"), Owner::User).first() {
        bail!("{p}");
    }
    let value = s.to_user_with_enabled(!disabled);
    svc.edit_scoped(scope, |h| {
        h.snippets.insert(id.clone(), value.clone());
    })?
    .print();
    goatty_config::say!(
        "Added snippet {} ({} blanks). Edit inputs in Settings → Snippets or via `goattyd snippet import -`.",
        s.id,
        s.inputs.len()
    );
    Ok(())
}

/// `goattyd snippet enable|disable ID… [--shared|--host]`: switch your snippets
/// on or off without removing them.
pub fn set_enabled(svc: &HostService, ids: &[String], enabled: bool, scope: EditScope) -> Result<()> {
    let settings = svc.settings().value;
    for id in ids {
        if !settings.snippets.contains_key(id) {
            bail!("you have no snippet {id:?} (goattyd snippet list)");
        }
    }
    let ids = ids.to_vec();
    svc.edit_scoped(scope, |h| {
        for id in &ids {
            if let Some(o) = h.snippets.get_mut(id).and_then(|v| v.as_object_mut()) {
                if enabled {
                    o.remove("enabled");
                } else {
                    o.insert("enabled".into(), false.into());
                }
            }
        }
    })?
    .print();
    Ok(())
}

/// `goattyd snippet remove ID… [--shared|--host]` (yours; expansions by id too).
pub fn remove(svc: &HostService, ids: &[String], scope: EditScope) -> Result<()> {
    let settings = svc.settings().value;
    for id in ids {
        if !settings.snippets.contains_key(id) && !settings.expansions.contains_key(id) {
            bail!("you have no snippet or expansion {id:?} (goattyd snippet list)");
        }
    }
    let ids = ids.to_vec();
    svc.edit_scoped(scope, |h| {
        for id in &ids {
            h.snippets.remove(id);
            h.expansions.remove(id);
        }
    })?
    .print();
    Ok(())
}

/// `goattyd snippet export [FILE]`: yours as TOML (stdout without a file).
pub fn export(svc: &HostService, file: Option<&std::path::Path>) -> Result<()> {
    let settings = svc.settings().value;
    let mine: Vec<Snippet> = crate::snippets::user_snippets_all(&settings).into_iter().filter_map(|(_, r, _)| r.ok()).collect();
    let exp: Vec<_> = crate::expansions::user_expansions(&settings).into_iter().filter_map(|(id, e, on)| Some((id, e.ok()?, on))).collect();
    let pack = Pack {
        snippets: mine
            .into_iter()
            .map(|mut s| {
                // The id is the file's: it comes back on import.
                if s.id.is_empty() {
                    s.id = "snippet".into();
                }
                s
            })
            .collect(),
        expansions: exp.into_iter().map(|(_, e, _)| e).collect(),
    };
    let text = format!("# goatty snippets and expansions (goattyd snippet import FILE)\n{}", pack.to_toml());
    match file {
        Some(f) => {
            std::fs::write(f, text).with_context(|| format!("write {}", f.display()))?;
            goatty_config::say!("Wrote {} snippets and {} expansions to {}", pack.snippets.len(), pack.expansions.len(), f.display());
        }
        None => print!("{text}"),
    }
    Ok(())
}

/// `goattyd snippet import FILE [--force] [--shared|--host]`: add snippets and
/// expansions from a TOML file (`-` for stdin). `--force` replaces matching ids.
pub fn import(svc: &HostService, file: &std::path::Path, force: bool, scope: EditScope) -> Result<()> {
    let (label, text) = if file == std::path::Path::new("-") {
        let mut buf = String::new();
        std::io::stdin().read_to_string(&mut buf).context("read stdin")?;
        ("<stdin>".to_string(), buf)
    } else {
        (file.display().to_string(), std::fs::read_to_string(file).with_context(|| format!("read {}", file.display()))?)
    };
    import_toml(svc, &label, &text, force, scope)
}

/// Parse TOML `text` and import its snippets and expansions into `svc`.
pub fn import_toml(svc: &HostService, label: &str, text: &str, force: bool, scope: EditScope) -> Result<()> {
    let pack = Pack::from_toml(text).map_err(|e| anyhow::anyhow!("{label}: {e}"))?;
    let settings = svc.settings().value;
    let mut snippets_in = Vec::new();
    let mut skipped = Vec::new();
    for mut s in pack.snippets {
        if s.id.is_empty() {
            s.id = snippets::id_from(&s.title, &|c| settings.snippets.contains_key(c));
        }
        if settings.snippets.contains_key(&s.id) && !force {
            skipped.push(s.id.clone());
            continue;
        }
        if let Some(p) = snippets::check_snippet(&s, &format!("snippet {}", s.id), Owner::User).first() {
            bail!("{p}");
        }
        snippets_in.push((s.id.clone(), s.to_user()));
    }
    let mut expansions_in = Vec::new();
    for e in pack.expansions {
        snippets::compile(&e).map_err(|why| anyhow::anyhow!("expansion {:?}: {why}", e.say))?;
        let id = snippets::id_from(e.say.trim_start_matches(['|', ' ']), &|c| settings.expansions.contains_key(c));
        if settings.expansions.values().any(|v| v.get("say").and_then(|s| s.as_str()) == Some(e.say.as_str())) && !force {
            skipped.push(e.say.clone());
            continue;
        }
        expansions_in.push((id, serde_json::to_value(&e)?));
    }
    let (n, m) = (snippets_in.len(), expansions_in.len());
    svc.edit_scoped(scope, |h| {
        h.snippets.extend(snippets_in.clone());
        h.expansions.extend(expansions_in.clone());
    })?
    .print();
    goatty_config::say!("Imported {n} snippets and {m} expansions.");
    if !skipped.is_empty() {
        goatty_config::say!("Skipped (you have them already; --force replaces): {}", skipped.join(", "));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dirs::Dirs;
    use crate::launch::Launcher;

    #[test]
    fn import_toml_and_toggle_enabled_filters_picker_list() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(&tmp.path().join("host"));
        let svc = HostService::new(Launcher::new(Some(dirs), None), Some(tmp.path().join("host.json")));
        let toml = r#"
[[snippet]]
id = "cut-video"
title = "Cut video"
line = "ffmpeg -i {input} -ss {start} -to {end} -c copy {output}"

[[snippet.input]]
id = "input"
label = "Input"
type = "path"

[[snippet.input]]
id = "start"
label = "Start"

[[snippet.input]]
id = "end"
label = "End"

[[snippet.input]]
id = "output"
label = "Output"
"#;
        import_toml(&svc, "<stdin>", toml, false, EditScope::Host).unwrap();
        let s = svc.settings().value;
        assert_eq!(crate::snippets::user_snippets(&s).0.len(), 1);

        // Disable hides it from `user_snippets` (picker) while keeping it in `user_snippets_all`.
        set_enabled(&svc, &["cut-video".into()], false, EditScope::Host).unwrap();
        let s = svc.settings().value;
        assert_eq!(crate::snippets::user_snippets(&s).0.len(), 0);
        let all = crate::snippets::user_snippets_all(&s);
        assert_eq!(all.len(), 1);
        assert!(!all[0].2);

        // Re-enable restores it.
        set_enabled(&svc, &["cut-video".into()], true, EditScope::Host).unwrap();
        let s = svc.settings().value;
        assert_eq!(crate::snippets::user_snippets(&s).0.len(), 1);
    }
}
