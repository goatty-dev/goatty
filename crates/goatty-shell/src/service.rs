//! Host settings operations: read, validate + preview, apply (build →
//! activate → save), generations, rollback. goattyd serves these over the
//! protocol; `goatty --local` (no daemon) calls them directly.

use std::collections::BTreeSet;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

use anyhow::{Context, Result};
use goatty_config::{Effective, HostSettings, Loaded, store};
use goatty_plugin::api::{self, Changed};
use goatty_plugin::fetch::Fetch;

use crate::generation::{self, FileDiff, Generation};
use crate::launch::{FileStamp, Launcher};
use crate::plugins::jobs::Jobs;
use crate::plugins::registry::Source;
use crate::plugins::{Candidate, Plugins};

/// The host settings as stored, for an editor.
#[derive(Debug, Clone)]
pub struct HostSnapshot {
    /// The settings document (non-default values only).
    pub json: String,
    pub issues: Vec<String>,
    pub env_overrides: Vec<String>,
    pub generation: Option<u32>,
}

/// Where a CLI host-setting edit goes on a host that follows the shared config (#313).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum EditScope {
    /// This host only: its override when following the shared config (default).
    #[default]
    Host,
    /// Every host: a shared entry signed by this host.
    Shared,
}

/// Outcome of [`HostService::edit_scoped`].
#[derive(Debug, Clone)]
pub enum ScopedOutcome {
    /// Saved to this host (and captured as an override if following the shared config).
    Host { outcome: ApplyOutcome, captured: usize },
    /// Published to the shared config.
    Shared { entries: usize, trusted: bool },
}

impl ScopedOutcome {
    /// Print a concise summary for CLI commands.
    pub fn print(&self) {
        match self {
            ScopedOutcome::Host { outcome, captured } => {
                match outcome.generation {
                    Some(g) if !outcome.diff.is_empty() => {
                        goatty_config::say!("Applied (generation {g}). Reload running shells: `goattyd shell reload`.");
                    }
                    _ => goatty_config::say!("Saved."),
                }
                for i in &outcome.issues {
                    println!("\u{26a0} {i}");
                }
                if *captured > 0 {
                    goatty_config::say!("Kept as this host's override (pass --shared to apply on every synced host).");
                }
            }
            ScopedOutcome::Shared { entries, trusted } => {
                goatty_config::say!("Saved in the shared config ({entries} change(s)).");
                if !trusted {
                    goatty_config::say!("This host isn't trusted yet: it applies once a trusted goatty approves it (Settings → Sync).");
                }
            }
        }
    }
}

#[derive(Debug, Clone)]
pub struct ApplyOutcome {
    pub issues: Vec<String>,
    /// Generated-file changes relative to the active generation, computed
    /// before applying.
    pub diff: Vec<FileDiff>,
    pub applied: bool,
    pub generation: Option<u32>,
}

type SettingsCache = Arc<Mutex<Option<(Option<FileStamp>, Loaded<HostSettings>)>>>;

#[derive(Debug, Clone)]
pub struct HostService {
    pub launcher: Launcher,
    /// `None` without `$HOME`.
    pub host_file: Option<PathBuf>,
    /// Running managed shells (pids), for [`HostService::reload_shells`].
    /// Shared between clones.
    shells: Arc<Mutex<BTreeSet<u32>>>,
    /// Downloads for plugins (curl; fixed responses in tests).
    fetch: Arc<dyn Fetch>,
    /// Built-in plugin registries (the official one).
    registries: Vec<Source>,
    /// Plugin installs, running and recently finished. Shared between clones.
    installs: Jobs,
    /// What applying the shared config did last (#313). Shared between clones.
    pub(crate) shared_state: Arc<Mutex<crate::shared::State>>,
    /// One apply of the shared config at a time.
    pub(crate) shared_apply: Arc<Mutex<()>>,
    /// One change to `shared.json` / `shared-trust.json` at a time.
    pub(crate) shared_files_lock: Arc<Mutex<()>>,
    /// Cached `host.json` parse keyed on file metadata stamp.
    settings_cache: SettingsCache,
}

impl HostService {
    pub fn new(launcher: Launcher, host_file: Option<PathBuf>) -> Self {
        let cache = launcher.dirs().map(|d| d.cache.clone()).unwrap_or_else(std::env::temp_dir);
        Self {
            launcher,
            host_file,
            shells: Arc::default(),
            fetch: Arc::new(goatty_plugin::fetch::Curl { cache }),
            registries: vec![Source::official()],
            installs: Jobs::default(),
            shared_state: Arc::default(),
            shared_apply: Arc::default(),
            shared_files_lock: Arc::default(),
            settings_cache: Arc::default(),
        }
    }

