//! `goattyd plugin …`: search, inspect, install, configure and remove
//! plugins on this host from the command line. Same operations as the
//! settings window's Plugins page (through [`HostService`]).

use std::io::{BufRead, IsTerminal, Write};
use std::path::Path;

use anyhow::{Context, Result, bail};
use goatty_config::cli_style as cs;
use goatty_plugin::api::{Changed, Installed, PackageState, Plan};
use goatty_plugin::manifest::SettingKind;
use goatty_plugin::{Permission, schema};

use super::Candidate;
use super::registry::{self, Source};
use crate::service::HostService;

fn size(bytes: u64) -> String {
    if bytes < 1_000_000 { format!("{} kB", bytes.div_ceil(1000)) } else { format!("{:.1} MB", bytes as f64 / 1e6) }
}

fn badges(perms: &[Permission]) -> String {
    let mut b = Vec::new();
    if perms.contains(&Permission::Binaries) {
        b.push("installs programs");
    }
    if perms.contains(&Permission::ShellCode) {
        b.push("runs shell code");
    }
    if perms.contains(&Permission::Network) {
        b.push("uses the network");
    }
    if b.is_empty() { String::new() } else { format!("  [{}]", b.join(", ")) }
}

/// A permission's mark: `⚠` (yellow) when it runs code, else a dim `•`.
fn mark(runs_code: bool) -> String {
    if runs_code { cs::warn("⚠").to_string() } else { cs::dim("•").to_string() }
}

/// Ask; anything but y/yes is no. Without a terminal, `--yes` is required:
/// the error says how the user can approve `id` in goatty instead.
fn approve(prompt: &str, id: &str) -> Result<bool> {
    if !std::io::stdin().is_terminal() {
        bail!(
            "not asking without a terminal: the user approves plugins. Show them the review in goatty \
             (`goatty open goatty://plugins/{id}`), or ask them to run this in a terminal (`--yes` approves it unseen)"
        );
    }
    ask(prompt)
}

