//! Which shell a new session runs, and with what environment.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{SystemTime, UNIX_EPOCH};

use anyhow::{Context, Result};
use goatty_config::{Effective, HostSettings, store};

use crate::dirs::Dirs;
use crate::generation::{self, Activated, FileDiff};
use crate::zsh::{self, GeneratedFile, ZshConfig};

/// Metadata stamp of a file for cheap cache invalidation.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileStamp {
    len: u64,
    mtime_secs: u64,
    mtime_nanos: u32,
    #[cfg(unix)]
    ino: u64,
}

impl FileStamp {
    pub(crate) fn of(path: &Path) -> Option<Self> {
        let meta = std::fs::metadata(path).ok()?;
        let dur = meta.modified().ok()?.duration_since(UNIX_EPOCH).ok()?;
        #[cfg(unix)]
        let ino = {
            use std::os::unix::fs::MetadataExt;
            meta.ino()
        };
        Some(Self {
            len: meta.len(),
            mtime_secs: dur.as_secs(),
            mtime_nanos: dur.subsec_nanos(),
            #[cfg(unix)]
            ino,
        })
    }
}

/// Cached result of the last successful [`Launcher::apply`] call.
#[derive(Debug, Clone)]
struct ApplyCache {
    generation: u32,
    settings_json: String,
    value: HostSettings,
    plugins_lock: Option<FileStamp>,
}

/// A shell to spawn: what goattyd and `goatty --local` hand to the PTY.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Launch {
    pub program: String,
    pub args: Vec<String>,
    /// Added to the inherited environment.
    pub env: Vec<(String, String)>,
    /// Runs goatty's managed zsh configuration.
    pub managed: bool,
}

/// Builds [`Launch`]es and the generations behind them.
#[derive(Debug, Clone)]
pub struct Launcher {
    dirs: Option<Dirs>,
    daemon_exe: Option<PathBuf>,
    /// Where imports of the user's shell setup come from.
    import: ImportFrom,
    /// Whether a Nerd Font is installed ([`crate::fonts`]).
    nerd_font: NerdFont,
    /// Last activated generation, to skip re-rendering and re-reading every
    /// generated file on every new session when nothing changed.
    apply_cache: Arc<Mutex<Option<ApplyCache>>>,
    /// Refreshed inherited Windows `PATH` after goatty edits the Windows
    /// Registry, so new sessions see the change without restarting `goattyd`.
    refreshed_windows_path: Arc<Mutex<Option<String>>>,
    /// Cached pre-resolved `GOATTY_RESOLVED_CMDS` payload on Windows so new
    /// PowerShell tabs skip dozens of `Get-Command` PATH/module scans.
    #[cfg(windows)]
    resolved_cmds_cache: Arc<Mutex<Option<ResolvedCmdsCache>>>,
}

#[cfg(windows)]
#[derive(Debug, Clone)]
struct ResolvedCmdsCache {
    effective_path: String,
    commands_key: String,
    bin_stamp: Option<FileStamp>,
    at: std::time::Instant,
    payload: String,
}

/// How [`Launcher`] knows whether a Nerd Font is installed.
#[derive(Debug, Clone, Copy)]
enum NerdFont {
    /// Given: [`Launcher::new`] assumes none, so tests don't depend on the
    /// machine's fonts ([`Launcher::assume_nerd_font`]).
    Given(bool),
    /// Ask fontconfig (goattyd).
    Probe,
}

/// Whose shell [`Launcher`] imports from.
#[derive(Debug, Clone)]
enum ImportFrom {
    /// Nobody's: a launcher built with [`Launcher::new`] (tests, tools)
    /// never runs the developer's real login shell.
    Nobody,
    /// This process's home, login shell and environment (goattyd).
    Env,
    Given(crate::import::Context),
}

impl Launcher {
    /// `dirs`: where the managed environment lives (`None`: no `$HOME`, so
    /// no managed zsh). `daemon_exe`: the goattyd that `goatty-setup` runs.
    /// It imports nobody's shell setup ([`Self::from_env`] and
    /// [`Self::with_import_context`] do).
    pub fn new(dirs: Option<Dirs>, daemon_exe: Option<PathBuf>) -> Self {
        Self {
            dirs,
            daemon_exe,
            import: ImportFrom::Nobody,
            nerd_font: NerdFont::Given(false),
            apply_cache: Arc::default(),
            refreshed_windows_path: Arc::new(Mutex::new(None)),
            #[cfg(windows)]
            resolved_cmds_cache: Arc::new(Mutex::new(None)),
        }
    }

    /// Remember an updated Windows `PATH` after registry edits so new shells
    /// inherit it immediately without restarting `goattyd`.
    pub fn set_refreshed_windows_path(&self, path: String) {
        *self.refreshed_windows_path.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = Some(path);
    }

    /// The refreshed Windows `PATH` if registry edits have been applied in this
    /// process.
    pub fn refreshed_windows_path(&self) -> Option<String> {
        self.refreshed_windows_path.lock().unwrap_or_else(std::sync::PoisonError::into_inner).clone()
    }

    /// Import the user's shell setup from `ctx` instead of this process's
    /// home and environment (tests, sandboxes).
    pub fn with_import_context(mut self, ctx: crate::import::Context) -> Self {
        self.import = ImportFrom::Given(ctx);
        self
    }

    /// Whether a Nerd Font is installed, instead of asking fontconfig
    /// (tests, sandboxes).
    pub fn assume_nerd_font(mut self, installed: bool) -> Self {
        self.nerd_font = NerdFont::Given(installed);
        self
    }

