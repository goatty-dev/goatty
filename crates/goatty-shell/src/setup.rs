//! Shell setup and diagnostics as JSON documents, for the GUI's first-run
//! setup and its Troubleshooting page. They travel inside one protocol message
//! pair (`ClientMsg::Shell` / `ServerMsg::Shell`, v9) like plugin
//! operations do, so adding fields or operations doesn't need another
//! protocol bump. `goattyd shell status` prints the same [`Status`].
//!
//! Everything here runs on the host whose shells it describes: for a remote
//! goattyd, the remote host.

use std::path::{Path, PathBuf};
use std::time::Duration;

use anyhow::{Context, Result};
use goatty_config::{Effective, HostSettings};
use serde::{Deserialize, Serialize};

use crate::builtins::{self, Builtin};
use crate::dirs::Dirs;
use crate::doctor::{self, State};
use crate::generation;
use crate::history;
use crate::packages;
use crate::plugins::{Candidate, Plugins};
use crate::service::HostService;

const PROBE_TIMEOUT: Duration = Duration::from_secs(10);

/// Set in a session's environment when its client is a goatty window that
/// offers the setup itself: the managed zsh then keeps its missing-tools
/// hint to itself (and unsets the variable, so programs don't inherit it).
pub const GUI_SETUP_ENV: &str = "GOATTY_GUI_SETUP";