fn ask(prompt: &str) -> Result<bool> {
    let stdin = std::io::stdin();
    print!("{prompt} [y/N] ");
    std::io::stdout().flush()?;
    let mut line = String::new();
    stdin.lock().read_line(&mut line)?;
    Ok(matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

/// Escape control characters in daemon-provided strings before writing to stdout.
fn safe(s: &str) -> String {
    if !s.chars().any(char::is_control) {
        return s.to_string();
    }
    let mut out = String::with_capacity(s.len());
    for c in s.chars() {
        if c.is_control() {
            for e in c.escape_default() {
                out.push(e);
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn reload_hint(remote_host: Option<&str>) -> String {
    match remote_host {
        Some(host) => format!("Running shells ({}): run `goattyd shell reload` there (or `goatty-reload` in one shell).", safe(host)),
        None => "Running shells: `goattyd shell reload` (or `goatty-reload` in one shell).".to_string(),
    }
}

pub fn print_changed(c: &Changed) {
    print_changed_for(c, None);
}

pub fn print_changed_for(c: &Changed, remote_host: Option<&str>) {
    for l in &c.lines {
        println!("{}", safe(l));
    }
    if c.reload {
        println!("{}", reload_hint(remote_host));
    }
}

/// `goattyd plugin search [QUERY]`.
pub fn search(svc: &HostService, query: Option<&str>, refresh: bool) -> Result<()> {
    let cat = svc.plugins(|p| Ok(p.catalog(refresh, &svc.settings().value)))?;
    for r in cat.registries.iter().filter(|r| r.error.is_some()) {
        cs::println!("{} registry {}: {}", cs::warn_mark(), r.name, r.error.as_deref().unwrap_or_default());
    }
    let q = query.map(str::to_lowercase);
    let hits: Vec<_> = cat
        .available
        .iter()
        .filter(|a| {
            q.as_deref().is_none_or(|q| {
                a.id.contains(q)
                    || a.name.to_lowercase().contains(q)
                    || a.summary.to_lowercase().contains(q)
                    || a.keywords.iter().any(|k| k.contains(q))
            })
        })
        .collect();
    if hits.is_empty() {
        goatty_config::say!("No plugins found{}.", query.map(|q| format!(" for {q:?}")).unwrap_or_default());
        return Ok(());
    }
    let width = hits.iter().map(|a| a.id.len()).max().unwrap_or(0);
    for a in hits {
        let state = match (&a.installed, &a.incompatible) {
            (Some(v), _) if *v == a.version => "  (installed)".to_string(),
            (Some(v), _) => format!("  (installed {v}; update available)"),
            (None, Some(why)) => format!("  (not for this host: {why})"),
            _ => String::new(),
        };
        cs::println!(
            "{}  {:<8} {}{}{}",
            cs::name(format!("{:<width$}", a.id)),
            a.version,
            a.summary,
            cs::warn(badges(&a.permissions)),
            cs::dim(state)
        );
    }
    goatty_config::say!("\nDetails: goattyd plugin info ID · install: goattyd plugin install ID");
    Ok(())
}

/// `goattyd plugin info ID`.
pub fn info(svc: &HostService, id: &str) -> Result<()> {
    let c = svc.plugins(|p| match p.find(id, None) {
        Ok(c) => Ok(c),
        Err(e) => match p.find_installed(id)? {
            Some(c) => Ok(c),
            None => Err(e),
        },
    })?;
    // What this host would use of it.
    let m = &c.manifest.for_platform(&goatty_plugin::manifest::Platform::host());
    cs::println!("{} {}  {}", cs::heading(&m.name), m.version, cs::dim(format!("({})", m.id)));
    println!("  {}", m.summary);
    if !m.description.trim().is_empty() {
        for line in m.description.trim().lines() {
            println!("  {line}");
        }
    }
    goatty_config::say!("  {} {}", cs::label("publisher", 10), m.publisher);
    if let Some(h) = &m.homepage {
        goatty_config::say!("  {} {h}", cs::label("homepage", 10));
    }
    let how = match (c.builtin, c.verified) {
        (Some(_), _) => " (comes with goatty)",
        (None, true) => " (signed registry)",
        (None, false) => " (local, unverified)",
    };
    goatty_config::say!("  {} {}{how}", cs::label("source", 10), c.source);
    let stored = svc.settings().value.plugins.get(id).map(|p| p.settings.clone()).unwrap_or_default();
    let (values, _) = schema::resolve(m, &stored);
    if !m.settings.is_empty() {
        cs::println!("\n{} {}", cs::heading("Settings"), cs::rich(&format!("(`goattyd plugin set {id} KEY VALUE`):")));
        for s in &m.settings {
            let v = match s.kind {
                // Never the value, and the file only matters to the plugin.
                SettingKind::Secret => {
                    let set = svc.launcher.dirs().is_some_and(|d| super::secrets::is_set(d, id, &s.id));
                    (if set { "set" } else { "not set" }).to_owned()
                }
                _ => values.get(&s.id).map(schema::plain_string).unwrap_or_default(),
            };
            let kind = match s.kind {
                SettingKind::Choice => s.choices.iter().map(|c| c.value.as_str()).collect::<Vec<_>>().join("|"),
                k => k.label().to_owned(),
            };
            cs::println!("  {} {v:<12} {} {}", cs::name(format!("{:<18}", s.id)), s.label, cs::dim(format!("({kind})")));
            if !s.help.is_empty() {
                cs::println!("  {:<18} {:<12} {}", "", "", cs::dim(&s.help));
            }
        }
    }
    cs::println!("\n{}", cs::heading("Permissions:"));
    for g in goatty_plugin::permissions::describe(m) {
        cs::println!("  {} {}{}", mark(g.permission.runs_code()), cs::bold(&g.title), details(&g.details));
        if !g.reason.is_empty() {
            goatty_config::say!("      why: {}", g.reason);
        }
    }
    Ok(())
}

fn details(d: &[String]) -> String {
    if d.is_empty() { String::new() } else { format!(": {}", d.join(", ")) }
}

/// Without a terminal (a coding agent runs the command), a personal
/// plugin's install waits for the user's approval in goatty's review, where
/// `goatty://plugins/<id>` opens it. Not an error: the folder is written and
/// nothing else needs doing until the user approves.
fn awaiting_review(id: &str, what: &str) {
    goatty_config::say!("{what}: plugins run code, so the user approves them. Nothing changed in the shell yet.");
    goatty_config::say!("  Show them the review in goatty: `goatty open goatty://plugins/{id}` (they approve it there),");
    goatty_config::say!("  or they run `goattyd plugin reload {id}` in a terminal.");
    goatty_config::say!("  `goattyd plugin list` shows it once it's installed.");
}

/// Whether to go on with a personal plugin's install: yes with `--yes` or
/// when the user says so; without a terminal it waits ([`awaiting_review`]).
fn approve_personal(prompt: &str, id: &str, yes: bool, waiting: &str) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        awaiting_review(id, waiting);
        return Ok(false);
    }
    ask(prompt)
}

/// Print an install plan the way the user approves it: the plugins it
/// needs first, then the plugin.
pub fn print_plan(plan: &Plan) {
    if !plan.dependencies.is_empty() {
        let names: Vec<String> = plan.dependencies.iter().map(|d| safe(&d.name)).collect();
        goatty_config::say!(
            "{} needs plugins that aren't installed here: {}. They're installed first, as planned below.\n",
            safe(&plan.name),
            names.join(", ")
        );
    }
    for p in plan.all() {
        print_one(p);
    }
}

/// The approval question for `plan`: "Install Base and Addon?".
pub fn question(plan: &Plan) -> String {
    let verb = match &plan.replaces {
        Some(old) if *old != plan.version => "Update",
        Some(_) => "Reinstall",
        None => "Install",
    };
    let mut names: Vec<&str> = plan.all().map(|p| p.name.as_str()).collect();
    let last = names.pop().unwrap_or_default();
    if names.is_empty() { format!("{verb} {last}?") } else { format!("{verb} {} and {last}?", names.join(", ")) }
}

fn print_one(plan: &Plan) {
    let name = safe(&plan.name);
    let version = safe(&plan.version);
    let verb = match &plan.replaces {
        Some(old) if *old != plan.version => format!("Update {name} {} → {version}", safe(old)),
        Some(_) => format!("Reinstall {name} {version}"),
        None => format!("Install {name} {version}"),
    };
    let from = if plan.builtin {
        "goatty (built in)".to_string()
    } else if plan.verified {
        format!("registry {:?} (signature checked)", safe(&plan.source))
    } else {
        safe(&plan.source)
    };
    cs::println!("{} from {}", cs::heading(&verb), cs::rich(&from));
    println!("  {}", safe(&plan.summary));
    let mut who = vec![format!("by {}", safe(&plan.publisher))];
    who.extend(plan.homepage.as_deref().map(safe));
    who.extend(plan.license.as_deref().map(safe));
    println!("  {}", who.join(" · "));

    if !plan.downloads.is_empty() {
        cs::println!(
            "\n{} {}",
            cs::heading("Downloads into goatty's own directory"),
            cs::dim("(no sudo; checked against the sha256 before anything is unpacked):")
        );
        for d in &plan.downloads {
            let pkg = safe(&d.package);
            let ver = safe(&d.version);
            match &d.system {
                Some(p) => goatty_config::say!("  {pkg} {ver}: already installed at {}; goatty uses that copy", safe(p)),
                None if d.current => goatty_config::say!("  {pkg} {ver}: goatty's copy is already installed"),
                None => {
                    cs::println!("  {} {ver}  {}  {}", cs::name(&pkg), size(d.size), cs::dim(safe(&d.url)));
                    cs::println!("      {}", cs::dim(format!("sha256 {}", safe(&d.sha256))));
                }
            }
        }
        let bins: Vec<String> = plan.downloads.iter().flat_map(|d| d.bins.iter().map(|b| safe(b))).collect();
        if !bins.is_empty() {
            goatty_config::say!("  On PATH in goatty shells: {}", bins.join(", "));
        }
        let scripts: Vec<String> = plan.downloads.iter().filter_map(|d| d.script.as_deref().map(safe)).collect();
        if !scripts.is_empty() {
            goatty_config::say!("  Sourced by goatty shells: {}", scripts.join(", "));
        }
    }
    cs::println!("\n{}", cs::heading("Permissions:"));
    for g in &plan.permissions {
        cs::println!("  {} {}{}", mark(g.permission.runs_code()), cs::bold(safe(&g.title)), safe(&details(&g.details)));
        if !g.reason.is_empty() {
            goatty_config::say!("      why: {}", safe(&g.reason));
        }
        cs::println!("      {}", cs::dim(safe(&g.meaning)));
    }
    if !plan.aliases.is_empty() {
        cs::println!("\n{}", cs::heading("Aliases:"));
        for a in &plan.aliases {
            println!("  {}", safe(a));
        }
    }
    if !plan.env.is_empty() {
        cs::println!("\n{}", cs::heading("Environment:"));
        for e in &plan.env {
            println!("  {}", safe(e));
        }
    }
    if !plan.secrets.is_empty() {
        cs::println!("\n{}", cs::heading("Asks for secrets (kept only on this computer, in a file only you can read):"));
        for e in &plan.secrets {
            println!("  {}", safe(e));
        }
    }
    if let Some((file, code)) = &plan.shell_code {
        goatty_config::say!("\nShell code ({}), run at the start of every goatty shell:", safe(file));
        for line in code.lines() {
            cs::println!("  {} {}", cs::dim("│"), safe(line));
        }
    }
    for sc in &plan.scripts {
        goatty_config::say!("\nScript `{}` ({}), on PATH in goatty shells:", safe(&sc.name), safe(&sc.file));
        for line in sc.code.lines() {
            cs::println!("  {} {}", cs::dim("│"), safe(line));
        }
    }
    for r in &plan.requires {
        goatty_config::say!("\nNeeds {}", safe(r));
    }
    for w in &plan.warnings {
        cs::println!("\n{} {}", cs::warn_mark(), safe(w));
    }
    println!();
}

/// `goattyd plugin install ID[@VERSION]… | --path DIR`.
pub fn install(svc: &HostService, targets: &[String], path: Option<&Path>, yes: bool, this_host_only: bool) -> Result<()> {
    let mut candidates = Vec::new();
    // A folder in goatty's plugins folder is a personal plugin: without a
    // terminal it waits for the user's review in goatty.
    let mut personal = None;
    if let Some(dir) = path {
        let c = Candidate::local(dir)?;
        let home = svc.plugins(|p| Ok(p.dirs.personal_plugins_dir().join(&c.manifest.id)))?;
        if home.canonicalize().is_ok_and(|h| h == c.dir) {
            personal = Some(c.manifest.id.clone());
        }
        candidates.push(c);
    }
    for t in targets {
        let (id, version) = match t.split_once('@') {
            Some((id, v)) => (id, Some(v)),
            None => (t.as_str(), None),
        };
        candidates.push(svc.plugins(|p| p.find(id, version))?);
    }
    if candidates.is_empty() {
        bail!("name the plugins to install (goattyd plugin search lists them), or pass --path DIR");
    }
    let settings = svc.settings().value;
    for c in candidates {
        let plan = svc.plugins(|p| p.plan(&c, &settings))?;
        print_plan(&plan);
        let ok = if personal.as_deref() == Some(c.manifest.id.as_str()) {
            approve_personal(&question(&plan), &c.manifest.id, yes, "Not installed yet")?
        } else if c.is_local() && !yes && !std::io::stdin().is_terminal() {
            let home = svc.plugins(|p| Ok(p.dirs.personal_plugins_dir()))?;
            bail!(
                "not asking without a terminal: the user approves plugins. goatty can show them the review of a plugin in {}: \
                 move this folder to {} and run `goatty open goatty://plugins/{id}`, or ask them to run this in a terminal",
                home.display(),
                home.join(&c.manifest.id).display(),
                id = c.manifest.id
            );
        } else {
            yes || approve(&question(&plan), &c.manifest.id)?
        };
        if !ok {
            if std::io::stdin().is_terminal() {
                goatty_config::say!("Not installed.");
            }
            continue;
        }
        print_changed(&svc.install_plugin(&c, &plan.digest)?);
        if personal.as_deref() == Some(c.manifest.id.as_str()) {
            share_installed(svc, &c.manifest.id, this_host_only);
        }
    }
    Ok(())
}

/// `goattyd plugin validate [DIR|ID]`: check a plugin against this goattyd
/// (the same checks and the same plan an install shows) without installing
/// anything, so an author (or an agent) sees every problem first.
pub fn validate(svc: &HostService, target: &str) -> Result<()> {
    let dir = Path::new(target);
    let c = if dir.join(goatty_plugin::manifest::FILE).is_file() {
        Candidate::local(dir)?
    } else if let Some(c) = svc.plugins(|p| p.personal_folder(target))? {
        c
    } else if dir.is_dir() {
        bail!("{} has no {}", dir.display(), goatty_plugin::manifest::FILE);
    } else {
        bail!("{target:?} is neither a plugin folder nor a personal plugin in goatty's plugins folder");
    };
    let plan = svc.plugins(|p| p.plan(&c, &svc.settings().value))?;
    print_plan(&plan);
    goatty_config::say!(
        "✓ {} {} checks out with this goattyd ({}). Nothing was installed; read the warnings above, if any.",
        safe(&plan.name),
        safe(&plan.version),
        goatty_plugin::GOATTY_VERSION
    );
    Ok(())
}

/// `goattyd plugin create ID [--script FILE]…`: write a personal plugin
/// into goatty's personal plugins folder and install it (#564).
pub fn create(
    svc: &HostService,
    id: &str,
    scripts: &[std::path::PathBuf],
    summary: Option<&str>,
    yes: bool,
    this_host_only: bool,
) -> Result<()> {
    use goatty_plugin::personal::{self, NewScript};
    let dirs = svc.plugins(|p| Ok(p.dirs.clone()))?;
    let dir = dirs.personal_plugins_dir().join(id);
    if dir.exists() {
        bail!("{} exists already: edit it there, then `goattyd plugin reload {id}`", dir.display());
    }
    let mut new = Vec::new();
    for path in scripts {
        let text = std::fs::read_to_string(path).with_context(|| format!("read {} (a script is a text file)", path.display()))?;
        let file = path.file_name().and_then(|f| f.to_str()).with_context(|| format!("{} has no file name", path.display()))?;
        let name = Path::new(file).file_stem().and_then(|f| f.to_str()).unwrap_or(file);
        new.push(NewScript { name: name.to_owned(), file: file.to_owned(), text });
    }
    if new.is_empty() {
        // A starting point for this host's shell, to be replaced.
        new.push(if cfg!(windows) {
            NewScript { name: id.into(), file: format!("{id}.ps1"), text: format!("Write-Output \"hello from {id}: $args\"\r\n") }
        } else {
            NewScript { name: id.into(), file: id.into(), text: format!("#!/bin/sh\necho \"hello from {id}: $*\"\n") }
        });
    }
    check_shadowed(&dirs, scripts, &new)?;
    let files = personal::scaffold(id, summary.unwrap_or_default(), "me", &new)?;
    write_new_plugin(&dir, &files)?;
    goatty_config::say!("Wrote {} ({} file(s)).\n", dir.display(), files.len());
    let c = Candidate::local(&dir)?;
    let plan = svc.plugins(|p| p.plan(&c, &svc.settings().value)).with_context(|| {
        format!("{id} was written but can't be installed: fix it in {}, then `goattyd plugin reload {id}`", dir.display())
    })?;
    print_plan(&plan);
    if !approve_personal(&question(&plan), id, yes, &format!("Wrote {id}, not installed yet"))? {
        if std::io::stdin().is_terminal() {
            goatty_config::say!("Not installed. To install it later: goattyd plugin reload {id}");
        }
        return Ok(());
    }
    print_changed(&svc.install_plugin(&c, &plan.digest)?);
    share_installed(svc, id, this_host_only);
    goatty_config::say!("Edit it in {}, then `goattyd plugin reload {id}`.", dir.display());
    Ok(())
}

/// Refuse scripts that would never run by their name: another program by
/// that name comes first on PATH. When that program is the very file given
/// with `--script` (moving a script into a plugin), only warn: it has to go
/// once the plugin works.
fn check_shadowed(dirs: &crate::Dirs, given: &[std::path::PathBuf], new: &[goatty_plugin::personal::NewScript]) -> Result<()> {
    let path = std::env::var("PATH").ok();
    for (i, sc) in new.iter().enumerate() {
        let ext = Path::new(&sc.file).extension().and_then(|e| e.to_str()).unwrap_or_default().to_ascii_lowercase();
        if cfg!(windows) != matches!(ext.as_str(), "ps1" | "cmd" | "bat") {
            continue; // a script for another OS
        }
        let Some(found) = crate::packages::which(&sc.name, path.as_deref(), &dirs.bin_dir()).filter(|p| !p.starts_with(dirs.shell_dir()))
        else {
            continue;
        };
        let same = given.get(i).and_then(|g| g.canonicalize().ok()).is_some_and(|g| found.canonicalize().is_ok_and(|f| f == g));
        if same {
            cs::eprintln!(
                "{} `{}` is on PATH already as {}, before goatty's scripts: once the plugin works, remove or rename that copy, or it keeps running instead.\n",
                cs::warn_mark(),
                sc.name,
                found.display()
            );
        } else {
            bail!(
                "`{}` is already {}, which comes first on PATH, so the plugin's script would never run by that name. \
                 Rename the script file (its name without the extension is the command), or move that program out of the way first",
                sc.name,
                found.display()
            );
        }
    }
    Ok(())
}

/// Write a new plugin's files into `dir` (which doesn't exist yet), with
/// scripts executable on Unix.
fn write_new_plugin(dir: &Path, files: &std::collections::BTreeMap<String, String>) -> Result<()> {
    for (rel, text) in files {
        let to = dir.join(rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).with_context(|| format!("create {}", parent.display()))?;
        }
        std::fs::write(&to, text).with_context(|| format!("write {}", to.display()))?;
        #[cfg(unix)]
        if rel.starts_with("scripts/") {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&to, std::fs::Permissions::from_mode(0o755))?;
        }
    }
    Ok(())
}

/// `goattyd plugin reload ID`: install a personal plugin again from its
/// folder, after a review of what changed.
pub fn reload(svc: &HostService, id: &str, yes: bool, this_host_only: bool) -> Result<()> {
    use goatty_plugin::api::{Reply, Request};
    let plan = match svc.plugin_request(Request::Reload { id: id.into(), approved: None })? {
        Reply::Plan(p) => *p,
        other => bail!("unexpected reply {other:?}"),
    };
    let current = svc.plugins(|p| Ok(super::lock::Lock::load(p.dirs)?.plugins.get(id).map(|e| e.digest.clone())))?;
    if current.as_deref() == Some(plan.digest.as_str()) {
        goatty_config::say!("{} {} is up to date: nothing in its folder changed.", safe(&plan.name), safe(&plan.version));
        // Installed before sharing was the default (or the share failed): share it now.
        share_installed(svc, id, this_host_only);
        return Ok(());
    }
    if let Some(changes) = plan.changes() {
        let reasons = changes.review_reasons();
        if !reasons.is_empty() {
            cs::println!("{}", cs::heading("What changed:"));
            for r in &reasons {
                println!("  • {}", safe(r));
            }
            println!();
        }
    }
    print_plan(&plan);
    let installed = current.is_some();
    let (prompt, waiting) =
        if installed { (format!("Reload {}?", plan.name), "Not reloaded yet") } else { (question(&plan), "Not installed yet") };
    if !approve_personal(&prompt, id, yes, waiting)? {
        if std::io::stdin().is_terminal() {
            goatty_config::say!("{}", if installed { "Not reloaded." } else { "Not installed." });
        }
        return Ok(());
    }
    match svc.plugin_request(Request::Reload { id: id.into(), approved: Some(plan.digest) })? {
        Reply::Changed(c) => print_changed(&c),
        other => bail!("unexpected reply {other:?}"),
    }
    share_installed(svc, id, this_host_only);
    Ok(())
}

/// Whether a personal plugin just installed or reloaded here goes into the
/// shared config, as the Plugins page does with "Applies to" on all synced
/// hosts: [`Sharing::Share`] on a host that follows the shared config.
#[derive(Debug, Clone, PartialEq, Eq)]
enum Sharing {
    /// Put this version into the shared config.
    Share,
    /// The shared config has these files already.
    Current,
    /// Keep it here, and why (empty: nothing worth saying).
    Keep(String),
}

fn sharing(
    doc: &goatty_config::shared::SharedDoc,
    trust: &goatty_config::shared::Trust,
    me: &str,
    id: &str,
    value: Option<&serde_json::Value>,
    this_host_only: bool,
) -> Sharing {
    if this_host_only {
        return Sharing::Keep(String::new());
    }
    if doc.member(me, trust) != Some(true) {
        // No other hosts to share it with from here.
        return Sharing::Keep(String::new());
    }
    if doc.removed_personal(trust).iter().any(|r| r == id) {
        return Sharing::Keep(format!(
            "{id} stays on this host: you took it out of the shared config. `goattyd plugin share {id}` puts it back."
        ));
    }
    match value {
        Some(v) if doc.personal(trust).get(id).is_some_and(|(shared, _)| shared == v) => Sharing::Current,
        _ => Sharing::Share,
    }
}

/// Share a personal plugin installed (or reloaded) from its folder with the
/// user's other hosts, unless `this_host_only` (`--host`), this host
/// doesn't follow the shared config, or the user took it out of it
/// (`share --remove`). One the shared config can't carry (a download,
/// files that aren't text, too big) stays here, with a note why. Never
/// fails the install, which happened already.
pub(crate) fn share_installed(svc: &HostService, id: &str, this_host_only: bool) {
    use goatty_config::shared::Signer;
    let run = || -> Result<()> {
        let (doc, _, trust) = svc.shared_doc()?;
        let me = svc.device()?.device();
        // What would be shared; an error here only matters when it would be.
        let value = svc.plugins(|p| p.bundle(id)).and_then(|b| crate::shared::personal_value(&b));
        match sharing(&doc, &trust, &me, id, value.as_ref().ok(), this_host_only) {
            Sharing::Keep(why) => {
                if !why.is_empty() {
                    goatty_config::say!("{why}");
                }
                Ok(())
            }
            Sharing::Current => Ok(()),
            Sharing::Share => {
                let value = value.with_context(|| format!("{id} can't go into the shared config, so it stays on this host"))?;
                svc.publish(|doc, trust, _, device| crate::shared::personal_entries(doc, trust, id, Some(value), device))?;
                goatty_config::say!(
                    "Shared {id} with your other hosts: each one installs it after a review there (Settings → Sync). \
                     `goattyd plugin share {id} --remove` keeps it on this host only."
                );
                if !svc.shared_doc()?.2.contains(&me) {
                    goatty_config::say!("This host isn't trusted yet: it counts once a trusted goatty approves it (Settings → Sync).");
                }
                Ok(())
            }
        }
    };
    if let Err(e) = run() {
        cs::eprintln!("{} not shared with your other hosts: {e:#}", cs::warn_mark());
    }
}

/// `goattyd plugin share ID [--remove]`: put a personal plugin into the
/// shared config (or take it out), so every host that follows it gets it.
pub fn share(svc: &HostService, id: &str, remove: bool) -> Result<()> {
    use goatty_config::shared::Signer;
    let value = if remove {
        None
    } else {
        let bundle = svc.plugins(|p| p.bundle(id))?;
        Some(crate::shared::personal_value(&bundle)?)
    };
    let me = svc.device()?.device();
    let n = svc.publish(|doc, trust, _, device| crate::shared::personal_entries(doc, trust, id, value, device))?;
    if n == 0 {
        goatty_config::say!("The shared config has that already.");
        return Ok(());
    }
    goatty_config::say!(
        "{} the shared config. Hosts that follow it install it after a review there (Settings → Sync, or `goattyd sync status`).",
        if remove { format!("Removed {id} from") } else { format!("Put {id} into") }
    );
    if !svc.shared_doc()?.2.contains(&me) {
        goatty_config::say!("This host isn't trusted yet: it counts once a trusted goatty approves it (Settings → Sync).");
    }
    Ok(())
}

/// `goattyd plugin update [ID…]`: newer versions from the registries.
pub fn update(svc: &HostService, ids: &[String], yes: bool) -> Result<()> {
    let cat = svc.plugins(|p| Ok(p.catalog(true, &svc.settings().value)))?;
    let todo: Vec<_> = cat.installed.iter().filter(|i| i.update.is_some() && (ids.is_empty() || ids.contains(&i.id))).collect();
    if todo.is_empty() {
        goatty_config::say!("Everything is up to date.");
        return Ok(());
    }
    let settings = svc.settings().value;
    for i in todo {
        let c = svc.plugins(|p| p.find(&i.id, i.update.as_deref()))?;
        let plan = svc.plugins(|p| p.plan(&c, &settings))?;
        print_plan(&plan);
        if !yes && !approve(&question(&plan), &i.id)? {
            goatty_config::say!("Not updated.");
            continue;
        }
        print_changed(&svc.install_plugin(&c, &plan.digest)?);
    }
    Ok(())
}

/// `goattyd plugin uninstall ID…`. Offers to remove the plugins that
/// were installed only for these and that nothing needs now (`yes`:
/// without asking).
pub fn uninstall(svc: &HostService, ids: &[String], yes: bool) -> Result<()> {
    if ids.is_empty() {
        bail!("name the plugins to remove");
    }
    let mut unneeded = Vec::new();
    for id in ids {
        let c = svc.uninstall_plugin(id)?;
        print_changed(&c);
        unneeded = c.unneeded;
    }
    // Ones named on the command line are gone already.
    unneeded.retain(|u| !ids.contains(u));
    if unneeded.is_empty() {
        return Ok(());
    }
    let ask = !yes && std::io::stdin().is_terminal();
    if !yes && !ask {
        goatty_config::say!("Remove them with: goattyd plugin uninstall {}", unneeded.join(" "));
        return Ok(());
    }
    if ask && !self::ask(&format!("Also uninstall {}?", unneeded.join(", ")))? {
        return Ok(());
    }
    for id in &unneeded {
        print_changed(&svc.uninstall_plugin(id)?);
    }
    Ok(())
}

/// `goattyd plugin repair [ID…]`: download missing (or outdated) managed
/// tools for already-installed plugins without changing their versions.
pub fn repair(svc: &HostService, ids: &[String], yes: bool) -> Result<()> {
    let settings = svc.settings().value;
    let (installed, issues) = svc.plugins(|p| Ok(p.installed(&settings)))?;
    for issue in &issues {
        cs::println!("{} {issue}", cs::warn_mark());
    }
    let todo = select_repair_targets(&installed, ids)?;
    if ids.is_empty() {
        for i in installed
            .iter()
            .filter(|i| !i.builtin && i.enabled && i.incompatible.is_none() && i.packages.iter().any(|p| !p.available && p.needs_install()))
        {
            let missing: Vec<&str> = i.packages.iter().filter(|p| !p.available && p.needs_install()).map(|p| p.id.as_str()).collect();
            goatty_config::say!(
                "{} has no build for this host ({}); install it with your package manager.",
                safe(&i.manifest.name),
                missing.join(", ")
            );
        }
    }
    if todo.is_empty() {
        if ids.is_empty() {
            goatty_config::say!("All installed plugin tools are present.");
            if installed
                .iter()
                .any(|i| i.builtin && i.enabled && i.incompatible.is_none() && i.packages.iter().any(|p| p.available && p.needs_install()))
            {
                goatty_config::say!("Built-in shell tools can be installed with `goattyd shell install`.");
            }
        }
        return Ok(());
    }
    for i in todo {
        let Some(c) = svc.plugins(|p| p.find_installed(&i.id))? else {
            bail!("{} isn't installed", i.id);
        };
        let plan = svc.plugins(|p| p.plan(&c, &settings))?;
        if !plan.downloads.iter().any(|d| d.fetches()) {
            goatty_config::say!("{} already has its tools installed.", safe(&plan.name));
            continue;
        }
        print_plan(&plan);
        if !yes && !approve(&question(&plan), &i.id)? {
            goatty_config::say!("Not installed.");
            continue;
        }
        print_changed(&svc.install_plugin(&c, &plan.digest)?);
    }
    Ok(())
}

/// Which installed plugins `goattyd plugin repair [ids...]` should download
/// tools for. Explicit `ids` are validated against `installed` (and checked
/// for compatibility); without `ids`, every enabled non-builtin plugin with a
/// missing or outdated downloadable package is picked.
fn select_repair_targets<'a>(installed: &'a [Installed], ids: &[String]) -> Result<Vec<&'a Installed>> {
    if ids.is_empty() {
        return Ok(installed
            .iter()
            .filter(|i| !i.builtin && i.enabled && i.incompatible.is_none() && i.packages.iter().any(|p| p.available && p.needs_install()))
            .collect());
    }
    let mut selected = Vec::new();
    for id in ids {
        let Some(inst) = installed.iter().find(|i| i.id == *id) else {
            bail!("{id:?} isn't installed (try `goattyd plugin list`)");
        };
        if !selected.iter().any(|r: &&Installed| r.id == inst.id) {
            selected.push(inst);
        }
    }
    let mut todo = Vec::new();
    for inst in selected {
        if let Some(why) = &inst.incompatible {
            bail!("{} can't be repaired here: {why}", inst.manifest.name);
        }
        if !inst.packages.iter().any(|p| p.needs_install()) {
            goatty_config::say!("{} already has its tools installed.", safe(&inst.manifest.name));
            continue;
        }
        todo.push(inst);
    }
    Ok(todo)
}