    /// Where the user's shell setup is imported from (`None` without
    /// `$HOME`, or for a launcher that imports nothing).
    pub fn import_context(&self) -> Option<crate::import::Context> {
        match &self.import {
            ImportFrom::Given(c) => Some(c.clone()),
            ImportFrom::Env => crate::import::Context::from_env(&self.dirs.as_ref()?.zsh_dir()),
            ImportFrom::Nobody => None,
        }
    }

    /// Bring the import of the user's shell setup up to date, if it's on
    /// (may run their shell: call off the UI thread).
    pub fn prepare_import(&self, settings: &HostSettings) {
        if !settings.shell.import.enabled {
            return;
        }
        let (Some(dirs), Some(ctx)) = (&self.dirs, self.import_context()) else { return };
        match crate::import::prepare(dirs, settings, &ctx) {
            Ok(p) => log::debug!("import: {p:?}"),
            Err(e) => log::warn!("import: {e:#}"),
        }
    }

    /// The user's dirs, importing their shell setup from this process's
    /// environment.
    pub fn from_env(daemon_exe: Option<PathBuf>) -> Self {
        Self { import: ImportFrom::Env, nerd_font: NerdFont::Probe, ..Self::new(Dirs::from_env(), daemon_exe) }
    }

    pub fn dirs(&self) -> Option<&Dirs> {
        self.dirs.as_ref()
    }

    /// The goattyd that `goatty-setup` and coding agents' session hooks run.
    pub fn daemon_exe(&self) -> Option<&Path> {
        self.daemon_exe.as_deref()
    }

    fn render(&self, dirs: &Dirs, settings: &HostSettings) -> Vec<GeneratedFile> {
        let (plugins, _) = crate::plugins::active(dirs, settings);
        if cfg!(windows) {
            crate::powershell::render(&crate::powershell::PowerShellConfig {
                settings,
                dirs,
                daemon_exe: self.daemon_exe.as_deref(),
                plugins: &plugins,
            })
        } else {
            let mut starship_toml = None;
            let nerd_font = settings.prompt.elsewhere() == goatty_config::IconsElsewhere::Auto
                && match self.nerd_font {
                    NerdFont::Given(b) => b,
                    NerdFont::Probe => {
                        let rendered = crate::starship::render(settings);
                        let found = crate::fonts::installed_for_cached(Some(&dirs.cache), &rendered).unwrap_or(false);
                        starship_toml = Some(rendered);
                        found
                    }
                };
            zsh::render_with_starship(
                &ZshConfig { settings, dirs, daemon_exe: self.daemon_exe.as_deref(), plugins: &plugins, nerd_font },
                starship_toml,
            )
        }
    }

    fn apply_cached(&self, dirs: &Dirs, host: &Effective<HostSettings>, settings_json: &str) -> Option<Activated> {
        let active = generation::current(dirs)?;
        let plugins_lock = FileStamp::of(&dirs.installed_dir().join("lock.json"));
        let cache = self.apply_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
        let c = cache.as_ref()?;
        if c.generation == active && c.plugins_lock == plugins_lock && c.settings_json == settings_json && c.value == host.value {
            let entry = if cfg!(windows) { dirs.pwsh_dir().join("init.ps1") } else { dirs.zsh_dir().join(".zshrc") };
            if entry.is_file() {
                return Some(Activated { generation: active, created: false });
            }
        }
        None
    }

    /// Build and activate the generation for `host` (a no-op when the
    /// active one matches). The snapshot stored with it is the file's
    /// settings, without environment overrides, so a rollback restores
    /// exactly what was saved.
    pub fn apply(&self, host: &Effective<HostSettings>) -> Result<Activated> {
        let dirs = self.dirs.as_ref().context("no home directory")?;
        let settings_json = store::to_json(&host.file.value, &host.file.unknown);
        if let Some(hit) = self.apply_cached(dirs, host, &settings_json) {
            return Ok(hit);
        }
        let files = self.render(dirs, &host.value);
        let activated = generation::activate(dirs, &files, &settings_json)?;
        let plugins_lock = FileStamp::of(&dirs.installed_dir().join("lock.json"));
        *self.apply_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(ApplyCache { generation: activated.generation, settings_json, value: host.value.clone(), plugins_lock });
        Ok(activated)
    }