    /// Use other downloads and built-in registries (tests, sandboxes).
    pub fn with_plugin_sources(mut self, fetch: Arc<dyn Fetch>, registries: Vec<Source>) -> Self {
        self.fetch = fetch;
        self.registries = registries;
        self
    }

    /// Run `f` with this host's plugin operations.
    pub fn plugins<R>(&self, f: impl FnOnce(&Plugins<'_>) -> Result<R>) -> Result<R> {
        let dirs = self.launcher.dirs().context("$HOME is not set, so goatty has nowhere to keep plugins")?;
        f(&Plugins { dirs, fetch: self.fetch.as_ref(), builtin: &self.registries })
    }

    /// This process's host: XDG dirs, `goatty_config::host_file()`.
    pub fn from_env(daemon_exe: Option<PathBuf>) -> Self {
        Self::new(Launcher::from_env(daemon_exe), goatty_config::host_file())
    }

    /// Bring the configuration and the import up to date, as a new session
    /// would (`goattyd shell refresh`; see [`Launcher::refresh`]).
    pub fn refresh(&self) -> Result<()> {
        let started = std::time::SystemTime::now();
        self.launcher.refresh(&self.settings(), started)
    }

    /// The settings as of now: the file plus the environment.
    pub fn settings(&self) -> Effective<HostSettings> {
        let file = match self.host_file.as_deref() {
            Some(path) => {
                let stamp = FileStamp::of(path);
                let mut cache = self.settings_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
                if let Some((cached_stamp, loaded)) = cache.as_ref()
                    && *cached_stamp == stamp
                {
                    loaded.clone()
                } else {
                    let loaded = store::load(path);
                    *cache = Some((stamp, loaded.clone()));
                    loaded
                }
            }
            None => Loaded::default(),
        };
        goatty_config::with_host_env(file)
    }

    pub fn active_generation(&self) -> Option<u32> {
        self.launcher.dirs().and_then(generation::current)
    }

    /// Problems only this host can see: plugins' settings against their
    /// schemas, a shell program that isn't installed.
    fn environment_issues(&self, value: &HostSettings) -> Vec<String> {
        let mut issues = Vec::new();
        if let Some(dirs) = self.launcher.dirs() {
            let mut found = crate::plugins::active(dirs, value).1;
            // Settings the shared shell config brings for a plugin that isn't
            // for this host (another OS or shell) aren't a problem here.
            if found.iter().any(|i| crate::plugins::missing_plugin_issue(i).is_some())
                && let Ok(mut foreign) = self.plugins(|p| Ok(p.not_for_this_host()))
            {
                let shared = self.shared_personal();
                foreign.extend(shared.iter().filter(|(_, here)| !**here).map(|(id, _)| id.clone()));
                found.retain(|i| crate::plugins::missing_plugin_issue(i).is_none_or(|id| !foreign.contains(id)));
                let offered = |id: &str| shared.contains_key(id) || self.plugins(|p| Ok(p.offers(id))).unwrap_or(true);
                found = found.into_iter().map(|i| crate::plugins::explain_missing(i, offered)).collect();
            }
            issues.extend(found);
        }
        if cfg!(windows) {
            issues.extend(crate::aliases::powershell_issues(value));
        }
        issues.extend(crate::launch::program_issue(value.shell.program.as_deref()).map(|i| i.to_string()));
        issues
    }

    pub fn snapshot(&self) -> HostSnapshot {
        let host = self.settings();
        let mut issues: Vec<String> = host.file.issues.iter().map(ToString::to_string).collect();
        issues.extend(self.environment_issues(&host.value));
        HostSnapshot {
            json: store::to_json(&host.file.value, &host.file.unknown),
            issues,
            env_overrides: host.env_overrides.iter().map(|s| s.to_string()).collect(),
            generation: self.active_generation(),
        }
    }

    /// Validate `json` and compute the diff; with `apply`, build and
    /// activate the generation, then save the file. A configuration that
    /// fails validation is rejected before anything is written.
    pub fn set(&self, json: &str, apply: bool) -> Result<ApplyOutcome> {
        let path = self.host_file.as_deref().context("no $HOME on this host: nowhere to store settings")?;
        let loaded = store::parse::<HostSettings>(json);
        let mut issues: Vec<String> = loaded.issues.iter().map(ToString::to_string).collect();
        let host = goatty_config::with_host_env(loaded);
        issues.extend(self.environment_issues(&host.value));
        let diff = self.launcher.preview(&host.value);
        if !apply {
            return Ok(ApplyOutcome { issues, diff, applied: false, generation: self.active_generation() });
        }
        let started = std::time::SystemTime::now();
        let activated = self.launcher.apply(&host).context("not applied")?;
        store::save(path, &host.file.value, &host.file.unknown)
            .with_context(|| format!("built generation {} but couldn't save {}", activated.generation, path.display()))?;
        *self.settings_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        log::info!("host settings saved; generation {} active", activated.generation);
        // This save, right after writing it (a later one by someone else stays newer).
        let saved = std::fs::metadata(path).and_then(|m| m.modified()).unwrap_or(started).max(started);
        // Shells reloaded after this apply read the import straight away.
        self.launcher.prepare_import(&host.value);
        // Current now, host.json included: shells outside goatty needn't ask
        // for a refresh because of this save.
        if let Some(dirs) = self.launcher.dirs() {
            crate::launch::touch_stamp(dirs, saved);
        }
        Ok(ApplyOutcome { issues, diff, applied: true, generation: Some(activated.generation) })
    }

    /// Change the stored host settings with `f` and apply them like the
    /// settings window does (validated generation, then the save).
    pub fn edit(&self, f: impl FnOnce(&mut HostSettings)) -> Result<ApplyOutcome> {
        let host = self.settings();
        let mut value = host.file.value.clone();
        f(&mut value);
        self.set(&store::to_json(&value, &host.file.unknown), true)
    }

    /// Change host settings with `f`, targeting either this host (recording
    /// overrides when following the shared config) or the shared config directly.
    pub fn edit_scoped(&self, scope: EditScope, f: impl Fn(&mut HostSettings)) -> Result<ScopedOutcome> {
        use goatty_config::shared::{self, Signer};
        let host = self.settings();
        let before = host.file.value.clone();
        if scope == EditScope::Shared {
            let (doc, _, trust) = self.shared_doc()?;
            let me = self.device()?.device();
            if doc.member(&me, &trust) != Some(true) {
                anyhow::bail!("this host doesn't follow the shared config (choose that from goatty when you connect); leave out --shared");
            }
            let shared_before = doc.resolve(None, &trust, &before).value;
            let mut shared_after = shared_before.clone();
            f(&mut shared_after);
            let entries =
                self.publish(|doc, trust, hlc, device| shared::shared_entries_in(doc, trust, &shared_before, &shared_after, hlc, device))?;
            let trusted = self.shared_doc()?.2.contains(&me);
            return Ok(ScopedOutcome::Shared { entries, trusted });
        }
        let mut after = before.clone();
        f(&mut after);
        let outcome = self.set(&store::to_json(&after, &host.file.unknown), true)?;
        let captured = self.capture(&before, &after).unwrap_or(0);
        Ok(ScopedOutcome::Host { outcome, captured })
    }

    /// Answer a plugin request (the protocol's `Plugin` message, the GUI).
    /// Installs download: call off the UI thread.
    pub fn plugin_request(&self, req: api::Request) -> Result<api::Reply> {
        let settings = self.settings().value;
        match req {
            api::Request::Catalog { refresh } => {
                let mut cat = self.plugins(|p| Ok(p.catalog(refresh, &settings)))?;
                if cat.issues.iter().any(|i| crate::plugins::missing_plugin_issue(i).is_some()) {
                    // A shared personal plugin for another OS or shell isn't written out here.
                    let shared = self.shared_personal();
                    cat.issues.retain(|i| crate::plugins::missing_plugin_issue(i).is_none_or(|id| shared.get(id) != Some(&false)));
                    let offered: BTreeSet<&str> =
                        cat.available.iter().map(|a| a.id.as_str()).chain(shared.keys().map(String::as_str)).collect();
                    let issues = std::mem::take(&mut cat.issues);
                    cat.issues = issues.into_iter().map(|i| crate::plugins::explain_missing(i, |id| offered.contains(id))).collect();
                }
                Ok(api::Reply::Catalog(cat))
            }
            api::Request::Installed => self.plugins(|p| {
                let (installed, issues) = p.installed(&settings);
                Ok(api::Reply::Installed { installed, issues })
            }),
            api::Request::Plan { id, version } => {
                self.plugins(|p| Ok(api::Reply::Plan(Box::new(p.plan(&p.find(&id, version.as_deref())?, &settings)?))))
            }
            api::Request::Install { id, version, approved } => {
                let c = self.plugins(|p| p.find(&id, version.as_deref()))?;
                Ok(api::Reply::Changed(self.install_plugin(&c, &approved)?))
            }
            api::Request::Uninstall { id } => Ok(api::Reply::Changed(self.uninstall_plugin(&id)?)),
            api::Request::Snippets => self.plugins(|p| Ok(api::Reply::Snippets(crate::snippets::list(p.dirs, &settings)))),
            api::Request::Suggest { owner, snippet, input, values, cwd } => self.plugins(|p| {
                crate::snippets::suggest(p.dirs, &settings, &owner, &snippet, &input, &values, cwd.as_deref()).map(api::Reply::Suggestions)
            }),
            api::Request::CommandSuggest { plugin, command, input, values, cwd } => self.plugins(|p| {
                crate::snippets::suggest_command(p.dirs, &settings, &plugin, &command, &input, &values, cwd.as_deref())
                    .map(api::Reply::Suggestions)
            }),
            api::Request::Installs => Ok(api::Reply::Installs { installs: self.installs.list() }),
            api::Request::CancelInstall { id } => {
                self.installs.cancel(&id)?;
                Ok(api::Reply::Installs { installs: self.installs.list() })
            }
            api::Request::Updates => self.plugins(|p| Ok(api::Reply::Updates { updates: p.updates(true) })),
            api::Request::Reload { id, approved } => {
                let c = self.plugins(|p| p.reload_candidate(&id))?;
                match approved {
                    None => self.plugins(|p| Ok(api::Reply::Plan(Box::new(p.plan(&c, &settings)?)))),
                    Some(approved) => Ok(api::Reply::Changed(self.install_plugin(&c, &approved)?)),
                }
            }
            api::Request::Bundle { id } => self.plugins(|p| Ok(api::Reply::Bundle { bundle: p.bundle(&id)? })),
            api::Request::SetSecret { id, key, value } => self.set_secret(&id, &key, value.as_ref().map(|v| v.0.as_str())),
        }
    }

    /// Keep (or with `None` clear) secret setting `key` of installed plugin
    /// `id` on this host (#625). The shell configuration doesn't change: it
    /// only ever names the secret's file.
    pub fn set_secret(&self, id: &str, key: &str, value: Option<&str>) -> Result<api::Reply> {
        self.plugins(|p| {
            let m = crate::plugins::cmd::installed_manifest_in(p.dirs, id)?;
            match value {
                Some(v) => crate::plugins::secrets::store(p.dirs, &m, key, v)?,
                None => crate::plugins::secrets::clear(p.dirs, &m, key)?,
            }
            log::info!("plugin {id}: secret {key} {}", if value.is_some() { "set" } else { "cleared" });
            Ok(api::Reply::Secret { set: crate::plugins::secrets::is_set(p.dirs, id, key) })
        })
    }

    /// Fetch the plugin registries that are older than a day, when a
    /// plugin from one is installed (goattyd does this now and then, #95).
    pub fn refresh_stale_registries(&self) {
        let _ = self.plugins(|p| {
            p.updates(true);
            Ok(())
        });
    }

    /// Install `c` as approved (`approved`: the plan's digest), enable it,
    /// and build the shell configuration.
    /// The install runs as a job: [`api::Request::Installs`] shows its
    /// progress and [`api::Request::CancelInstall`] stops it.
    pub fn install_plugin(&self, c: &Candidate, approved: &str) -> Result<Changed> {
        let m = &c.manifest;
        self.installs.run(&m.id, &m.name, &m.version, |job| self.install_plugin_with(c, approved, job))
    }

    fn install_plugin_with(&self, c: &Candidate, approved: &str, job: &crate::plugins::jobs::Job) -> Result<Changed> {
        let settings = self.settings().value;
        let plan = self.plugins(|p| p.install_with(c, approved, &settings, job))?;
        let id = plan.id.clone();
        // Someone reviewed it: a shared plugin waiting for that waits no more.
        self.shared_state.lock().unwrap_or_else(|e| e.into_inner()).needs_review.retain(|r| r.id != id);
        let outcome = self.edit(|h| {
            // Dependencies are never built in (those are always there).
            for d in &plan.dependencies {
                h.plugins.entry(d.id.clone()).or_default().enabled = true;
            }
            match c.builtin {
                // Built-in plugins are on by default: keep host.json sparse.
                Some(_) => h.edit_plugin(&id, |p| p.enabled = true),
                None => h.plugins.entry(id).or_default().enabled = true,
            }
        })?;
        let mut verb = match &plan.replaces {
            Some(old) if *old != plan.version => format!("Updated {} from {old} to {}", plan.name, plan.version),
            Some(_) => format!("Reinstalled {} {}", plan.name, plan.version),
            None => format!("Installed {} {}", plan.name, plan.version),
        };
        if !plan.dependencies.is_empty() {
            let deps: Vec<String> = plan.dependencies.iter().map(|d| format!("{} {}", d.name, d.version)).collect();
            verb.push_str(&format!(" with {}, which it needs", deps.join(", ")));
        }
        Ok(changed(verb, &outcome))
    }

    /// Remove a plugin and its settings, and build the shell configuration.
    pub fn uninstall_plugin(&self, id: &str) -> Result<Changed> {
        let (entry, unneeded) = self.plugins(|p| p.uninstall(id))?;
        // Its secrets go with it (#625).
        if let Some(dirs) = self.launcher.dirs()
            && let Err(e) = crate::plugins::secrets::remove_plugin(dirs, id)
        {
            log::warn!("uninstalled {id} but kept its secrets: {e:#}");
        }
        let id = id.to_owned();
        let outcome = self.edit(|h| {
            h.plugins.remove(&id);
        })?;
        let mut c = changed(format!("Uninstalled {id} {}", entry.version), &outcome);
        if !unneeded.is_empty() {
            c.lines.push(format!("Installed only because other plugins needed them, and unused now: {}.", unneeded.join(", ")));
        }
        c.unneeded = unneeded;
        Ok(c)
    }

    pub fn generations(&self) -> Vec<Generation> {
        self.launcher.dirs().map(generation::list).unwrap_or_default()
    }

    /// Remember a managed shell this process started, so
    /// [`reload_shells`](Self::reload_shells) can reach it.
    pub fn track_shell(&self, pid: u32) {
        self.shells.lock().unwrap_or_else(|e| e.into_inner()).insert(pid);
    }

    /// The shell exited.
    pub fn untrack_shell(&self, pid: u32) {
        self.shells.lock().unwrap_or_else(|e| e.into_inner()).remove(&pid);
    }

    /// Ask every tracked managed shell to restart with the active
    /// generation. They get `SIGURG`: the managed zsh reloads at once when
    /// it's idle at an empty prompt, otherwise at its next prompt (and not
    /// at all while it has jobs; it says so instead). `SIGURG` is ignored
    /// by default, so a process that isn't our zsh (the user ran
    /// `exec bash`, or the pid was reused) is unaffected. Returns how many
    /// shells were signaled.
    pub fn reload_shells(&self) -> Result<usize> {
        #[cfg(unix)]
        {
            let mut shells = self.shells.lock().unwrap_or_else(|e| e.into_inner());
            shells.retain(|&pid| {
                let Ok(pid) = libc::pid_t::try_from(pid) else { return false };
                // SAFETY: kill(2) has no memory-safety preconditions; a stale
                // pid at worst gets an ignored-by-default signal.
                unsafe { libc::kill(pid, libc::SIGURG) == 0 }
            });
            log::info!("asked {} managed shell(s) to reload", shells.len());
            Ok(shells.len())
        }
        #[cfg(not(unix))]
        {
            use std::sync::atomic::{AtomicU64, Ordering};
            static SEQ: AtomicU64 = AtomicU64::new(0);
            if let Some(dirs) = self.launcher.dirs() {
                let sentinel = dirs.reload_sentinel();
                if let Some(parent) = sentinel.parent() {
                    std::fs::create_dir_all(parent).with_context(|| format!("create reload sentinel directory {}", parent.display()))?;
                }
                let nanos = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0);
                let seq = SEQ.fetch_add(1, Ordering::Relaxed);
                let token = format!("{nanos}-{seq}\n");
                std::fs::write(&sentinel, token).with_context(|| format!("write reload sentinel {}", sentinel.display()))?;
            }
            let count = self.shells.lock().unwrap_or_else(|e| e.into_inner()).len();
            log::info!("updated reload sentinel for {count} tracked managed shell(s)");
            Ok(count)
        }
    }