/// Parenthetical status notes for one plugin in `goattyd plugin list`.
fn list_notes(i: &Installed) -> Vec<String> {
    let mut notes = Vec::new();
    if !i.enabled {
        notes.push(if i.builtin { "off" } else { "disabled" }.to_string());
    }
    if i.builtin {
        notes.push("built in".into());
    } else if !i.verified {
        notes.push("local, unverified".into());
    }
    if i.incompatible.is_none() {
        for p in i.packages.iter().filter(|p| p.needs_install()) {
            let cmd = if i.builtin { format!("goattyd shell install {}", i.id) } else { format!("goattyd plugin repair {}", i.id) };
            notes.push(match &p.state {
                PackageState::Managed { version } if p.available => format!("{} {version} → {}: {cmd}", p.id, p.version),
                PackageState::Managed { version } => format!("{} {version} → {} (no build for this host)", p.id, p.version),
                _ if p.available => format!("{} not installed: {cmd}", p.id),
                _ => format!("{} not installed (no build for this host)", p.id),
            });
        }
    }
    if let Some(why) = &i.incompatible {
        notes.push(format!("off: {why}"));
    }
    if let Some(u) = &i.update {
        notes.push(format!("{u} available"));
    }
    notes
}

/// `goattyd plugin list`.
pub fn list(svc: &HostService) -> Result<()> {
    let cat = svc.plugins(|p| Ok(p.catalog(false, &svc.settings().value)))?;
    if cat.installed.iter().all(|i| i.builtin) {
        goatty_config::say!("Only goatty's built-in plugins so far. Browse more with `goattyd plugin search`.");
    }
    let mut needs_repair = false;
    for i in &cat.installed {
        if !i.builtin && i.enabled && i.incompatible.is_none() && i.packages.iter().any(|p| p.available && p.needs_install()) {
            needs_repair = true;
        }
        let notes = list_notes(i);
        let notes = if notes.is_empty() { String::new() } else { format!("  ({})", notes.join("; ")) };
        cs::println!(
            "{} {:<8} {} {}{}",
            cs::name(format!("{:<20}", i.id)),
            i.version,
            cs::dim(format!("{:<10}", i.source)),
            i.manifest.summary,
            cs::dim(notes)
        );
    }
    if needs_repair {
        goatty_config::say!("\nInstall missing plugin tools with `goattyd plugin repair`.");
    }
    for issue in &cat.issues {
        cs::println!("{} {issue}", cs::warn_mark());
    }
    Ok(())
}

