//! `goatty settings …` and `goatty theme …`: everything the settings window
//! does with profiles and themes, without a window (scripts, SSH sessions,
//! dotfile setups). Host settings go through the local goattyd when it
//! runs, else straight to this machine's `host.json`; `goattyd settings`
//! on a server edits that host's file.

use std::collections::BTreeSet;
use std::io::{IsTerminal, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

use anyhow::{Context, Result, bail};
use goatty_client::{Connection, Control, Endpoint, RemoteProblem, ReplyLost};
use goatty_config::cli_style::{self as cs, eprintln, print, println};
use goatty_config::theme_import;
use goatty_config::themes::ThemeFile;
use goatty_config::{ClientSettings, Document, HostSettings, Loaded, ThemeLibrary, store};
use goatty_plugin::api;
use goatty_shell::HostService;

use crate::cli::{CommandCmd, KeybindCmd, NetCmd, SettingsCmd, ThemeCmd, ThemeFor};

const CLIENT: &str = concat!("goatty-cli ", env!("CARGO_PKG_VERSION"));
const VIA_HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(15);
const REMOTE_APPLY_TIMEOUT: Duration = Duration::from_secs(60);

fn client_path() -> Result<PathBuf> {
    goatty_config::client_file().context("$HOME is not set: goatty has no settings directory")
}

fn read_or_empty(path: &Path) -> Result<String> {
    match std::fs::read_to_string(path) {
        Ok(t) => Ok(t),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
        Err(e) => Err(e).with_context(|| format!("read {}", path.display())),
    }
}

/// Escape control characters in daemon-provided strings before printing to the terminal.
fn sanitize_terminal(s: &str) -> String {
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

/// "Paired with HOST (dns, port N)." and how to connect to it.
fn paired_with(host: &goatty_net::pairing::KnownHost) {
    println!(
        "{} {} {}",
        cs::good("Paired with"),
        cs::name(sanitize_terminal(&host.name)),
        cs::dim(format!("({}, port {}).", sanitize_terminal(&host.dns), host.port))
    );
    println!("Connect with: {}", cs::literal(format!("goatty --tailnet {}", sanitize_terminal(&host.name))));
}

fn print_issues(label: &str, issues: &[String]) {
    let label = sanitize_terminal(label);
    for i in issues {
        eprintln!("{} {label}: {}", cs::warn_mark(), sanitize_terminal(i));
    }
}

/// The host side: a connected goattyd (remote over `--ssh`/`--via`, or the
/// running local one), else this machine's files.
enum Host {
    Remote(Arc<Connection>),
    Daemon(Control),
    Local(Box<HostService>),
}

impl Host {
    fn open(endpoint: Option<Endpoint>) -> Result<Self> {
        let local_daemon = || {
            let name = if cfg!(windows) { "goattyd.exe" } else { "goattyd" };
            goatty_client::sibling(name)
        };
        match endpoint {
            None => Ok(Host::Local(Box::new(HostService::from_env(local_daemon())))),
            Some(Endpoint::Local) => Ok(match Control::connect_local(CLIENT) {
                Ok(c) => Host::Daemon(c),
                Err(_) => Host::Local(Box::new(HostService::from_env(local_daemon()))),
            }),
            Some(remote) => {
                let custom_daemon = remote.remote_target().and_then(|t| t.remote_daemon.clone());
                // What connecting once from the GUI with installs goattyd there.
                let flag = if matches!(remote, Endpoint::Wsl(_)) { "--wsl" } else { "--ssh" };
                // Bound `--via` handshakes so a silent relay cannot hang the CLI; leave
                // SSH unbounded so interactive password/passphrase prompts aren't cut short.
                let handshake_timeout = matches!(&remote, Endpoint::Command { .. }).then_some(VIA_HANDSHAKE_TIMEOUT);
                let conn = Connection::open_once(remote, CLIENT, handshake_timeout).map_err(|e| {
                    let hint = match e.downcast_ref::<RemoteProblem>() {
                        Some(RemoteProblem::NotInstalled { host, platform }) if platform.target().is_some() => match &custom_daemon {
                            Some(path) => Some(format!(
                                "check `--remote-daemon {path}` on {host}, or drop `--remote-daemon` and run `goatty {flag} {host}` once to install goattyd there"
                            )),
                            None => Some(format!("run `goatty {flag} {host}` once to install goattyd there")),
                        },
                        Some(RemoteProblem::Incompatible { host, mismatch, .. }) if !mismatch.daemon_is_newer => match &custom_daemon {
                            Some(path) => Some(format!(
                                "update `{path}` on {host}, or drop `--remote-daemon` and run `goatty {flag} {host}` to update goattyd there"
                            )),
                            None => Some(format!("run `goatty {flag} {host}` to update goattyd there")),
                        },
                        _ => None,
                    };
                    let sanitized = anyhow::anyhow!("{}", sanitize_terminal(&format!("{e:#}")));
                    match hint {
                        Some(msg) => sanitized.context(sanitize_terminal(&msg)),
                        None => sanitized,
                    }
                })?;
                Ok(Host::Remote(conn))
            }
        }
    }

    fn is_remote(&self) -> bool {
        matches!(self, Host::Remote(_))
    }

    fn label(&self) -> String {
        match self {
            Host::Remote(c) => {
                let h = c.host();
                match (h.user.is_empty(), h.hostname.is_empty()) {
                    (false, false) => format!("goattyd on {}@{}", sanitize_terminal(&h.user), sanitize_terminal(&h.hostname)),
                    (true, false) => format!("goattyd on {}", sanitize_terminal(&h.hostname)),
                    _ => format!("goattyd via {}", sanitize_terminal(c.endpoint().label())),
                }
            }
            Host::Daemon(c) => format!("goattyd on {}", sanitize_terminal(&c.host().hostname)),
            Host::Local(_) => "this machine (no goattyd running)".into(),
        }
    }

    fn json(&mut self) -> Result<String> {
        match self {
            Host::Remote(c) => Ok(c.host_settings().map_err(|e| anyhow::anyhow!("{}", sanitize_terminal(&format!("{e:#}"))))?.json),
            Host::Daemon(c) => c.host_settings_json(),
            Host::Local(s) => Ok(s.snapshot().json),
        }
    }

    /// Validate, build the generation, save. Returns the issues.
    fn apply(&mut self, json: String) -> Result<Vec<String>> {
        match self {
            Host::Remote(c) => {
                let r = match c.set_host_settings_within(json, true, REMOTE_APPLY_TIMEOUT) {
                    Ok(r) => r,
                    Err(e) if e.downcast_ref::<ReplyLost>().is_some() => {
                        bail!(
                            "lost confirmation while applying host settings on {}; the daemon may still have applied them — check the host before retrying",
                            self.label()
                        );
                    }
                    Err(e) => bail!("{}", sanitize_terminal(&format!("{e:#}"))),
                };
                if !r.applied {
                    bail!("host settings were not applied ({})", self.label());
                }
                Ok(r.issues)
            }
            Host::Daemon(c) => c.apply_host_settings(json),
            Host::Local(s) => Ok(s.set(&json, true)?.issues),
        }
    }

    fn plugin(&mut self, req: api::Request) -> Result<api::Reply> {
        match self {
            Host::Remote(c) => {
                let raw = c.plugin(serde_json::to_string(&req)?).map_err(|e| {
                    if e.downcast_ref::<ReplyLost>().is_some() { e } else { anyhow::anyhow!("{}", sanitize_terminal(&format!("{e:#}"))) }
                })?;
                Ok(serde_json::from_str(&raw)?)
            }
            Host::Daemon(c) => Ok(serde_json::from_str(&c.plugin(serde_json::to_string(&req)?)?)?),
            Host::Local(s) => s.plugin_request(req),
        }
    }
}

pub(crate) fn confirm(question: &str, yes: bool) -> Result<bool> {
    if yes {
        return Ok(true);
    }
    if !std::io::stdin().is_terminal() {
        bail!("not asking without a terminal; pass --yes");
    }
    print!("{question} {} ", cs::dim("[y/N]"));
    std::io::stdout().flush()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line)?;
    Ok(matches!(line.trim().to_ascii_lowercase().as_str(), "y" | "yes"))
}

/// `goatty net pair` without a code: ask for one when there's a terminal.
fn ask_pair_code() -> Option<String> {
    if !std::io::stdin().is_terminal() {
        return None;
    }
    print!("{} ", cs::rich("Paste the pairing code from `goattyd net pair` (or type a Tailscale host):"));
    std::io::stdout().flush().ok()?;
    let mut line = String::new();
    std::io::stdin().read_line(&mut line).ok()?;
    let line = line.trim();
    (!line.is_empty()).then(|| line.to_string())
}

fn missing_plugin_issue_id(issue: &str) -> Option<&str> {
    let rest = issue.strip_prefix("plugins.")?;
    let (id, msg) = rest.split_once(": ")?;
    msg.starts_with("not installed on this host; ignored").then_some(id)
}

#[derive(Debug, Default, PartialEq, Eq)]
struct ImportPluginReport {
    listed: Vec<String>,
    installed: Vec<String>,
    skipped: Vec<String>,
    failed: Vec<String>,
}

fn offer_imported_plugins(
    target: &mut Host,
    profile_plugins: &[(String, bool)],
    apply_issues: &[String],
    yes: bool,
) -> Result<ImportPluginReport> {
    offer_imported_plugins_with(target, profile_plugins, apply_issues, yes, std::io::stdin().is_terminal(), |q| confirm(q, false))
}

fn offer_imported_plugins_with(
    target: &mut Host,
    profile_plugins: &[(String, bool)],
    apply_issues: &[String],
    yes: bool,
    is_terminal: bool,
    mut ask: impl FnMut(&str) -> Result<bool>,
) -> Result<ImportPluginReport> {
    let mut report = ImportPluginReport::default();
    let on_host = if target.is_remote() { " on that host" } else { "" };
    let cat = match target.plugin(api::Request::Catalog { refresh: false }) {
        Ok(api::Reply::Catalog(c)) => c,
        Ok(other) => {
            print_issues("host", apply_issues);
            goatty_config::say!("Host settings applied ({}).", target.label());
            goatty_config::esay!("⚠ Couldn't check plugins: unexpected reply {}", sanitize_terminal(&format!("{other:?}")));
            return Ok(report);
        }
        Err(e) => {
            print_issues("host", apply_issues);
            goatty_config::say!("Host settings applied ({}).", target.label());
            goatty_config::esay!("⚠ Couldn't check plugins: {}", sanitize_terminal(&format!("{e:#}")));
            let ids: Vec<String> = profile_plugins.iter().map(|(id, _)| sanitize_terminal(id)).collect();
            goatty_config::say!("Review and install profile plugins{on_host} with: goattyd plugin install {}", ids.join(" "));
            return Ok(report);
        }
    };

    let installed_ids: BTreeSet<&str> = cat.installed.iter().map(|i| i.id.as_str()).collect();
    let missing: Vec<(String, bool)> = profile_plugins.iter().filter(|(id, _)| !installed_ids.contains(id.as_str())).cloned().collect();
    let missing_ids: BTreeSet<&str> = missing.iter().map(|(id, _)| id.as_str()).collect();

    let other_issues: Vec<String> =
        apply_issues.iter().filter(|issue| missing_plugin_issue_id(issue).is_none_or(|id| !missing_ids.contains(id))).cloned().collect();
    print_issues("host", &other_issues);
    goatty_config::say!("Host settings applied ({}).", target.label());

    if missing.is_empty() {
        return Ok(report);
    }

    let reg_errors = cat.registries.iter().any(|r| r.error.is_some());
    let mut installable = Vec::new();
    let mut unfound = false;
    goatty_config::say!("\n{} plugin(s) in this profile are not installed ({}):", missing.len(), target.label());
    for (id, enabled) in &missing {
        report.listed.push(id.clone());
        let safe_id = sanitize_terminal(id);
        let disabled_note = if !enabled { " [disabled in profile]" } else { "" };
        match cat.available.iter().find(|a| a.id == *id) {
            Some(a) if a.incompatible.is_none() => {
                println!(
                    "  {} ({}) {} — {}{disabled_note}",
                    sanitize_terminal(&a.id),
                    sanitize_terminal(&a.registry),
                    sanitize_terminal(&a.version),
                    sanitize_terminal(&a.summary),
                );
                installable.push((id.clone(), *enabled));
            }
            Some(a) => {
                let why = sanitize_terminal(a.incompatible.as_deref().unwrap_or("not compatible"));
                goatty_config::say!("  {} — not for this host ({why}){disabled_note}", sanitize_terminal(&a.id));
            }
            None if reg_errors => {
                goatty_config::say!("  {safe_id} — not in a readable registry on this host{disabled_note}");
            }
            None => {
                goatty_config::say!("  {safe_id} — not in any registry on this host{disabled_note}");
                unfound = true;
            }
        }
    }
    for r in cat.registries.iter().filter(|r| r.error.is_some()) {
        goatty_config::esay!("⚠ registry {}: {}", sanitize_terminal(&r.name), sanitize_terminal(r.error.as_deref().unwrap_or_default()),);
    }

    if installable.is_empty() {
        if unfound {
            goatty_config::say!(
                "Add a registry{on_host} with `goattyd plugin registry add …` or install{on_host} from a directory with `goattyd plugin install --path DIR`."
            );
        }
        return Ok(report);
    }

    let ids: Vec<String> = installable.iter().map(|(id, _)| sanitize_terminal(id)).collect();
    if yes || !is_terminal {
        goatty_config::say!("Review and install{on_host} with: goattyd plugin install {}", ids.join(" "));
        return Ok(report);
    }

    if !ask("Review and install them now?")? {
        goatty_config::say!("Install later{on_host} with: goattyd plugin install {}", ids.join(" "));
        report.skipped.extend(installable.into_iter().map(|(id, _)| id));
        return Ok(report);
    }

    // A plan includes the plugins it needs: ones installed along with an
    // earlier plugin aren't asked about again.
    for (id, enabled) in installable {
        if report.installed.contains(&id) {
            continue;
        }
        let safe_id = sanitize_terminal(&id);
        let plan = match target.plugin(api::Request::Plan { id: id.clone(), version: None }) {
            Ok(api::Reply::Plan(p)) => p,
            Ok(other) => {
                goatty_config::esay!("⚠ Couldn't plan {safe_id}: unexpected reply {}", sanitize_terminal(&format!("{other:?}")));
                report.failed.push(id);
                continue;
            }
            Err(e) => {
                goatty_config::esay!("⚠ Couldn't install {safe_id}: {}", sanitize_terminal(&format!("{e:#}")));
                report.failed.push(id);
                continue;
            }
        };
        if !enabled {
            goatty_config::say!("Note: {safe_id} was disabled in the imported profile; installing it will enable it.");
        }
        goatty_shell::plugins::cmd::print_plan(&plan);
        if !ask(&sanitize_terminal(&goatty_shell::plugins::cmd::question(&plan)))? {
            goatty_config::say!("Skipped {}.", sanitize_terminal(&plan.name));
            report.skipped.push(id);
            continue;
        }
        match target.plugin(api::Request::Install {
            id: plan.id.clone(),
            version: Some(plan.version.clone()),
            approved: plan.digest.clone(),
        }) {
            Ok(api::Reply::Changed(c)) => {
                let remote_host = target.is_remote().then(|| target.label());
                goatty_shell::plugins::cmd::print_changed_for(&c, remote_host.as_deref());
                report.installed.extend(plan.all().map(|p| p.id.clone()));
            }
            Ok(other) => {
                goatty_config::esay!("⚠ Couldn't install {safe_id}: unexpected reply {}", sanitize_terminal(&format!("{other:?}")));
                report.failed.push(id);
            }
            Err(e) if e.downcast_ref::<ReplyLost>().is_some() => {
                goatty_config::esay!(
                    "⚠ Lost confirmation while installing {safe_id} ({}); it may still have been installed — check the host before retrying",
                    target.label()
                );
                report.failed.push(id);
            }
            Err(e) => {
                goatty_config::esay!("⚠ Couldn't install {safe_id}: {}", sanitize_terminal(&format!("{e:#}")));
                report.failed.push(id);
            }
        }
    }
    Ok(report)
}

/// Print a document: one key, every value (`all`), or what's stored.
fn show<T: Document + serde::Serialize>(loaded: &Loaded<T>, effective: &T, key: Option<&str>, all: bool) -> Result<()> {
    match key {
        Some(k) => {
            let v = store::get_key(effective, k).with_context(|| format!("no setting {k:?}"))?;
            println!("{}", serde_json::to_string_pretty(&v)?);
        }
        None if all => println!("{}", serde_json::to_string_pretty(effective)?),
        None => print!("{}", store::to_json(&loaded.value, &loaded.unknown)),
    }
    Ok(())
}

fn parse_host_settings_for_export(raw: &str, remote: bool, label: &str) -> Result<HostSettings> {
    if remote && !matches!(serde_json::from_str::<serde_json::Value>(raw), Ok(serde_json::Value::Object(_))) {
        bail!("unexpected host settings from {label}: expected a JSON object");
    }
    Ok(store::parse::<HostSettings>(raw).value)
}

pub fn settings(cmd: SettingsCmd, endpoint: Option<Endpoint>) -> Result<()> {
    match cmd {
        SettingsCmd::Path => {
            let dir = goatty_config::config_dir().context("$HOME is not set")?;
            goatty_config::say!("{} {}", cs::label("client", 7), dir.join("settings.json").display());
            goatty_config::say!(
                "{} {}  (this machine; goattyd on other hosts keeps its own)",
                cs::label("host", 7),
                dir.join("host.json").display()
            );
            goatty_config::say!("{} {}", cs::label("themes", 7), dir.join("themes").display());
            Ok(())
        }
        SettingsCmd::Show { key, all } => {
            let c = goatty_config::load_client();
            print_issues("settings.json", &c.file.issues.iter().map(ToString::to_string).collect::<Vec<_>>());
            if !c.env_overrides.is_empty() {
                goatty_config::esay!("(overridden by {})", c.env_overrides.join(", "));
            }
            show(&c.file, &c.value, key.as_deref(), all)
        }
        SettingsCmd::Validate { file } => {
            let path = match file {
                Some(f) => f,
                None => client_path()?,
            };
            let text = read_or_empty(&path)?;
            let loaded = store::parse::<ClientSettings>(&text);
            let mut problems: Vec<String> = loaded.issues.iter().map(ToString::to_string).collect();
            let lib = ThemeLibrary::load_default();
            problems.extend(lib.issues.iter().map(ToString::to_string));
            problems.extend(lib.check(&loaded.value.theme).iter().map(ToString::to_string));
            problems.extend(ClientSettings::lossy_colors(&text).iter().map(ToString::to_string));
            problems.extend(lib.lossy_colors().iter().map(ToString::to_string));
            // The checks the settings window makes, with the installed fonts
            // read from disk since there's no GPUI here (#150). The file's
            // values, without `GOATTY_*` overrides: this checks the file.
            let fonts = crate::fonts::installed_families();
            problems.extend(loaded.value.check_environment(&fonts, crate::settings::has_program).iter().map(ToString::to_string));
            // Keystrokes goatty can't read are already in `issues`; this
            // catches what only GPUI rejects.
            for key in loaded.value.keybindings.keys().filter(|k| goatty_config::keys::canonical_keystroke(k).is_ok()) {
                if gpui::Keystroke::parse(Box::leak(key.clone().into_boxed_str())).is_err() {
                    problems.push(format!("keybindings.{key}: not a valid keystroke"));
                }
            }
            if problems.is_empty() {
                println!("{}: {}", path.display(), cs::good("OK"));
                Ok(())
            } else {
                print_issues(&path.display().to_string(), &problems);
                bail!("{} problem(s); goatty uses fallbacks for them", problems.len())
            }
        }
        SettingsCmd::Set { key, value } => {
            // Carry the old sync choices over before this write drops them (#313).
            crate::shared_sync::migrate_once();
            let path = client_path()?;
            let loaded = store::set_key::<ClientSettings>(&read_or_empty(&path)?, &key, &value).map_err(anyhow::Error::msg)?;
            store::save(&path, &loaded.value, &loaded.unknown)?;
            println!("{key} = {}", store::get_key(&loaded.value, &key).map(|v| v.to_string()).unwrap_or_default());
            // Colors are stored as #rrggbb: say what a CSS color lost on the way
            // (`value` read as `set_key` reads it: JSON, else a string).
            if key == "theme" || key.starts_with("theme.") {
                let raw = serde_json::from_str(&value).unwrap_or_else(|_| serde_json::Value::String(value.clone()));
                for (path, loss) in goatty_config::colorspace::lossy_colors(&raw, &key) {
                    goatty_config::esay!("note: {path}: {loss}");
                }
            }
            Ok(())
        }
        SettingsCmd::Unset { key } => {
            // Carry the old sync choices over before this write drops them (#313).
            crate::shared_sync::migrate_once();
            let path = client_path()?;
            let loaded = store::unset_key::<ClientSettings>(&read_or_empty(&path)?, &key).map_err(anyhow::Error::msg)?;
            store::save(&path, &loaded.value, &loaded.unknown)?;
            goatty_config::say!("{key} = {} (default)", store::get_key(&loaded.value, &key).map(|v| v.to_string()).unwrap_or_default());
            Ok(())
        }
        SettingsCmd::Export { file, .. } => {
            let client = goatty_config::load_client().file.value;
            let mut host = Host::open(endpoint)?;
            let raw = host.json()?;
            let host_settings = parse_host_settings_for_export(&raw, host.is_remote(), &host.label())?;
            let text = goatty_config::profile::export(&client, &host_settings);
            if file.as_os_str() == "-" {
                print!("{text}");
            } else {
                std::fs::write(&file, text).with_context(|| format!("write {}", file.display()))?;
                goatty_config::esay!("Exported this computer's settings and {}'s shell settings to {}.", host.label(), file.display());
            }
            Ok(())
        }
        SettingsCmd::Import { file, yes, .. } => {
            let text = if file.as_os_str() == "-" {
                let mut s = String::new();
                std::io::stdin().read_to_string(&mut s)?;
                s
            } else {
                std::fs::read_to_string(&file).with_context(|| format!("read {}", file.display()))?
            };
            let (client, host) = goatty_config::profile::import(&text).map_err(anyhow::Error::msg)?;
            if !yes && !std::io::stdin().is_terminal() {
                bail!("not asking without a terminal; pass --yes");
            }
            let remote_label = endpoint.as_ref().filter(|e| !e.is_local()).map(|e| sanitize_terminal(e.label()));
            let mut target = if host.is_some() { Some(Host::open(endpoint)?) } else { None };
            if host.is_none()
                && let Some(label) = remote_label
            {
                goatty_config::esay!("Note: this profile has no host settings; nothing will be sent to {label}.");
            }
            cs::println!("{}", cs::heading("This profile replaces:"));
            if client.is_some() {
                goatty_config::say!("  appearance, shortcuts and workspace settings on this computer");
            }
            if let Some(t) = &target {
                goatty_config::say!("  shell, prompt and history settings of {}", t.label());
            }
            goatty_config::say!("(the current files are kept in backups/, and the shell configuration can be rolled back)");
            if !confirm("Import?", yes)? {
                println!("{}", cs::warn("Cancelled."));
                return Ok(());
            }
            if let Some(c) = client {
                print_issues("client", &c.issues.iter().map(ToString::to_string).collect::<Vec<_>>());
                store::save(&client_path()?, &c.value, &c.unknown)?;
                goatty_config::say!("Client settings saved.");
            }
            if let (Some(h), Some(t)) = (host, target.as_mut()) {
                let profile_plugins: Vec<(String, bool)> = h
                    .value
                    .plugins
                    .iter()
                    .filter(|(id, _)| goatty_shell::builtins::get(id).is_none())
                    .map(|(id, cfg)| (id.clone(), cfg.enabled))
                    .collect();
                print_issues("host", &h.issues.iter().map(ToString::to_string).collect::<Vec<_>>());
                let issues = t.apply(store::to_json(&h.value, &h.unknown))?;
                if profile_plugins.is_empty() {
                    print_issues("host", &issues);
                    goatty_config::say!("Host settings applied ({}).", t.label());
                } else {
                    offer_imported_plugins(t, &profile_plugins, &issues, yes)?;
                }
            }
            Ok(())
        }
    }
}

/// Import every scheme in `path` as a user theme. Returns (id, name, format).
pub fn import_theme_file(path: &Path) -> Result<Vec<(String, String, &'static str)>> {
    import_theme_file_named(path, None)
}

/// Import every scheme in `text` (pasted from the clipboard) as a user
/// theme in `dir`; schemes without a name are called `fallback`. Returns
/// (id, name, format).
pub fn import_theme_text(dir: &Path, text: &str, fallback: &str) -> Result<Vec<(String, String, &'static str)>> {
    let schemes = theme_import::import(text, fallback).map_err(anyhow::Error::msg)?;
    save_imported(dir, schemes, None)
}

fn import_theme_file_named(path: &Path, name: Option<&str>) -> Result<Vec<(String, String, &'static str)>> {
    let text = std::fs::read_to_string(path).with_context(|| format!("read {}", path.display()))?;
    let stem = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_else(|| "imported".into());
    let schemes = theme_import::import(&text, &stem).map_err(anyhow::Error::msg)?;
    if name.is_some() && schemes.len() > 1 {
        bail!("{} holds {} schemes; --name works with one", path.display(), schemes.len());
    }
    let dir = goatty_config::themes::themes_dir().context("no $HOME: nowhere to store themes")?;
    save_imported(&dir, schemes, name)
}

fn save_imported(dir: &Path, schemes: Vec<theme_import::Imported>, name: Option<&str>) -> Result<Vec<(String, String, &'static str)>> {
    let mut out = Vec::new();
    for s in schemes {
        // Reload so names saved a moment ago count as taken.
        let lib = ThemeLibrary::load(dir);
        let name = name.map(str::to_owned).unwrap_or(s.name);
        let id = lib.unique_id(&name);
        lib.save(&id, &name, &s.colors)?;
        out.push((id, name, s.format.label()));
    }
    Ok(out)
}

pub fn theme(cmd: ThemeCmd) -> Result<()> {
    let lib = ThemeLibrary::load_default();
    for i in &lib.issues {
        eprintln!("{} {i}", cs::warn_mark());
    }
    match cmd {
        ThemeCmd::List => {
            let c = goatty_config::load_client().value;
            let t = &c.theme;
            for e in lib.all() {
                let mut marks = Vec::new();
                if !t.follow_system && e.id == t.name {
                    marks.push("active");
                }
                if t.follow_system && e.id == t.light {
                    marks.push("light");
                }
                if t.follow_system && e.id == t.dark {
                    marks.push("dark");
                }
                let kind = if e.user { "mine" } else { "built-in" };
                println!("{:<22} {:<24} {kind:<8} {}", e.id, e.name, marks.join(", "));
            }
            Ok(())
        }
        ThemeCmd::Import { files, name } => {
            if name.is_some() && files.len() > 1 {
                bail!("--name works with one file");
            }
            for f in files {
                for (id, n, format) in import_theme_file_named(&f, name.as_deref())? {
                    goatty_config::say!("Imported {n:?} ({format}) as {id}. Use it: goatty theme set {id}");
                }
            }
            Ok(())
        }
        ThemeCmd::Export { id, file } => {
            let e = lib.get(&id).with_context(|| format!("no theme {id:?} (see `goatty theme list`)"))?;
            let text = ThemeFile { based_on: None, ..e.file() }.to_text();
            match file {
                Some(f) => std::fs::write(&f, text).with_context(|| format!("write {}", f.display()))?,
                None => print!("{text}"),
            }
            Ok(())
        }
        ThemeCmd::Set { id, target } => {
            if lib.get(&id).is_none() {
                bail!("no theme {id:?} (see `goatty theme list`)");
            }
            let path = client_path()?;
            let mut loaded = store::parse::<ClientSettings>(&read_or_empty(&path)?);
            let t = &mut loaded.value.theme;
            match target {
                None => {
                    t.name = id.clone();
                    t.follow_system = false;
                }
                Some(ThemeFor::Light) => {
                    t.light = id.clone();
                    t.follow_system = true;
                }
                Some(ThemeFor::Dark) => {
                    t.dark = id.clone();
                    t.follow_system = true;
                }
            }
            store::save(&path, &loaded.value, &loaded.unknown)?;
            goatty_config::say!("Theme set to {id}{}.", if target.is_some() { " (following the system)" } else { "" });
            Ok(())
        }
        ThemeCmd::Delete { id } => {
            let e = lib.get(&id).filter(|e| e.user).with_context(|| format!("{id:?} isn't one of your themes"))?;
            lib.delete(&id)?;
            goatty_config::say!("Deleted {:?}.", e.name);
            Ok(())
        }
    }
}

pub fn net(cmd: NetCmd, top_ssh: Option<String>, top_remote_daemon: Option<String>) -> Result<()> {
    use goatty_client::tailnet::{self, DirectPairOutcome, Pairing};
    use goatty_net::identity::short;
    use goatty_net::pairing::{PairToken, looks_like_short_code, spaced};
    use goatty_net::tailscale::{Tailscale, parse_host_port};

    let paths = crate::tailnet::paths().context("no $HOME: goatty keeps this computer's device key there")?;
    let ts = Tailscale::system();

    match cmd {
        NetCmd::List { all, no_discover } => {
            let state = ts.detect();
            let described = state.describe();
            if state.running().is_some() {
                println!("{}", cs::good(described));
            } else {
                println!("{}", cs::dim(described));
            }
            let known = tailnet::known_hosts(&paths);
            if known.is_empty() {
                println!("{}", cs::dim("No paired hosts yet."));
            } else {
                cs::println!("{}", cs::heading("Paired hosts:"));
                for h in &known {
                    let mut via = Vec::new();
                    if let Some(ip) = &h.lan_addr {
                        let lp = h.lan_port.unwrap_or(goatty_net::DEFAULT_PORT);
                        if lp == goatty_net::DEFAULT_PORT {
                            via.push(format!("LAN {ip}"));
                        } else {
                            via.push(format!("LAN {ip}:{lp}"));
                        }
                    }
                    if h.has_tailnet() {
                        let port = if h.port == 0 || h.port == goatty_net::DEFAULT_PORT { String::new() } else { format!(":{}", h.port) };
                        via.push(format!("{}{port}", sanitize_terminal(&h.dns)));
                    }
                    println!(
                        "  {} {:<32}  {}",
                        cs::name(format!("{:<20}", sanitize_terminal(&h.name))),
                        via.join(", "),
                        cs::dim(format!("key {}", short(&h.key)))
                    );
                }
            }
            if !no_discover {
                let cfg = goatty_config::load_client().value.tailnet;
                let all_devices = all || cfg.all_devices;
                let disc = tailnet::discover_all(Some(&ts), &paths, goatty_net::DEFAULT_PORT, all_devices, cfg.discover, cfg.discover_lan);
                let unpaired: Vec<_> = disc.devices.into_iter().filter(|f| !f.paired).collect();
                if !unpaired.is_empty() {
                    cs::println!("{}", cs::heading("Discovered devices (available to pair):"));
                    for f in unpaired {
                        let via = match (&f.device.lan, &f.device.tailscale) {
                            (Some(lan), Some(te)) => format!("LAN {}:{} · {}", lan.addr, lan.port, te.node.host_id()),
                            (Some(lan), None) => format!("LAN {}:{}", lan.addr, lan.port),
                            (None, Some(te)) => te.node.host_id().to_string(),
                            (None, None) => String::new(),
                        };
                        let status =
                            if f.device.pairing { cs::good("(ready to pair)").to_string() } else { cs::dim("(not paired)").to_string() };
                        println!(
                            "  {} {:<32}  {status}",
                            cs::name(format!("{:<20}", sanitize_terminal(&f.device.name))),
                            sanitize_terminal(&via)
                        );
                    }
                }
            }
            goatty_config::say!(
                "\nOn another computer: run `goattyd net pair` (or Settings → Network → Show pairing code), then `goatty net pair <code|host>` here."
            );
            Ok(())
        }
        NetCmd::Pair { target, code, ssh, remote_daemon } => {
            let ssh = match (top_ssh, ssh) {
                (Some(_), Some(_)) => bail!("--ssh cannot be used more than once"),
                (Some(v), None) | (None, Some(v)) => Some(v),
                (None, None) => None,
            };
            let remote_daemon = match (top_remote_daemon, remote_daemon) {
                (Some(_), Some(_)) => bail!("--remote-daemon cannot be used more than once"),
                (Some(v), None) | (None, Some(v)) => Some(v),
                (None, None) => None,
            };
            if remote_daemon.is_some() && ssh.is_none() {
                bail!("--remote-daemon requires --ssh");
            }
            if ssh.is_some() && target.is_some() {
                bail!("pass either a pairing code/host or `--ssh HOST`, not both");
            }
            let my_name = tailnet::my_name();
            if let Some(ssh_host) = ssh {
                let endpoint = Endpoint::ssh(&ssh_host, remote_daemon.as_deref());
                let conn = Connection::open_once(endpoint, CLIENT, None).map_err(|e| {
                    let hint = match e.downcast_ref::<RemoteProblem>() {
                        Some(RemoteProblem::NotInstalled { host, platform }) if platform.target().is_some() => {
                            Some(format!("run `goatty --ssh {host}` once to install goattyd there"))
                        }
                        Some(RemoteProblem::Incompatible { host, mismatch, .. }) if !mismatch.daemon_is_newer => {
                            Some(format!("run `goatty --ssh {host}` to update goattyd there"))
                        }
                        _ => None,
                    };
                    let sanitized = anyhow::anyhow!("{}", sanitize_terminal(&format!("{e:#}")));
                    match hint {
                        Some(msg) => sanitized.context(sanitize_terminal(&msg)),
                        None => sanitized,
                    }
                })?;
                let outcome = tailnet::pair_via_remote(
                    |req| {
                        let reply = conn.net(serde_json::to_string(req)?)?;
                        serde_json::from_str::<goatty_net::api::Reply>(&reply)?.into_result()
                    },
                    &ts,
                    &paths,
                    &my_name,
                )?;
                match outcome {
                    DirectPairOutcome::Paired { host, reachability } => {
                        paired_with(&host);
                        match reachability {
                            Ok(via) => goatty_config::say!("Reachable over Tailscale ({}).", sanitize_terminal(&via)),
                            Err(note) => goatty_config::esay!("Note: {}", sanitize_terminal(&note)),
                        }
                        Ok(())
                    }
                    DirectPairOutcome::NeedsPermission { host_name, permission } => {
                        eprintln!(
                            "{} Tailscale on {} doesn't let goatty add its Serve route yet. {}",
                            cs::warn_mark(),
                            sanitize_terminal(&host_name),
                            cs::rich(&sanitize_terminal(permission.advice()))
                        );
                        eprintln!("    {}", cs::literal(sanitize_terminal(&permission.direct)));
                        goatty_config::esay!("Then run `goatty net pair --ssh {}` again.", sanitize_terminal(&ssh_host));
                        std::process::exit(1);
                    }
                }
            } else if let Some(target) = target.or_else(ask_pair_code) {
                if let Some(token) = PairToken::find(&target) {
                    let host = tailnet::pair_with_token(&ts, &paths, &token, &my_name)?;
                    paired_with(&host);
                    Ok(())
                } else if code.is_none() && looks_like_short_code(&target) && tailnet::find_known_host(&paths, &target).is_none() {
                    let cfg = goatty_config::load_client().value.tailnet;
                    let disc =
                        tailnet::discover_all(Some(&ts), &paths, goatty_net::DEFAULT_PORT, cfg.all_devices, cfg.discover, cfg.discover_lan);
                    let matches_device = disc
                        .devices
                        .iter()
                        .any(|d| d.device.name.eq_ignore_ascii_case(&target) || d.device.host_id().eq_ignore_ascii_case(&target));
                    if matches_device {
                        if !std::io::stdin().is_terminal() {
                            bail!("interactive 6-digit pairing needs a terminal; pass `--code XXXX-XXXX` instead");
                        }
                        let mut pairing = Pairing::start_target(&ts, &paths, &target, &my_name)?;
                        let host_name = sanitize_terminal(&pairing.host_name);
                        let code = spaced(&pairing.code);
                        goatty_config::say!(
                            "{} {}. Confirm the same code on {} (`goattyd net pair` or Settings → Network).",
                            cs::heading("Pairing with"),
                            cs::name(&host_name),
                            cs::name(&host_name)
                        );
                        if !confirm(&format!("Does {} show {}?", cs::name(&host_name), cs::literal(&code)), false)? {
                            println!("{}", cs::warn("Cancelled."));
                            return Ok(());
                        }
                        println!("{}", cs::dim(format!("Waiting for {host_name} to confirm…")));
                        pairing.wait()?;
                        let host = pairing.pin()?;
                        paired_with(&host);
                        return Ok(());
                    }
                    let ready: Vec<_> = disc.devices.into_iter().filter(|d| !d.paired && d.device.pairing).collect();
                    let chosen = match ready.len() {
                        1 => ready.into_iter().next().unwrap().device,
                        0 => bail!("no discovered device has pairing open; pass `<host> --code {target}` or a `goatty-pair:…` token"),
                        _ => bail!("multiple devices are ready to pair; pass `goatty net pair <host> --code {target}`"),
                    };
                    let host = tailnet::pair_with_short_code(Some(&ts), &paths, &chosen, &target, &my_name)?;
                    paired_with(&host);
                    Ok(())
                } else if let Some(short_code) = code {
                    let cfg = goatty_config::load_client().value.tailnet;
                    let disc =
                        tailnet::discover_all(Some(&ts), &paths, goatty_net::DEFAULT_PORT, cfg.all_devices, cfg.discover, cfg.discover_lan);
                    let matched = disc.devices.into_iter().find(|d| {
                        d.device.name.eq_ignore_ascii_case(&target)
                            || d.device.host_id().eq_ignore_ascii_case(&target)
                            || d.device.lan.as_ref().is_some_and(|l| l.addr.eq_ignore_ascii_case(&target))
                    });
                    let host = match matched {
                        Some(fd) => tailnet::pair_with_short_code(Some(&ts), &paths, &fd.device, &short_code, &my_name)?,
                        None => {
                            let (addr, port_override) = parse_host_port(&target);
                            let port = port_override.unwrap_or(goatty_net::DEFAULT_PORT);
                            tailnet::pair_with_short_code_direct(&paths, &addr, port, None, &short_code, &my_name)?
                        }
                    };
                    paired_with(&host);
                    Ok(())
                } else {
                    if !std::io::stdin().is_terminal() {
                        bail!("interactive 6-digit pairing needs a terminal; pass a `goatty-pair:…` code or `--code XXXX-XXXX` instead");
                    }
                    let mut pairing = Pairing::start_target(&ts, &paths, &target, &my_name)?;
                    let host_name = sanitize_terminal(&pairing.host_name);
                    let code = spaced(&pairing.code);
                    goatty_config::say!(
                        "{} {}. Confirm the same code on {} (`goattyd net pair` or Settings → Network).",
                        cs::heading("Pairing with"),
                        cs::name(&host_name),
                        cs::name(&host_name)
                    );
                    if !confirm(&format!("Does {} show {}?", cs::name(&host_name), cs::literal(&code)), false)? {
                        println!("{}", cs::warn("Cancelled."));
                        return Ok(());
                    }
                    println!("{}", cs::dim(format!("Waiting for {host_name} to confirm…")));
                    pairing.wait()?;
                    let host = pairing.pin()?;
                    paired_with(&host);
                    Ok(())
                }
            } else {
                bail!("pass a `goatty-pair:…` code, a short code (`XXXX-XXXX`), a host/IP, or `--ssh HOST`");
            }
        }
        NetCmd::Forget { host } => {
            if tailnet::forget(&paths, &host)? {
                println!("{} {}.", cs::good("Forgot"), cs::name(sanitize_terminal(&host)));
            } else {
                bail!("{} isn't a paired host (see `goatty net list`)", sanitize_terminal(&host));
            }
            Ok(())
        }
    }
}

/// `goatty sync [HOST…]`: discover and exchange the shared shell config
/// (#313, #382) between this computer's goattyd and each host's, and record
/// explicit choices (`--join [--keep]`, `--separate`, `--trust`). Undecided
/// and separate hosts are inspected read-only until opted in.
pub fn sync(hosts: Vec<String>, join: bool, keep: bool, separate: bool, trust: Vec<String>) -> Result<()> {
    use std::collections::BTreeSet;

    use goatty_config::shared::{self, Signer};
    use goatty_config::{HostSettings, store};
    use goatty_shell::shared::{self as host_shared, PeerAccess};

    use crate::settings_window::HostLink;

    let me = crate::shared_sync::this_device()?;
    let me_id = me.device();
    let local = match Connection::open_once(Endpoint::Local, CLIENT, None) {
        Ok(c) if c.shares_config() => HostLink::Daemon(c),
        Ok(_) => anyhow::bail!("this computer's goattyd is older than the shared shell config: restart it (`goattyd restart`)"),
        Err(_) => HostLink::Local(std::sync::Arc::new(HostService::from_env(None))),
    };
    let mut links = vec![local];
    for h in &hosts {
        let c = Connection::open_once(Endpoint::ssh(h, None), CLIENT, None)
            .map_err(|e| anyhow::anyhow!("{h}: {}", sanitize_terminal(&format!("{e:#}"))))?;
        anyhow::ensure!(c.shares_config(), "{h}: its goattyd is older than the shared shell config; update it with `goatty --ssh {h}`");
        links.push(HostLink::Daemon(c));
    }
    for d in &trust {
        anyhow::ensure!(shared::is_device_id(d), "{d:?} isn't a device id (64 hex digits; see `goattyd sync status`)");
    }

    // Pass 1: strictly read-only inspection (never sends Trust or Push).
    let refs: Vec<&dyn host_shared::Peer> = links.iter().map(|l| l as &dyn host_shared::Peer).collect();
    let mut x = host_shared::inspect(&refs);
    let local_st = x.statuses[0].as_ref();
    let local_was_member = local_st.is_some_and(|s| s.member == Some(true));
    let local_has_untrusted_me = local_st.is_some_and(|s| s.untrusted.iter().any(|u| u.device == me_id));
    let me_decided_member = {
        let mut roots: BTreeSet<String> = local_st.map(|s| s.roots.iter().cloned().collect()).unwrap_or_default();
        roots.insert(me_id.clone());
        let trust = x.doc.trust(&roots);
        x.doc.member(&me_id, &trust) == Some(true)
    };
    let local_member_effective = local_was_member || me_decided_member;
    let mut extra = Vec::new();
    let mut explicit_trust: BTreeSet<String> = BTreeSet::new();
    let mut explicit_push: BTreeSet<String> = BTreeSet::new();

    if !local_member_effective {
        if !trust.is_empty() {
            // Adopt an existing shared config by trusting the named devices (never seed defaults).
            // Only member hosts whose group trusts a named signer are written to; members of
            // any other group stay read-only.
            let mut remote_trust = shared::Trust::default();
            // A host's group is identified by which of the named signers it trusts.
            let mut groups: Vec<BTreeSet<&String>> = Vec::new();
            for (i, st) in x.statuses.iter().enumerate().skip(1) {
                let Some(s) = st.as_ref().filter(|s| s.member == Some(true)) else { continue };
                let t = x.trust_of(i);
                let hit: BTreeSet<&String> = trust.iter().filter(|d| t.contains(d)).collect();
                if hit.is_empty() {
                    continue;
                }
                if !groups.contains(&hit) {
                    groups.push(hit);
                }
                remote_trust.devices.extend(t.devices);
                explicit_trust.insert(s.host.clone());
            }
            anyhow::ensure!(
                !explicit_trust.is_empty(),
                "none of the connected hosts follows a shared config signed by the given --trust device(s); see the signers `goatty sync HOST` lists"
            );
            anyhow::ensure!(
                groups.len() == 1,
                "the given --trust device(s) match hosts in different shared configs; name one host (or one group's signer) to adopt"
            );
            let own = if keep { Some(store::parse::<HostSettings>(&links[0].get()?.json).value) } else { None };
            extra.extend(host_shared::adopt_shared_entries(&x.doc, &remote_trust, &trust, &me_id, &me.name, own.as_ref(), &me));
        } else if join {
            let remote_has_shared = x.statuses.iter().skip(1).any(|st| st.as_ref().is_some_and(|s| s.member == Some(true)));
            anyhow::ensure!(
                !remote_has_shared,
                "a connected host already follows a shared config; pass `--trust <device>` to adopt it without overwriting"
            );
            extra.extend(crate::shared_sync::seed_entries_for(&links[0], &me, &me_id)?);
            let mut seed_doc = x.doc.clone();
            seed_doc.merge(extra.clone());
            let local_trust = seed_doc.trust(&[me_id.clone()].into());
            for (i, h) in hosts.iter().enumerate() {
                let Some(st) = x.statuses[i + 1].clone() else { continue };
                let own = if keep { Some(store::parse::<HostSettings>(&links[i + 1].get()?.json).value) } else { None };
                extra.extend(host_shared::join_entries(&seed_doc, &local_trust, &st.host, h, own.as_ref(), &me));
                explicit_trust.insert(st.host);
            }
        }
    } else {
        let mut local_roots: BTreeSet<String> = x.statuses[0].as_ref().map(|s| s.roots.iter().cloned().collect()).unwrap_or_default();
        local_roots.insert(me_id.clone());
        let local_trust = x.doc.trust(&local_roots);
        for d in &trust {
            if d != &me_id {
                extra.extend(host_shared::trust_entries(&x.doc, &local_trust, d, true, &me));
            }
        }
        if join || separate {
            for (i, h) in hosts.iter().enumerate() {
                let Some(st) = x.statuses[i + 1].clone() else { continue };
                if separate {
                    extra.extend(host_shared::leave_entries(&x.doc, &local_trust, &st.host, h, &me));
                    if st.member == Some(true) {
                        explicit_push.insert(st.host);
                    }
                } else {
                    let own = if keep { Some(store::parse::<HostSettings>(&links[i + 1].get()?.json).value) } else { None };
                    extra.extend(host_shared::join_entries(&x.doc, &local_trust, &st.host, h, own.as_ref(), &me));
                    explicit_trust.insert(st.host);
                }
            }
        }
    }

    if local_member_effective || local_has_untrusted_me || !extra.is_empty() {
        x.doc.merge(extra);
        let mut local_roots: BTreeSet<String> = x.statuses[0].as_ref().map(|s| s.roots.iter().cloned().collect()).unwrap_or_default();
        local_roots.insert(me_id.clone());
        let local_trust = x.doc.trust(&local_roots);
        let local_is_member = x.doc.member(&me_id, &local_trust) == Some(true);
        let mut access: Vec<(&dyn host_shared::Peer, PeerAccess)> = Vec::with_capacity(links.len());
        for (i, link) in links.iter().enumerate() {
            let Some(st) = x.statuses[i].as_ref() else {
                access.push((link as &dyn host_shared::Peer, PeerAccess::ReadOnly));
                continue;
            };
            let a = if i == 0 || explicit_trust.contains(&st.host) {
                if st.roots.contains(&me_id) { PeerAccess::Sync } else { PeerAccess::TrustAndSync }
            } else if explicit_push.contains(&st.host) {
                PeerAccess::Sync
            } else if local_is_member && st.member == Some(true) && x.doc.member(&st.host, &local_trust) == Some(true) {
                // Automatic sync only reaches hosts that report membership themselves.
                if st.trusted.contains(&me_id) {
                    PeerAccess::Sync
                } else if st.trusted.iter().any(|d| local_trust.contains(d)) {
                    PeerAccess::TrustAndSync
                } else {
                    PeerAccess::ReadOnly
                }
            } else {
                PeerAccess::ReadOnly
            };
            access.push((link as &dyn host_shared::Peer, a));
        }
        host_shared::push_selective(&mut x, &access, &me);
    }

    let local_member_now = x.statuses[0].as_ref().is_some_and(|s| s.member == Some(true));
    let mut failed = false;
    for i in 0..links.len() {
        let label = if i == 0 { "this computer".to_string() } else { hosts[i - 1].clone() };
        if let Some((_, e)) = x.errors.iter().find(|(j, _)| *j == i) {
            eprintln!("{label}: {}", sanitize_terminal(e));
            failed = true;
            continue;
        }
        let Some(st) = &x.statuses[i] else { continue };
        let follows = if i > 0 && !local_member_now && st.member == Some(true) {
            "has an existing shared config (pass --trust <device> to adopt)"
        } else {
            match st.member {
                Some(true) => "follows the shared config",
                Some(false) => "keeps its own settings",
                None => "not synced (use --join or --separate)",
            }
        };
        goatty_config::say!("{label}: {follows}; {} change(s) passed on", x.pushed[i]);
        if i > 0 && !local_member_now && st.member == Some(true) {
            for r in &st.roots {
                let name = x.doc.name(r, &x.trust_of(i)).unwrap_or_default();
                goatty_config::say!(
                    "  signer: {} {} (`goatty sync {} --trust {}`)",
                    sanitize_terminal(&name),
                    shared::short_id(r),
                    hosts[i - 1],
                    r
                );
            }
        }
        if let Some(a) = st.last_apply.as_ref().filter(|a| !a.lines.is_empty()) {
            for l in &a.lines {
                println!("  {}", sanitize_terminal(l));
            }
        }
        for r in &st.needs_review {
            goatty_config::say!("  needs review: {}: {}", r.id, sanitize_terminal(&r.reason));
        }
        if st.conflicts > 0 {
            goatty_config::say!("  {} unresolved setting conflict(s) (review under Settings → Sync)", st.conflicts);
        }
        if i == 0 && local_member_now {
            for u in &st.untrusted {
                if u.device == me_id {
                    continue;
                }
                let name = u.name.clone().unwrap_or_default();
                goatty_config::say!(
                    "  {} change(s) from an untrusted device {} {}: `goatty sync --trust {}` if it's yours",
                    u.entries,
                    sanitize_terminal(&name),
                    shared::short_id(&u.device),
                    u.device
                );
            }
        }
    }
    if failed {
        anyhow::bail!("couldn't sync with every host");
    }
    Ok(())
}

/// `goatty command list|add|remove`: manage `commands.custom` in `settings.json`.
pub fn custom_command(cmd: CommandCmd) -> Result<()> {
    let path = client_path()?;
    custom_command_in(&path, cmd)
}

pub(crate) fn custom_command_in(path: &Path, cmd: CommandCmd) -> Result<()> {
    use goatty_config::{CommandOpenIn, UserCommand, keys};
    let mut loaded = store::load::<ClientSettings>(path);
    match cmd {
        CommandCmd::List => {
            if loaded.value.commands.custom.is_empty() {
                goatty_config::say!("No custom commands yet. Add one: goatty command add \"Lazygit\" --run lazygit --open-in split-right");
                return Ok(());
            }
            let width = loaded.value.commands.custom.keys().map(|k| k.chars().count()).max().unwrap_or(0).max(8);
            for (id, c) in &loaded.value.commands.custom {
                let action = keys::custom_command_action(id);
                let bound = keys::keys_for(&action, &loaded.value.keybindings);
                let key_str = if bound.is_empty() { String::new() } else { format!("   [{}]", bound.join(", ")) };
                let detail = crate::custom_commands::command_detail(c);
                println!("  {id:<width$}  {}  ({detail}){key_str}", c.title);
            }
            Ok(())
        }
        CommandCmd::Add { title, run, keys: send_keys, id, open_in, when_program, keywords, key, force } => {
            let title = title.trim().to_owned();
            if title.is_empty() {
                bail!("title can't be empty");
            }
            let run = run.map(|s| s.trim().to_owned()).filter(|s| !s.is_empty());
            if run.is_none() && send_keys.is_empty() {
                bail!("pass either --run COMMAND or --keys STEP…");
            }
            if run.is_some() && !send_keys.is_empty() {
                bail!("pass either --run or --keys, not both");
            }
            if let Some(ref line) = run
                && goatty_config::split_command_words(line).is_none()
            {
                bail!("--run has an unterminated quote");
            }
            let open_in: CommandOpenIn = open_in.into();
            if !send_keys.is_empty() && open_in != CommandOpenIn::Current {
                bail!("--open-in only applies to --run commands");
            }
            let id = match id {
                Some(explicit) => {
                    if !keys::is_custom_command_id(&explicit) {
                        bail!("invalid command id {explicit:?}: use lowercase letters, digits and `-`, starting with a letter");
                    }
                    if loaded.value.commands.custom.contains_key(&explicit) && !force {
                        bail!("custom command {explicit:?} already exists; pass --force to replace it");
                    }
                    explicit
                }
                None => {
                    let base = keys::slugify_command_id(&title);
                    if !loaded.value.commands.custom.contains_key(&base) || force {
                        base
                    } else {
                        let mut n = 2usize;
                        loop {
                            let candidate = format!("{base}-{n}");
                            if !loaded.value.commands.custom.contains_key(&candidate) {
                                break candidate;
                            }
                            n += 1;
                        }
                    }
                }
            };
            let canonical_key = match key {
                Some(ref raw) => Some(keys::canonical_keystroke(raw).map_err(|e| anyhow::anyhow!("invalid --key {raw:?}: {e}"))?),
                None => None,
            };
            if let Some(k) = canonical_key.as_deref().filter(|k| keys::typing_key(k)) {
                bail!("--key {k} is plain typing and would stop working in every pane: add Ctrl, Alt or Super");
            }
            let entry = UserCommand { title: title.clone(), run, open_in, send_keys, when_program, keywords };
            loaded.value.commands.custom.insert(id.clone(), entry);
            let action = keys::custom_command_action(&id);
            if let Some(ref k) = canonical_key {
                if let Some(prev) = keys::action_for(k, &loaded.value.keybindings)
                    && prev != action
                {
                    goatty_config::say!("Note: {k} was bound to `{prev}` and now runs `{action}`.");
                }
                if let Some(warn) = keys::shell_conflict(k) {
                    goatty_config::say!("Note: {warn}.");
                }
                keys::set_binding(&mut loaded.value.keybindings, k, Some(&action));
            }
            store::save(path, &loaded.value, &loaded.unknown)?;
            match canonical_key {
                Some(k) => {
                    goatty_config::say!(
                        "Saved custom command `{id}` ({title}), bound to {k}. Running goatty windows pick it up automatically."
                    )
                }
                None => {
                    goatty_config::say!("Saved custom command `{id}` ({title}). Bind a key with `goatty keybind set {action} <keystroke>`.")
                }
            }
            Ok(())
        }
        CommandCmd::Remove { ids } => {
            for id in &ids {
                if !loaded.value.commands.custom.contains_key(id) {
                    bail!("no custom command {id:?} (see `goatty command list`)");
                }
            }
            for id in &ids {
                loaded.value.commands.custom.remove(id);
                let action = keys::custom_command_action(id);
                keys::reset_action(&mut loaded.value.keybindings, &action);
            }
            store::save(path, &loaded.value, &loaded.unknown)?;
            goatty_config::say!("Removed {}.", ids.join(", "));
            Ok(())
        }
    }
}

/// `goatty keybind list|set|unset|unbind`: manage `keybindings` in `settings.json`.
pub fn keybind(cmd: KeybindCmd) -> Result<()> {
    let path = client_path()?;
    keybind_in(&path, cmd)
}

pub(crate) fn keybind_in(path: &Path, cmd: KeybindCmd) -> Result<()> {
    use goatty_config::keys;
    let mut loaded = store::load::<ClientSettings>(path);
    match cmd {
        KeybindCmd::List { changed } => {
            let defaults = keys::default_bindings();
            let overrides = &loaded.value.keybindings;
            let mut rows: Vec<(String, Vec<String>, bool, String)> = Vec::new();
            for info in keys::ACTIONS {
                let current = keys::keys_for(info.name, overrides);
                let def: Vec<String> = defaults.iter().filter(|(_, a)| *a == info.name).map(|(k, _)| (*k).to_string()).collect();
                let is_changed = current != def;
                if !changed || is_changed {
                    rows.push((info.name.to_string(), current, is_changed, info.label.to_string()));
                }
            }
            for (id, c) in &loaded.value.commands.custom {
                let action = keys::custom_command_action(id);
                let current = keys::keys_for(&action, overrides);
                let is_changed = !current.is_empty();
                if !changed || is_changed {
                    rows.push((action, current, is_changed, format!("Custom: {}", c.title)));
                }
            }
            let mut extra_plugins: BTreeSet<String> = BTreeSet::new();
            for a in overrides.values().flatten() {
                if keys::parse_plugin_action(a).is_some() {
                    extra_plugins.insert(a.clone());
                }
            }
            for action in extra_plugins {
                let current = keys::keys_for(&action, overrides);
                rows.push((action, current, true, "Plugin command".into()));
            }
            if rows.is_empty() {
                goatty_config::say!("No changed keybindings.");
                return Ok(());
            }
            let width = rows.iter().map(|(a, _, _, _)| a.chars().count()).max().unwrap_or(0).max(16);
            for (action, ks, is_changed, label) in rows {
                let mark = if is_changed { '*' } else { ' ' };
                let bound = if ks.is_empty() { "(unbound)".to_string() } else { ks.join(", ") };
                println!("{mark} {action:<width$}  {bound:<24}  {label}");
            }
            Ok(())
        }
        KeybindCmd::Set { action, keys: raw_keys, add } => {
            if !keys::is_valid_action(&action) {
                bail!("unknown action {action:?} (see `goatty keybind list`)");
            }
            if let Some(id) = keys::parse_custom_action(&action)
                && !loaded.value.commands.custom.contains_key(id)
            {
                bail!("custom command {id:?} doesn't exist yet (add it with `goatty command add`)");
            }
            let mut canonical = Vec::with_capacity(raw_keys.len());
            for raw in &raw_keys {
                let k = keys::canonical_keystroke(raw).map_err(|e| anyhow::anyhow!("invalid keystroke {raw:?}: {e}"))?;
                if keys::typing_key(&k) {
                    bail!("{k} is plain typing and would stop working in every pane: add Ctrl, Alt or Super");
                }
                canonical.push(k);
            }
            if !add {
                for existing in keys::keys_for(&action, &loaded.value.keybindings) {
                    if !canonical.contains(&existing) {
                        keys::set_binding(&mut loaded.value.keybindings, &existing, None);
                    }
                }
            }
            for k in &canonical {
                if let Some(prev) = keys::action_for(k, &loaded.value.keybindings)
                    && prev != action
                {
                    goatty_config::say!("Note: {k} was bound to `{prev}` and now runs `{action}`.");
                }
                if let Some(warn) = keys::shell_conflict(k) {
                    goatty_config::say!("Note: {warn}.");
                }
                keys::set_binding(&mut loaded.value.keybindings, k, Some(&action));
            }
            store::save(path, &loaded.value, &loaded.unknown)?;
            let now = keys::keys_for(&action, &loaded.value.keybindings);
            println!("{action} = {}", now.join(", "));
            Ok(())
        }
        KeybindCmd::Unset { action } => {
            if !keys::is_valid_action(&action) {
                bail!("unknown action {action:?} (see `goatty keybind list`)");
            }
            keys::reset_action(&mut loaded.value.keybindings, &action);
            store::save(path, &loaded.value, &loaded.unknown)?;
            let now = keys::keys_for(&action, &loaded.value.keybindings);
            if now.is_empty() {
                goatty_config::say!("{action} reset (unbound).");
            } else {
                goatty_config::say!("{action} reset to default ({}).", now.join(", "));
            }
            Ok(())
        }
        KeybindCmd::Unbind { action } => {
            if !keys::is_valid_action(&action) {
                bail!("unknown action {action:?} (see `goatty keybind list`)");
            }
            for existing in keys::keys_for(&action, &loaded.value.keybindings) {
                keys::set_binding(&mut loaded.value.keybindings, &existing, None);
            }
            store::save(path, &loaded.value, &loaded.unknown)?;
            goatty_config::say!("{action} unbound.");
            Ok(())
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;
    use std::sync::Arc;

    use goatty_config::PluginConfig;
    use goatty_plugin::fetch::Fixed;
    use goatty_plugin::{index, sign};
    use goatty_shell::dirs::Dirs;
    use goatty_shell::launch::Launcher;
    use goatty_shell::plugins::registry::Source;

    use super::*;

    fn test_world() -> (tempfile::TempDir, Host) {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(&tmp.path().join("host"));
        let reg = tmp.path().join("registry");
        let greet = r#"
schema = 1
id = "greet"
name = "Greet"
version = "0.1.0"
summary = "Defines a greet function"
publisher = "tests"

[compat]
os = ["linux", "macos", "windows"]
shells = ["zsh", "powershell"]

[[setting]]
id = "name"
label = "Name"
type = "string"
default = "world"

[zsh]
init = "zsh/init.zsh"

[powershell]
init = "pwsh/init.ps1"

[permissions]
shell-code = "defines the greet function in every shell"
"#;
        let addon = r#"
schema = 1
id = "addon"
name = "Addon"
version = "0.2.0"
summary = "Depends on greet"
publisher = "tests"

[compat]
os = ["linux", "macos", "windows"]
shells = ["zsh", "powershell"]

[requires]
plugins = ["greet"]

[zsh]
init = "zsh/init.zsh"

[powershell]
init = "pwsh/init.ps1"

[permissions]
shell-code = "uses greet"
"#;
        let key_path = tmp.path().join("reg.key");
        let public = sign::keygen_file(&key_path).unwrap();
        let key = sign::load_secret(&key_path).unwrap();
        std::fs::create_dir_all(&reg).unwrap();
        std::fs::write(reg.join(index::META), format!("name = \"test\"\nkeys = [\"{public}\"]\n")).unwrap();
        for (id, v, manifest, zsh_init, pwsh_init) in [
            ("greet", "0.1.0", greet, "greet() { echo hi }\n", "function global:greet { Write-Output 'hi' }\n"),
            ("addon", "0.2.0", addon, "addon() { greet }\n", "function global:addon { greet }\n"),
        ] {
            let p = reg.join("plugins").join(id).join(v);
            std::fs::create_dir_all(p.join("zsh")).unwrap();
            std::fs::create_dir_all(p.join("pwsh")).unwrap();
            std::fs::write(p.join("plugin.toml"), manifest).unwrap();
            std::fs::write(p.join("zsh/init.zsh"), zsh_init).unwrap();
            std::fs::write(p.join("pwsh/init.ps1"), pwsh_init).unwrap();
        }
        let idx = index::build(&reg).unwrap();
        std::fs::write(reg.join(index::INDEX), idx.to_bytes()).unwrap();
        index::sign_dir(&reg, &key).unwrap();

        let source = Source { name: "test".into(), url: reg.to_string_lossy().into_owned(), keys: vec![public], builtin: true };
        let svc = HostService::new(Launcher::new(Some(dirs), None), Some(tmp.path().join("host.json")))
            .with_plugin_sources(Arc::new(Fixed(BTreeMap::new())), vec![source]);
        (tmp, Host::Local(Box::new(svc)))
    }

    #[test]
    fn missing_plugin_issue_id_matches_only_uninstalled_plugin_issues() {
        assert_eq!(
            missing_plugin_issue_id("plugins.greet: not installed on this host; ignored (goattyd plugin install greet)"),
            Some("greet")
        );
        assert_eq!(missing_plugin_issue_id("plugins.greet.settings.name: bad value"), None);
        assert_eq!(missing_plugin_issue_id("shell.program: not found"), None);
    }

    #[test]
    fn import_lists_plugins_and_requires_review_in_non_interactive_or_yes_mode() {
        let (_tmp, mut host) = test_world();
        let issues = host.apply(r#"{"version": 3, "plugins": {"greet": {"settings": {"name": "ada"}}, "missing": {}}}"#.into()).unwrap();
        let report =
            offer_imported_plugins_with(&mut host, &[("greet".into(), true), ("missing".into(), false)], &issues, true, true, |_| {
                panic!("--yes must not auto-approve or prompt")
            })
            .unwrap();
        assert_eq!(report.listed, vec!["greet", "missing"]);
        assert!(report.installed.is_empty());
        assert!(report.skipped.is_empty());
    }

    #[test]
    fn import_reviews_and_installs_approved_plugins_with_dependencies() {
        let (_tmp, mut host) = test_world();
        // Put `addon` before `greet` in the list: `addon` requires `greet`,
        // which its plan installs first; `greet` isn't asked about again.
        let issues = host.apply(r#"{"version": 3, "plugins": {"addon": {}, "greet": {}}}"#.into()).unwrap();
        let mut prompts = Vec::new();
        let report = offer_imported_plugins_with(&mut host, &[("addon".into(), true), ("greet".into(), true)], &issues, false, true, |q| {
            prompts.push(q.to_owned());
            Ok(true)
        })
        .unwrap();
        assert_eq!(report.listed, vec!["addon", "greet"]);
        assert_eq!(report.installed, vec!["greet", "addon"]);
        assert!(report.failed.is_empty());
        assert_eq!(prompts, vec!["Review and install them now?", "Install Greet and Addon?"]);
        let api::Reply::Catalog(cat) = host.plugin(api::Request::Catalog { refresh: false }).unwrap() else { panic!("expected catalog") };
        let installed: BTreeSet<_> = cat.installed.iter().map(|i| i.id.as_str()).collect();
        assert!(installed.contains("greet") && installed.contains("addon"), "{installed:?}");
    }

    #[test]
    fn import_respects_declined_plugin_and_never_reprompts() {
        let (_tmp, mut host) = test_world();
        let issues = host.apply(r#"{"version": 3, "plugins": {"addon": {}, "greet": {}}}"#.into()).unwrap();
        let mut prompts = Vec::new();
        let mut answers = [true, false].into_iter();
        let report = offer_imported_plugins_with(&mut host, &[("addon".into(), true), ("greet".into(), true)], &issues, false, true, |q| {
            prompts.push(q.to_owned());
            Ok(answers.next().unwrap_or(false))
        })
        .unwrap();
        assert_eq!(report.installed, Vec::<String>::new());
        assert_eq!(report.skipped, vec!["addon", "greet"]);
        assert!(report.failed.is_empty());
        assert_eq!(prompts, vec!["Review and install them now?", "Install Greet and Addon?", "Install Greet?"]);
    }

    #[test]
    fn import_skips_already_installed_plugins() {
        let (_tmp, mut host) = test_world();
        let api::Reply::Plan(plan) = host.plugin(api::Request::Plan { id: "greet".into(), version: None }).unwrap() else {
            panic!("expected plan")
        };
        host.plugin(api::Request::Install { id: "greet".into(), version: Some(plan.version), approved: plan.digest }).unwrap();
        let h = HostSettings { plugins: BTreeMap::from([("greet".into(), PluginConfig::default())]), ..Default::default() };
        let issues = host.apply(store::to_json(&h, &[])).unwrap();
        let report = offer_imported_plugins_with(&mut host, &[("greet".into(), true)], &issues, false, true, |_| {
            panic!("nothing missing, should not prompt")
        })
        .unwrap();
        assert_eq!(report, ImportPluginReport::default());
    }

    #[test]
    fn sanitize_terminal_escapes_control_sequences() {
        assert_eq!(sanitize_terminal("goattyd on deploy@box-1"), "goattyd on deploy@box-1");
        assert_eq!(sanitize_terminal("hello \x1b[31mred\x1b[0m\r\n"), "hello \\u{1b}[31mred\\u{1b}[0m\\r\\n");
        assert_eq!(sanitize_terminal("title\x1b]0;evil\x07\u{009b}K"), "title\\u{1b}]0;evil\\u{7}\\u{9b}K");
    }

    #[test]
    fn remote_export_rejects_non_object_json_and_accepts_valid_objects() {
        assert!(parse_host_settings_for_export("[]", true, "goattyd on box").is_err());
        assert!(parse_host_settings_for_export("null", true, "goattyd on box").is_err());
        assert!(parse_host_settings_for_export("not json", true, "goattyd on box").is_err());

        assert_eq!(
            parse_host_settings_for_export("{}", true, "goattyd on box").unwrap().history.size,
            HostSettings::default().history.size
        );
        let with_unknown =
            parse_host_settings_for_export(r#"{"version": 999, "future_key": true, "history": {"size": 2500}}"#, true, "goattyd on box")
                .unwrap();
        assert_eq!(with_unknown.history.size, 2500);
    }

    #[test]
    fn pasted_color_schemes_become_themes() {
        let tmp = tempfile::tempdir().unwrap();
        let dir = tmp.path().join("themes");
        // A base16 scheme as copied from a website, without a name.
        let mut base16 = String::new();
        for (i, hex) in ["1d1f21", "282a2e", "373b41", "969896", "b4b7b4", "c5c8c6", "e0e0e0", "ffffff"]
            .into_iter()
            .chain(["cc6666", "de935f", "f0c674", "b5bd68", "8abeb7", "81a2be", "b294bb", "a3685a"])
            .enumerate()
        {
            base16.push_str(&format!("base{i:02X}: \"{hex}\"\n"));
        }
        let saved = super::import_theme_text(&dir, &base16, "Pasted theme").unwrap();
        assert_eq!(saved, [("pasted-theme".to_string(), "Pasted theme".to_string(), "base16 scheme")]);
        // The same paste again gets its own id, and the first file stays.
        let again = super::import_theme_text(&dir, &base16, "Pasted theme").unwrap();
        assert_eq!(again[0].0, "pasted-theme-2");
        let lib = goatty_config::ThemeLibrary::load(&dir);
        assert_eq!(lib.user.len(), 2);
        assert_eq!(lib.get("pasted-theme").unwrap().colors.background, goatty_config::Color(0x1d1f21));
        // Not a color scheme: an error, and nothing written.
        assert!(super::import_theme_text(&dir, "just some text", "Pasted theme").is_err());
        assert_eq!(goatty_config::ThemeLibrary::load(&dir).user.len(), 2);
    }

    #[test]
    fn custom_command_and_keybind_cli_round_trip() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("settings.json");

        custom_command_in(
            &file,
            CommandCmd::Add {
                title: "Open Lazygit".into(),
                run: Some("lazygit".into()),
                keys: Vec::new(),
                id: None,
                open_in: crate::cli::OpenInArg::SplitRight,
                when_program: Vec::new(),
                keywords: vec!["git".into()],
                key: Some("ctrl-alt-g".into()),
                force: false,
            },
        )
        .unwrap();

        let loaded = store::load::<ClientSettings>(&file);
        assert!(loaded.value.commands.custom.contains_key("open-lazygit"));
        assert_eq!(goatty_config::keys::keys_for("custom.open-lazygit", &loaded.value.keybindings), vec!["ctrl-alt-g"]);

        // Rebind to a different keystroke and verify old binding is replaced.
        keybind_in(&file, KeybindCmd::Set { action: "custom.open-lazygit".into(), keys: vec!["alt-g".into()], add: false }).unwrap();
        let loaded = store::load::<ClientSettings>(&file);
        assert_eq!(goatty_config::keys::keys_for("custom.open-lazygit", &loaded.value.keybindings), vec!["alt-g"]);

        // A plain typing key is refused and leaves the binding alone.
        let err = keybind_in(&file, KeybindCmd::Set { action: "custom.open-lazygit".into(), keys: vec!["g".into()], add: false });
        assert!(err.unwrap_err().to_string().contains("plain typing"));
        let loaded = store::load::<ClientSettings>(&file);
        assert_eq!(goatty_config::keys::keys_for("custom.open-lazygit", &loaded.value.keybindings), vec!["alt-g"]);

        // Removing the custom command cleans up its keybinding too.
        custom_command_in(&file, CommandCmd::Remove { ids: vec!["open-lazygit".into()] }).unwrap();
        let loaded = store::load::<ClientSettings>(&file);
        assert!(!loaded.value.commands.custom.contains_key("open-lazygit"));
        assert!(goatty_config::keys::keys_for("custom.open-lazygit", &loaded.value.keybindings).is_empty());
    }
}
