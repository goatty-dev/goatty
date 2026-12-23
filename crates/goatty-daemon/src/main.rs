//! `goattyd`: run the goatty session daemon, or talk to a running one.

#[cfg(all(target_os = "linux", target_env = "musl"))]
#[global_allocator]
static GLOBAL: mimalloc::MiMalloc = mimalloc::MiMalloc;

use anyhow::Result;
use clap::{Parser, Subcommand};
use goatty_client::Control;
use goatty_config::cli_style as st;
use goatty_proto::SessionId;

mod net_cmd;
mod qr;
mod ssh_code_cmd;

#[derive(Parser)]
#[command(
    name = "goattyd",
    version,
    about = "goatty session daemon: owns shells so they outlive the window",
    styles = goatty_config::cli_style::clap_styles()
)]
struct Cli {
    #[command(subcommand)]
    cmd: Option<Cmd>,
}

#[derive(Subcommand)]
enum Cmd {
    /// Run the daemon in the foreground (default).
    Serve {
        /// Take over from the previous goattyd (what a restart runs).
        #[arg(long, hide = true, value_name = "FILE")]
        restore: Option<std::path::PathBuf>,
        /// Append logs to FILE (used by the Windows Scheduled Task).
        #[arg(long, hide = true, value_name = "FILE")]
        log: Option<std::path::PathBuf>,
    },
    /// Relay stdin/stdout to the daemon, starting it if needed (`ssh host goattyd proxy`).
    Proxy,
    /// List sessions.
    List,
    /// List workspaces: each one's tabs, sessions and the windows showing it.
    Workspaces,
    /// Kill a session.
    Kill { id: SessionId },
    /// Type text into a session. `\r`, `\n` and `\e` are unescaped (`\r` = Enter).
    Send { id: SessionId, text: String },
    /// Restart the daemon with this goattyd (e.g. after an update). Sessions keep running.
    Restart {
        /// Also restart a daemon too old to keep its sessions (they end).
        #[arg(long)]
        force: bool,
    },
    /// The newest restore format this goattyd reads (a restart checks it).
    #[command(hide = true)]
    RestoreVersion,
    /// In WSL: start the daemon if needed and keep the distribution running
    /// while it serves (goatty on Windows runs this in a `wsl.exe` of its own).
    #[command(hide = true)]
    WslKeep,
    /// Stop the daemon and all its sessions.
    Stop {
        /// Also stop a daemon this goattyd can't talk to (another protocol
        /// version), found through its socket.
        #[arg(long)]
        force: bool,
    },
    /// Run goattyd as a user service (systemd on Linux, launchd on macOS, Scheduled Task on Windows).
    #[command(subcommand)]
    Service(ServiceCmd),
    /// goatty's managed shell on this host (zsh on Unix, PowerShell on Windows): status, tool installs and updates.
    #[command(subcommand)]
    Shell(ShellCmd),
    /// This host's settings (host.json: shell, prompt, history).
    #[command(subcommand)]
    Settings(SettingsCmd),
    /// The shared shell config on this host (one config on every host, with per-host overrides).
    #[command(subcommand)]
    Sync(SyncCmd),
    /// Plugins on this host: search, install (with a review of what they do), configure, remove.
    #[command(subcommand)]
    Plugin(PluginCmd),
    /// Aliases in goatty's shells on this host: yours and the ones plugins bring.
    #[command(subcommand)]
    Alias(AliasCmd),
    /// Snippets (commands with blanks) on this host: yours and the plugins'.
    #[command(subcommand)]
    Snippet(SnippetCmd),
    /// Expansions on this host (words that expand as you type): yours and the plugins'.
    #[command(subcommand)]
    Expansion(ExpansionCmd),
    /// This computer on your tailnet: make it available to your other devices, pair them.
    #[command(subcommand)]
    Net(net_cmd::NetCmd),
    /// A code that lets goatty on a phone reach this computer over SSH, without Tailscale:
    /// its addresses, port, user and host key fingerprints (nothing secret).
    SshCode(ssh_code_cmd::SshCodeArgs),
    /// Show images in the terminal (PNG, JPEG, GIF, WebP, BMP, TIFF, …): `icat` in goatty's shell.
    /// Uses the kitty graphics protocol, so it works in goatty, kitty, WezTerm and Ghostty.
    Icat(IcatArgs),
    /// Install or manage the bundled Goatty skill (SKILL.md) for coding agents
    /// (Claude Code, Codex, Copilot CLI, Antigravity, OpenCode, Cursor, Gemini CLI, Pi, ~/.agents).
    #[command(subcommand, visible_alias = "agent-skills")]
    AgentSkill(AgentSkillCmd),
    /// Session hooks in coding agents' configs, so a tab resumes the agent's
    /// conversation after a reboot (Claude Code, Codex, Copilot, Antigravity, OpenCode).
    #[command(subcommand)]
    AgentHooks(AgentHooksCmd),
    /// What an agent's session hook runs (reads the agent's JSON on stdin).
    #[command(hide = true)]
    AgentHook { agent: String },
    /// Elevated Windows helper: applies staged system PATH edits from PLAN.
    #[command(hide = true)]
    ApplySystemPath {
        #[arg(long)]
        plan: std::path::PathBuf,
        #[arg(long)]
        result: std::path::PathBuf,
        #[arg(long)]
        sha256: String,
    },
    /// Print the completion script for SHELL (goatty's managed shell has it already).
    Completions {
        #[arg(value_enum)]
        shell: clap_complete::Shell,
    },
}

#[derive(Subcommand)]
enum AgentSkillCmd {
    /// Show which coding agents are detected here and whether the goatty skill is installed.
    Status,
    /// Install the goatty SKILL.md for coding agents (asks which agents if omitted).
    Install {
        /// Agent ids (`agents`, `claude`, `codex`, `copilot`, `agy`, `opencode`, `cursor`, `gemini`, `pi`, or `all`).
        agents: Vec<String>,
        /// Install into a custom or project skills directory (`<DIR>/goatty/SKILL.md`).
        #[arg(long, value_name = "DIR", conflicts_with = "agents")]
        dir: Option<std::path::PathBuf>,
        /// Don't ask; install into all detected agents (or `~/.agents/skills` if none detected).
        #[arg(short, long)]
        yes: bool,
        /// Overwrite an existing custom (non-goatty) `goatty/SKILL.md`.
        #[arg(short, long)]
        force: bool,
    },
    /// Remove goatty's installed SKILL.md from the given agents (or every installed one).
    #[command(visible_alias = "rm")]
    Remove {
        agents: Vec<String>,
        /// Remove from a custom or project skills directory (`<DIR>/goatty/SKILL.md`).
        #[arg(long, value_name = "DIR", conflicts_with = "agents")]
        dir: Option<std::path::PathBuf>,
    },
    /// Print the bundled SKILL.md to stdout.
    Print,
}