/// The installed plugin `id` as this host uses it ([`Manifest::for_platform`](goatty_plugin::manifest::Manifest::for_platform)).
fn installed_manifest(svc: &HostService, id: &str) -> Result<goatty_plugin::Manifest> {
    let dirs = svc.launcher.dirs().context("$HOME is not set")?;
    installed_manifest_in(dirs, id)
}

/// Installed plugin `id`'s manifest, as it applies on this host.
pub(crate) fn installed_manifest_in(dirs: &crate::dirs::Dirs, id: &str) -> Result<goatty_plugin::Manifest> {
    let here = goatty_plugin::manifest::Platform::host();
    if let Some(b) = crate::builtins::get(id) {
        return Ok(b.manifest().for_platform(&here));
    }
    let lock = super::lock::Lock::load(dirs)?;
    let e = lock.plugins.get(id).with_context(|| format!("{id} isn't installed"))?;
    Ok(super::lock::manifest_of(dirs, id, e)?.for_platform(&here))
}

fn print_outcome(o: &crate::service::ApplyOutcome) {
    match o.generation {
        Some(g) if !o.diff.is_empty() => goatty_config::say!("Applied (generation {g}). Running shells: `goattyd shell reload`."),
        _ => goatty_config::say!("Saved; the shell configuration didn't change."),
    }
    for i in &o.issues {
        cs::println!("{} {i}", cs::warn_mark());
    }
}