    /// Drop the in-memory generation cache (e.g. after a rollback or plugin change).
    pub(crate) fn invalidate_apply_cache(&self) {
        *self.apply_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner) = None;
    }

    /// Bring both the active generation and the shell import up to date,
    /// overlapping them on separate threads when a generation build or check
    /// is needed.
    fn apply_and_import(&self, host: &Effective<HostSettings>) -> Result<Activated> {
        if let Some(dirs) = &self.dirs {
            let settings_json = store::to_json(&host.file.value, &host.file.unknown);
            if let Some(hit) = self.apply_cached(dirs, host, &settings_json) {
                self.prepare_import(&host.value);
                return Ok(hit);
            }
        }
        if !host.value.shell.import.enabled || self.dirs.is_none() {
            return self.apply(host);
        }
        std::thread::scope(|s| {
            let import_handle = s.spawn(|| self.prepare_import(&host.value));
            let built = self.apply(host);
            let _ = import_handle.join();
            built
        })
    }

    /// Pre-warm the shell import and fontconfig probe in the background (daemon
    /// startup), so the first session does not wait for either, without
    /// creating a generation before the first session or settings apply.
    pub fn warm(&self, host: &Effective<HostSettings>) {
        let Some(dirs) = &self.dirs else { return };
        let probe_fonts = !cfg!(windows)
            && host.value.shell.managed
            && host.value.prompt.elsewhere() == goatty_config::IconsElsewhere::Auto
            && matches!(self.nerd_font, NerdFont::Probe);
        if probe_fonts && host.value.shell.import.enabled {
            std::thread::scope(|s| {
                let font_handle = s.spawn(|| {
                    let rendered = crate::starship::render(&host.value);
                    let _ = crate::fonts::installed_for_in(Some(&dirs.cache), &rendered);
                });
                self.prepare_import(&host.value);
                let _ = font_handle.join();
            });
        } else {
            if probe_fonts {
                let rendered = crate::starship::render(&host.value);
                let _ = crate::fonts::installed_for_in(Some(&dirs.cache), &rendered);
            }
            self.prepare_import(&host.value);
        }
    }

    /// How the generated files would change if `settings` were applied.
    pub fn preview(&self, settings: &HostSettings) -> Vec<FileDiff> {
        match &self.dirs {
            Some(dirs) => generation::diff(dirs, &self.render(dirs, settings)),
            None => Vec::new(),
        }
    }

    /// The login shell for a new session. zsh (on Unix) or PowerShell (on
    /// Windows) gets goatty's managed configuration when `shell.managed` is on:
    /// the generation for these settings is built if needed. If that fails
    /// (say, validation), the last good generation is used, and with none, a
    /// plain shell. Other shells start as they are.
    pub fn launch(&self, host: &Effective<HostSettings>) -> Launch {
        let shell = &host.value.shell;
        let program = resolve_program(shell.program.as_deref());
        let args = if cfg!(windows) && !is_zsh(&program) { Vec::new() } else { vec!["-l".into()] };
        let mut launch = Launch { program, args, env: Vec::new(), managed: false };
        #[cfg(windows)]
        {
            if let Some(refreshed) = self.refreshed_windows_path() {
                launch.env.push(("PATH".into(), refreshed));
            }
            if !(shell.managed && is_powershell(&launch.program)) {
                return launch;
            }
            let Some(dirs) = &self.dirs else {
                log::warn!("no user profile directory: starting plain PowerShell");
                return launch;
            };
            let started = SystemTime::now();
            if let Err(e) = self.apply_and_import(host) {
                log::warn!("couldn't build the PowerShell configuration: {e:#}");
            }
            touch_stamp(dirs, started);
            let init = dirs.pwsh_dir().join("init.ps1");
            if !init.is_file() {
                log::warn!("no usable PowerShell configuration generation: starting plain PowerShell");
                return launch;
            }
            let dot_cmd = format!(". {}", goatty_plugin::powershell::quote(&init.to_string_lossy()));
            launch.args = vec![
                "-NoLogo".into(),
                "-NoProfile".into(),
                "-ExecutionPolicy".into(),
                "RemoteSigned".into(),
                "-NoExit".into(),
                "-Command".into(),
                dot_cmd,
            ];
            let base_path = self.refreshed_windows_path().or_else(|| std::env::var("PATH").ok()).unwrap_or_default();
            if let Some(payload) = self.resolve_windows_startup_cmds(dirs, &host.value, &base_path) {
                launch.env.push(("GOATTY_RESOLVED_CMDS".into(), payload));
            }
            launch.managed = true;
            launch
        }
        #[cfg(not(windows))]
        {
            if !(shell.managed && is_zsh(&launch.program)) {
                return launch;
            }
            let Some(dirs) = &self.dirs else {
                log::warn!("no $HOME: starting plain zsh");
                return launch;
            };
            let started = SystemTime::now();
            if let Err(e) = self.apply_and_import(host) {
                log::warn!("couldn't build the shell configuration: {e:#}");
            }
            touch_stamp(dirs, started);
            if !dirs.zsh_dir().join(".zshrc").is_file() {
                log::warn!("no usable shell configuration generation: starting plain zsh");
                return launch;
            }
            let zdotdir = dirs.zsh_dir();
            launch.env.push(("ZDOTDIR".to_owned(), zdotdir.to_string_lossy().into_owned()));
            // The user's own ZDOTDIR, for .zshenv to put back. Ignore our own
            // (a daemon started from inside a goatty shell mid-startup).
            if let Some(orig) = std::env::var_os("ZDOTDIR").filter(|o| Path::new(o) != zdotdir) {
                launch.env.push(("GOATTY_ORIG_ZDOTDIR".to_owned(), orig.to_string_lossy().into_owned()));
            }
            launch.managed = true;
            launch
        }
    }

    /// Bring the configuration and the import of the user's shell setup up
    /// to date, as a new session would, and note when
    /// ([`Dirs::refresh_stamp`]): `goattyd shell refresh`, which shells
    /// outside goatty ask for when a startup file changed
    /// ([`crate::everywhere`]). `started`: taken before `host` was read, so
    /// a change to `host.json` after that still counts as newer. May run the
    /// user's shell: off the UI thread.
    pub fn refresh(&self, host: &Effective<HostSettings>, started: SystemTime) -> Result<()> {
        let dirs = self.dirs.as_ref().context("no home directory on this host, so goatty has nowhere to keep its shell environment")?;
        // Also with goatty's managed shell off: entry script then says so.
        let built = self.apply_and_import(host).map(|_| ());
        touch_stamp(dirs, started);
        built
    }

    /// Launch a direct program (`argv`, no shell) using this host's managed
    /// `PATH` (imported folders, daemon `PATH`, `shell.path`, and goatty
    /// plugin binaries in `bin/`), imported shell variables, and active
    /// plugins' environment/config variables (#241).
    pub fn launch_command(&self, host: &Effective<HostSettings>, argv: Vec<String>, cwd: Option<&str>) -> Result<Launch> {
        self.launch_command_from(host, argv, cwd, None)
    }

    /// [`Self::launch_command`] for a caller with a `PATH` of its own
    /// (`goatty -e`, handed to a goatty that runs already): `caller_path`
    /// stands in for this process's.
    pub fn launch_command_from(
        &self,
        host: &Effective<HostSettings>,
        mut argv: Vec<String>,
        cwd: Option<&str>,
        caller_path: Option<&str>,
    ) -> Result<Launch> {
        anyhow::ensure!(!argv.is_empty(), "nothing to run");
        let raw_program = argv.remove(0);
        let mut env_map = std::collections::BTreeMap::<String, String>::new();
        let (path, has_dirs) = match &self.dirs {
            Some(dirs) => {
                let settings = &host.value;
                if settings.shell.import.enabled {
                    let record = crate::import::Record::load(dirs);
                    if let Some(h) = &record.harvest {
                        for var in &h.vars {
                            if var.name == "PATH"
                                || var.name == "ZDOTDIR"
                                || var.name.starts_with("GOATTY_")
                                || settings.shell.import.skip_vars.iter().any(|s| s == &var.name)
                            {
                                continue;
                            }
                            env_map.insert(var.name.clone(), var.value.clone());
                        }
                    }
                }
                let (plugins, _) = crate::plugins::active(dirs, settings);
                let needs_gen = plugins.iter().any(|a| a.manifest.files.iter().any(|f| f.env.is_some()));
                let entry_file = if cfg!(windows) { dirs.pwsh_dir().join("init.ps1") } else { dirs.zsh_dir().join(".zshrc") };
                if needs_gen && !entry_file.is_file() {
                    let _ = self.apply(host);
                }
                let home = Dirs::home_dir().map(|h| h.to_string_lossy().into_owned());
                for a in &plugins {
                    let mut values = a.values.clone();
                    if cfg!(windows) {
                        goatty_plugin::powershell::expand_home(&a.manifest, &mut values, home.as_deref());
                    } else {
                        goatty_plugin::zsh::expand_home(&a.manifest, &mut values, home.as_deref());
                    }
                    for e in a.manifest.env.iter().filter(|e| goatty_plugin::manifest::applies(&e.when, &values)) {
                        let v = goatty_plugin::template::expand_inline(&e.value, &a.manifest, &values, None);
                        if !v.is_empty() {
                            env_map.insert(e.name.clone(), v);
                        }
                    }
                    for f in a.manifest.files.iter().filter(|f| goatty_plugin::manifest::applies(&f.when, &values)) {
                        if let Some(var) = &f.env {
                            let file_path = dirs.shell_dir().join("plugins").join(&a.manifest.id).join(&f.name);
                            if file_path.is_file() {
                                env_map.insert(var.clone(), file_path.to_string_lossy().into_owned());
                            }
                        }
                    }
                }
                let base = caller_path.map(str::to_owned).or_else(|| self.refreshed_windows_path()).or_else(|| std::env::var("PATH").ok());
                let managed = crate::snippets::managed_path_with(dirs, settings, base.as_deref());
                env_map.insert("PATH".into(), managed.clone());
                (managed, true)
            }
            None => (caller_path.map(str::to_owned).or_else(|| std::env::var("PATH").ok()).unwrap_or_default(), false),
        };
        let resolved = crate::snippets::find_in_with_cwd(&path, &raw_program, cwd)
            .with_context(|| format!("{raw_program:?} isn't installed on this host (not found on PATH)"))?;
        let env = if has_dirs { env_map.into_iter().collect() } else { Vec::new() };
        if cfg!(windows) && crate::snippets::is_ps1(&resolved) {
            // A plugin's script (`gw.ps1`, #655), in a pane of its own.
            let (program, args) = powershell_script(host.value.shell.program.as_deref(), &resolved, &argv, true)?;
            return Ok(Launch { program, args, env, managed: false });
        }
        Ok(Launch { program: resolved.to_string_lossy().into_owned(), args: argv, env, managed: false })
    }

    /// Pre-resolve the commands that managed PowerShell startup checks
    /// (`goattyd`, `icat`, fzf helpers, and active plugins' commands) against
    /// the exact effective `PATH` that `init.ps1` constructs, returning the
    /// `GOATTY_RESOLVED_CMDS` payload (`<effective_path>\nname=path\n...`).
    #[cfg(windows)]
    fn resolve_windows_startup_cmds(&self, dirs: &Dirs, settings: &HostSettings, base_path: &str) -> Option<String> {
        let effective_path = build_windows_init_path(dirs, settings, base_path);
        let (plugins, _) = crate::plugins::active(dirs, settings);
        let mut names: Vec<String> =
            ["goattyd", "icat", "fzf", "fd", "fdfind", "rg", "bat", "batcat", "eza", "starship"].into_iter().map(str::to_owned).collect();
        for a in &plugins {
            for p in a.manifest.packages.iter().filter(|p| p.applies_to_shell("powershell")) {
                for b in &p.bin {
                    names.push(goatty_plugin::manifest::command_name(b).to_owned());
                }
            }
            names.extend(a.manifest.requires.commands.iter().cloned());
            names.extend(a.manifest.requires.optional.iter().cloned());
            names.extend(a.manifest.scripts.iter().map(|s| s.name.clone()));
        }
        names.sort_unstable_by_key(|s| s.to_ascii_lowercase());
        names.dedup_by(|a, b| a.eq_ignore_ascii_case(b));

        let commands_key = names.join("\0");
        let bin_stamp = FileStamp::of(&dirs.bin_dir());
        {
            let guard = self.resolved_cmds_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(c) = guard.as_ref()
                && c.effective_path == effective_path
                && c.commands_key == commands_key
                && c.bin_stamp == bin_stamp
                && c.at.elapsed() < std::time::Duration::from_secs(5)
            {
                return Some(c.payload.clone());
            }
        }

        // As `_goatty_which` looks: a `.ps1` (plugins' scripts) first, as
        // PowerShell runs one by name (#655), then `PATHEXT`.
        let mut exts: Vec<String> = vec![".ps1".into()];
        for e in std::env::var("PATHEXT").unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into()).split(';').map(str::trim) {
            let e = e.to_ascii_lowercase();
            if !e.is_empty() && !exts.contains(&e) {
                exts.push(e);
            }
        }
        let search_dirs: Vec<PathBuf> = effective_path
            .split(';')
            .map(|d| d.trim().trim_matches('"'))
            .filter(|d| !d.is_empty())
            .map(PathBuf::from)
            .filter(|d| d.is_dir())
            .collect();

        let mut payload = String::with_capacity(effective_path.len() + names.len() * 48);
        payload.push_str(&effective_path);
        for name in &names {
            if name.contains(['\r', '\n', '=']) {
                continue;
            }
            let found = resolve_in_dirs(&search_dirs, &exts, name);
            payload.push('\n');
            payload.push_str(name);
            payload.push('=');
            if let Some(p) = found {
                payload.push_str(&p);
            }
        }

        *self.resolved_cmds_cache.lock().unwrap_or_else(std::sync::PoisonError::into_inner) =
            Some(ResolvedCmdsCache { effective_path, commands_key, bin_stamp, at: std::time::Instant::now(), payload: payload.clone() });
        Some(payload)
    }
}