impl AgentSkillCmd {
    fn run(self) -> Result<()> {
        use goatty_shell::cmd;
        match self {
            AgentSkillCmd::Status => cmd::agent_skill_status(),
            AgentSkillCmd::Install { agents, dir, yes, force } => cmd::agent_skill_install(&agents, dir.as_deref(), yes, force),
            AgentSkillCmd::Remove { agents, dir } => cmd::agent_skill_remove(&agents, dir.as_deref()),
            AgentSkillCmd::Print => {
                cmd::agent_skill_print();
                Ok(())
            }
        }
    }
}

#[derive(Subcommand)]
enum AgentHooksCmd {
    /// Which agents are set up here and whether goatty's hook is in their config.
    Status,
    /// Add goatty's hook to AGENT's config (claude, codex, copilot, agy,
    /// opencode), or to every agent set up here. The file is backed up first.
    Install {
        agent: Option<String>,
        /// Don't ask before changing the files.
        #[arg(short, long)]
        yes: bool,
    },
    /// Take goatty's hook out again.
    Remove { agent: Option<String> },
}

impl AgentHooksCmd {
    fn run(self) -> Result<()> {
        use goatty_shell::agent_hooks::{Action, Agent};
        let svc = goatty_shell::HostService::from_env(std::env::current_exe().ok());
        let agent = |a: Option<String>| -> Result<Option<Agent>> {
            a.map(|id| Agent::from_id(&id).ok_or_else(|| anyhow::anyhow!("no agent {id:?}: claude, codex, copilot, agy or opencode")))
                .transpose()
        };
        match self {
            AgentHooksCmd::Status => goatty_shell::cmd::agent_hooks(&svc, Action::Status, None, false),
            AgentHooksCmd::Install { agent: a, yes } => goatty_shell::cmd::agent_hooks(&svc, Action::Install, agent(a)?, yes),
            AgentHooksCmd::Remove { agent: a } => goatty_shell::cmd::agent_hooks(&svc, Action::Remove, agent(a)?, false),
        }
    }
}

#[derive(Debug, clap::Args)]
pub struct IcatArgs {
    /// Image files (`-` reads one from standard input).
    #[arg(required = true, value_hint = clap::ValueHint::FilePath)]
    pub files: Vec<std::path::PathBuf>,
    /// At most this many columns wide (default: the terminal's width).
    #[arg(short = 'W', long, value_name = "COLUMNS")]
    pub width: Option<u16>,
    /// At most this many rows high (default: the terminal's height).
    #[arg(short = 'H', long, value_name = "ROWS")]
    pub height: Option<u16>,
    /// Send the images without asking the terminal whether it shows them.
    #[arg(long)]
    pub force: bool,
}

impl IcatArgs {
    /// Show the images; exit status 1 when one couldn't be shown.
    pub fn run(self) -> anyhow::Result<()> {
        let opts = goatty_term::icat::Options { files: self.files, width: self.width, height: self.height, force: self.force };
        if goatty_term::icat::run(&opts)? > 0 {
            std::process::exit(1);
        }
        Ok(())
    }
}

#[derive(Subcommand)]
enum ServiceCmd {
    /// Install and enable the user service (systemd on Linux, LaunchAgent on macOS, Scheduled Task on Windows).
    Install,
    /// Disable and remove the user service.
    Uninstall,
    /// Show whether the user service is installed and running.
    Status,
}

#[derive(clap::Args, Clone, Copy, Default)]
struct ScopeFlags {
    /// Save in the shared config (applies to every synced host).
    #[arg(long, conflicts_with = "host")]
    shared: bool,
    /// Save only on this host (default; recorded as an override if synced).
    #[arg(long)]
    host: bool,
}

impl ScopeFlags {
    fn scope(self) -> goatty_shell::cmd::EditScope {
        edit_scope(self.shared)
    }
}