/// `goattyd plugin enable|disable ID`.
pub fn set_enabled(svc: &HostService, id: &str, enabled: bool) -> Result<()> {
    installed_manifest(svc, id)?;
    let id = id.to_owned();
    print_outcome(&svc.edit(|h| h.edit_plugin(&id, |p| p.enabled = enabled))?);
    Ok(())
}

/// `goattyd plugin set ID KEY VALUE` (checked against the plugin's schema),
/// or with `value: None` back to the default.
pub fn set(svc: &HostService, id: &str, key: &str, value: Option<&str>) -> Result<()> {
    let m = installed_manifest(svc, id)?;
    let Some(s) = m.setting(key) else {
        let keys: Vec<&str> = m.settings.iter().map(|s| s.id.as_str()).collect();
        bail!("{} has no setting {key:?}; it has: {}", m.name, keys.join(", "));
    };
    if s.kind == SettingKind::Secret {
        return set_secret(svc, id, key, value);
    }
    let v = value.map(|t| schema::parse_input(s, t).map_err(anyhow::Error::msg)).transpose()?;
    let (id, key) = (id.to_owned(), key.to_owned());
    print_outcome(&svc.edit(|h| {
        h.edit_plugin(&id, |entry| {
            match v {
                Some(v) => entry.settings.insert(key, v),
                None => entry.settings.remove(&key),
            };
        })
    })?);
    Ok(())
}