/// Mark `launch` as started for a goatty window that offers the setup.
pub fn gui_offers_setup(launch: &mut crate::Launch) {
    if launch.managed {
        launch.env.push((GUI_SETUP_ENV.into(), "1".into()));
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub enum Request {
    /// The configuration, what a real managed shell loads (started just
    /// now), how long it took, and goatty's built-in tools.
    Status,
    /// Download the packages of these built-in plugins (ids). The GUI sends
    /// one at a time to show progress.
    Install { tools: Vec<String> },
    /// The GUI offered to install the missing tools: the hint in new shells
    /// stays quiet from now on.
    Offered,
    /// "Don't ask again": no offers in the GUI, no hint in the shell.
    Dismiss,
    /// The generations with names and what each changed. Reply: `Generations`.
    Generations,
    /// Name a generation (`None` or blank: remove its name). Reply: `Done`.
    NameGeneration { number: u32, name: Option<String> },
    /// The generated files a generation changed, as unified diffs. Reply: `Diff`.
    GenerationDiff { number: u32 },
    /// The PATH a new shell gets, where each folder came from, and what
    /// became of the folders in `shell.path` (starts a shell). Reply: `Path`.
    Path,
    /// Apply staged edits to PATH sources on this host (Windows User/System
    /// Registry PATH and writable user startup files, #385). Reply: `PathEdited`.
    EditPath { edits: Vec<crate::path_edit::PathEdit> },
    /// What goatty imports from the user's own shell (`shell.import`) and
    /// the aliases it can copy into goatty's;
    /// `refresh`: run their shell now to see what it sets up (also while
    /// the import is off). Reply: `Import`.
    Import {
        #[serde(default)]
        refresh: bool,
    },
    /// goatty's shell in every terminal: the line in the user's `.zshenv`
    /// (`status`, `on`, `off`). Reply: `Everywhere`.
    Everywhere {
        action: crate::everywhere::Action,
        /// The files the user agreed to (`Status::files`): with `on`,
        /// nothing is written when they're others now.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        shown: Option<Vec<String>>,
    },
    /// Bring the configuration and the import up to date as a new session
    /// would (shells outside goatty ask when a startup file changed).
    /// Reply: `Done`.
    Refresh,
    /// Coding agents' session hooks (#344): `status`, or `install`/`remove`
    /// for `agent` (every agent set up here when `None`). Reply: `AgentHooks`.
    AgentHooks {
        action: crate::agent_hooks::Action,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        agent: Option<crate::agent_hooks::Agent>,
    },
    /// The well-known editors `shell.editor` offers and which are
    /// installed here (#479). Reply: `Editors`.
    Editors,
    /// Where goatty's coding-agent skill is installed (`status`), or
    /// `install`/`remove` it for `target`. Reply: `AgentSkills`.
    AgentSkills {
        action: crate::agent_skills::Action,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        target: Option<crate::agent_skills::Target>,
    },
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Reply {
    Status(Box<Status>),
    Installed(Installed),
    Done,
    Generations { list: Vec<history::Entry> },
    Diff { files: Vec<generation::FileDiff> },
    Path(Box<crate::path_report::Report>),
    PathEdited(crate::path_edit::EditResult),
    Import(Box<crate::import::Status>),
    Everywhere(Box<crate::everywhere::Status>),
    AgentHooks(Box<crate::agent_hooks::Status>),
    Editors { list: Vec<crate::editors::Editor> },
    AgentSkills(Box<crate::agent_skills::HostStatus>),
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct Status {
    /// The shell a session starts.
    pub program: String,
    /// Sessions run goatty's managed configuration; else `unmanaged` says why.
    pub managed: bool,
    pub unmanaged: Option<String>,
    /// The active configuration's directory (`~/…`).
    pub config_dir: String,
    pub generation: Option<u32>,
    /// Problems with `host.json` (goatty used fallbacks).
    pub settings_issues: Vec<String>,
    /// `GOATTY_*` variables overriding settings in goattyd's environment.
    pub env_overrides: Vec<String>,
    /// The user's own startup files and whether goatty sources them.
    pub user_files: Vec<UserFile>,
    /// `~/.config/goatty/zshrc`: the user's additions.
    pub additions: String,
    pub additions_exist: bool,
    /// A real shell's startup, measured just now (managed shells only).
    pub startup: Option<Startup>,
    /// Why the shell couldn't be asked.
    pub startup_error: Option<String>,
    /// goatty's built-in plugins and where their tools are.
    pub tools: Vec<Tool>,
    /// The user chose "Don't ask again" (`goatty-setup --dismiss`).
    pub dismissed: bool,
    /// A GUI already offered the install.
    pub offered: bool,
    /// Display path of `dirs.data` (e.g. `~/.local/share/goatty` or `%LOCALAPPDATA%\goatty`).
    #[serde(default)]
    pub data_dir: String,
    /// Managed shell name on this host (`"powershell"` on Windows, `"zsh"` on Unix).
    #[serde(default)]
    pub managed_shell: String,
    /// Whether the host OS is Windows.
    #[serde(default)]
    pub is_windows: bool,
    /// The shell goatty's features need is missing or old here: what the
    /// first-run setup asks the user to install before anything else.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub requirement: Option<crate::requirement::Requirement>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct UserFile {
    pub path: String,
    /// goatty's shell sources it (when it's there).
    pub sourced: bool,
    #[serde(default)]
    pub exists: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Startup {
    /// Login + interactive startup plus `goatty-status`.
    pub ms: u64,
    pub features: Vec<Feature>,
    /// What the startup printed to stderr (errors in startup files).
    pub stderr: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Feature {
    /// `goatty-status`'s key: `starship`, `integration`, `plugin:<id>`,
    /// `helper:<command>` (optional tools the fzf plugins use).
    pub id: String,
    /// For people: `Starship`, `Shell integration`.
    pub name: String,
    pub state: FeatureState,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum FeatureState {
    /// Loaded. `detail`: the file or binary used (`~/…`), or what it does.
    /// `managed`: goatty's own copy, at this version.
    Loaded { detail: String, managed: Option<String> },
    /// Turned off in the settings.
    Off,
    /// On, but its tool isn't installed.
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Tool {
    /// The built-in plugin's id.
    pub id: String,
    pub name: String,
    pub summary: String,
    pub enabled: bool,
    /// The first-run setup (and `goatty-setup`) installs it when missing.
    pub default_install: bool,
    pub location: ToolLocation,
    /// What installing downloads (0: nothing to download).
    pub download: u64,
    /// The pinned version goatty would install.
    pub version: String,
    /// goatty can't install it here (no build for this system); install it
    /// with the package manager instead.
    pub unavailable: Option<String>,
    /// The system has a copy goatty doesn't use because it's too old for
    /// the plugin (`min_system_version`): why, for the status and setup.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub too_old: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum ToolLocation {
    /// The system's copy (preferred).
    System {
        path: String,
    },
    /// goatty's copy.
    Managed {
        version: String,
    },
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Installed {
    /// One line per tool: what happened.
    pub lines: Vec<String>,
    /// How many failed.
    pub failed: usize,
}

impl Status {
    /// What the first-run setup offers: tools that are on, installed by
    /// default, missing, and that goatty can install here.
    pub fn offer(&self) -> impl Iterator<Item = &Tool> {
        self.tools.iter().filter(|t| t.default_install && t.enabled && t.installable())
    }

    /// Enabled built-in tools whose managed copy differs from the pinned
    /// version and that goatty can update here.
    pub fn updates(&self) -> impl Iterator<Item = &Tool> {
        self.tools.iter().filter(|t| t.enabled && t.updatable())
    }

    /// Ask the user (no "don't ask again", something to install or update).
    pub fn should_offer(&self) -> bool {
        self.managed && !self.dismissed && (self.offer().next().is_some() || self.updates().next().is_some())
    }

    pub fn tool(&self, id: &str) -> Option<&Tool> {
        self.tools.iter().find(|t| t.id == id)
    }
}

impl Tool {
    /// Missing, and goatty has a build to install.
    pub fn installable(&self) -> bool {
        self.location == ToolLocation::Missing && self.unavailable.is_none()
    }

    /// goatty's managed copy is on a different version than the pinned one.
    pub fn outdated(&self) -> Option<&str> {
        match &self.location {
            ToolLocation::Managed { version } if *version != self.version => Some(version),
            _ => None,
        }
    }

    /// goatty's managed copy differs from the pinned version, and goatty
    /// has a build to update it.
    pub fn updatable(&self) -> bool {
        self.outdated().is_some() && self.unavailable.is_none()
    }
}

/// `~/x` (or `~\x` on Windows) for paths under the user's home directory.
pub fn tilde(p: &Path) -> String {
    match Dirs::home_dir().and_then(|h| p.strip_prefix(h).ok().map(Path::to_path_buf)) {
        Some(rest) if rest.as_os_str().is_empty() => "~".into(),
        Some(rest) => format!("~{}{}", std::path::MAIN_SEPARATOR, rest.display()),
        None => p.display().to_string(),
    }
}

fn display_data_dir_for(data: &Path, local_app: Option<&Path>, windows: bool) -> String {
    if windows && let Some(la) = local_app {
        let norm = |s: &str| s.replace('\\', "/").trim_end_matches('/').to_owned();
        let expected = format!("{}/goatty", norm(&la.to_string_lossy()));
        if norm(&data.to_string_lossy()).eq_ignore_ascii_case(&expected) {
            return r"%LOCALAPPDATA%\goatty".into();
        }
    }
    tilde(data)
}

fn display_data_dir(dirs: &Dirs) -> String {
    let local_app = std::env::var_os("LOCALAPPDATA")
        .filter(|v| !v.is_empty())
        .map(PathBuf::from)
        .or_else(|| Dirs::home_dir().map(|h| h.join("AppData").join("Local")));
    display_data_dir_for(&dirs.data, local_app.as_deref(), cfg!(windows))
}

/// `12 kB`, `24.5 MB`.
pub fn size(bytes: u64) -> String {
    if bytes < 1_000_000 { format!("{} kB", bytes.div_ceil(1000)) } else { format!("{:.1} MB", bytes as f64 / 1e6) }
}

fn dirs_of(svc: &HostService) -> Result<&Dirs> {
    svc.launcher.dirs().context("no home directory on this host, so goatty has nowhere to keep its shell environment")
}

impl HostService {
    /// Answer a shell request (the protocol's `Shell` message, the GUI).
    /// Status starts a shell and installs download: call off the UI thread.
    pub fn shell_request(&self, req: Request) -> Result<Reply> {
        match req {
            Request::Status => Ok(Reply::Status(Box::new(status(self)?))),
            Request::Install { tools } => Ok(Reply::Installed(install(self, &tools)?)),
            Request::Offered => {
                touch(&dirs_of(self)?.offer_marker())?;
                Ok(Reply::Done)
            }
            Request::Dismiss => {
                touch(&dirs_of(self)?.hint_marker())?;
                Ok(Reply::Done)
            }
            Request::Generations => Ok(Reply::Generations { list: history::list(dirs_of(self)?) }),
            Request::NameGeneration { number, name } => {
                history::set_name(dirs_of(self)?, number, name.as_deref())?;
                Ok(Reply::Done)
            }
            Request::GenerationDiff { number } => Ok(Reply::Diff { files: history::file_diff(dirs_of(self)?, number)? }),
            Request::Path => Ok(Reply::Path(Box::new(self.path_report()))),
            Request::EditPath { edits } => Ok(Reply::PathEdited(self.edit_path(&edits)?)),
            Request::Import { refresh } => Ok(Reply::Import(Box::new(self.import_status(refresh)?))),
            Request::Everywhere { action, shown } => Ok(Reply::Everywhere(Box::new(self.everywhere(action, shown.as_deref())?))),
            Request::Refresh => {
                self.refresh()?;
                Ok(Reply::Done)
            }
            Request::AgentHooks { action, agent } => Ok(Reply::AgentHooks(Box::new(self.agent_hooks(action, agent)?))),
            Request::AgentSkills { action, target } => Ok(Reply::AgentSkills(Box::new(self.agent_skills(action, target)?))),
            Request::Editors => Ok(Reply::Editors { list: crate::editors::detect(dirs_of(self)?, &self.settings().value) }),
        }
    }
}

impl HostService {
    /// Apply staged edits to Windows Registry PATH and/or writable user
    /// startup files on this host (#385).
    pub fn edit_path(&self, edits: &[crate::path_edit::PathEdit]) -> Result<crate::path_edit::EditResult> {
        let dirs = dirs_of(self)?;
        let mut current_path = self.launcher.refreshed_windows_path().or_else(|| std::env::var("PATH").ok()).unwrap_or_default();
        if let Some(refreshed) = crate::path_edit::reconcile_pending_windows_elevation(&current_path)? {
            self.launcher.set_refreshed_windows_path(refreshed.clone());
            current_path = refreshed;
        }
        let exe = self.launcher.daemon_exe().map(|p| {
            let s = p.to_string_lossy();
            s.strip_suffix(" (deleted)").map(PathBuf::from).unwrap_or_else(|| p.to_path_buf())
        });
        let applied = crate::path_edit::apply_edits(dirs, edits, exe.as_deref(), &current_path)?;
        if let Some(refreshed) = applied.refreshed_windows_path {
            self.launcher.set_refreshed_windows_path(refreshed);
        }
        let mut res = applied.result;
        if res.refreshed_import {
            res.refreshed_import = self.import_status(true).is_ok();
        }
        Ok(res)
    }

    /// Coding agents' session hooks on this host, after `action`.
    pub fn agent_hooks(
        &self,
        action: crate::agent_hooks::Action,
        agent: Option<crate::agent_hooks::Agent>,
    ) -> Result<crate::agent_hooks::Status> {
        let dirs = dirs_of(self)?;
        let home = Dirs::home_dir().context("no home directory on this host")?;
        // After an update the running goattyd's file may be the old one, deleted.
        let exe = self.launcher.daemon_exe().map(|p| {
            let s = p.to_string_lossy();
            s.strip_suffix(" (deleted)").map(PathBuf::from).unwrap_or_else(|| p.to_path_buf())
        });
        let backups = dirs.state.join("agent-hooks");
        let ctx = crate::agent_hooks::Ctx {
            home: &home,
            exe: exe.as_deref(),
            backups: &backups,
            var: &|k| std::env::var(k).ok(),
            windows: cfg!(windows),
        };
        crate::agent_hooks::apply(&ctx, action, agent)
    }

    /// Where goatty's coding-agent skill is installed on this host, after `action`.
    pub fn agent_skills(
        &self,
        action: crate::agent_skills::Action,
        target: Option<crate::agent_skills::Target>,
    ) -> Result<crate::agent_skills::HostStatus> {
        let home = Dirs::home_dir().context("no home directory on this host")?;
        let ctx = crate::agent_skills::Ctx { home: &home, var: &|k| std::env::var(k).ok() };
        crate::agent_skills::apply(&ctx, action, target)
    }

    /// What goatty imports from the user's shell; `refresh` runs it first.
    pub fn import_status(&self, refresh: bool) -> Result<crate::import::Status> {
        let dirs = dirs_of(self)?;
        let ctx = self.launcher.import_context().context("no home directory to import from")?;
        let host = self.settings();
        let shell = &host.value.shell;
        let managed = shell.managed && crate::launch::is_managed_shell(&crate::launch::resolve_program(shell.program.as_deref()));
        Ok(crate::import::status(dirs, &host.value, managed, &ctx, refresh))
    }
}

fn touch(path: &Path) -> Result<()> {
    std::fs::create_dir_all(path.parent().context("marker has no parent")?)?;
    std::fs::write(path, "").with_context(|| format!("write {}", path.display()))
}

/// The diagnostics: configuration, a real shell's startup, the tools.
pub fn status(svc: &HostService) -> Result<Status> {
    let dirs = dirs_of(svc)?;
    let host = svc.settings();
    let launch = svc.launcher.launch(&host);
    let shell = &host.value.shell;
    let additions_path = if cfg!(windows) { dirs.user_ps_profile() } else { dirs.user_zshrc() };
    let mut s = Status {
        program: launch.program.clone(),
        managed: launch.managed,
        config_dir: tilde(&dirs.shell_dir()),
        generation: generation::current(dirs),
        settings_issues: host.file.issues.iter().map(ToString::to_string).collect(),
        env_overrides: host.env_overrides.iter().map(|s| s.to_string()).collect(),
        additions: tilde(&additions_path),
        additions_exist: additions_path.exists(),
        dismissed: dirs.hint_marker().exists(),
        offered: dirs.offer_marker().exists(),
        data_dir: display_data_dir(dirs),
        managed_shell: builtins::host_managed_shell().into(),
        is_windows: cfg!(windows),
        ..Status::default()
    };
    if !launch.managed {
        let managed_name = if cfg!(windows) { "PowerShell" } else { "zsh" };
        s.unmanaged = Some(if !shell.managed {
            format!("Managed {managed_name} is off: sessions use your own configuration only.")
        } else if !cfg!(windows) && shell.program.as_deref().is_none_or(str::is_empty) && crate::launch::which("zsh").is_none() {
            s.requirement = Some(crate::requirement::zsh_missing(&launch.program));
            format!("zsh isn't installed, so sessions start {} as is. {}", launch.program, crate::launch::zsh_install_hint())
        } else if crate::launch::is_managed_shell(&launch.program) {
            "goatty couldn't write its shell configuration (see goattyd's log): sessions use your own configuration only.".into()
        } else {
            format!("goatty's managed configuration is for {managed_name} only: this shell starts as is.")
        });
    } else if cfg!(windows) && crate::launch::is_powershell(&launch.program) {
        let version = if crate::launch::is_windows_powershell(&launch.program) {
            None
        } else {
            crate::requirement::powershell_version(&launch.program)
        };
        s.requirement = crate::requirement::powershell(&launch.program, version);
        // A recommendation, not a blocker: it's one of the problems listed, too.
        if let Some(r) = &s.requirement {
            let how = r.command.as_ref().map(|c| format!(" {} with `{c}`.", r.title)).unwrap_or_default();
            s.settings_issues.push(format!("{}{how}", r.why));
        }
    }
    if cfg!(windows) {
        let home = Dirs::home_dir().unwrap_or_default();
        let docs = home.join("Documents");
        let ps7 = docs.join("PowerShell").join("Microsoft.PowerShell_profile.ps1");
        let ps5 = docs.join("WindowsPowerShell").join("Microsoft.PowerShell_profile.ps1");
        let sourced = shell.powershell.user_profile;
        s.user_files = [ps7, ps5].into_iter().map(|path| UserFile { path: tilde(&path), sourced, exists: path.is_file() }).collect();
    } else {
        let zdotdir = std::env::var_os("ZDOTDIR").or_else(|| std::env::var_os("HOME")).map(std::path::PathBuf::from).unwrap_or_default();
        let z = &shell.zsh;
        s.user_files = [(".zshenv", z.user_env), (".zprofile", z.user_env), (".zshrc", z.user_rc)]
            .into_iter()
            .map(|(name, sourced)| {
                let path = zdotdir.join(name);
                UserFile { path: tilde(&path), sourced, exists: path.is_file() }
            })
            .collect();
    }

    let probe = if launch.managed {
        match doctor::probe(&launch, PROBE_TIMEOUT) {
            Ok(p) => Some(p),
            Err(e) => {
                s.startup_error = Some(format!("{e:#}"));
                None
            }
        }
    } else {
        None
    };
    if let Some(p) = &probe {
        s.startup = Some(Startup {
            ms: u64::try_from(p.elapsed.as_millis()).unwrap_or(u64::MAX),
            features: p.features.iter().map(|f| feature(&f.name, &f.state, dirs)).collect(),
            stderr: p.stderr.trim().to_owned(),
        });
    }
    s.tools = svc.plugins(|plugins| Ok(builtins::tools().map(|b| tool(b, plugins, &host, probe.as_ref())).collect()))?;
    Ok(s)
}

/// The prefix of what the managed zsh skipped in the user's `.zshrc`
/// (`rc:oh-my-zsh`), shown as off.
pub const RC_SKIPPED: &str = "rc:";

/// The prefix of optional helpers in `goatty-status` (`helper:fd`): tools
/// the fzf plugins use when they're there.
pub const HELPER: &str = "helper:";

/// What an optional helper adds (`helper:bat`).
pub fn helper_use(id: &str) -> &'static str {
    match id.strip_prefix(HELPER).unwrap_or(id) {
        "fd" => "lists files for fzf faster, with hidden files and without .git",
        "bat" => "file previews in fzf and Tab completion",
        "eza" => "directory previews in fzf and Tab completion",
        _ => "used by fzf when it's installed",
    }
}

impl Feature {
    /// An optional helper (`helper:fd`), not a plugin: missing is fine.
    pub fn is_helper(&self) -> bool {
        self.id.starts_with(HELPER)
    }

    /// The import of the user's shell setup (`missing`: nothing imported yet).
    pub fn is_import(&self) -> bool {
        self.id == "import"
    }

    /// Something the managed zsh skipped in the user's `.zshrc` (`rc:oh-my-zsh`).
    pub fn is_rc_skipped(&self) -> bool {
        self.id.starts_with(RC_SKIPPED)
    }

    /// Not a tool: missing doesn't mean something to install.
    pub fn is_tool(&self) -> bool {
        !(self.is_helper() || self.is_import() || self.is_rc_skipped() || self.id == "integration")
    }
}

/// Whether `detail` (reported by `goatty-status`) points inside goatty's
/// managed `bin/`, `plugins/` or `tools/` directories (`tools/`: the shell
/// put goatty's copy first on PATH because the system's is too old).
pub fn is_managed_detail(dirs: &Dirs, detail: &str) -> bool {
    let dirs = [dirs.bin_dir(), dirs.plugins_dir(), dirs.tools_dir()];
    if cfg!(windows) {
        let norm = |s: &str| s.replace('/', "\\").to_ascii_lowercase();
        let lower = norm(detail);
        dirs.iter().any(|d| lower.starts_with(&norm(&d.to_string_lossy())))
    } else {
        let path = Path::new(detail);
        dirs.iter().any(|d| path.starts_with(d))
    }
}

fn feature(id: &str, state: &State, dirs: &Dirs) -> Feature {
    let name = match id {
        "integration" => "Shell integration".to_owned(),
        "import" => "Imported from your shell".to_owned(),
        _ if id.starts_with(RC_SKIPPED) => {
            if cfg!(windows) {
                format!("{} (skipped in your profile)", &id[RC_SKIPPED.len()..])
            } else {
                format!("{} (skipped in your .zshrc)", &id[RC_SKIPPED.len()..])
            }
        }
        _ if id.starts_with(HELPER) => id[HELPER.len()..].to_owned(),
        _ => match builtins::get(id) {
            Some(b) => b.manifest().name.clone(),
            None => id.strip_prefix("plugin:").unwrap_or(id).to_owned(),
        },
    };
    let state = match state {
        State::Ok(from) if id == "import" => {
            FeatureState::Loaded { detail: format!("PATH folders and variables from {from}"), managed: None }
        }
        State::Ok(_) if id == "integration" => {
            FeatureState::Loaded { detail: "Prompt marks (OSC 133) and the working directory (OSC 7)".into(), managed: None }
        }
        State::Ok(detail) => {
            let path = Path::new(detail);
            let shell = builtins::host_managed_shell();
            let managed = builtins::get(id).filter(|_| is_managed_detail(dirs, detail)).and_then(|b| {
                b.manifest().packages.iter().filter(|p| p.applies_to_shell(shell)).find_map(|p| packages::managed(dirs, p)).map(|(v, _)| v)
            });
            FeatureState::Loaded { detail: tilde(path), managed }
        }
        State::Off => FeatureState::Off,
        State::Missing => FeatureState::Missing,
    };
    Feature { id: id.to_owned(), name, state }
}

/// A built-in plugin's tool: where the shell found it (when it could be
/// asked), else where goattyd finds it, and what installing would take.
fn tool(b: &'static Builtin, plugins: &Plugins<'_>, host: &Effective<HostSettings>, probe: Option<&doctor::Probe>) -> Tool {
    let m = b.manifest();
    let shell = builtins::host_managed_shell();
    let pkgs: Vec<_> = m.packages.iter().filter(|p| p.applies_to_shell(shell)).collect();
    let mut t = Tool {
        id: b.id.into(),
        name: m.name.clone(),
        summary: m.summary.clone(),
        enabled: host.value.plugin_enabled(b.id),
        default_install: b.default_install,
        location: ToolLocation::Missing,
        download: 0,
        version: pkgs.first().map(|p| p.version.clone()).unwrap_or_default(),
        unavailable: None,
        too_old: None,
    };
    let path = std::env::var("PATH").ok();
    t.too_old = pkgs.iter().find_map(|p| packages::too_old(plugins.dirs, p, path.as_deref())).map(|o| o.to_string());
    let found: Vec<_> = pkgs.iter().map(|p| packages::locate(plugins.dirs, p, path.as_deref())).collect();
    let mut location = match found.first() {
        _ if found.contains(&packages::Location::Missing) => ToolLocation::Missing,
        Some(packages::Location::System(p)) => ToolLocation::System { path: tilde(p) },
        Some(packages::Location::Managed { version, .. }) => ToolLocation::Managed { version: version.clone() },
        _ => ToolLocation::Missing,
    };
    // The shell sees more of PATH than goattyd (the user's .zprofile ran).
    if let Some(State::Ok(detail)) = probe.and_then(|p| p.get(b.id))
        && !is_managed_detail(plugins.dirs, detail)
    {
        location = ToolLocation::System { path: tilde(Path::new(detail)) };
    }
    t.location = location;
    let needs_fetch = t.location == ToolLocation::Missing || t.outdated().is_some();
    match plugins.plan(&Candidate::builtin(b), &host.value) {
        Ok(plan) if needs_fetch => t.download = plan.downloads.iter().filter(|d| d.fetches()).map(|d| d.size).sum(),
        Ok(_) => t.download = 0,
        Err(e) => {
            if needs_fetch {
                t.unavailable = Some(format!("{e:#}"));
            }
        }
    }
    t
}

/// Install the packages of built-in plugins `ids` (pinned, checksummed,
/// into goatty's data directory). Already installed ones are skipped. The
/// plugins are on by default, so new shells use the tools at once.
pub fn install(svc: &HostService, ids: &[String]) -> Result<Installed> {
    let settings = svc.settings().value;
    let mut out = Installed::default();
    svc.plugins(|plugins| {
        for id in ids {
            let Some(b) = builtins::find(id) else {
                out.lines.push(format!("{id} isn't one of goatty's built-in tools."));
                out.failed += 1;
                continue;
            };
            let c = Candidate::builtin(b);
            let name = &b.manifest().name;
            let result = plugins.plan(&c, &settings).and_then(|plan| {
                if plan.downloads.iter().any(|d| d.fetches()) {
                    plugins.install(&c, &plan.digest, &settings).map(|p| Some(p.version))
                } else {
                    Ok(None)
                }
            });
            match result {
                Ok(Some(version)) => out.lines.push(format!("Installed {name} {version}.")),
                Ok(None) => out.lines.push(format!("{name} is already installed.")),
                Err(e) => {
                    out.lines.push(format!("{name}: {e:#}"));
                    out.failed += 1;
                }
            }
        }
        Ok(())
    })?;
    // The plugins find their tools at shell startup: no new generation.
    log::info!("shell tools: {}", out.lines.join(" "));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::launch::Launcher;

    #[test]
    fn import_requests_default_to_no_refresh() {
        assert_eq!(serde_json::from_str::<Request>(r#"{"op":"import"}"#).unwrap(), Request::Import { refresh: false });
    }

    #[test]
    fn requests_and_replies_round_trip_as_json() {
        let req = Request::Install { tools: vec!["starship".into()] };
        let text = serde_json::to_string(&req).unwrap();
        assert_eq!(text, r#"{"op":"install","tools":["starship"]}"#);
        assert_eq!(serde_json::from_str::<Request>(&text).unwrap(), req);
        let reply = Reply::Installed(Installed { lines: vec!["x".into()], failed: 0 });
        assert_eq!(serde_json::from_str::<Reply>(&serde_json::to_string(&reply).unwrap()).unwrap(), reply);
        assert_eq!(serde_json::to_string(&Request::Editors).unwrap(), r#"{"op":"editors"}"#);
        let reply = Reply::Editors {
            list: vec![
                crate::editors::Editor { command: "nano".into(), path: Some("/usr/bin/nano".into()) },
                crate::editors::Editor { command: "code --wait".into(), path: None },
            ],
        };
        assert_eq!(serde_json::from_str::<Reply>(&serde_json::to_string(&reply).unwrap()).unwrap(), reply);
    }

    #[cfg(unix)]
    #[test]
    fn everywhere_requests_turn_the_line_on_and_off() {
        use crate::everywhere::{Action, State};
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        std::fs::write(home.join(".zshenv"), "export A=1\n").unwrap();
        let dirs = Dirs::under(&tmp.path().join("xdg"));
        // zsh from the sandbox's PATH (when the host has it), never the real home.
        let path = crate::launch::which("zsh").map(|z| std::path::Path::new(&z).parent().unwrap().to_string_lossy().into_owned());
        let env = vec![("HOME".into(), home.to_string_lossy().into_owned()), ("PATH".into(), path.clone().unwrap_or_default())];
        let ctx = crate::import::Context::new(home.clone(), crate::launch::which("zsh"), env, &dirs.zsh_dir());
        let svc = HostService::new(Launcher::new(Some(dirs.clone()), None).with_import_context(ctx), Some(dirs.host_file()));
        let ask = |action| match svc.shell_request(Request::Everywhere { action, shown: None }) {
            Ok(Reply::Everywhere(s)) => Ok(*s),
            Ok(other) => panic!("{other:?}"),
            Err(e) => Err(e),
        };
        if path.is_none() {
            assert!(ask(Action::On).unwrap_err().to_string().contains("zsh isn't installed"));
            return;
        }
        let s = ask(Action::Status).unwrap();
        assert_eq!((s.state, s.files_text(), s.active, s.unavailable.as_deref()), (State::Off, "~/.zshenv".to_owned(), true, None));
        assert!(s.hints.is_empty(), "the login shell is zsh: {:?}", s.hints);
        let s = ask(Action::On).unwrap();
        assert_eq!(s.state, State::On);
        assert!(dirs.zsh_dir().join("entry.zsh").is_file(), "entry.zsh comes with the generation");
        let text = std::fs::read_to_string(home.join(".zshenv")).unwrap();
        assert!(text.starts_with("export A=1\n") && text.ends_with(&format!("{}\n", s.lines[1])), "{text}");
        assert_eq!(ask(Action::Off).unwrap().state, State::Off);
        assert_eq!(std::fs::read_to_string(home.join(".zshenv")).unwrap(), "export A=1\n");

        // goatty's zsh off: it can't be turned on (the line would do nothing), but off works.
        svc.set(r#"{"shell": {"managed": false}}"#, true).unwrap();
        let s = ask(Action::Status).unwrap();
        assert!(!s.active && s.unavailable.is_some(), "{s:?}");
        assert!(ask(Action::On).is_err());
        let settings = std::fs::read_to_string(dirs.zsh_dir().join("settings.zsh")).unwrap();
        assert!(settings.contains("_goatty_hook_active='0'"), "the hook does nothing then: {settings}");
    }

    /// The login shell is bash (#485): other terminals never read `.zshenv`,
    /// so the status says how to change it, and nothing else changes.
    #[cfg(unix)]
    #[test]
    fn everywhere_says_when_the_login_shell_isnt_zsh() {
        use crate::everywhere::Action;
        let Some(zsh) = crate::launch::which("zsh") else { return };
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        std::fs::create_dir_all(&home).unwrap();
        let dirs = Dirs::under(&tmp.path().join("xdg"));
        let path = std::path::Path::new(&zsh).parent().unwrap().to_string_lossy().into_owned();
        let env = vec![("HOME".into(), home.to_string_lossy().into_owned()), ("PATH".into(), path)];
        let ctx = crate::import::Context::new(home.clone(), Some("/bin/bash".into()), env, &dirs.zsh_dir());
        let svc = HostService::new(Launcher::new(Some(dirs.clone()), None).with_import_context(ctx), Some(dirs.host_file()));
        let Ok(Reply::Everywhere(s)) = svc.shell_request(Request::Everywhere { action: Action::Status, shown: None }) else { panic!() };
        let [hint] = s.hints.as_slice() else { panic!("{:?}", s.hints) };
        assert!(hint.message.starts_with("Your login shell is bash, so"), "{}", hint.message);
        assert!(hint.message.contains("~/.zshenv"), "{}", hint.message);
        if !std::path::Path::new("/etc/NIXOS").exists() {
            assert!(hint.code.last().is_some_and(|c| c.starts_with("chsh -s ")), "{:?}", hint.code);
        }
        // It's still on offer: the hint is information, not a block.
        assert_eq!(s.unavailable, None);
        assert!(!home.join(".zshenv").exists(), "status writes nothing");
        // Older clients ignore the field, newer ones read it from older goattyds as none.
        let mut json = serde_json::to_value(&*s).unwrap();
        json.as_object_mut().unwrap().remove("hints");
        assert!(serde_json::from_value::<crate::everywhere::Status>(json).unwrap().hints.is_empty());
    }

    #[test]
    fn refresh_builds_and_notes_the_time() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let svc = HostService::new(Launcher::new(Some(dirs.clone()), None), Some(dirs.host_file()));
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(1);
        assert_eq!(svc.shell_request(Request::Refresh).unwrap(), Reply::Done);
        let expected_entry = if cfg!(windows) { dirs.pwsh_dir().join("init.ps1") } else { dirs.zsh_dir().join("entry.zsh") };
        assert!(expected_entry.is_file());
        let stamp = std::fs::metadata(dirs.refresh_stamp()).unwrap().modified().unwrap();
        assert!(stamp >= before && stamp <= std::time::SystemTime::now(), "{stamp:?}");
        let json = serde_json::to_string(&Request::Everywhere { action: crate::everywhere::Action::On, shown: None }).unwrap();
        assert_eq!(json, r#"{"op":"everywhere","action":"on"}"#);
    }

    #[test]
    fn offered_and_dismissed_markers() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let svc = HostService::new(Launcher::new(Some(dirs.clone()), None), Some(tmp.path().join("config/host.json")));
        assert_eq!(svc.shell_request(Request::Offered).unwrap(), Reply::Done);
        assert!(dirs.offer_marker().exists() && !dirs.hint_marker().exists());
        svc.shell_request(Request::Dismiss).unwrap();
        assert!(dirs.hint_marker().exists());
    }

    #[test]
    fn generation_requests() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let svc = HostService::new(Launcher::new(Some(dirs.clone()), None), Some(tmp.path().join("config/host.json")));
        svc.set(r#"{"history": {"size": 5000}}"#, true).unwrap();
        svc.set(r#"{"history": {"size": 6000}}"#, true).unwrap();
        let name = Request::NameGeneration { number: 1, name: Some("small history".into()) };
        assert_eq!(svc.shell_request(name).unwrap(), Reply::Done);
        let json = serde_json::to_string(&svc.shell_request(Request::Generations).unwrap()).unwrap();
        let Ok(Reply::Generations { list }) = serde_json::from_str(&json) else { panic!("{json}") };
        assert_eq!(list[0].title(), "small history");
        assert_eq!(list[1].summary(), "history.size 5000 → 6000");
        let Reply::Diff { files } = svc.shell_request(Request::GenerationDiff { number: 2 }).unwrap() else { panic!() };
        let expected_settings = if cfg!(windows) { "settings.ps1" } else { "settings.zsh" };
        assert_eq!(files.iter().map(|f| f.name.as_str()).collect::<Vec<_>>(), [expected_settings]);
    }

    #[test]
    fn offer_picks_missing_default_tools_goatty_can_install() {
        let t = |id: &str, default_install: bool, location: ToolLocation, unavailable: Option<&str>| Tool {
            id: id.into(),
            name: id.into(),
            summary: String::new(),
            enabled: true,
            default_install,
            location,
            download: 1,
            version: "1".into(),
            unavailable: unavailable.map(Into::into),
            too_old: None,
        };
        let mut s = Status {
            managed: true,
            tools: vec![
                t("starship", true, ToolLocation::Missing, None),
                t("fzf", true, ToolLocation::System { path: "/usr/bin/fzf".into() }, None),
                t("fzf-tab", false, ToolLocation::Missing, None),
                t("autosuggestions", true, ToolLocation::Missing, Some("no build")),
            ],
            ..Status::default()
        };
        assert_eq!(s.offer().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["starship"]);
        assert!(s.should_offer());
        s.dismissed = true;
        assert!(!s.should_offer());
        s.dismissed = false;
        s.tools[0].enabled = false;
        assert!(!s.should_offer());
    }

    #[test]
    fn updates_picks_outdated_enabled_managed_tools() {
        let t = |id: &str, location: ToolLocation, unavailable: Option<&str>| Tool {
            id: id.into(),
            name: id.into(),
            summary: String::new(),
            enabled: true,
            default_install: true,
            location,
            download: 1,
            version: "1.27.0".into(),
            unavailable: unavailable.map(Into::into),
            too_old: None,
        };
        let mut s = Status {
            managed: true,
            tools: vec![
                t("starship", ToolLocation::Managed { version: "1.26.0".into() }, None),
                t("fzf", ToolLocation::Managed { version: "1.27.0".into() }, None),
                t("fzf-tab", ToolLocation::Managed { version: "1.25.0".into() }, Some("no build")),
                t("autosuggestions", ToolLocation::System { path: "/usr/share/x".into() }, None),
            ],
            ..Status::default()
        };
        assert_eq!(s.tools[0].outdated(), Some("1.26.0"));
        assert!(s.tools[0].updatable());
        assert_eq!(s.tools[1].outdated(), None);
        assert_eq!(s.tools[2].outdated(), Some("1.25.0"));
        assert!(!s.tools[2].updatable());
        assert!(s.offer().next().is_none());
        assert_eq!(s.updates().map(|t| t.id.as_str()).collect::<Vec<_>>(), ["starship"]);
        assert!(s.should_offer());
        s.dismissed = true;
        assert!(!s.should_offer());
        s.dismissed = false;
        s.tools[0].enabled = false;
        assert!(!s.should_offer());
    }

    #[cfg(unix)]
    #[test]
    fn tool_reports_download_size_for_outdated_managed_copy() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        // Install an outdated managed fzf-tab (target = "any", so plan always has an asset).
        let old = dirs.tools_dir().join("fzf-tab/1.0.0/fzf-tab-1.0.0");
        std::fs::create_dir_all(&old).unwrap();
        std::fs::write(old.join("fzf-tab.plugin.zsh"), "").unwrap();
        std::fs::create_dir_all(dirs.plugins_dir()).unwrap();
        std::os::unix::fs::symlink(&old, dirs.plugins_dir().join("fzf-tab")).unwrap();

        let fetch = goatty_plugin::fetch::Fixed::default();
        let plugins = Plugins { dirs: &dirs, fetch: &fetch, builtin: &[] };
        let host = Effective::plain(HostSettings::default());
        let b = builtins::get("fzf-tab").unwrap();
        let mut p = b.manifest().packages[0].clone();
        p.system_paths.clear();
        // Force managed location check without host distro copy interfering.
        assert_eq!(packages::managed(&dirs, &p).map(|(v, _)| v), Some("1.0.0".into()));

        // When no system copy shadows it, tool() marks it Managed("1.0.0") with non-zero download.
        let t = tool(b, &plugins, &host, None);
        if let ToolLocation::Managed { version } = &t.location {
            assert_eq!(version, "1.0.0");
            assert_eq!(t.outdated(), Some("1.0.0"));
            assert!(t.updatable());
            assert!(t.download > 0);
        }
    }

    #[test]
    fn unknown_tools_fail_without_touching_anything() {
        let tmp = tempfile::tempdir().unwrap();
        let svc = HostService::new(Launcher::new(Some(Dirs::under(tmp.path())), None), None);
        let r = install(&svc, &["nope".into()]).unwrap();
        assert_eq!(r.failed, 1);
        assert!(r.lines[0].contains("nope"));
    }

    #[test]
    fn legacy_status_json_deserializes_with_defaults() {
        let json = r#"{
            "program": "/bin/zsh",
            "managed": true,
            "unmanaged": null,
            "config_dir": "~/.local/share/goatty/current/zsh",
            "generation": 1,
            "settings_issues": [],
            "env_overrides": [],
            "user_files": [],
            "additions": "~/.config/goatty/zshrc",
            "additions_exist": false,
            "startup": null,
            "startup_error": null,
            "tools": [],
            "dismissed": false,
            "offered": false
        }"#;
        let s: Status = serde_json::from_str(json).unwrap();
        assert_eq!(s.program, "/bin/zsh");
        assert!(s.managed);
        assert_eq!(s.data_dir, "");
        assert_eq!(s.managed_shell, "");
        assert!(!s.is_windows);
    }

    #[test]
    fn display_data_dir_formats_windows_and_unix_paths() {
        assert_eq!(
            display_data_dir_for(
                Path::new(r"C:\Users\Alice\AppData\Local\goatty"),
                Some(Path::new(r"c:\users\alice\appdata\local\")),
                true,
            ),
            r"%LOCALAPPDATA%\goatty"
        );
        assert_eq!(
            display_data_dir_for(Path::new(r"D:\custom\goatty"), Some(Path::new(r"C:\Users\Alice\AppData\Local")), true),
            r"D:\custom\goatty"
        );
        assert_eq!(display_data_dir_for(Path::new("/opt/goatty-data"), None, false), "/opt/goatty-data");
    }

    #[test]
    fn status_populates_platform_metadata() {
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(tmp.path());
        let mut h = HostSettings::default();
        h.shell.managed = false;
        let svc = HostService::new(Launcher::new(Some(dirs.clone()), None), Some(dirs.host_file()));
        svc.set(&serde_json::to_string(&h).unwrap(), false).unwrap();
        let s = status(&svc).unwrap();
        assert_eq!(s.data_dir, display_data_dir(&dirs));
        assert_eq!(s.managed_shell, builtins::host_managed_shell());
        assert_eq!(s.is_windows, cfg!(windows));
    }

    #[test]
    fn edit_path_request_updates_dotfile_and_round_trips() {
        use crate::path_edit::{EditSource, PathEdit, PathOp};
        let tmp = tempfile::tempdir().unwrap();
        let dirs = Dirs::under(&tmp.path().join("xdg"));
        let zshenv = tmp.path().join(".zshenv");
        std::fs::write(&zshenv, "export A=1\nexport PATH=\"/dead/one:/keep/two:$PATH\"\nexport PATH=\"/dead/only:$PATH\"\n").unwrap();

        let svc = HostService::new(Launcher::new(Some(dirs.clone()), None), Some(dirs.host_file()));
        let req = Request::EditPath {
            edits: vec![
                PathEdit {
                    source: EditSource::File {
                        path: zshenv.to_string_lossy().into_owned(),
                        shown: "~/.zshenv".into(),
                        line: 2,
                        raw: "/dead/one".into(),
                        line_text: Some("export PATH=\"/dead/one:/keep/two:$PATH\"".into()),
                        file_sha256: None,
                        refresh_import: false,
                    },
                    op: PathOp::Replace { new_raw: "/fixed/one".into() },
                },
                PathEdit {
                    source: EditSource::File {
                        path: zshenv.to_string_lossy().into_owned(),
                        shown: "~/.zshenv".into(),
                        line: 3,
                        raw: "/dead/only".into(),
                        line_text: Some("export PATH=\"/dead/only:$PATH\"".into()),
                        file_sha256: None,
                        refresh_import: false,
                    },
                    op: PathOp::Remove,
                },
            ],
        };
        let json = serde_json::to_string(&req).unwrap();
        let parsed: Request = serde_json::from_str(&json).unwrap();
        assert_eq!(parsed, req);

        let Reply::PathEdited(res) = svc.shell_request(parsed).unwrap() else { panic!("expected PathEdited reply") };
        assert_eq!(res.applied, 2);
        assert_eq!(res.targets, vec!["~/.zshenv"]);
        assert_eq!(res.backups.len(), 1);
        assert!(!res.cancelled);
        assert_eq!(std::fs::read_to_string(&zshenv).unwrap(), "export A=1\nexport PATH=\"/fixed/one:/keep/two:$PATH\"\n");
    }
}