#[derive(Subcommand)]
enum SnippetCmd {
    /// List your snippets (and plugins' snippets).
    List,
    /// Show one snippet's command, inputs and source.
    Show {
        id: String,
        /// Show a plugin's snippet with that id (default: yours first).
        #[arg(short, long)]
        plugin: Option<String>,
    },
    /// Add a snippet: `goattyd snippet add "Cut video" 'ffmpeg -i {in} -ss {start} -to {end} -c copy {out}'`.
    /// Each `{name}` becomes a text blank; use `import -` for typed inputs, choices, defaults or sources.
    Add {
        title: String,
        line: String,
        #[arg(short, long)]
        description: Option<String>,
        /// Topic tag for filtering (repeatable).
        #[arg(short, long = "tag")]
        tags: Vec<String>,
        /// Add it switched off (visible in Settings, hidden from picker).
        #[arg(long)]
        disabled: bool,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Enable your snippets by id.
    Enable {
        #[arg(required = true)]
        ids: Vec<String>,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Disable your snippets without deleting them.
    Disable {
        #[arg(required = true)]
        ids: Vec<String>,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Remove your snippets (or expansions) by id.
    #[command(visible_alias = "rm")]
    Remove {
        #[arg(required = true)]
        ids: Vec<String>,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Export your snippets and expansions as TOML (stdout if FILE omitted).
    Export { file: Option<std::path::PathBuf> },
    /// Import snippets/expansions from TOML FILE (`-` reads stdin). Supports typed inputs, choices, flags & sources.
    Import {
        file: std::path::PathBuf,
        /// Replace existing entries with the same id.
        #[arg(short, long)]
        force: bool,
        #[command(flatten)]
        scope: ScopeFlags,
    },
}

#[derive(Subcommand)]
enum ExpansionCmd {
    /// List your expansions by group, then each plugin's.
    List,
    /// Add an expansion: `goattyd expansion add gc 'git commit -m "{cursor}"'`.
    Add {
        say: String,
        to: String,
        /// Expand only at the start of a command (default for plain words like `gc`).
        #[arg(long, conflicts_with = "anywhere")]
        command: bool,
        /// Expand anywhere on the line (default for `| top`, `2null`, `--flags`).
        #[arg(long)]
        anywhere: bool,
        /// Placeholder taking a whole number (repeatable).
        #[arg(long = "number", value_name = "NAME")]
        numbers: Vec<String>,
        /// Placeholder taking any word (repeatable).
        #[arg(long = "word", value_name = "NAME")]
        words: Vec<String>,
        /// Group heading in Settings.
        #[arg(short, long)]
        group: Option<String>,
        #[arg(short, long)]
        description: Option<String>,
        /// Explicit id in host.json (default: derived from SAY).
        #[arg(long)]
        id: Option<String>,
        /// Add it switched off.
        #[arg(long)]
        disabled: bool,
        /// Replace an existing expansion with that id.
        #[arg(short, long)]
        force: bool,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Remove your expansions by id.
    #[command(visible_alias = "rm")]
    Remove {
        #[arg(required = true)]
        ids: Vec<String>,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Enable expansions (yours by id, or plugins' with --plugin ID).
    Enable {
        keys: Vec<String>,
        /// That plugin's expansions (all of them if keys omitted).
        #[arg(short, long)]
        plugin: Option<String>,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Disable expansions without removing them (yours or plugins').
    Disable {
        keys: Vec<String>,
        #[arg(short, long)]
        plugin: Option<String>,
        #[command(flatten)]
        scope: ScopeFlags,
    },
}

#[derive(Subcommand)]
enum AliasCmd {
    /// List your aliases and suffix aliases, then each plugin's.
    List,
    /// Add an alias (`goattyd alias add gs git status`) or suffix alias (`--suffix md bat`).
    Add {
        #[command(flatten)]
        kind: SuffixFlag,
        /// Alias name (with --suffix: file extension without the dot).
        name: String,
        /// Command to run (quote pipes/options or place after `--`).
        #[arg(required = true)]
        command: Vec<String>,
        /// Group heading in Settings.
        #[arg(short, long)]
        group: Option<String>,
        #[arg(short, long)]
        description: Option<String>,
        /// Add it switched off.
        #[arg(long)]
        disabled: bool,
        /// Replace an existing alias with that name.
        #[arg(short, long)]
        force: bool,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Edit one of your aliases.
    Edit {
        #[command(flatten)]
        kind: SuffixFlag,
        name: String,
        /// New command.
        #[arg(short, long, allow_hyphen_values = true)]
        command: Option<String>,
        /// Rename it.
        #[arg(short = 'n', long = "name", value_name = "NEW")]
        rename: Option<String>,
        /// Move to another group ("" clears it).
        #[arg(short, long)]
        group: Option<String>,
        #[arg(short, long)]
        description: Option<String>,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Remove your aliases.
    #[command(visible_alias = "rm")]
    Remove {
        #[command(flatten)]
        kind: SuffixFlag,
        #[arg(required = true)]
        names: Vec<String>,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Enable aliases (by name, --group, or --plugin).
    Enable {
        #[command(flatten)]
        kind: SuffixFlag,
        names: Vec<String>,
        #[arg(short, long, conflicts_with = "plugin")]
        group: Option<String>,
        /// That plugin's aliases (all if names omitted).
        #[arg(short, long)]
        plugin: Option<String>,
        #[command(flatten)]
        scope: ScopeFlags,
    },
    /// Disable aliases without removing them (yours or plugins').
    Disable {
        #[command(flatten)]
        kind: SuffixFlag,
        names: Vec<String>,
        #[arg(short, long, conflicts_with = "plugin")]
        group: Option<String>,
        #[arg(short, long)]
        plugin: Option<String>,
        #[command(flatten)]
        scope: ScopeFlags,
    },
}

#[derive(clap::Args)]
struct SuffixFlag {
    /// Suffix aliases (#480): NAME is a file extension (`md`), and typing a file's name
    /// (`README.md`) runs the command with it.
    #[arg(short, long)]
    suffix: bool,
}

impl SuffixFlag {
    fn kind(&self) -> goatty_shell::aliases::Kind {
        if self.suffix { goatty_shell::aliases::Kind::Suffix } else { goatty_shell::aliases::Kind::Name }
    }
}

#[derive(Subcommand)]
enum PluginCmd {
    /// What the registries offer (QUERY matches names, summaries, keywords).
    Search {
        query: Option<String>,
        /// Fetch the registries first.
        #[arg(long)]
        refresh: bool,
    },
    /// Details, settings and permissions of a plugin.
    Info { id: String },
    /// Review and install plugins (ID or ID@VERSION), or one from a directory.
    Install {
        plugins: Vec<String>,
        /// Install the plugin in DIR (development; not verified by any registry).
        #[arg(long, value_name = "DIR")]
        path: Option<std::path::PathBuf>,
        /// Approve the plan without asking (it's still printed).
        #[arg(short, long)]
        yes: bool,
        /// Keep a personal plugin on this host. Without it, a host that
        /// follows the shared config shares it with your other hosts.
        #[arg(long = "host")]
        this_host_only: bool,
    },
    /// Install newer versions from the registries (default: all plugins).
    Update {
        plugins: Vec<String>,
        #[arg(short, long)]
        yes: bool,
    },
    /// Download missing (or outdated) managed tools for installed plugins (default: all enabled plugins).
    Repair {
        plugins: Vec<String>,
        /// Approve the plan without asking (it's still printed).
        #[arg(short, long)]
        yes: bool,
    },
    /// Remove plugins, their programs and their settings.
    Uninstall {
        plugins: Vec<String>,
        /// Also remove the plugins they needed that nothing else needs, without asking.
        #[arg(short, long)]
        yes: bool,
    },
    /// Installed plugins and their state.
    List,
    /// Load an installed plugin in new shells again.
    Enable { id: String },
    /// Keep a plugin installed but out of the shell.
    Disable { id: String },
    /// Change a plugin setting (checked against the plugin's settings). For a
    /// secret, VALUE is `-` and the value comes from stdin.
    Set { id: String, key: String, value: String },
    /// Reset a plugin setting to its default (a secret: forget it).
    Unset { id: String, key: String },
    /// Write a personal plugin (your own scripts and helpers) into goatty's
    /// personal plugins folder, install it and share it with your other hosts.
    Create {
        /// The plugin's id (lowercase letters, digits and '-').
        id: String,
        /// A script to put on PATH in goatty shells, run by its file name
        /// without the extension (repeatable). Without one, a starter script.
        #[arg(long = "script", value_name = "FILE")]
        scripts: Vec<std::path::PathBuf>,
        /// One line about what it's for.
        #[arg(long)]
        summary: Option<String>,
        /// Approve the plan without asking (it's still printed).
        #[arg(short, long)]
        yes: bool,
        /// Keep a personal plugin on this host. Without it, a host that
        /// follows the shared config shares it with your other hosts.
        #[arg(long = "host")]
        this_host_only: bool,
    },
    /// Install a personal plugin again from its folder, after you changed it
    /// (or for the first time, when `create` wasn't approved).
    Reload {
        id: String,
        /// Approve the plan without asking (it's still printed).
        #[arg(short, long)]
        yes: bool,
        /// Keep a personal plugin on this host. Without it, a host that
        /// follows the shared config shares it with your other hosts.
        #[arg(long = "host")]
        this_host_only: bool,
    },
    /// Check a plugin folder (or a personal plugin by id) against this
    /// goattyd and print the plan its install would show. Installs nothing.
    Validate {
        /// A plugin folder, or the id of a personal plugin in goatty's plugins folder.
        #[arg(default_value = ".")]
        target: String,
    },
    /// Put a personal plugin into the shared shell config, so every host
    /// that follows it installs it the next time it syncs.
    Share {
        id: String,
        /// Take it out of the shared config instead (hosts that got it
        /// from there uninstall it).
        #[arg(long)]
        remove: bool,
    },
    /// Plugin registries.
    #[command(subcommand)]
    Registry(RegistryCmd),
}

#[derive(Subcommand)]
enum RegistryCmd {
    /// The registries and their state.
    List {
        #[arg(long)]
        refresh: bool,
    },
    /// Fetch every registry now.
    Refresh,
    /// Trust another registry: URL of its .tar.gz (or an absolute directory) and its signing key.
    Add {
        name: String,
        url: String,
        /// Public key (hex) that signs its index (repeatable).
        #[arg(long = "key", required = true)]
        keys: Vec<String>,
    },
    /// Stop using an added registry (installed plugins stay).
    Remove { name: String },
}

#[derive(Subcommand)]
enum SettingsCmd {
    /// Where host.json is.
    Path,
    /// Print what's stored, `--all` values, or one dotted KEY.
    Show {
        key: Option<String>,
        #[arg(long, conflicts_with = "key")]
        all: bool,
    },
    /// Check host.json (or FILE); exit status 1 on problems.
    Validate { file: Option<std::path::PathBuf> },
    /// Set a dotted KEY (e.g. history.size 5000); builds and activates the shell configuration.
    /// On a host that follows the shared config, the change is this host's override.
    Set {
        key: String,
        value: String,
        /// Change it in the shared config, for every host that follows it.
        #[arg(long, conflicts_with = "host")]
        shared: bool,
        /// Only on this host (the default).
        #[arg(long)]
        host: bool,
    },
    /// Reset KEY to its default.
    Unset {
        key: String,
        #[arg(long, conflicts_with = "host")]
        shared: bool,
        #[arg(long)]
        host: bool,
    },
}

#[derive(Subcommand)]
enum SyncCmd {
    /// This host's view of the shared shell config: whether it follows it,
    /// trusted devices, overrides, plugins that need a review.
    Status {
        #[arg(long)]
        json: bool,
    },
    /// Resolve and apply the shared config now.
    Apply,
}

#[derive(Subcommand)]
enum ShellCmd {
    /// What the managed shell loads, what's missing, and its startup time.
    Status,
    /// Install the tools of goatty's built-in plugins into goatty's data
    /// directory (no sudo). Without names: missing default ones plus outdated
    /// managed copies (what `goatty-setup` runs).
    Install {
        /// Built-in plugins: fzf, fzf-tab, autosuggestions, syntax-highlighting, starship.
        tools: Vec<String>,
        /// Don't ask before downloading.
        #[arg(short, long)]
        yes: bool,
    },
    /// Update goatty's managed copies of built-in plugins' tools to the pinned
    /// versions (no sudo). Without names: all outdated managed copies.
    Update {
        /// Built-in plugins: fzf, fzf-tab, autosuggestions, syntax-highlighting, starship.
        tools: Vec<String>,
        /// Don't ask before downloading.
        #[arg(short, long)]
        yes: bool,
    },
    /// Remove goatty's downloads of built-in plugins' tools (the plugins stay on; system copies still work).
    Uninstall {
        tools: Vec<String>,
        #[arg(long, conflicts_with = "tools")]
        all: bool,
    },
    /// Stop new shells from mentioning missing tools.
    Dismiss,
    /// List the built shell configurations (generations) and what each changed.
    Generations,
    /// Name a generation, so it's easy to find again: `goattyd shell name 7 before trying fish`.
    /// Without a name: remove it.
    Name { generation: u32, name: Vec<String> },
    /// Show how the current settings would change the generated files; with a
    /// generation, what that one changed.
    Diff { generation: Option<u32> },
    /// Activate an older generation (default: the previous one) and restore
    /// the settings it was built from.
    Rollback { generation: Option<u32> },
    /// Ask the daemon's running managed shells to restart with the active
    /// configuration (idle ones now, busy ones at their next prompt).
    Reload,
    /// What goatty imports from your own shell's startup files (PATH folders
    /// and variables), and the aliases it can copy into goatty's.
    Import {
        /// Run your shell now to see what it sets up (also while the import is off).
        #[arg(long)]
        refresh: bool,
    },
    /// goatty's shell in every terminal: one line in your shell startup file
    /// makes every interactive shell on this host (IDE terminals, other
    /// terminals, SSH logins) run goatty's shell. Without an argument: whether
    /// it's on.
    Everywhere {
        #[arg(value_enum, default_value_t = Everywhere::Status)]
        action: Everywhere,
        /// Don't ask before adding the line.
        #[arg(short, long)]
        yes: bool,
    },
    /// Bring the shell configuration and what goatty imports from your own
    /// shell up to date now, as a new goatty tab would. Shells outside goatty
    /// run it when a startup file changed.
    Refresh {
        /// Return after this many seconds at most; the refresh finishes in the background.
        #[arg(long, value_name = "SECS")]
        wait: Option<f64>,
    },
}

#[derive(Clone, Copy, clap::ValueEnum)]
enum Everywhere {
    Status,
    On,
    Off,
}

const CLIENT: &str = concat!("goattyd-cli ", env!("CARGO_PKG_VERSION"));

fn edit_scope(shared: bool) -> goatty_shell::cmd::EditScope {
    if shared { goatty_shell::cmd::EditScope::Shared } else { goatty_shell::cmd::EditScope::Host }
}

/// macOS: a goattyd started by launchd or over SSH gets
/// `/usr/bin:/bin:/usr/sbin:/sbin`, so plugin plans wouldn't find
/// Homebrew's copies of the tools (the only copy of eza on a Mac, #412).
/// Appends what a login shell has, where missing, as goatty.app does.
#[cfg(target_os = "macos")]
fn macos_login_path() {
    let current = std::env::var("PATH").unwrap_or_default();
    let path = goatty_term::pty::login_path(&current);
    if path != current {
        // SAFETY: called first thing in `main`, before goattyd starts any
        // thread, so nothing reads the environment concurrently.
        unsafe { std::env::set_var("PATH", path) };
    }
}

fn main() -> Result<()> {
    #[cfg(target_os = "macos")]
    macos_login_path();
    let cli = Cli::parse();
    let cmd = cli.cmd.unwrap_or(Cmd::Serve { restore: None, log: None });
    if matches!(cmd, Cmd::Serve { .. }) {
        // systemd's variables, before any thread starts.
        goatty_daemon::systemd::capture_env();
    }
    // The proxy's stderr goes back over ssh into the GUI's log: keep it quiet.
    // Silence rio_vt's [unhandled osc_dispatch] warnings (e.g. systemd OSC 3008) by default (#20).
    let default_level = if matches!(
        cmd,
        Cmd::Proxy
            | Cmd::RestoreVersion
            | Cmd::WslKeep
            | Cmd::Shell(_)
            | Cmd::Settings(_)
            | Cmd::Sync(_)
            | Cmd::Plugin(_)
            | Cmd::Alias(_)
            | Cmd::Snippet(_)
            | Cmd::Expansion(_)
            | Cmd::Net(_)
            | Cmd::SshCode(_)
            | Cmd::AgentSkill(_)
            | Cmd::AgentHooks(_)
            | Cmd::AgentHook { .. }
            | Cmd::ApplySystemPath { .. }
    ) {
        "warn,rio_vt=error"
    } else {
        "info,rio_vt=error"
    };
    let mut logger = env_logger::Builder::from_env(env_logger::Env::default().default_filter_or(default_level));
    if let Cmd::Serve { log: Some(ref path), .. } = cmd {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
            && let Err(e) = std::fs::create_dir_all(parent)
        {
            st::eprintln!("goattyd: {} couldn't create log directory {}: {e}", st::warn("warning:"), parent.display());
        }
        match std::fs::OpenOptions::new().create(true).append(true).open(path) {
            Ok(file) => {
                logger.target(env_logger::Target::Pipe(Box::new(file)));
            }
            Err(e) => {
                st::eprintln!("goattyd: {} couldn't open --log {}: {e}; logging to stderr", st::warn("warning:"), path.display());
            }
        }
    }
    logger.init();

    match cmd {
        Cmd::Serve { restore, .. } => {
            // Keep goattyd's completions (and those of goatty's tool copies)
            // in the managed shell current, off the startup path.
            let _ = std::thread::Builder::new().name("completions".into()).spawn(|| {
                let dirs = goatty_shell::Dirs::from_env();
                let shell = if cfg!(windows) { clap_complete::Shell::PowerShell } else { clap_complete::Shell::Zsh };
                goatty_shell::completions::write_own_if_stale(dirs.as_ref(), "goattyd", || completion_script(shell));
                if let Some(dirs) = &dirs {
                    goatty_shell::completions::backfill(dirs);
                }
            });
            let start = match restore {
                Some(file) => goatty_daemon::Start::Restore(file),
                None => goatty_daemon::Start::Normal,
            };
            goatty_daemon::serve(&goatty_proto::socket_path(), start)
        }
        Cmd::RestoreVersion => {
            println!("{}", goatty_daemon::STATE_VERSION);
            Ok(())
        }
        Cmd::Restart { force } => restart(force),
        Cmd::Completions { shell } => {
            print!("{}", completion_script(shell));
            Ok(())
        }
        Cmd::Icat(args) => args.run(),
        Cmd::AgentSkill(cmd) => cmd.run(),
        Cmd::AgentHooks(cmd) => cmd.run(),
        Cmd::AgentHook { agent } => {
            let report = goatty_config::agent_report_file();
            goatty_shell::agent_hooks::run_hook(&agent, std::io::stdin().lock(), std::io::stdout().lock(), report.as_deref());
            Ok(())
        }
        Cmd::ApplySystemPath { plan, result, sha256 } => goatty_shell::path_edit::run_elevated_plan(&plan, &result, &sha256),
        Cmd::Proxy => goatty_daemon::proxy(),
        Cmd::WslKeep => goatty_daemon::wsl::keep(),
        Cmd::List => {
            let list = Control::connect_local(CLIENT)?.list_sessions()?;
            if list.is_empty() {
                println!("no sessions");
            }
            for s in list {
                println!(
                    "{:>3}  pid {:<8} {}x{:<4} attached {}  running {:<10} cwd {}  {}",
                    s.id,
                    s.pid.map(|p| p.to_string()).unwrap_or_default(),
                    s.cols,
                    s.rows,
                    s.attached,
                    s.process.unwrap_or_else(|| "?".into()),
                    s.cwd.unwrap_or_default(),
                    s.title
                );
            }
            Ok(())
        }
        Cmd::Workspaces => {
            let list = Control::connect_local(CLIENT)?.list_workspaces()?;
            let width = list.iter().map(|w| w.name.chars().count()).max().unwrap_or(0);
            let newest = list.iter().map(|w| w.active).max();
            for w in list {
                let count = |n: usize, one: &str, many: &str| if n == 1 { format!("1 {one}") } else { format!("{n} {many}") };
                let peers = if w.peers.is_empty() {
                    String::new()
                } else {
                    let names: Vec<&str> = w.peers.iter().map(|p| p.label.as_str()).collect();
                    format!("  [+{}]", names.join(", "))
                };
                println!(
                    "{:<width$}  {:<8} {:<12} {:<10}{}{}",
                    w.name,
                    count(w.tabs as usize, "tab", "tabs"),
                    count(w.sessions.len(), "session", "sessions"),
                    count(w.views as usize, "window", "windows"),
                    peers,
                    if Some(w.active) == newest { "  (most recent)" } else { "" },
                );
            }
            Ok(())
        }
        Cmd::Kill { id } => Control::connect_local(CLIENT)?.kill(id),
        Cmd::Send { id, text } => {
            let data = text.replace("\\r", "\r").replace("\\n", "\n").replace("\\e", "\x1b").into_bytes();
            Control::connect_local(CLIENT)?.send_input(id, data)
        }
        Cmd::Stop { force } => stop(force),
        Cmd::SshCode(args) => ssh_code_cmd::run(args),
        Cmd::Net(cmd) => net_cmd::run(cmd, CLIENT),
        Cmd::Service(cmd) => match cmd {
            ServiceCmd::Install => service_install(),
            ServiceCmd::Uninstall => service_uninstall(),
            ServiceCmd::Status => service_status(),
        },
        Cmd::Settings(cmd) => {
            use goatty_shell::cmd;
            let svc = goatty_shell::HostService::from_env(std::env::current_exe().ok());
            match cmd {
                SettingsCmd::Path => cmd::settings_path(&svc),
                SettingsCmd::Show { key, all } => cmd::settings_show(&svc, key.as_deref(), all),
                SettingsCmd::Validate { file } => cmd::settings_validate(&svc, file.as_deref()),
                SettingsCmd::Set { key, value, shared, host: _ } => cmd::settings_set(&svc, &key, &value, edit_scope(shared)),
                SettingsCmd::Unset { key, shared, host: _ } => cmd::settings_unset(&svc, &key, edit_scope(shared)),
            }
        }
        Cmd::Sync(cmd) => {
            use goatty_shell::cmd;
            let svc = goatty_shell::HostService::from_env(std::env::current_exe().ok());
            match cmd {
                SyncCmd::Status { json } => cmd::sync_status(&svc, json),
                SyncCmd::Apply => cmd::sync_apply(&svc),
            }
        }
        Cmd::Plugin(cmd) => {
            use goatty_shell::plugins::cmd;
            let svc = goatty_shell::HostService::from_env(std::env::current_exe().ok());
            match cmd {
                PluginCmd::Search { query, refresh } => cmd::search(&svc, query.as_deref(), refresh),
                PluginCmd::Info { id } => cmd::info(&svc, &id),
                PluginCmd::Install { plugins, path, yes, this_host_only } => {
                    cmd::install(&svc, &plugins, path.as_deref(), yes, this_host_only)
                }
                PluginCmd::Update { plugins, yes } => cmd::update(&svc, &plugins, yes),
                PluginCmd::Repair { plugins, yes } => cmd::repair(&svc, &plugins, yes),
                PluginCmd::Uninstall { plugins, yes } => cmd::uninstall(&svc, &plugins, yes),
                PluginCmd::List => cmd::list(&svc),
                PluginCmd::Enable { id } => cmd::set_enabled(&svc, &id, true),
                PluginCmd::Disable { id } => cmd::set_enabled(&svc, &id, false),
                PluginCmd::Set { id, key, value } => cmd::set(&svc, &id, &key, Some(&value)),
                PluginCmd::Unset { id, key } => cmd::set(&svc, &id, &key, None),
                PluginCmd::Create { id, scripts, summary, yes, this_host_only } => {
                    cmd::create(&svc, &id, &scripts, summary.as_deref(), yes, this_host_only)
                }
                PluginCmd::Reload { id, yes, this_host_only } => cmd::reload(&svc, &id, yes, this_host_only),
                PluginCmd::Validate { target } => cmd::validate(&svc, &target),
                PluginCmd::Share { id, remove } => cmd::share(&svc, &id, remove),
                PluginCmd::Registry(r) => match r {
                    RegistryCmd::List { refresh } => cmd::registries(&svc, refresh),
                    RegistryCmd::Refresh => cmd::registries(&svc, true),
                    RegistryCmd::Add { name, url, keys } => cmd::registry_add(&svc, &name, &url, &keys),
                    RegistryCmd::Remove { name } => cmd::registry_remove(&svc, &name),
                },
            }
        }
        Cmd::Alias(cmd) => {
            use goatty_shell::aliases::cmd;
            let svc = goatty_shell::HostService::from_env(std::env::current_exe().ok());
            match cmd {
                AliasCmd::List => cmd::list(&svc),
                AliasCmd::Add { kind, name, command, group, description, disabled, force, scope } => cmd::add(
                    &svc,
                    kind.kind(),
                    &name,
                    &cmd::command_from(&command),
                    group.as_deref(),
                    description.as_deref(),
                    !disabled,
                    force,
                    scope.scope(),
                ),
                AliasCmd::Edit { kind, name, command, rename, group, description, scope } => {
                    cmd::edit(&svc, kind.kind(), &name, cmd::Edit { rename, command, group, description }, scope.scope())
                }
                AliasCmd::Remove { kind, names, scope } => cmd::remove(&svc, kind.kind(), &names, scope.scope()),
                AliasCmd::Enable { kind, names, group, plugin, scope } => {
                    cmd::set_enabled(&svc, kind.kind(), cmd::Selection { names, group, plugin }, true, scope.scope())
                }
                AliasCmd::Disable { kind, names, group, plugin, scope } => {
                    cmd::set_enabled(&svc, kind.kind(), cmd::Selection { names, group, plugin }, false, scope.scope())
                }
            }
        }
        Cmd::Snippet(cmd) => {
            use goatty_shell::snippet_cmd as cmd;
            let svc = goatty_shell::HostService::from_env(std::env::current_exe().ok());
            match cmd {
                SnippetCmd::List => cmd::list(&svc),
                SnippetCmd::Show { id, plugin } => cmd::show(&svc, &id, plugin.as_deref()),
                SnippetCmd::Add { title, line, description, tags, disabled, scope } => {
                    cmd::add(&svc, &title, &line, description.as_deref(), &tags, disabled, scope.scope())
                }
                SnippetCmd::Enable { ids, scope } => cmd::set_enabled(&svc, &ids, true, scope.scope()),
                SnippetCmd::Disable { ids, scope } => cmd::set_enabled(&svc, &ids, false, scope.scope()),
                SnippetCmd::Remove { ids, scope } => cmd::remove(&svc, &ids, scope.scope()),
                SnippetCmd::Export { file } => cmd::export(&svc, file.as_deref()),
                SnippetCmd::Import { file, force, scope } => cmd::import(&svc, &file, force, scope.scope()),
            }
        }
        Cmd::Expansion(cmd) => {
            use goatty_shell::expansion_cmd as cmd;
            let svc = goatty_shell::HostService::from_env(std::env::current_exe().ok());
            match cmd {
                ExpansionCmd::List => cmd::list(&svc),
                ExpansionCmd::Add { say, to, command, anywhere, numbers, words, group, description, id, disabled, force, scope } => {
                    use goatty_plugin::snippets::Position;
                    let position = if command {
                        Some(Position::Command)
                    } else if anywhere {
                        Some(Position::Anywhere)
                    } else {
                        None
                    };
                    cmd::add(&svc, cmd::Add { say, to, position, numbers, words, group, description, id, disabled, force }, scope.scope())
                }
                ExpansionCmd::Remove { ids, scope } => cmd::remove(&svc, &ids, scope.scope()),
                ExpansionCmd::Enable { keys, plugin, scope } => cmd::set_enabled(&svc, &keys, plugin.as_deref(), true, scope.scope()),
                ExpansionCmd::Disable { keys, plugin, scope } => cmd::set_enabled(&svc, &keys, plugin.as_deref(), false, scope.scope()),
            }
        }
        Cmd::Shell(cmd) => {
            use goatty_shell::cmd;
            let host = goatty_config::load_host();
            let launcher = goatty_shell::Launcher::from_env(std::env::current_exe().ok());
            let host_file = || goatty_config::host_file().ok_or_else(|| anyhow::anyhow!("$HOME is not set"));
            match cmd {
                ShellCmd::Status => cmd::status(&goatty_shell::HostService::from_env(std::env::current_exe().ok())),
                ShellCmd::Install { tools, yes } => cmd::install(&host, &launcher, &tools, yes),
                ShellCmd::Update { tools, yes } => cmd::update(&host, &launcher, &tools, yes),
                ShellCmd::Generations => cmd::generations(&launcher),
                ShellCmd::Name { generation, name } => cmd::name(&launcher, generation, &name),
                ShellCmd::Diff { generation } => cmd::diff(&host, &launcher, generation),
                ShellCmd::Rollback { generation } => cmd::rollback(&launcher, &host_file()?, generation),
                ShellCmd::Uninstall { tools, all } => cmd::uninstall(&launcher, &tools, all),
                ShellCmd::Dismiss => cmd::dismiss(&launcher),
                ShellCmd::Import { refresh } => cmd::import(&goatty_shell::HostService::from_env(std::env::current_exe().ok()), refresh),
                ShellCmd::Reload => {
                    let n = Control::connect_local(CLIENT)?.reload_shells()?;
                    println!("asked {n} running shell(s) to reload");
                    Ok(())
                }
                ShellCmd::Everywhere { action, yes } => {
                    use goatty_shell::everywhere::Action;
                    let action = match action {
                        Everywhere::Status => Action::Status,
                        Everywhere::On => Action::On,
                        Everywhere::Off => Action::Off,
                    };
                    cmd::everywhere(&goatty_shell::HostService::from_env(std::env::current_exe().ok()), action, yes)
                }
                ShellCmd::Refresh { wait: Some(secs) } => cmd::refresh_detached(std::time::Duration::from_secs_f64(secs.clamp(0., 60.))),
                ShellCmd::Refresh { wait: None } => match refresh_via_daemon() {
                    Some(r) => r,
                    None => cmd::refresh(&goatty_shell::HostService::from_env(std::env::current_exe().ok())),
                },
            }
        }
    }
}

/// `goattyd shell refresh` through the running goattyd, which harvests with
/// its own environment (the one the import compares against). `None`: no
/// goattyd here, or one that couldn't do it (older than `refresh`, or it
/// failed), so this process does it: the refresh stamp has to move on, or
/// every new shell outside goatty would ask again.
fn refresh_via_daemon() -> Option<Result<()>> {
    let request = serde_json::to_string(&goatty_shell::setup::Request::Refresh).ok()?;
    let mut c = Control::connect_within(&goatty_proto::socket_path(), CLIENT, Some(std::time::Duration::from_secs(2))).ok()?;
    if c.protocol_version() < goatty_proto::SHELL_SINCE {
        return None;
    }
    let done = c.shell(request).and_then(|reply| match serde_json::from_str(&reply)? {
        goatty_shell::setup::Reply::Done => Ok(()),
        other => anyhow::bail!("unexpected reply from goattyd: {other:?}"),
    });
    match done {
        Ok(()) => Some(Ok(())),
        Err(e) => {
            log::info!("goattyd didn't refresh ({e:#}); doing it here");
            None
        }
    }
}

/// goattyd's completion script for `shell`.
fn completion_script(shell: clap_complete::Shell) -> String {
    use clap::CommandFactory;
    let mut out = Vec::new();
    clap_complete::generate(shell, &mut Cli::command(), "goattyd", &mut out);
    String::from_utf8_lossy(&out).into_owned()
}

/// `goattyd restart`: replace the running daemon with this goattyd.
fn restart(force: bool) -> Result<()> {
    use goatty_client::local::{Restarted, Stopped, restart_daemon};
    let exe = std::env::current_exe()?;
    match restart_daemon(Some(&exe), force)? {
        Restarted::NotRunning => st::eprintln!("{}", st::warn("goattyd isn't running")),
        Restarted::Kept { sessions } => {
            st::eprintln!("{} {} now; its {sessions} session(s) kept running", st::good("goattyd runs"), st::bold(exe.display()))
        }
        Restarted::Stopped(how) => {
            let why = match how {
                Stopped::Service { why } | Stopped::Killed { why, .. } => format!(" ({why})"),
                Stopped::NotRunning | Stopped::Asked => String::new(),
            };
            st::eprintln!("{}{why}, which ended its sessions; the next connection starts this one", st::warn("stopped the old goattyd"));
        }
    }
    Ok(())
}

/// `goattyd stop`: ask the daemon to shut down; with `force`, stop one that
/// doesn't speak our protocol too (old versions, after an upgrade).
fn stop(force: bool) -> Result<()> {
    use goatty_client::local::{Stopped, stop_daemon};
    match stop_daemon(force)? {
        Stopped::NotRunning => st::eprintln!("{}", st::warn("goattyd isn't running")),
        Stopped::Asked => {}
        Stopped::Service { why } => st::eprintln!("goattyd: {why}\n{} {}", st::good("stopped"), goatty_client::service::service_name()),
        Stopped::Killed { pid, why } => st::eprintln!("goattyd: {why}\n{} pid {pid}", st::good("stopped")),
    }
    Ok(())
}

fn service_install() -> Result<()> {
    use goatty_client::service;
    let exe = std::env::current_exe()?;
    let done = service::install(&exe, &goatty_proto::socket_path())?;
    #[cfg(target_os = "macos")]
    {
        st::println!("{} {} in {}", st::good("installed"), service::LAUNCHD_PLIST, done.unit_dir.display());
        if done.started {
            st::println!(
                "{} {}",
                st::good("goattyd now starts through launchd on the first connection"),
                st::dim(format!("(logs: {})", service::logs_hint()))
            );
        } else {
            st::println!(
                "{}\n{}",
                st::warn("a goattyd started outside launchd is still running; launchd takes over once it stops"),
                st::rich("(`goattyd stop` ends its sessions now, or it happens at your next login)")
            );
        }
    }
    #[cfg(windows)]
    {
        st::println!("{} Scheduled Task \\{} (logs: {})", st::good("registered"), service::WINDOWS_TASK_NAME, service::logs_hint());
        if done.started {
            st::println!("{}", st::good("goattyd is now running in the background and will start automatically at logon"));
        } else {
            st::println!(
                "{}\n{}",
                st::warn("a goattyd started outside Task Scheduler is still running; the Scheduled Task takes over once it stops"),
                st::rich("(`goattyd stop` ends its sessions now, or it happens at your next logon)")
            );
        }
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        st::println!("{} {} and {} in {}", st::good("installed"), service::SOCKET_UNIT, service::SERVICE_UNIT, done.unit_dir.display());
        if done.started {
            st::println!(
                "{} {}",
                st::good("goattyd now starts through systemd on the first connection"),
                st::dim("(logs: journalctl --user -u goattyd)")
            );
        } else {
            st::println!(
                "{}\n{}",
                st::warn("a goattyd started outside systemd is still running; systemd takes over once it stops"),
                st::rich("(`goattyd stop` ends its sessions now, or it happens at your next login)")
            );
        }
        print_linger(done.linger);
    }
    Ok(())
}

#[cfg(all(not(target_os = "macos"), not(windows)))]
fn print_linger(linger: Option<bool>) {
    match linger {
        Some(true) => st::println!("{}: goattyd and its sessions keep running after you log out", st::good("lingering is on")),
        Some(false) => st::println!(
            "{}: systemd stops goattyd, and every session in it, when your last login session ends.\n{}",
            st::warn("lingering is off"),
            st::rich("On a server, keep them with `loginctl enable-linger` (may ask for your password).")
        ),
        None => st::println!("{}", st::rich("couldn't check lingering (`loginctl show-user $USER -p Linger`)")),
    }
}

fn service_uninstall() -> Result<()> {
    let removed = goatty_client::service::uninstall()?;
    #[cfg(target_os = "macos")]
    {
        if removed {
            st::println!("{} {}", st::good("unloaded and removed"), goatty_client::service::LAUNCHD_PLIST);
        } else {
            println!("goattyd's launchd agent isn't installed");
        }
    }
    #[cfg(windows)]
    {
        if removed {
            st::println!("{} Scheduled Task \\{}", st::good("removed"), goatty_client::service::WINDOWS_TASK_NAME);
        } else {
            println!("goattyd's Scheduled Task isn't installed");
        }
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        if removed {
            st::println!(
                "{} goattyd's systemd units; {}",
                st::good("removed"),
                st::rich("a running goattyd keeps its sessions until `goattyd stop`")
            );
        } else {
            println!("goattyd's systemd units aren't installed");
        }
    }
    Ok(())
}

fn service_status() -> Result<()> {
    let s = goatty_client::service::status();
    #[cfg(not(windows))]
    let dir = s.unit_dir.as_ref().map(|d| d.display().to_string()).unwrap_or_else(|| "?".into());
    if !s.installed {
        #[cfg(target_os = "macos")]
        st::println!(
            "{} {}",
            st::warn("not installed"),
            st::rich(&format!("(plist would go to {dir}); `goattyd service install` sets it up"))
        );
        #[cfg(windows)]
        st::println!(
            "{} {}",
            st::warn("not installed"),
            st::rich(&format!("(Scheduled Task \\{}); `goattyd service install` sets it up", goatty_client::service::WINDOWS_TASK_NAME))
        );
        #[cfg(all(not(target_os = "macos"), not(windows)))]
        st::println!(
            "{} {}",
            st::warn("not installed"),
            st::rich(&format!("(units would go to {dir}); `goattyd service install` sets them up"))
        );
        return Ok(());
    }
    #[cfg(windows)]
    st::println!("{} as Scheduled Task \\{}", st::good("installed"), goatty_client::service::WINDOWS_TASK_NAME);
    #[cfg(not(windows))]
    st::println!("{} in {}", st::good("installed"), st::bold(&dir));
    if let Some(exec) = &s.exec_start {
        st::println!("{} {exec}", st::label("runs", 9));
    }
    let state = |on: bool| if on { st::good("active").to_string() } else { st::warn("inactive").to_string() };
    st::println!("{} {}", st::label("socket", 9), state(s.socket_active));
    st::println!("{} {}", st::label("service", 9), state(s.service_active));
    #[cfg(target_os = "macos")]
    {
        if let Some(log) = &s.log_path {
            st::println!("{} {}", st::label("logs", 9), log.display());
        }
        st::println!(
            "{} {}",
            st::label("sessions", 9),
            st::rich("survive `goattyd restart` (re-exec); crashes and `launchctl kickstart -k` end them (launchd has no fd store)")
        );
    }
    #[cfg(windows)]
    {
        if let Some(log) = &s.log_path {
            st::println!("{} {}", st::label("logs", 9), log.display());
        }
        st::println!(
            "{} {}",
            st::label("sessions", 9),
            st::rich("end when goattyd stops or restarts (Windows has no execve or ConPTY handle handoff)")
        );
    }
    #[cfg(all(not(target_os = "macos"), not(windows)))]
    {
        if s.keeps_sessions {
            st::println!(
                "{} {}",
                st::label("sessions", 9),
                st::rich("survive daemon restarts and crashes; `systemctl --user stop goattyd` ends them")
            );
        } else {
            st::println!(
                "{} {}",
                st::label("sessions", 9),
                st::rich("end when the daemon does: units from an older goattyd (`goattyd service install` updates them)")
            );
        }
        print_linger(s.linger);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    #[test]
    fn cli_is_consistent() {
        use clap::CommandFactory;
        super::Cli::command().debug_assert();
    }

    #[test]
    fn zsh_completions() {
        let s = super::completion_script(clap_complete::Shell::Zsh);
        assert!(s.starts_with("#compdef goattyd"), "{s}");
        assert!(s.contains("rollback") && s.contains("registry"), "subcommands are in it");
    }
}