/// `goattyd plugin set ID KEY -` for a secret (#625): the value comes from
/// stdin, never the command line (which `ps` shows); `unset` clears it.
fn set_secret(svc: &HostService, id: &str, key: &str, value: Option<&str>) -> Result<()> {
    let secret = match value {
        None => None,
        Some("-") => {
            use std::io::{IsTerminal, Read};
            let stdin = std::io::stdin();
            if stdin.is_terminal() {
                eprintln!("Type the value and press Enter (it isn't shown):");
                let mut line = String::new();
                // No echo where the terminal allows it.
                let echo_off = cfg!(unix) && std::process::Command::new("stty").arg("-echo").status().is_ok_and(|s| s.success());
                let read = stdin.read_line(&mut line);
                if echo_off {
                    let _ = std::process::Command::new("stty").arg("echo").status();
                    eprintln!();
                }
                read.context("reading the secret")?;
                Some(line)
            } else {
                let mut text = String::new();
                stdin
                    .lock()
                    .take(goatty_plugin::schema::MAX_SECRET as u64 + 2)
                    .read_to_string(&mut text)
                    .context("reading the secret from stdin")?;
                Some(text)
            }
        }
        Some(_) => bail!(
            "{key} is a secret: pass - and give the value on stdin (`goattyd plugin set {id} {key} - < file`), so it doesn't show up in `ps` or your shell history"
        ),
    };
    // One trailing line break is from `echo` or a file, not part of it.
    let secret = secret.map(|s| s.strip_suffix('\n').map(|s| s.strip_suffix('\r').unwrap_or(s)).unwrap_or(&s).to_owned());
    match svc.set_secret(id, key, secret.as_deref())? {
        goatty_plugin::api::Reply::Secret { set: true } => goatty_config::say!("✓ Kept {key} for {id}, only on this computer."),
        _ => goatty_config::say!("✓ Cleared {key} for {id}."),
    }
    Ok(())
}