#[cfg(windows)]
fn append_windows_path_dir(path: &mut String, raw_dir: &str, home: Option<&Path>) {
    if raw_dir.trim().is_empty() {
        return;
    }
    let dir = if raw_dir == "~" {
        match home {
            Some(h) => h.to_string_lossy().into_owned(),
            None => raw_dir.to_owned(),
        }
    } else if let Some(rest) = raw_dir.strip_prefix("~/").or_else(|| raw_dir.strip_prefix(r"~\")) {
        match home {
            Some(h) => h.join(rest).to_string_lossy().into_owned(),
            None => raw_dir.to_owned(),
        }
    } else {
        raw_dir.to_owned()
    };
    if !Path::new(&dir).is_dir() {
        return;
    }
    let norm = dir.trim_end_matches(['\\', '/']);
    if !path.is_empty() && path.split(';').any(|p| p.trim_end_matches(['\\', '/']).eq_ignore_ascii_case(norm)) {
        return;
    }
    if !path.is_empty() {
        path.push(';');
    }
    path.push_str(&dir);
}

#[cfg(windows)]
fn build_windows_init_path(dirs: &Dirs, settings: &HostSettings, base_path: &str) -> String {
    let home = Dirs::home_dir();
    let mut path = base_path.to_owned();
    if settings.shell.import.enabled && !settings.shell.import.skip_vars.iter().any(|v| v.eq_ignore_ascii_case("PATH")) {
        let record = crate::import::Record::load(dirs);
        if let Some(h) = &record.harvest {
            for d in h.added_path() {
                append_windows_path_dir(&mut path, d, home.as_deref());
            }
        }
    }
    for d in &settings.shell.path {
        append_windows_path_dir(&mut path, d, home.as_deref());
    }
    let bin = dirs.bin_dir().to_string_lossy().into_owned();
    if !bin.is_empty() {
        let norm = bin.trim_end_matches(['\\', '/']);
        if !path.split(';').any(|p| p.trim_end_matches(['\\', '/']).eq_ignore_ascii_case(norm)) {
            if !path.is_empty() {
                path.push(';');
            }
            path.push_str(&bin);
        }
    }
    // Plugins' scripts (#564), as init.ps1 adds them (when there are any).
    append_windows_path_dir(&mut path, &dirs.pwsh_dir().join(crate::zsh::SCRIPTS_DIR).to_string_lossy(), home.as_deref());
    path
}

#[cfg(windows)]
fn resolve_in_dirs(dirs: &[PathBuf], exts: &[String], bin: &str) -> Option<String> {
    let has_ext = Path::new(bin).extension().is_some();
    for dir in dirs {
        if has_ext {
            let direct = dir.join(bin);
            if direct.is_file() {
                return Some(direct.to_string_lossy().into_owned());
            }
        }
        for ext in exts {
            let candidate = dir.join(format!("{bin}{ext}"));
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
    }
    None
}

/// Note that the configuration and the import were current as of `at`
/// (the check's start, so a file changed while it ran still counts as newer).
pub(crate) fn touch_stamp(dirs: &Dirs, at: SystemTime) {
    let path = dirs.refresh_stamp();
    let touched = path
        .parent()
        .map_or(Ok(()), std::fs::create_dir_all)
        .and_then(|()| std::fs::File::options().create(true).truncate(false).write(true).open(&path))
        .and_then(|f| f.set_modified(at));
    if let Err(e) = touched {
        log::warn!("couldn't note the shell refresh in {}: {e}", path.display());
    }
}

/// Find PowerShell on this host: PowerShell 7 (`pwsh.exe`) first, then
/// Windows PowerShell 5.1 (`powershell.exe`). On non-Windows hosts checks
/// `pwsh` on PATH.
pub fn find_powershell() -> Option<String> {
    #[cfg(windows)]
    {
        if let Some(p) = which("pwsh.exe") {
            return Some(p);
        }
        for env_var in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(pf) = std::env::var_os(env_var) {
                let candidate = PathBuf::from(pf).join("PowerShell").join("7").join("pwsh.exe");
                if candidate.is_file() {
                    return Some(candidate.to_string_lossy().into_owned());
                }
            }
        }
        if let Some(p) = which("powershell.exe") {
            return Some(p);
        }
        if let Some(root) = std::env::var_os("SystemRoot") {
            let candidate = PathBuf::from(root).join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe");
            if candidate.is_file() {
                return Some(candidate.to_string_lossy().into_owned());
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        which("pwsh")
    }
}

/// `program` if given; on Unix, else zsh if installed, else `$SHELL`, else `/bin/sh`;
/// on Windows, else `pwsh.exe`, else `powershell.exe`, else `%COMSPEC%` / `cmd.exe`.
pub fn resolve_program(program: Option<&str>) -> String {
    if let Some(p) = program.filter(|p| !p.is_empty()) {
        return p.to_owned();
    }
    #[cfg(windows)]
    {
        find_powershell().or_else(|| std::env::var("COMSPEC").ok().filter(|s| !s.is_empty())).unwrap_or_else(|| "cmd.exe".into())
    }
    #[cfg(not(windows))]
    {
        which("zsh").or_else(|| std::env::var("SHELL").ok().filter(|s| !s.is_empty())).unwrap_or_else(|| "/bin/sh".into())
    }
}

/// The program and arguments that run the PowerShell script `script` with
/// `args` outside a shell, as goatty's PowerShell sessions would run it by
/// name: a plugin's `.ps1` from `bin/` as a list source or a palette
/// command in a pane of its own (#655). It's `shell.program` when that is a
/// PowerShell, else the one [`find_powershell`] finds, with the execution
/// policy goatty's sessions get. `interactive`: in a terminal, so it may
/// ask for input.
pub fn powershell_script(shell_program: Option<&str>, script: &Path, args: &[String], interactive: bool) -> Result<(String, Vec<String>)> {
    let configured = shell_program
        .map(str::trim)
        .filter(|p| !p.is_empty() && is_powershell(p))
        .and_then(|p| if p.contains(['/', '\\']) { Path::new(p).is_file().then(|| p.to_owned()) } else { which(p) });
    let program = configured
        .or_else(find_powershell)
        .with_context(|| format!("{} is a PowerShell script, and PowerShell isn't installed here", script.display()))?;
    let mut out: Vec<String> = vec!["-NoLogo".into(), "-NoProfile".into()];
    if !interactive {
        out.push("-NonInteractive".into());
    }
    out.extend(["-ExecutionPolicy".into(), "RemoteSigned".into(), "-File".into(), script.to_string_lossy().into_owned()]);
    out.extend(args.iter().cloned());
    Ok((program, out))
}

/// `shell.program` names a shell that isn't on this host: new sessions
/// would fail to start. `None` (the default shell) is always fine.
pub fn program_issue(program: Option<&str>) -> Option<goatty_config::Issue> {
    let p = program.map(str::trim).filter(|p| !p.is_empty())?;
    let is_path = p.contains('/') || (cfg!(windows) && p.contains('\\'));
    let found = if is_path { Path::new(p).is_file() } else { which(p).is_some() };
    (!found).then(|| goatty_config::Issue::new("shell.program", format!("{p:?} isn't installed on this host; new sessions won't start")))
}

pub fn is_zsh(program: &str) -> bool {
    Path::new(program).file_name().is_some_and(|n| n == "zsh")
}

/// Whether `program` is PowerShell (`pwsh`, `pwsh.exe`, `powershell`, or
/// `powershell.exe`, matched case-insensitively on the basename).
pub fn is_powershell(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    matches!(name.to_ascii_lowercase().as_str(), "pwsh" | "pwsh.exe" | "powershell" | "powershell.exe")
}

/// Whether `program` is legacy Windows PowerShell 5.1 (`powershell` / `powershell.exe`).
pub fn is_windows_powershell(program: &str) -> bool {
    let name = program.rsplit(['/', '\\']).next().unwrap_or(program);
    matches!(name.to_ascii_lowercase().as_str(), "powershell" | "powershell.exe")
}

/// Whether `program` is the shell managed by goatty on this host (`zsh` on
/// Unix, PowerShell on Windows).
pub fn is_managed_shell(program: &str) -> bool {
    if cfg!(windows) { is_powershell(program) } else { is_zsh(program) }
}

/// How to install zsh on this host, as a sentence for when it's missing:
/// "Install it with `sudo pacman -S zsh`." goatty only names the command
/// and never runs it.
pub fn zsh_install_hint() -> String {
    match zsh_install_command() {
        Some(c @ "programs.zsh.enable = true;") => format!("Enable it with `{c}` in your NixOS configuration."),
        Some(c) => format!("Install it with `{c}`."),
        None => "Install it with your package manager.".into(),
    }
}

/// The command that installs zsh on this host (on NixOS, the configuration
/// line), for the `os-release` of this system. `None`: goatty doesn't know
/// its package manager.
pub fn zsh_install_command() -> Option<&'static str> {
    if cfg!(target_os = "macos") {
        return Some("brew install zsh");
    }
    if !cfg!(target_os = "linux") {
        return None;
    }
    let release =
        std::fs::read_to_string("/etc/os-release").or_else(|_| std::fs::read_to_string("/usr/lib/os-release")).unwrap_or_default();
    zsh_install_command_for(&release)
}

/// The command that installs zsh, for the contents of an `os-release` file: `ID`
/// first, then each of `ID_LIKE`.
fn zsh_install_command_for(os_release: &str) -> Option<&'static str> {
    let field = |key: &str| {
        os_release.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=')).map(|v| v.trim().trim_matches(['"', '\'']).to_owned())
    };
    let ids = field("ID").into_iter().chain(field("ID_LIKE").unwrap_or_default().split_whitespace().map(str::to_owned).collect::<Vec<_>>());
    ids.map(|id| id.to_ascii_lowercase()).find_map(|id| {
        Some(match id.as_str() {
            "arch" => "sudo pacman -S zsh",
            "debian" | "ubuntu" => "sudo apt install zsh",
            "fedora" | "rhel" | "centos" => "sudo dnf install zsh",
            "suse" | "opensuse" => "sudo zypper install zsh",
            "alpine" => "sudo apk add zsh",
            "void" => "sudo xbps-install zsh",
            "gentoo" => "sudo emerge app-shells/zsh",
            "nixos" => "programs.zsh.enable = true;",
            _ if id.starts_with("opensuse") => "sudo zypper install zsh",
            _ => return None,
        })
    })
}

/// First `bin` in `$PATH`.
pub fn which(bin: &str) -> Option<String> {
    let path = std::env::var_os("PATH")?;
    #[cfg(windows)]
    {
        let has_ext = Path::new(bin).extension().is_some();
        let exts: Vec<String> = if has_ext {
            Vec::new()
        } else {
            std::env::var("PATHEXT")
                .unwrap_or_else(|_| ".COM;.EXE;.BAT;.CMD".into())
                .split(';')
                .filter(|e| !e.is_empty())
                .map(|e| e.to_ascii_lowercase())
                .collect()
        };
        for dir in std::env::split_paths(&path) {
            let direct = dir.join(bin);
            if direct.is_file() {
                return Some(direct.to_string_lossy().into_owned());
            }
            for ext in &exts {
                let candidate = dir.join(format!("{bin}{ext}"));
                if candidate.is_file() {
                    return Some(candidate.to_string_lossy().into_owned());
                }
            }
        }
        None
    }
    #[cfg(not(windows))]
    {
        std::env::split_paths(&path).map(|d| d.join(bin)).find(|p| p.is_file()).map(|p| p.to_string_lossy().into_owned())
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn ps1_scripts_run_with_the_configured_powershell() {
        let tmp = tempfile::tempdir().unwrap();
        let pwsh = tmp.path().join("pwsh.exe");
        std::fs::write(&pwsh, "").unwrap();
        let pwsh = pwsh.to_string_lossy().into_owned();
        let script = tmp.path().join("gw.ps1");
        let args = vec!["build".to_string(), "-p".to_string()];
        let (program, argv) = super::powershell_script(Some(&pwsh), &script, &args, false).unwrap();
        assert_eq!(program, pwsh);
        let s = script.to_string_lossy().into_owned();
        assert_eq!(
            argv,
            ["-NoLogo", "-NoProfile", "-NonInteractive", "-ExecutionPolicy", "RemoteSigned", "-File", s.as_str(), "build", "-p"]
        );
        let (_, argv) = super::powershell_script(Some(&pwsh), &script, &args, true).unwrap();
        assert!(!argv.iter().any(|a| a == "-NonInteractive"), "a pane may ask: {argv:?}");
    }

    #[test]
    fn zsh_install_command_follows_os_release() {
        let f = super::zsh_install_command_for;
        assert_eq!(f("NAME=\"CachyOS Linux\"\nID=cachyos\nID_LIKE=arch\n"), Some("sudo pacman -S zsh"));
        assert_eq!(f("ID=ubuntu\nID_LIKE=debian\n"), Some("sudo apt install zsh"));
        assert_eq!(f("ID=\"rocky\"\nID_LIKE=\"rhel centos fedora\"\n"), Some("sudo dnf install zsh"));
        assert_eq!(f("ID=\"opensuse-tumbleweed\"\nID_LIKE=\"opensuse suse\"\n"), Some("sudo zypper install zsh"));
        assert_eq!(f("ID=alpine\n"), Some("sudo apk add zsh"));
        assert_eq!(f("VERSION_ID=1\n"), None);
        assert_eq!(f("ID=plan9\n"), None);
    }

    use super::*;

    fn host(program: &str) -> HostSettings {
        let mut h = HostSettings::default();
        h.shell.program = Some(program.into());
        h
    }

    #[test]
    fn missing_programs_are_reported() {
        assert!(program_issue(None).is_none());
        assert!(program_issue(Some(" ")).is_none());
        if cfg!(windows) {
            assert!(program_issue(Some("cmd.exe")).is_none(), "found on PATH");
            assert_eq!(program_issue(Some(r"C:\nonexistent\fish.exe")).unwrap().path, "shell.program");
        } else {
            assert!(program_issue(Some("/bin/sh")).is_none());
            assert!(program_issue(Some("sh")).is_none(), "found on PATH");
            assert_eq!(program_issue(Some("/nonexistent/fish")).unwrap().path, "shell.program");
        }
        assert!(program_issue(Some("goatty-no-such-shell")).is_some());
    }

    #[test]
    fn zsh_and_powershell_detection() {
        assert!(is_zsh("/usr/bin/zsh"));
        assert!(is_zsh("zsh"));
        assert!(!is_zsh("/bin/zsh5"));
        assert!(!is_zsh("/bin/bash"));

        assert!(is_powershell("pwsh"));
        assert!(is_powershell("pwsh.exe"));
        assert!(is_powershell(r"C:\Program Files\PowerShell\7\PWSH.EXE"));
        assert!(is_powershell(r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe"));
        assert!(is_windows_powershell("powershell.exe"));
        assert!(!is_windows_powershell("pwsh.exe"));
        assert!(!is_powershell("cmd.exe"));
        assert!(!is_powershell("/bin/bash"));
    }

    #[test]
    fn unmanaged_shells_start_plain() {
        let tmp = tempfile::tempdir().unwrap();
        let l = Launcher::new(Some(Dirs::under(tmp.path())), None);
        if cfg!(windows) {
            let launch = l.launch(&Effective::plain(host("cmd.exe")));
            assert_eq!(launch, Launch { program: "cmd.exe".into(), args: vec![], env: vec![], managed: false });
        } else {
            let launch = l.launch(&Effective::plain(host("/bin/sh")));
            assert_eq!(launch, Launch { program: "/bin/sh".into(), args: vec!["-l".into()], env: vec![], managed: false });
        }
        assert!(!tmp.path().join("data").exists(), "nothing written for other shells");
    }

    #[cfg(unix)]
    #[test]
    fn managed_zsh_uses_the_current_generation() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let l = Launcher::new(Some(dirs.clone()), None);
        let mut h = Effective::plain(host("/usr/bin/zsh"));
        let launch = l.launch(&h);
        assert!(launch.managed);
        assert_eq!(launch.env[0], ("ZDOTDIR".into(), dirs.zsh_dir().to_string_lossy().into_owned()));
        assert!(dirs.zsh_dir().join(".zshrc").is_file());
        assert_eq!(generation::current(&dirs), Some(1));

        // Same settings: same generation. Changed: preview shows it, the next launch builds it.
        l.launch(&h);
        assert_eq!(generation::current(&dirs), Some(1));
        h.value.history.size = 777;
        h.file.value.history.size = 777;
        let diff = l.preview(&h.value);
        assert_eq!(diff.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["settings.zsh"]);
        l.launch(&h);
        assert_eq!(generation::current(&dirs), Some(2));
        let snapshot = generation::list(&dirs).pop().unwrap().settings_json().unwrap();
        assert!(snapshot.contains("777"), "{snapshot}");

        let mut off = h.clone();
        off.value.shell.managed = false;
        assert!(!l.launch(&off).managed);
        assert!(!Launcher::new(None, None).launch(&h).managed, "no HOME: plain zsh");
    }

    #[cfg(windows)]
    #[test]
    fn managed_powershell_uses_the_current_generation() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let l = Launcher::new(Some(dirs.clone()), None);
        let mut h = Effective::plain(host("pwsh.exe"));
        let launch = l.launch(&h);
        assert!(launch.managed);
        assert!(launch.args.iter().any(|a| a == "-NoProfile"));
        assert!(launch.args.iter().any(|a| a == "-NoExit"));
        assert!(launch.args.iter().any(|a| a.contains("init.ps1")));
        assert!(dirs.pwsh_dir().join("init.ps1").is_file());
        assert_eq!(generation::current(&dirs), Some(1));

        l.launch(&h);
        assert_eq!(generation::current(&dirs), Some(1));
        h.value.history.size = 777;
        h.file.value.history.size = 777;
        let diff = l.preview(&h.value);
        assert_eq!(diff.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["settings.ps1"]);
        l.launch(&h);
        assert_eq!(generation::current(&dirs), Some(2));

        let mut off = h.clone();
        off.value.shell.managed = false;
        assert!(!l.launch(&off).managed);
        assert!(!Launcher::new(None, None).launch(&h).managed);
    }

    #[cfg(unix)]
    #[test]
    fn launch_command_finds_managed_bin_and_shell_path_and_sets_env() {
        use std::os::unix::fs::PermissionsExt;

        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        std::fs::create_dir_all(dirs.bin_dir()).unwrap();
        let plugin_tool = dirs.bin_dir().join("goatty-test-tool");
        std::fs::write(&plugin_tool, "#!/bin/sh\necho ok\n").unwrap();
        std::fs::set_permissions(&plugin_tool, std::fs::Permissions::from_mode(0o755)).unwrap();

        let extra_dir = tmp.path().join("extra-bin");
        std::fs::create_dir_all(&extra_dir).unwrap();
        let extra_tool = extra_dir.join("goatty-extra-tool");
        std::fs::write(&extra_tool, "#!/bin/sh\necho extra\n").unwrap();
        std::fs::set_permissions(&extra_tool, std::fs::Permissions::from_mode(0o755)).unwrap();

        let mut h = HostSettings::default();
        h.shell.path.push(extra_dir.to_string_lossy().into_owned());
        let eff = Effective::plain(h);
        let l = Launcher::new(Some(dirs.clone()), None);

        let launch = l.launch_command(&eff, vec!["goatty-test-tool".into(), "--flag".into()], None).unwrap();
        assert_eq!(launch.program, plugin_tool.to_string_lossy());
        assert_eq!(launch.args, ["--flag"]);
        assert!(!launch.managed);
        let path_val = launch.env.iter().find(|(k, _)| k == "PATH").map(|(_, v)| v.as_str()).unwrap();
        assert!(path_val.contains(dirs.bin_dir().to_str().unwrap()), "{path_val}");
        assert!(path_val.contains(extra_dir.to_str().unwrap()), "{path_val}");

        let launch2 = l.launch_command(&eff, vec!["goatty-extra-tool".into()], None).unwrap();
        assert_eq!(launch2.program, extra_tool.to_string_lossy());

        // A caller's own PATH stands in for this process's.
        let theirs = tmp.path().join("their-bin");
        std::fs::create_dir_all(&theirs).unwrap();
        std::fs::copy(&extra_tool, theirs.join("goatty-their-tool")).unwrap();
        let argv = || vec!["goatty-their-tool".to_string()];
        assert!(l.launch_command(&eff, argv(), None).is_err());
        let launch = l.launch_command_from(&eff, argv(), None, theirs.to_str()).unwrap();
        assert_eq!(launch.program, theirs.join("goatty-their-tool").to_string_lossy());

        // Relative path resolves against cwd.
        let launch3 = l.launch_command(&eff, vec!["./goatty-extra-tool".into()], Some(extra_dir.to_str().unwrap())).unwrap();
        assert_eq!(std::fs::canonicalize(&launch3.program).unwrap(), std::fs::canonicalize(&extra_tool).unwrap());

        // Missing tool reports a clear error.
        let err = l.launch_command(&eff, vec!["goatty-no-such-program-xyz".into()], None).unwrap_err();
        assert!(err.to_string().contains("not found on PATH"), "{err}");
    }
}
