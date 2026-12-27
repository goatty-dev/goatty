//! The commands for working with a host that `goatty` and `goattyd` share:
//! sessions, the managed shell, plugins, aliases, coding agents.
//!
//! Only the definitions live here, so both binaries have the same help and
//! completions. goattyd runs them (`goatty-daemon/src/main.rs`); goatty hands
//! them to the goattyd next to it (`goatty-app/src/forward.rs`), because a
//! remote host has only goattyd.
//!
//! What belongs here is what people use day to day and what means the same in
//! both binaries. Running the daemon (`stop`, `restart`, `service`) stays with
//! goattyd, and so do its `settings`, `net` and `sync`: goatty has commands of
//! its own by those names.

use std::path::PathBuf;

use clap::Subcommand;

/// See the module docs. The help is shown by both binaries, so examples in it
/// leave out the program's name.
#[derive(Debug, Subcommand)]
pub enum HostCommand {
    /// List sessions.
    List,
    /// List workspaces: each one's tabs, sessions and the windows showing it.
    Workspaces,
    /// Kill a session.
    Kill { id: u64 },
    /// Type text into a session. `\r`, `\n` and `\e` are unescaped (`\r` = Enter).
    Send { id: u64, text: String },
    /// goatty's managed shell on this host (zsh on Unix, PowerShell on Windows): status, tool installs and updates.
    #[command(subcommand)]
    Shell(ShellCmd),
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
    /// Install or manage the bundled Goatty skill (SKILL.md) for coding agents
    /// (Claude Code, Codex, Copilot CLI, Antigravity, OpenCode, Cursor, Gemini CLI, Pi, ~/.agents).
    #[command(subcommand, visible_alias = "agent-skills")]
    AgentSkill(AgentSkillCmd),
    /// Session hooks in coding agents' configs, so a tab resumes the agent's
    /// conversation after a reboot (Claude Code, Codex, Copilot, Antigravity, OpenCode).
    #[command(subcommand)]
    AgentHooks(AgentHooksCmd),
    /// A code that lets goatty on a phone reach this computer over SSH, without Tailscale:
    /// its addresses, port, user and host key fingerprints (nothing secret).
    SshCode(SshCodeArgs),
}

#[derive(Debug, Subcommand)]
pub enum AgentSkillCmd {
    /// Show which coding agents are detected here and whether the goatty skill is installed.
    Status,
    /// Install the goatty SKILL.md for coding agents (asks which agents if omitted).
    Install {
        /// Agent ids (`agents`, `claude`, `codex`, `copilot`, `agy`, `opencode`, `cursor`, `gemini`, `pi`, or `all`).
        agents: Vec<String>,
        /// Install into a custom or project skills directory (`<DIR>/goatty/SKILL.md`).
        #[arg(long, value_name = "DIR", conflicts_with = "agents")]
        dir: Option<PathBuf>,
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
        dir: Option<PathBuf>,
    },
    /// Print the bundled SKILL.md to stdout.
    Print,
}

#[derive(Debug, Subcommand)]
pub enum AgentHooksCmd {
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

#[derive(Debug, clap::Args, Clone, Copy, Default)]
pub struct ScopeFlags {
    /// Save in the shared config (applies to every synced host).
    #[arg(long, conflicts_with = "host")]
    pub shared: bool,
    /// Save only on this host (default; recorded as an override if synced).
    #[arg(long)]
    pub host: bool,
}

impl ScopeFlags {
    pub fn scope(self) -> crate::cmd::EditScope {
        edit_scope(self.shared)
    }
}

pub fn edit_scope(shared: bool) -> crate::cmd::EditScope {
    if shared { crate::cmd::EditScope::Shared } else { crate::cmd::EditScope::Host }
}

#[derive(Debug, Subcommand)]
pub enum SnippetCmd {
    /// List your snippets (and plugins' snippets).
    List,
    /// Show one snippet's command, inputs and source.
    Show {
        id: String,
        /// Show a plugin's snippet with that id (default: yours first).
        #[arg(short, long)]
        plugin: Option<String>,
    },
    /// Add a snippet: `snippet add "Cut video" 'ffmpeg -i {in} -ss {start} -to {end} -c copy {out}'`.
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
    Export { file: Option<PathBuf> },
    /// Import snippets/expansions from TOML FILE (`-` reads stdin). Supports typed inputs, choices, flags & sources.
    Import {
        file: PathBuf,
        /// Replace existing entries with the same id.
        #[arg(short, long)]
        force: bool,
        #[command(flatten)]
        scope: ScopeFlags,
    },
}

#[derive(Debug, Subcommand)]
pub enum ExpansionCmd {
    /// List your expansions by group, then each plugin's.
    List,
    /// Add an expansion: `expansion add gc 'git commit -m "{cursor}"'`.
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

#[derive(Debug, Subcommand)]
pub enum AliasCmd {
    /// List your aliases and suffix aliases, then each plugin's.
    List,
    /// Add an alias (`alias add gs git status`) or suffix alias (`--suffix md bat`).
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

#[derive(Debug, clap::Args)]
pub struct SuffixFlag {
    /// Suffix aliases (#480): NAME is a file extension (`md`), and typing a file's name
    /// (`README.md`) runs the command with it.
    #[arg(short, long)]
    pub suffix: bool,
}

impl SuffixFlag {
    pub fn kind(&self) -> crate::aliases::Kind {
        if self.suffix { crate::aliases::Kind::Suffix } else { crate::aliases::Kind::Name }
    }
}

#[derive(Debug, Subcommand)]
pub enum PluginCmd {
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
        path: Option<PathBuf>,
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
        scripts: Vec<PathBuf>,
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

#[derive(Debug, Subcommand)]
pub enum RegistryCmd {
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

#[derive(Debug, Subcommand)]
pub enum ShellCmd {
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
    /// Name a generation, so it's easy to find again: `shell name 7 before trying fish`.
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

#[derive(Debug, Clone, Copy, clap::ValueEnum)]
pub enum Everywhere {
    Status,
    On,
    Off,
}

#[derive(Debug, clap::Args)]
pub struct SshCodeArgs {
    /// Also draw it as a QR code, to scan with a phone.
    #[arg(long)]
    pub qr: bool,
    /// Add a name or address that works from elsewhere, such as your router's DynDNS name (repeatable).
    #[arg(long, value_name = "HOST", conflicts_with = "address")]
    pub public: Vec<String>,
    /// Use only this name or address, not the ones found on this computer (repeatable).
    #[arg(long, value_name = "HOST")]
    pub address: Vec<String>,
    /// The port phones connect to (default: the one sshd listens on here).
    #[arg(long, value_parser = clap::value_parser!(u16).range(1..))]
    pub port: Option<u16>,
    /// The user to log in as (default: you).
    #[arg(long)]
    pub user: Option<String>,
    /// A public host key file of the SSH server (default: the ones in its configuration directory; repeatable).
    #[arg(long, value_name = "FILE.pub")]
    pub host_key: Vec<PathBuf>,
}