/// `goattyd plugin registry list`.
pub fn registries(svc: &HostService, refresh: bool) -> Result<()> {
    let (_, status, issues) = svc.plugins(|p| Ok(p.snapshots(refresh, false)))?;
    for r in status {
        let state = match (&r.error, r.sequence) {
            (Some(e), _) => cs::error(format!("error: {e}")).to_string(),
            (None, Some(seq)) => format!("{} plugins, index #{seq}", r.plugins),
            (None, None) => cs::dim("not fetched yet").to_string(),
        };
        cs::println!(
            "{} {}{}\n             {state}",
            cs::name(format!("{:<12}", r.name)),
            r.url,
            cs::dim(if r.builtin { " (built in)" } else { "" })
        );
    }
    for i in issues {
        cs::println!("{} {i}", cs::warn_mark());
    }
    Ok(())
}

/// `goattyd plugin registry add NAME URL --key HEX…`.
pub fn registry_add(svc: &HostService, name: &str, url: &str, keys: &[String]) -> Result<()> {
    let source = Source { name: name.into(), url: url.into(), keys: keys.to_vec(), builtin: false };
    let dirs = svc.launcher.dirs().context("$HOME is not set")?;
    svc.plugins(|p| registry::add_source(dirs, p.builtin, source.clone()))?;
    goatty_config::say!("Added registry {name}. Its plugins are signed by {}.", keys.join(", "));
    match svc.plugins(|p| registry::refresh(dirs, &source, p.fetch)) {
        Ok(s) => goatty_config::say!("Fetched: {} plugins.", s.index.plugins.len()),
        Err(e) => goatty_config::say!("⚠ couldn't fetch it yet: {e:#}"),
    }
    Ok(())
}