    /// Activate generation `to` (default: the previous one) and restore its
    /// settings file.
    pub fn rollback(&self, to: Option<u32>) -> Result<HostSnapshot> {
        let dirs = self.launcher.dirs().context("no $HOME on this host")?;
        let path = self.host_file.as_deref().context("no $HOME on this host")?;
        let g = crate::cmd::rollback_to(dirs, path, to)?;
        *self.settings_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        self.launcher.invalidate_apply_cache();
        log::info!("rolled back to generation {}", g.number);
        Ok(self.snapshot())
    }
}

fn changed(what: String, o: &ApplyOutcome) -> Changed {
    let mut lines = vec![match o.generation {
        Some(g) if !o.diff.is_empty() => {
            format!("{what}. New goatty shells have it (generation {g}); reload running shells to use it there too.")
        }
        _ => format!("{what}."),
    }];
    lines.extend(o.issues.iter().map(|i| format!("⚠ {i}")));
    Changed { lines, generation: o.generation, reload: !o.diff.is_empty(), unneeded: Vec::new() }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::dirs::Dirs;

    #[test]
    fn set_preview_apply_rollback() {
        let tmp = tempfile::tempdir().unwrap();
        let file = tmp.path().join("config/host.json");
        let svc = HostService::new(Launcher::new(Some(Dirs::under(tmp.path())), None), Some(file.clone()));
        assert_eq!(
            svc.snapshot().json,
            format!("{{\n  \"version\": {}\n}}\n", <goatty_config::HostSettings as goatty_config::Document>::VERSION)
        );

        let preview = svc.set(r#"{"prompt": {"two_line": false}}"#, false).unwrap();
        assert!(!preview.applied && !preview.diff.is_empty() && !file.exists());

        let a = svc.set(r#"{"prompt": {"two_line": false}}"#, true).unwrap();
        assert_eq!(a.generation, Some(1));
        assert!(svc.snapshot().json.contains("two_line"));
        let b = svc.set(r#"{"prompt": {"two_line": false}, "history": {"size": 2000}}"#, true).unwrap();
        assert_eq!(b.generation, Some(2));
        let expected_settings = if cfg!(windows) { "settings.ps1" } else { "settings.zsh" };
        assert_eq!(b.diff.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), [expected_settings]);

        let back = svc.rollback(None).unwrap();
        assert_eq!(back.generation, Some(1));
        assert!(!back.json.contains("2000"));
        assert_eq!(svc.generations().len(), 2);
    }

    #[cfg(windows)]
    #[test]
    fn reload_shells_writes_monotonically_changing_sentinel() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let svc = HostService::new(Launcher::new(Some(dirs.clone()), None), Some(dirs.host_file()));
        svc.track_shell(42);
        assert_eq!(svc.reload_shells().unwrap(), 1);
        let first = std::fs::read_to_string(dirs.reload_sentinel()).unwrap();
        assert_eq!(svc.reload_shells().unwrap(), 1);
        let second = std::fs::read_to_string(dirs.reload_sentinel()).unwrap();
        assert_ne!(first, second, "each reload writes a fresh token");
        svc.untrack_shell(42);
        assert_eq!(svc.reload_shells().unwrap(), 0);

        // Sentinel write failure propagates instead of reporting success.
        std::fs::remove_file(dirs.reload_sentinel()).unwrap();
        std::fs::create_dir_all(dirs.reload_sentinel()).unwrap();
        assert!(svc.reload_shells().is_err());
    }

    #[cfg(unix)]
    #[test]
    fn plugin_requests_install_enable_and_uninstall() {
        let w = crate::plugins::tests::world();
        let file = w.tmp.path().join("config/host.json");
        let svc = HostService::new(Launcher::new(Some(w.dirs.clone()), None), Some(file.clone()))
            .with_plugin_sources(Arc::new(w.fetch.clone()), w.sources.clone());

        let api::Reply::Plan(plan) = svc.plugin_request(api::Request::Plan { id: "demo".into(), version: None }).unwrap() else {
            panic!("expected a plan")
        };
        let req = api::Request::Install { id: "demo".into(), version: None, approved: plan.digest.clone() };
        let api::Reply::Changed(c) = svc.plugin_request(req).unwrap() else { panic!("expected a change") };
        assert!(c.lines[0].starts_with("Installed Demo 1.0.0"), "{:?}", c.lines);
        assert!(c.reload);
        // The install's outcome stays listed for a client that lost its reply.
        let api::Reply::Installs { installs } = svc.plugin_request(api::Request::Installs).unwrap() else { panic!() };
        assert!(matches!(&installs[..], [p] if p.id == "demo" && p.step == api::Step::Done(c.clone())), "{installs:?}");
        let e = svc.plugin_request(api::Request::CancelInstall { id: "demo".into() }).unwrap_err();
        assert!(e.to_string().contains("isn't being installed any more"), "{e}");
        let api::Reply::Updates { updates } = svc.plugin_request(api::Request::Updates).unwrap() else { panic!() };
        assert!(updates.is_empty(), "{updates:?}");
        assert!(std::fs::read_to_string(&file).unwrap().contains("\"demo\""), "enabled in host.json");
        let plugins_zsh = std::fs::read_to_string(w.dirs.zsh_dir().join("plugins.zsh")).unwrap();
        assert!(plugins_zsh.contains("alias -- d='demo'"), "{plugins_zsh}");

        // A setting changed through the host settings reaches the generation.
        svc.edit(|h| {
            h.plugins.get_mut("demo").unwrap().settings.insert("loud".into(), "yes".into());
        })
        .map(|o| assert!(o.issues.iter().any(|i| i.contains("plugins.demo.settings.loud")), "{:?}", o.issues))
        .unwrap();

        let api::Reply::Catalog(cat) = svc.plugin_request(api::Request::Catalog { refresh: false }).unwrap() else { panic!() };
        let demo: Vec<_> = cat.installed.iter().filter(|i| !i.builtin).collect();
        assert_eq!(demo.len(), 1);
        assert!(demo[0].enabled);

        let api::Reply::Installed { installed: local_installed, issues } = svc.plugin_request(api::Request::Installed).unwrap() else {
            panic!()
        };
        assert!(issues.is_empty(), "{issues:?}");
        let demo_local: Vec<_> = local_installed.iter().filter(|i| !i.builtin).collect();
        assert_eq!(demo_local.len(), 1);
        assert_eq!(demo_local[0].id, "demo");

        let api::Reply::Changed(c) = svc.plugin_request(api::Request::Uninstall { id: "demo".into() }).unwrap() else { panic!() };
        assert!(c.lines[0].starts_with("Uninstalled demo"));
        assert!(!std::fs::read_to_string(&file).unwrap().contains("\"demo\""));
        assert!(!std::fs::read_to_string(w.dirs.zsh_dir().join("plugins.zsh")).unwrap().contains("alias --"));
    }

    #[cfg(unix)]
    #[test]
    fn installing_a_plugin_enables_what_it_needs_and_uninstalling_offers_it() {
        let w = crate::plugins::tests::world();
        crate::plugins::tests::publish_dependents(&w);
        let file = w.tmp.path().join("config/host.json");
        let svc = HostService::new(Launcher::new(Some(w.dirs.clone()), None), Some(file.clone()))
            .with_plugin_sources(Arc::new(w.fetch.clone()), w.sources.clone());
        let api::Reply::Plan(plan) = svc.plugin_request(api::Request::Plan { id: "top".into(), version: None }).unwrap() else { panic!() };
        // Through the protocol's JSON, as a client sees it.
        let plan: api::Plan = serde_json::from_str(&serde_json::to_string(&plan).unwrap()).unwrap();
        assert_eq!(plan.dependencies.len(), 2);
        let req = api::Request::Install { id: "top".into(), version: None, approved: plan.digest };
        let api::Reply::Changed(c) = svc.plugin_request(req).unwrap() else { panic!() };
        assert!(c.lines[0].starts_with("Installed TOP 1.0.0 with Demo 1.0.0, MID 1.0.0, which it needs"), "{:?}", c.lines);
        let host = svc.settings().value;
        assert!(["demo", "mid", "top"].iter().all(|id| host.plugins.get(*id).is_some_and(|p| p.enabled)), "{:?}", host.plugins);
        assert!(std::fs::read_to_string(w.dirs.zsh_dir().join("plugins.zsh")).unwrap().contains("alias -- d='demo'"));

        let api::Reply::Changed(c) = svc.plugin_request(api::Request::Uninstall { id: "top".into() }).unwrap() else { panic!() };
        assert_eq!(c.unneeded, ["mid", "demo"]);
        assert!(c.lines.iter().any(|l| l.contains("unused now: mid, demo")), "{:?}", c.lines);
    }

    /// A personal plugin written into goatty's plugins folder but not
    /// approved (a `goattyd plugin create` without a terminal) is offered
    /// for review, installs by id or reload, and shows when its folder
    /// changes afterwards (#611).
    #[cfg(unix)]
    #[test]
    fn unapproved_personal_plugin_installs_from_its_folder() {
        use goatty_plugin::personal::{NewScript, scaffold};
        let w = crate::plugins::tests::world();
        let svc = HostService::new(Launcher::new(Some(w.dirs.clone()), None), Some(w.tmp.path().join("config/host.json")))
            .with_plugin_sources(Arc::new(w.fetch.clone()), w.sources.clone());
        let dir = w.dirs.personal_plugins_dir().join("notes");
        let script = NewScript { name: "note".into(), file: "note".into(), text: "#!/bin/sh\necho note\n".into() };
        for (rel, mut text) in scaffold("notes", "My notes", "me", &[script]).unwrap() {
            if rel == "plugin.toml" {
                text.push_str("\n[[setting]]\nid = \"key\"\nlabel = \"Key file\"\ntype = \"path\"\ndefault = \"~/.config/notes/key\"\n");
                text.push_str("\n[[env]]\nname = \"NOTES_KEY_FILE\"\nvalue = \"{key}\"\n");
                text = text.replacen("[permissions]", "[permissions]\nenv = \"where the key file is\"", 1);
            }
            let to = dir.join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, text).unwrap();
        }

        // Offered for review, from "local".
        let cat = svc.plugins(|p| Ok(p.catalog(false, &svc.settings().value))).unwrap();
        let a = cat.available.iter().find(|a| a.id == "notes").expect("offered");
        assert_eq!(a.registry, api::LOCAL_SOURCE);
        assert!(cat.installed.iter().all(|i| i.id != "notes"));

        // The plan by id is the folder's, with `~` expanded in its environment.
        let api::Reply::Plan(plan) = svc.plugin_request(api::Request::Plan { id: "notes".into(), version: None }).unwrap() else {
            panic!("expected a plan")
        };
        let home = Dirs::home_dir().unwrap();
        assert!(plan.env.iter().any(|e| *e == format!("NOTES_KEY_FILE={}/.config/notes/key", home.display())), "{:?}", plan.env);

        // A reload of the not-yet-installed plugin installs it (what goatty's review sends).
        let api::Reply::Plan(plan) = svc.plugin_request(api::Request::Reload { id: "notes".into(), approved: None }).unwrap() else {
            panic!("expected a plan")
        };
        assert_eq!(plan.replaces, None);
        let req = api::Request::Reload { id: "notes".into(), approved: Some(plan.digest.clone()) };
        let api::Reply::Changed(c) = svc.plugin_request(req).unwrap() else { panic!("expected a change") };
        assert!(c.lines[0].starts_with("Installed"), "{:?}", c.lines);
        let installed = |svc: &HostService| {
            let cat = svc.plugins(|p| Ok(p.catalog(false, &svc.settings().value))).unwrap();
            assert!(cat.available.iter().all(|a| a.id != "notes"), "no longer offered once installed");
            cat.installed.into_iter().find(|i| i.id == "notes").expect("installed")
        };
        assert!(!installed(&svc).folder_changed);

        // Edited since: the catalog says so.
        std::fs::write(dir.join("scripts/note"), "#!/bin/sh\necho changed\n").unwrap();
        assert!(installed(&svc).folder_changed);

        // Without a folder, the error says where it looked.
        let e = svc.plugin_request(api::Request::Reload { id: "nothing".into(), approved: None }).unwrap_err();
        assert!(e.to_string().contains("isn't installed, and"), "{e}");
    }

    /// A `secret` setting (#625): the plan lists it, it's set and cleared
    /// through the plugin API into a private file, the shell only gets the
    /// file's path, `host.json` never holds it, and uninstalling removes it.
    #[cfg(unix)]
    #[test]
    fn secret_settings_stay_in_their_own_file() {
        use goatty_plugin::personal::{NewScript, scaffold};
        let w = crate::plugins::tests::world();
        let file = w.tmp.path().join("config/host.json");
        let svc = HostService::new(Launcher::new(Some(w.dirs.clone()), None), Some(file.clone()))
            .with_plugin_sources(Arc::new(w.fetch.clone()), w.sources.clone());
        let dir = w.dirs.personal_plugins_dir().join("up");
        let script = NewScript { name: "up".into(), file: "up".into(), text: "#!/bin/sh\ncat \"$UP_TOKEN_FILE\"\n".into() };
        for (rel, mut text) in scaffold("up", "Upload", "me", &[script]).unwrap() {
            if rel == "plugin.toml" {
                text.push_str("\n[[setting]]\nid = \"token\"\nlabel = \"App password\"\ntype = \"secret\"\n");
                text.push_str("\n[[env]]\nname = \"UP_TOKEN_FILE\"\nvalue = \"{token}\"\n");
                text = text.replacen("[permissions]", "[permissions]\nenv = \"where the password is\"", 1);
            }
            let to = dir.join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, text).unwrap();
        }
        let api::Reply::Plan(plan) = svc.plugin_request(api::Request::Reload { id: "up".into(), approved: None }).unwrap() else {
            panic!("expected a plan")
        };
        assert_eq!(plan.secrets, ["App password"]);
        let req = api::Request::Reload { id: "up".into(), approved: Some(plan.digest.clone()) };
        svc.plugin_request(req).unwrap();

        let path = crate::plugins::secrets::path(&w.dirs, "up", "token");
        let early = std::fs::read_to_string(w.dirs.zsh_dir().join("plugins-early.zsh")).unwrap();
        assert!(
            early.contains(&format!("builtin export UP_TOKEN_FILE={}", goatty_plugin::zsh::quote(&path.display().to_string()))),
            "{early}"
        );
        let status = |svc: &HostService| {
            let api::Reply::Installed { installed, .. } = svc.plugin_request(api::Request::Installed).unwrap() else { panic!() };
            // As a client gets it: the manifest leaves the secret out, `secrets` has it.
            let up: api::Installed =
                serde_json::from_str(&serde_json::to_string(installed.iter().find(|i| i.id == "up").unwrap()).unwrap()).unwrap();
            assert!(up.manifest.settings.is_empty(), "{:?}", up.manifest.settings);
            up.secrets[0].set
        };
        assert!(!status(&svc));

        let set = |value: Option<&str>| api::Request::SetSecret {
            id: "up".into(),
            key: "token".into(),
            value: value.map(|v| api::SecretValue(v.into())),
        };
        assert_eq!(svc.plugin_request(set(Some("hunter2"))).unwrap(), api::Reply::Secret { set: true });
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "hunter2");
        assert!(status(&svc));
        assert!(!std::fs::read_to_string(&file).unwrap().contains("hunter2"));
        // Only settings that are secrets, of installed plugins.
        let e = svc.plugin_request(api::Request::SetSecret { id: "nope".into(), key: "token".into(), value: None }).unwrap_err();
        assert!(e.to_string().contains("isn't installed"), "{e}");
        assert_eq!(svc.plugin_request(set(None)).unwrap(), api::Reply::Secret { set: false });
        assert!(!path.exists());

        svc.plugin_request(set(Some("again"))).unwrap();
        svc.plugin_request(api::Request::Uninstall { id: "up".into() }).unwrap();
        assert!(!path.parent().unwrap().exists(), "its secrets go with it");
    }
}