/// `goattyd plugin registry remove NAME`.
pub fn registry_remove(svc: &HostService, name: &str) -> Result<()> {
    let dirs = svc.launcher.dirs().context("$HOME is not set")?;
    if registry::remove_source(dirs, name)? {
        goatty_config::say!("Removed registry {name}. Plugins installed from it stay installed.");
    } else {
        bail!("no added registry called {name:?} (built-in registries can't be removed)");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_escapes_control_sequences() {
        assert_eq!(safe("Clean summary"), "Clean summary");
        assert_eq!(safe("evil \x1b[31mred\x07\n"), "evil \\u{1b}[31mred\\u{7}\\n");
    }

    #[test]
    fn reload_hint_names_remote_host_only_when_provided() {
        assert_eq!(reload_hint(None), "Running shells: `goattyd shell reload` (or `goatty-reload` in one shell).");
        assert_eq!(
            reload_hint(Some("goattyd on deploy@box")),
            "Running shells (goattyd on deploy@box): run `goattyd shell reload` there (or `goatty-reload` in one shell)."
        );
        assert!(reload_hint(Some("box\x1b[31m")).contains("box\\u{1b}[31m"));
    }

    fn stub_installed(id: &str, builtin: bool, enabled: bool, packages: Vec<goatty_plugin::api::PackageStatus>) -> Installed {
        let m = goatty_plugin::manifest::parse(
            &format!("schema = 1\nid = \"{id}\"\nname = \"{id}\"\nversion = \"1.0.0\"\nsummary = \"s\"\npublisher = \"t\"\n"),
            None,
        )
        .unwrap();
        Installed {
            secrets: Vec::new(),
            id: id.into(),
            version: "1.0.0".into(),
            source: if builtin { "goatty".into() } else { "official".into() },
            verified: true,
            manifest: m,
            enabled,
            incompatible: None,
            update: None,
            installed_unix: 0,
            builtin,
            packages,
            unavailable_commands: Vec::new(),
            command_open_in: Default::default(),
            suffix_aliases: Vec::new(),
            scripts: Vec::new(),
            path: None,
            folder_changed: false,
        }
    }

    #[test]
    fn list_notes_surface_missing_and_outdated_packages_for_non_builtin_plugins() {
        use goatty_plugin::api::PackageStatus;

        let eza = stub_installed(
            "eza",
            false,
            true,
            vec![PackageStatus { id: "eza".into(), version: "0.23.4".into(), state: PackageState::Missing, available: true }],
        );
        assert_eq!(list_notes(&eza), ["eza not installed: goattyd plugin repair eza"]);

        let no_build = stub_installed(
            "custom",
            false,
            true,
            vec![PackageStatus { id: "custom".into(), version: "1.0".into(), state: PackageState::Missing, available: false }],
        );
        assert_eq!(list_notes(&no_build), ["custom not installed (no build for this host)"]);

        let outdated = stub_installed(
            "bat",
            false,
            true,
            vec![PackageStatus {
                id: "bat".into(),
                version: "0.25.0".into(),
                state: PackageState::Managed { version: "0.24.0".into() },
                available: true,
            }],
        );
        assert_eq!(list_notes(&outdated), ["bat 0.24.0 → 0.25.0: goattyd plugin repair bat"]);

        let builtin_missing = stub_installed(
            "fzf",
            true,
            true,
            vec![PackageStatus { id: "fzf".into(), version: "0.60.0".into(), state: PackageState::Missing, available: true }],
        );
        assert_eq!(list_notes(&builtin_missing), ["built in", "fzf not installed: goattyd shell install fzf"]);

        let mut incompat = eza.clone();
        incompat.incompatible = Some("supports windows only".into());
        assert_eq!(list_notes(&incompat), ["off: supports windows only"]);
    }

    #[test]
    fn select_repair_targets_filters_defaults_and_validates_explicit_ids() {
        use goatty_plugin::api::PackageStatus;

        let missing = |id: &str, available: bool| {
            vec![PackageStatus { id: id.into(), version: "1.0".into(), state: PackageState::Missing, available }]
        };
        let present = |id: &str| {
            vec![PackageStatus {
                id: id.into(),
                version: "1.0".into(),
                state: PackageState::Managed { version: "1.0".into() },
                available: true,
            }]
        };
        let list = vec![
            stub_installed("fzf", true, true, missing("fzf", true)),
            stub_installed("eza", false, true, missing("eza", true)),
            stub_installed("disabled-p", false, false, missing("disabled-p", true)),
            stub_installed("nobuild", false, true, missing("nobuild", false)),
            stub_installed("healthy", false, true, present("healthy")),
        ];
        // Default: only enabled non-builtin plugins with available missing packages.
        let default_ids: Vec<&str> = select_repair_targets(&list, &[]).unwrap().into_iter().map(|i| i.id.as_str()).collect();
        assert_eq!(default_ids, ["eza"]);

        // Explicit ids can target builtins or disabled plugins, deduplicate, and skip healthy ones.
        let explicit: Vec<&str> = select_repair_targets(&list, &["fzf".into(), "fzf".into(), "healthy".into(), "disabled-p".into()])
            .unwrap()
            .into_iter()
            .map(|i| i.id.as_str())
            .collect();
        assert_eq!(explicit, ["fzf", "disabled-p"]);

        // Unknown id errors.
        assert!(select_repair_targets(&list, &["ghost".into()]).unwrap_err().to_string().contains("isn't installed"));
    }

    #[test]
    fn question_uses_reinstall_for_same_version() {
        let mut p = Plan {
            secrets: Vec::new(),
            id: "eza".into(),
            name: "eza".into(),
            version: "1.0.0".into(),
            summary: String::new(),
            description: String::new(),
            publisher: "t".into(),
            homepage: None,
            license: None,
            source: "official".into(),
            verified: true,
            builtin: false,
            replaces: None,
            downloads: Vec::new(),
            permissions: Vec::new(),
            aliases: Vec::new(),
            env: Vec::new(),
            files: Vec::new(),
            shell_code: None,
            scripts: Vec::new(),
            requires: Vec::new(),
            warnings: Vec::new(),
            dependencies: Vec::new(),
            digest: "d".into(),
            previous: None,
        };
        assert_eq!(question(&p), "Install eza?");
        p.replaces = Some("1.0.0".into());
        assert_eq!(question(&p), "Reinstall eza?");
        p.replaces = Some("0.9.0".into());
        assert_eq!(question(&p), "Update eza?");
    }

    #[cfg(unix)]
    #[test]
    fn repair_command_downloads_missing_binary_without_upgrading_version() {
        use std::sync::Arc;

        let w = crate::plugins::tests::world();
        let file = w.tmp.path().join("config/host.json");
        let svc = HostService::new(crate::launch::Launcher::new(Some(w.dirs.clone()), None), Some(file))
            .with_plugin_sources(Arc::new(w.fetch.clone()), w.sources.clone());

        // Install `demo` 1.0.0, then delete its binary and record it as if a
        // previously-used system binary vanished.
        let c = svc.plugins(|p| p.find("demo", None)).unwrap();
        let plan = svc.plugins(|p| p.plan(&c, &svc.settings().value)).unwrap();
        svc.install_plugin(&c, &plan.digest).unwrap();
        crate::install::uninstall_package("demo", &["demo".into()], &w.dirs).unwrap();
        let mut lock = super::super::lock::Lock::load(&w.dirs).unwrap();
        lock.plugins.get_mut("demo").unwrap().packages[0].system = Some("/nix/store/gone/bin/demo".into());
        lock.save(&w.dirs).unwrap();
        assert!(!w.dirs.bin_dir().join("demo").exists());

        // `goattyd plugin repair --yes` restores the managed binary.
        repair(&svc, &[], true).unwrap();
        assert!(w.dirs.bin_dir().join("demo").is_file());
        let lock = super::super::lock::Lock::load(&w.dirs).unwrap();
        assert_eq!(lock.plugins["demo"].version, "1.0.0");
        assert_eq!(lock.plugins["demo"].packages[0].system, None);
    }
}
