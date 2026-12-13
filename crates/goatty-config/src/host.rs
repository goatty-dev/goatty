//! Host settings (`host.json` next to each goattyd): the shell environment
//! sessions on that host get. Edited through the daemon, so a remote host
//! keeps its own.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::prompt::PromptSettings;
use crate::store::{Document, Issue, Migration};

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct HostSettings {
    pub shell: ShellSettings,
    pub prompt: PromptSettings,
    pub history: HistorySettings,
    /// The user's own aliases, by name (#88). Rendered after the plugins'
    /// aliases, so one of these with the same name wins.
    pub aliases: BTreeMap<String, UserAlias>,
    /// The user's suffix aliases (#480), by file extension without the dot
    /// (`md`): typing a file's name (`README.md`) runs `command` with it
    /// (`bat --paging=always README.md`). zsh's `alias -s`; goatty's
    /// PowerShell does the same for a file that exists. Rendered after the
    /// plugins' suffix aliases, so one of these for the same extension wins.
    pub suffix_aliases: BTreeMap<String, UserAlias>,
    /// The user's own snippets (#89), by id: command lines with blanks for
    /// the snippet picker, in the format of a plugin's `[[snippet]]`
    /// (`goatty_plugin::snippets::Snippet`, without its `id`). Checked
    /// on the host, where the format is known; a broken one is left out
    /// and reported.
    pub snippets: BTreeMap<String, Value>,
    /// The user's own expansions (#89, #380), by id: words that turn into
    /// a command while typing (`goatty_plugin::snippets::Expansion`: `say`,
    /// `to`, `position`, `group` …, plus `"enabled": false` to keep one but
    /// switch it off).
    pub expansions: BTreeMap<String, Value>,
    /// Plugins' configuration, by plugin id (Stage 5): the built-in ones
    /// (`fzf`, `fzf-tab`, `autosuggestions`, `starship`,
    /// `syntax-highlighting`) and installed ones. Which plugins are installed is host state,
    /// not a setting (goatty-shell's lock file); an entry for a plugin that
    /// isn't there is ignored.
    pub plugins: BTreeMap<String, PluginConfig>,
    /// What comes back when the shells ended with goattyd (#344): after a
    /// reboot, a crash or `systemctl --user stop`. A restart keeps them.
    pub restore: RestoreSettings,
    /// A WSL distribution's goattyd (#568). Ignored on other hosts.
    pub wsl: WslSettings,
}

/// One plugin's configuration in `host.json`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PluginConfig {
    /// Load it in new shells. Off keeps it installed but out of the shell.
    #[serde(skip_serializing_if = "is_true")]
    pub enabled: bool,
    /// Setting id → value, checked against the plugin's own schema when
    /// the shell configuration is built (bad values fall back to the
    /// plugin's default and are reported there).
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub settings: BTreeMap<String, Value>,
    /// Names of the plugin's aliases the user switched off (the rest of
    /// the plugin stays on).
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_aliases: BTreeSet<String>,
    /// Extensions of the plugin's suffix aliases the user switched off (#480).
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_suffix_aliases: BTreeSet<String>,
    /// Keys of the plugin's expansions the user switched off (#380): an
    /// expansion's `id`, else its words (`goatty_plugin::snippets::Expansion::key`).
    #[serde(skip_serializing_if = "BTreeSet::is_empty")]
    pub disabled_expansions: BTreeSet<String>,
}

impl Default for PluginConfig {
    fn default() -> Self {
        Self {
            enabled: true,
            settings: BTreeMap::new(),
            disabled_aliases: BTreeSet::new(),
            disabled_suffix_aliases: BTreeSet::new(),
            disabled_expansions: BTreeSet::new(),
        }
    }
}

/// One of the user's aliases (`aliases.<name>` in `host.json`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct UserAlias {
    /// What typing the name runs: shell code as you'd type it
    /// (`git status --short`, `ls -l | less`).
    pub command: String,
    /// Heading it's listed under ("" = no group).
    #[serde(skip_serializing_if = "String::is_empty")]
    pub group: String,
    /// A few words for the list.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// Off keeps it in the list but out of the shell.
    #[serde(skip_serializing_if = "is_true")]
    pub enabled: bool,
}

fn is_true(b: &bool) -> bool {
    *b
}

impl Default for UserAlias {
    fn default() -> Self {
        Self { command: String::new(), group: String::new(), description: String::new(), enabled: true }
    }
}

impl UserAlias {
    pub fn new(command: impl Into<String>) -> Self {
        Self { command: command.into(), ..Self::default() }
    }
}

/// Names an alias can have: no quoting or globbing surprises in zsh
/// (letters, digits, `_ . + - : , @ %`; not starting with `-`; `..` and
/// `...` are fine, `.` alone is the `source` builtin).
pub fn is_alias_name(s: &str) -> bool {
    !s.is_empty()
        && s.len() <= 64
        && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_.+-:,@%".contains(&b))
        && !s.starts_with('-')
        && s != "."
}

/// Why `name` can't be an alias name, in words; `None` when it can.
pub fn alias_name_problem(name: &str) -> Option<String> {
    if name.is_empty() {
        Some("give the alias a name".into())
    } else if name.chars().any(char::is_whitespace) {
        Some("an alias name can't contain spaces".into())
    } else if name.len() > 64 {
        Some("at most 64 characters".into())
    } else if name.starts_with('-') {
        Some("an alias name can't start with -".into())
    } else if name == "." {
        Some("`.` is the source builtin".into())
    } else if !is_alias_name(name) {
        Some("use letters, digits and _ . + - : , @ % only".into())
    } else {
        None
    }
}

/// Extensions a suffix alias can be for (#480): what follows the last `.`
/// of a file name, as zsh compares it (literally, case matters): letters,
/// digits and `_ + -`, at most 32 characters, without the dot.
pub fn is_suffix_name(s: &str) -> bool {
    !s.is_empty() && s.len() <= 32 && s.bytes().all(|b| b.is_ascii_alphanumeric() || b"_+-".contains(&b)) && !s.starts_with('-')
}

/// Why `ext` can't be a suffix alias's extension, in words; `None` when it can.
pub fn suffix_name_problem(ext: &str) -> Option<String> {
    if ext.is_empty() {
        Some("give the file extension (md, pdf)".into())
    } else if ext.starts_with('.') {
        Some("leave out the dot: md, not .md".into())
    } else if ext.contains('.') {
        Some("only the part after the last dot counts (gz, not tar.gz)".into())
    } else if ext.chars().any(char::is_whitespace) {
        Some("an extension can't contain spaces".into())
    } else if ext.len() > 32 {
        Some("at most 32 characters".into())
    } else if !is_suffix_name(ext) {
        Some("use letters, digits and _ + - only".into())
    } else {
        None
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ShellSettings {
    /// Shell program. `None`: zsh if installed, else `$SHELL`, else /bin/sh
    /// (on Windows: `pwsh.exe`, else `powershell.exe`, else `cmd.exe`).
    pub program: Option<String>,
    /// Run the managed shell (zsh on Unix, PowerShell on Windows) with
    /// goatty's generated configuration (see `goatty-shell`). `false`: plain
    /// shell with only the user's own profile/dotfiles. Other shells are
    /// always launched as they are.
    pub managed: bool,
    pub zsh: ZshSettings,
    pub powershell: PowerShellSettings,
    /// Folders added to the end of `PATH` in goatty's managed shell, in this
    /// order (`~/…` is the home directory). Folders that don't exist when
    /// a shell starts are skipped.
    pub path: Vec<String>,
    /// Bring what the user's own shell sets up (PATH folders and variables
    /// from `.zshrc` or `.bashrc`) into goatty's managed zsh.
    pub import: ImportSettings,
    /// Expansions (#89): plain words turn into a command while you type
    /// (`| top 20` + Space → `| head -n 20`), in goatty's managed shell.
    pub expansions: bool,
    /// After an expansion, a dim line below the prompt says what the words
    /// became and that Backspace undoes it (zsh).
    pub expansion_hint: bool,
    /// Suggest a fix for mistyped commands (#482): zsh's `correct` option
    /// (commands only, never arguments) and PowerShell's
    /// `CommandNotFoundAction` prompt. Off by default because it adds a prompt
    /// in front of unrecognized commands.
    pub correct_commands: bool,
    /// The editor programs open (#479): `EDITOR` and `VISUAL` in goatty's
    /// managed shell, a command line like `nano` or `code --wait`. `None`:
    /// whatever the environment (or `shell.import`) sets.
    pub editor: Option<String>,
}

impl Default for ShellSettings {
    fn default() -> Self {
        Self {
            program: None,
            managed: true,
            zsh: ZshSettings::default(),
            powershell: PowerShellSettings::default(),
            path: Vec::new(),
            import: ImportSettings::default(),
            expansions: true,
            expansion_hint: true,
            correct_commands: false,
            editor: None,
        }
    }
}

/// How goatty's managed PowerShell starts on Windows (#278).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct PowerShellSettings {
    /// Also dot-source the user's `$PROFILE` (`CurrentUserCurrentHost`),
    /// guarded. Off by default: most profiles load their own prompt and
    /// modules, which would fight goatty's.
    pub user_profile: bool,
    /// OSC 133 prompt marks and OSC 7 working directory reports.
    pub integration: bool,
}

impl Default for PowerShellSettings {
    fn default() -> Self {
        Self { user_profile: false, integration: true }
    }
}

/// What goattyd brings back when its sessions' shells are gone the next
/// time it starts (#344): each tab and split in its folder, and in it the
/// coding agent or program that ran there.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct RestoreSettings {
    /// Reopen every tab with a new shell in the folder it was in.
    pub sessions: bool,
    /// Resume the conversation of a coding agent that ran in a tab
    /// (`claude --resume <id>`, `codex resume --last`, …).
    pub agents: bool,
    /// Other programs started again in their tab when they were running,
    /// by name, with the arguments they had. Only programs that are safe to
    /// run twice belong here: a long job (a build, a training run) is
    /// never started again unless it's listed.
    pub programs: Vec<String>,
}

impl RestoreSettings {
    /// Full-screen tools that only show things: starting them again changes nothing.
    pub const PROGRAMS: &[&str] = &["btop", "gitui", "htop", "k9s", "lazydocker", "lazygit", "tig", "yazi"];
}

impl Default for RestoreSettings {
    fn default() -> Self {
        Self { sessions: true, agents: true, programs: Self::PROGRAMS.iter().map(|&p| p.into()).collect() }
    }
}

/// What goattyd in a WSL distribution does when nothing runs there (#568).
/// goatty keeps a distribution running while its goattyd does
/// (`goattyd wsl-keep`); an empty one only keeps WSL's VM busy.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct WslSettings {
    /// goattyd ends once it has had no sessions and no window connected
    /// for [`idle_minutes`](Self::idle_minutes), so WSL can stop the
    /// distribution. A tab with anything in it, even an idle shell, keeps
    /// it running; the next connect starts goattyd again.
    pub release_when_idle: bool,
    /// How long goattyd waits, in minutes
    /// ([`MIN_IDLE_MINUTES`](Self::MIN_IDLE_MINUTES)..=[`MAX_IDLE_MINUTES`](Self::MAX_IDLE_MINUTES)).
    pub idle_minutes: u32,
}

impl WslSettings {
    pub const MIN_IDLE_MINUTES: u32 = 1;
    pub const MAX_IDLE_MINUTES: u32 = 24 * 60;
    /// The choices the settings window offers.
    pub const IDLE_CHOICES: &[u32] = &[1, 5, 15, 30, 60];
}

impl Default for WslSettings {
    fn default() -> Self {
        Self { release_when_idle: true, idle_minutes: 5 }
    }
}

/// Whether `name` can be in [`RestoreSettings::programs`]: a plain command
/// name (no path, no spaces), as the program's process is called.
pub fn is_program_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 64
        && !name.starts_with(['-', '.'])
        && name.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.' | b'+'))
}

/// Ids of the user's snippets and expansions: lowercase letters, digits
/// and `-`, starting with a letter, at most 40 characters.
pub fn is_snippet_id(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && s.as_bytes()[0].is_ascii_lowercase()
}

/// Importing the user's own shell setup (`shell.import`): goatty runs their
/// login shell with its startup files in a separate process, notes the
/// PATH folders and variables it adds, and goatty's managed zsh applies
/// them. Their prompt and plugin frameworks never run in goatty's shell
/// this way. On by default, so tools an installer put on PATH in `.zshrc`
/// or `.bashrc` work in goatty too. (Aliases aren't imported live: the
/// Aliases page offers to copy them into goatty's own, once.)
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ImportSettings {
    /// Apply the imported PATH folders and variables in new shells.
    pub enabled: bool,
    /// Whose startup files: the login shell's, zsh's or bash's.
    pub from: ImportFrom,
    /// Variables left out, by name (`PATH` too). Starts with
    /// [`ImportSettings::CONFLICTING`].
    pub skip_vars: Vec<String>,
}

impl ImportSettings {
    /// Variables that override goatty's own setup (fzf's options set the
    /// look of the fzf and fzf-tab plugins), so they start switched off.
    /// Sorted, like `skip_vars` after validation.
    pub const CONFLICTING: &[&str] = &["FZF_ALT_C_OPTS", "FZF_CTRL_T_OPTS", "FZF_DEFAULT_OPTS", "FZF_DEFAULT_OPTS_FILE"];
}

impl Default for ImportSettings {
    fn default() -> Self {
        Self { enabled: true, from: ImportFrom::Auto, skip_vars: Self::CONFLICTING.iter().map(|&n| n.into()).collect() }
    }
}

/// Which shell's startup files [`ImportSettings`] reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum ImportFrom {
    /// The login shell (zsh or bash on Unix; PowerShell on Windows). A zsh
    /// without any startup files of the user's falls back to bash's when
    /// those exist.
    #[default]
    Auto,
    Zsh,
    Bash,
    #[serde(rename = "powershell")]
    PowerShell,
}

/// Whether `dir` starts with a Windows drive root (`C:\…` or `C:/…`) or UNC prefix (`\\…`).
pub fn is_windows_abs_path(dir: &str) -> bool {
    let b = dir.as_bytes();
    (b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && matches!(b[2], b'\\' | b'/')) || dir.starts_with(r"\\")
}

/// Why `dir` can't go into [`ShellSettings::path`], if it can't: it must be
/// absolute or start with `~/`, and be one line without the platform's PATH
/// separator (`:` on Unix, `;` on Windows).
pub fn path_entry_problem(dir: &str) -> Option<&'static str> {
    path_entry_problem_for(cfg!(windows), dir)
}

/// [`path_entry_problem`] for an explicit host OS (`windows`: PowerShell/Windows
/// paths; `false`: Unix paths).
pub fn path_entry_problem_for(windows: bool, dir: &str) -> Option<&'static str> {
    if dir.trim().is_empty() {
        Some("Enter a folder")
    } else if dir.contains(['\0', '\n', '\r']) {
        Some("Must be a single line")
    } else if windows {
        if dir.contains(';') {
            Some("PATH entries can't contain ;")
        } else if is_windows_abs_path(dir) {
            // Only the drive-letter colon at index 1 is valid.
            if dir.len() > 2 && dir[2..].contains(':') { Some("PATH entries can't contain :") } else { None }
        } else if dir == "~" || dir.starts_with("~/") || dir.starts_with(r"~\") || dir.starts_with('/') {
            if dir.contains(':') { Some("PATH entries can't contain :") } else { None }
        } else {
            Some("Use a full path: C:\\… or ~\\…")
        }
    } else if dir.contains(':') {
        Some("PATH entries can't contain :")
    } else if !(dir.starts_with('/') || dir == "~" || dir.starts_with("~/")) {
        Some("Use a full path: /… or ~/…")
    } else {
        None
    }
}

/// `dir` as stored: without a trailing `/` or `\` (preserving `/` or `C:\`).
pub fn normalize_path_entry(dir: &str) -> String {
    let d = dir.trim();
    if is_windows_abs_path(d) {
        let t = d.trim_end_matches(['/', '\\']);
        if t.len() == 2 && t.as_bytes()[1] == b':' {
            return format!("{t}{}", &d[2..3]);
        }
        return if t.is_empty() { d.to_string() } else { t.to_string() };
    }
    let t = d.trim_end_matches('/');
    if t.is_empty() { d.chars().take(1).collect() } else { t.to_string() }
}

/// How goatty's managed zsh starts. The tools it loads (fzf, fzf-tab,
/// autosuggestions, Starship, syntax highlighting) are built-in plugins,
/// turned on and off in [`HostSettings::plugins`].
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ZshSettings {
    /// Source the user's `.zshenv` and `.zprofile` (environment: PATH,
    /// EDITOR, ...). Zsh reads these for every terminal, so this is on.
    pub user_env: bool,
    /// Also source the user's `.zshrc`. Off: most `.zshrc` files load their
    /// own prompt and plugins, which would fight goatty's.
    pub user_rc: bool,
    /// OSC 133 prompt marks and OSC 7 working directory reports.
    pub integration: bool,
    /// Show pasted text in reverse video until the next key, as plain zsh
    /// does (`zle_highlight` `paste:standout`). Off: a paste looks like
    /// typed text. Bracketed paste keeps a paste from running either way.
    pub highlight_paste: bool,
}

impl Default for ZshSettings {
    fn default() -> Self {
        Self { user_env: true, user_rc: false, integration: true, highlight_paste: false }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct HistorySettings {
    /// Entries kept in memory and in the history file.
    pub size: u32,
    pub ignore_duplicates: bool,
    /// Commands starting with a space aren't saved.
    pub ignore_space: bool,
    /// New commands show up in other running shells right away.
    pub share_between_sessions: bool,
}

impl HistorySettings {
    pub const MIN_SIZE: u32 = 100;
    pub const MAX_SIZE: u32 = 10_000_000;
}

impl Default for HistorySettings {
    fn default() -> Self {
        Self { size: 100_000, ignore_duplicates: true, ignore_space: true, share_between_sessions: false }
    }
}

impl Document for HostSettings {
    const NAME: &'static str = "host";
    const VERSION: u32 = 6;
    const OPEN_MAPS: &'static [&'static str] = &["aliases", "suffix_aliases", "snippets", "expansions", "plugins", "prompt.modules"];

    fn migrations() -> &'static [Migration] {
        &[
            (1, builtin_tools_became_plugins),
            (2, atuin_left_the_builtins),
            (3, minimal_prompt_became_lean),
            (4, conflicting_vars_skipped),
            (5, clock_kept_its_seconds),
        ]
    }

    fn validate(&mut self) -> Vec<Issue> {
        let mut issues = Vec::new();
        let h = &mut self.history;
        let size = h.size.clamp(HistorySettings::MIN_SIZE, HistorySettings::MAX_SIZE);
        if size != h.size {
            issues.push(Issue::new(
                "history.size",
                format!("{} is outside {}–{}; using {size}", h.size, HistorySettings::MIN_SIZE, HistorySettings::MAX_SIZE),
            ));
            h.size = size;
        }
        self.prompt.validate(&mut issues);
        let w = &mut self.wsl;
        let minutes = w.idle_minutes.clamp(WslSettings::MIN_IDLE_MINUTES, WslSettings::MAX_IDLE_MINUTES);
        if minutes != w.idle_minutes {
            issues.push(Issue::new(
                "wsl.idle_minutes",
                format!(
                    "{} is outside {}–{}; using {minutes}",
                    w.idle_minutes,
                    WslSettings::MIN_IDLE_MINUTES,
                    WslSettings::MAX_IDLE_MINUTES
                ),
            ));
            w.idle_minutes = minutes;
        }
        let bad: Vec<String> = self.aliases.keys().filter(|n| !is_alias_name(n)).cloned().collect();
        for name in bad {
            let why = alias_name_problem(&name).unwrap_or_default();
            issues.push(Issue::new(format!("aliases.{name}"), format!("not a usable alias name ({why}); ignored")));
            self.aliases.remove(&name);
        }
        let bad: Vec<String> = self.suffix_aliases.keys().filter(|n| !is_suffix_name(n)).cloned().collect();
        for ext in bad {
            let why = suffix_name_problem(&ext).unwrap_or_default();
            issues.push(Issue::new(format!("suffix_aliases.{ext}"), format!("not a file extension ({why}); ignored")));
            self.suffix_aliases.remove(&ext);
        }
        for dir in std::mem::take(&mut self.shell.path) {
            match path_entry_problem(&dir) {
                Some(why) => issues.push(Issue::new("shell.path", format!("{dir:?} ignored: {why}"))),
                None => self.shell.path.push(dir),
            }
        }
        let programs = &mut self.restore.programs;
        for name in std::mem::take(programs) {
            let name = name.trim().to_string();
            if is_program_name(&name) {
                programs.push(name);
            } else {
                issues.push(Issue::new("restore.programs", format!("{name:?} ignored: not a program name")));
            }
        }
        programs.sort();
        programs.dedup();
        if let Some(editor) = self.shell.editor.take() {
            let editor = editor.trim();
            if editor.contains(['\n', '\r', '\0']) {
                issues.push(Issue::new("shell.editor", "not a single command line; using the environment's editor"));
            } else if !editor.is_empty() {
                self.shell.editor = Some(editor.to_owned());
            }
        }
        let skip = &mut self.shell.import.skip_vars;
        skip.retain(|n| !n.trim().is_empty());
        skip.sort();
        skip.dedup();
        let empty: Vec<String> = self.aliases.iter().filter(|(_, a)| a.command.trim().is_empty()).map(|(n, _)| n.clone()).collect();
        for name in empty {
            issues.push(Issue::new(format!("aliases.{name}.command"), "empty; alias ignored"));
            self.aliases.remove(&name);
        }
        let empty: Vec<String> = self.suffix_aliases.iter().filter(|(_, a)| a.command.trim().is_empty()).map(|(n, _)| n.clone()).collect();
        for ext in empty {
            issues.push(Issue::new(format!("suffix_aliases.{ext}.command"), "empty; suffix alias ignored"));
            self.suffix_aliases.remove(&ext);
        }
        for a in self.aliases.values_mut().chain(self.suffix_aliases.values_mut()) {
            if a.group.trim() != a.group {
                a.group = a.group.trim().to_owned();
            }
        }
        for (what, map) in [("snippets", &mut self.snippets), ("expansions", &mut self.expansions)] {
            let bad: Vec<String> = map.iter().filter(|(id, v)| !is_snippet_id(id) || !v.is_object()).map(|(id, _)| id.clone()).collect();
            for id in bad {
                let why = if is_snippet_id(&id) { "not an object" } else { "not an id (lowercase letters, digits and -)" };
                issues.push(Issue::new(format!("{what}.{id}"), format!("{why}; ignored")));
                map.remove(&id);
            }
        }
        let bad: Vec<String> = self.plugins.keys().filter(|id| !is_plugin_id(id)).cloned().collect();
        for id in bad {
            issues.push(Issue::new(format!("plugins.{id}"), "not a plugin id; ignored"));
            self.plugins.remove(&id);
        }
        if let Some(p) = &self.shell.program
            && p.trim().is_empty()
        {
            issues.push(Issue::new("shell.program", "empty; using the default shell"));
            self.shell.program = None;
        }
        issues
    }
}

/// Version 1 → 2 (#98): the built-in tools became plugins. Their switches
/// move to `plugins.<id>.enabled`, Starship's and Atuin's options to their
/// plugin settings. Only keys present in the file move, so it stays sparse.
fn builtin_tools_became_plugins(doc: &mut Value) {
    // (where it was, plugin, its setting there: `None` for `enabled`)
    const MOVES: &[(&[&str], &str, Option<&str>)] = &[
        (&["shell", "zsh", "autosuggestions"], "autosuggestions", None),
        (&["shell", "zsh", "syntax_highlighting"], "syntax-highlighting", None),
        (&["shell", "zsh", "fzf"], "fzf", None),
        (&["prompt", "starship"], "starship", None),
        (&["prompt", "prefer_user_config"], "starship", Some("prefer_user_config")),
        (&["history", "atuin"], "atuin", None),
        (&["history", "atuin_up_arrow"], "atuin", Some("up_arrow")),
    ];
    let object = || Value::Object(Default::default());
    for &(path, plugin, setting) in MOVES {
        let (key, parents) = path.split_last().expect("non-empty path");
        let Some(v) = parents.iter().try_fold(&mut *doc, |v, p| v.get_mut(*p)).and_then(Value::as_object_mut).and_then(|o| o.remove(*key))
        else {
            continue;
        };
        let Some(root) = doc.as_object_mut() else { return };
        let Some(entry) = root.entry("plugins").or_insert_with(object).as_object_mut().map(|p| p.entry(plugin).or_insert_with(object))
        else {
            continue;
        };
        let target = match setting {
            None => entry.as_object_mut().map(|e| (e, "enabled")),
            Some(s) => entry.as_object_mut().and_then(|e| e.entry("settings").or_insert_with(object).as_object_mut()).map(|o| (o, s)),
        };
        if let Some((obj, name)) = target {
            obj.entry(name).or_insert(v);
        }
    }
}

/// Version 2 → 3 (#165): Atuin is no longer built in (fzf searches the
/// history), so its entry goes. It would only be reported as a plugin that
/// isn't installed; the Atuin plugin from the registry starts from its
/// defaults.
fn atuin_left_the_builtins(doc: &mut Value) {
    if let Some(plugins) = doc.get_mut("plugins").and_then(Value::as_object_mut) {
        plugins.remove("atuin");
    }
}

/// Version 3 → 4: the prompt got p10k-style options. The `minimal` style
/// was a plain look with few modules: it becomes Lean with text symbols,
/// the essential modules and no branch symbol, which looks the same.
fn minimal_prompt_became_lean(doc: &mut Value) {
    let Some(prompt) = doc.get_mut("prompt").and_then(Value::as_object_mut) else { return };
    if prompt.get("style").and_then(Value::as_str) != Some("minimal") {
        return;
    }
    prompt.insert("style".into(), "lean".into());
    prompt.entry("symbols").or_insert_with(|| "text".into());
    prompt.entry("show").or_insert_with(|| "essential".into());
    let modules = prompt.entry("modules").or_insert_with(|| Value::Object(Default::default()));
    if let Some(m) = modules.as_object_mut() {
        m.entry("git_branch").or_insert_with(|| serde_json::json!({ "symbol": "" }));
    }
}

/// Version 4 → 5: [`ImportSettings::CONFLICTING`] became skipped by
/// default. A stored `skip_vars` replaces that default, so it gets them too.
fn conflicting_vars_skipped(doc: &mut Value) {
    let Some(skip) = doc.pointer_mut("/shell/import/skip_vars").and_then(Value::as_array_mut) else { return };
    for &name in ImportSettings::CONFLICTING {
        if !skip.iter().any(|v| v == name) {
            skip.push(name.into());
        }
    }
}

/// Version 5 → 6 (#484): the clock got `prompt.time_format`, showing
/// hours and minutes by default. Starship showed seconds before, so a
/// clock someone switched on keeps them.
fn clock_kept_its_seconds(doc: &mut Value) {
    if doc.pointer("/prompt/modules/time/enabled") != Some(&Value::Bool(true)) {
        return;
    }
    if let Some(prompt) = doc.get_mut("prompt").and_then(Value::as_object_mut) {
        prompt.entry("time_format").or_insert_with(|| "seconds".into());
    }
}

impl HostSettings {
    /// Whether plugin `id` loads (on unless its entry says otherwise).
    pub fn plugin_enabled(&self, id: &str) -> bool {
        self.plugins.get(id).is_none_or(|p| p.enabled)
    }

    /// A plugin's stored setting as a bool, `default` when it isn't set
    /// (or isn't a bool: the shell build reports that).
    pub fn plugin_bool(&self, id: &str, key: &str, default: bool) -> bool {
        self.plugins.get(id).and_then(|p| p.settings.get(key)).and_then(Value::as_bool).unwrap_or(default)
    }

    /// Change plugin `id`'s entry; an entry left with nothing but defaults
    /// is dropped, so `host.json` stays sparse.
    pub fn edit_plugin(&mut self, id: &str, f: impl FnOnce(&mut PluginConfig)) {
        let entry = self.plugins.entry(id.to_owned()).or_default();
        f(entry);
        if *entry == PluginConfig::default() {
            self.plugins.remove(id);
        }
    }

    /// Apply `GOATTY_*` overrides read through `var`.
    pub fn apply_env(&mut self, var: impl Fn(&str) -> Option<String>) {
        if let Some(sh) = var("GOATTY_SHELL").filter(|s| !s.is_empty()) {
            self.shell.program = Some(sh);
        }
        if let Some(b) = var("GOATTY_SHELL_MANAGED").as_deref().and_then(parse_bool) {
            self.shell.managed = b;
        }
        if let Some(b) = var("GOATTY_ZSH_USER_RC").as_deref().and_then(parse_bool) {
            self.shell.zsh.user_rc = b;
        }
    }

    /// Names of the `GOATTY_*` variables [`apply_env`](Self::apply_env)
    /// accepts: one it ignores (an empty `GOATTY_SHELL`, a
    /// `GOATTY_SHELL_MANAGED` that isn't a boolean) overrides nothing.
    pub fn env_overrides(var: impl Fn(&str) -> Option<String>) -> Vec<&'static str> {
        let accepted = |name: &str| {
            let v = var(name);
            match name {
                "GOATTY_SHELL" => v.is_some_and(|s| !s.is_empty()),
                _ => v.as_deref().and_then(parse_bool).is_some(),
            }
        };
        Self::ENV_KEYS.iter().map(|(name, _)| *name).filter(|k| accepted(k)).collect()
    }

    /// Each `GOATTY_*` variable [`apply_env`](Self::apply_env) reads, with
    /// the settings it replaces.
    pub const ENV_KEYS: &'static [(&'static str, &'static [&'static str])] = &[
        ("GOATTY_SHELL", &["shell.program"]),
        ("GOATTY_SHELL_MANAGED", &["shell.managed"]),
        ("GOATTY_ZSH_USER_RC", &["shell.zsh.user_rc"]),
    ];

    /// The settings a `GOATTY_*` variable called `name` replaces.
    pub fn env_keys(name: &str) -> &'static [&'static str] {
        Self::ENV_KEYS.iter().find(|(n, _)| *n == name).map_or(&[], |(_, k)| k)
    }
}

/// Same rule as `goatty_plugin::manifest::is_id` (goatty-config doesn't
/// depend on the plugin crate).
pub(crate) fn is_plugin_id(s: &str) -> bool {
    (2..=40).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && s.as_bytes()[0].is_ascii_lowercase()
        && !s.ends_with('-')
}

pub(crate) fn parse_bool(s: &str) -> Option<bool> {
    match s.to_ascii_lowercase().as_str() {
        "1" | "true" | "yes" | "on" => Some(true),
        "0" | "false" | "no" | "off" => Some(false),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn import_settings() {
        let s = HostSettings::default();
        assert!(s.shell.import.enabled, "on by default");
        let mut s: HostSettings =
            serde_json::from_str(r#"{"shell": {"import": {"enabled": false, "from": "bash", "skip_vars": ["X", "", "A", "X"]}}}"#).unwrap();
        assert!(s.validate().is_empty());
        assert_eq!(s.shell.import.from, ImportFrom::Bash);
        assert_eq!(s.shell.import.skip_vars, ["A", "X"], "sorted, no blanks or repeats");
        let json = crate::store::to_json(&s, &[]);
        assert!(json.contains("\"from\": \"bash\"") && json.contains("\"enabled\": false"), "sparse: {json}");
        assert!(crate::store::is_known_key::<HostSettings>("shell.import.skip_vars"));
    }

    #[test]
    fn wsl_release() {
        let s = HostSettings::default();
        assert!(s.wsl.release_when_idle && s.wsl.idle_minutes == 5, "on by default, after a few minutes");
        assert!(!crate::store::to_json(&s, &[]).contains("wsl"), "defaults aren't written");
        let mut s: HostSettings = serde_json::from_str(r#"{"wsl": {"release_when_idle": false, "idle_minutes": 0}}"#).unwrap();
        let issues = s.validate();
        assert!(!s.wsl.release_when_idle);
        assert_eq!(s.wsl.idle_minutes, WslSettings::MIN_IDLE_MINUTES);
        assert!(issues.iter().any(|i| i.concerns("wsl.idle_minutes")), "{issues:?}");
        assert!(crate::store::is_known_key::<HostSettings>("wsl.idle_minutes"));
        assert!(WslSettings::IDLE_CHOICES.contains(&WslSettings::default().idle_minutes));
    }

    #[test]
    fn path_entries() {
        assert_eq!(path_entry_problem_for(false, "~/bin"), None);
        assert_eq!(path_entry_problem_for(false, "/opt/x y/bin"), None);
        assert_eq!(path_entry_problem_for(false, "bin"), Some("Use a full path: /… or ~/…"));
        assert_eq!(path_entry_problem_for(false, "~user/bin"), Some("Use a full path: /… or ~/…"));
        assert_eq!(path_entry_problem_for(false, "/a:/b"), Some("PATH entries can't contain :"));
        assert_eq!(path_entry_problem_for(false, " "), Some("Enter a folder"));
        assert_eq!(path_entry_problem_for(true, r"C:\Users\me\bin"), None);
        assert_eq!(path_entry_problem_for(true, "C:/tools"), None);
        assert_eq!(path_entry_problem_for(true, r"~\bin"), None);
        assert_eq!(path_entry_problem_for(true, "~/bin"), None);
        assert_eq!(path_entry_problem_for(true, r"\\server\share\bin"), None);
        assert_eq!(path_entry_problem_for(true, r"C:\a;C:\b"), Some("PATH entries can't contain ;"));
        assert_eq!(path_entry_problem_for(true, r"C:\a:b"), Some("PATH entries can't contain :"));
        assert_eq!(path_entry_problem_for(true, "bin"), Some("Use a full path: C:\\… or ~\\…"));
        assert_eq!(normalize_path_entry(" ~/bin/ "), "~/bin");
        assert_eq!(normalize_path_entry("/"), "/");
        assert_eq!(normalize_path_entry(r" C:\tools\ "), r"C:\tools");
        assert_eq!(normalize_path_entry(r"C:\"), r"C:\");
        let s: HostSettings = serde_json::from_str(r#"{"shell": {"path": ["~/bin"]}}"#).unwrap();
        assert_eq!(s.shell.path, ["~/bin"]);
        assert!(s.shell.managed, "other shell settings keep their defaults");
        assert!(!s.shell.powershell.user_profile && s.shell.powershell.integration);
        assert!(crate::store::is_known_key::<HostSettings>("shell.powershell.user_profile"));
        assert!(crate::store::is_known_key::<HostSettings>("shell.powershell.integration"));
        let mut s: HostSettings = serde_json::from_str(r#"{"shell": {"path": ["~/bin", "bin", "/a:/b"]}}"#).unwrap();
        let issues = s.validate();
        assert_eq!(s.shell.path, ["~/bin"], "bad entries are dropped on load");
        assert_eq!(issues.iter().filter(|i| i.to_string().contains("shell.path")).count(), 2, "{issues:?}");
    }

    fn with(vars: &[(&str, &str)]) -> HostSettings {
        let mut s = HostSettings::default();
        s.apply_env(|k| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string()));
        s
    }

    #[test]
    fn env_keys_name_real_settings() {
        for (var, keys) in HostSettings::ENV_KEYS {
            for k in *keys {
                assert!(crate::store::is_known_key::<HostSettings>(k), "{var}: {k}");
            }
        }
        assert_eq!(HostSettings::env_keys("GOATTY_SHELL"), ["shell.program"]);
        assert!(HostSettings::env_keys("GOATTY_NOPE").is_empty());
    }

    #[test]
    fn env_overrides_are_the_variables_apply_env_accepts() {
        let vars = [("GOATTY_SHELL", ""), ("GOATTY_SHELL_MANAGED", "maybe"), ("GOATTY_ZSH_USER_RC", "off")];
        let var = |k: &str| vars.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        assert_eq!(HostSettings::env_overrides(var), ["GOATTY_ZSH_USER_RC"]);
        assert_eq!(HostSettings::env_overrides(|k| (k == "GOATTY_SHELL").then(|| "/bin/sh".to_string())), ["GOATTY_SHELL"]);
    }

    #[test]
    fn shell_env_toggles() {
        let s = with(&[("GOATTY_SHELL_MANAGED", "0"), ("GOATTY_ZSH_USER_RC", "yes"), ("GOATTY_SHELL", "/bin/sh")]);
        assert!(!s.shell.managed);
        assert!(s.shell.zsh.user_rc);
        assert_eq!(s.shell.program.as_deref(), Some("/bin/sh"));
        assert!(with(&[("GOATTY_SHELL_MANAGED", "maybe")]).shell.managed);
    }

    #[test]
    fn validation() {
        let mut s = HostSettings::default();
        s.history.size = 5;
        s.shell.program = Some("  ".into());
        let issues = s.validate();
        assert_eq!(s.history.size, HistorySettings::MIN_SIZE);
        assert_eq!(s.shell.program, None);
        assert_eq!(issues.len(), 2);
        assert!(HostSettings::default().validate().is_empty());
    }

    #[test]
    fn plugin_entries_are_an_open_map() {
        let loaded = crate::store::parse::<HostSettings>(
            r#"{"plugins": {"eza": {"settings": {"icons": "always"}}, "zoxide": {"enabled": false}, "Bad Id": {}}}"#,
        );
        let p = &loaded.value.plugins;
        assert!(p["eza"].enabled, "enabled by default");
        assert_eq!(p["eza"].settings["icons"], "always");
        assert!(!p["zoxide"].enabled);
        assert!(!p.contains_key("Bad Id"));
        assert_eq!(loaded.issues.len(), 1, "{:?}", loaded.issues);
        assert!(loaded.unknown.is_empty(), "plugin ids aren't unknown settings");
        // Sparse save keeps the entries; `set` accepts plugin keys.
        let json = crate::store::to_json(&loaded.value, &loaded.unknown);
        assert!(json.contains("\"icons\": \"always\"") && json.contains("\"zoxide\""), "{json}");
        assert!(crate::store::is_known_key::<HostSettings>("plugins.eza.settings.icons"));
    }

    #[test]
    fn restore_programs_are_plain_names() {
        let loaded = crate::store::parse::<HostSettings>(
            r#"{"restore": {"agents": false, "programs": ["lazygit", " htop ", "/usr/bin/top", "rm -rf", "lazygit", "-x"]}}"#,
        );
        let r = &loaded.value.restore;
        assert!(r.sessions && !r.agents);
        assert_eq!(r.programs, ["htop", "lazygit"]);
        assert_eq!(loaded.issues.len(), 3, "{:?}", loaded.issues);
        let defaults = RestoreSettings::default();
        let mut sorted = defaults.programs.clone();
        sorted.sort();
        assert_eq!(defaults.programs, sorted, "the defaults are what validation keeps");
        assert!(defaults.programs.iter().all(|p| is_program_name(p)));
    }

    #[test]
    fn user_snippets_and_expansions() {
        let loaded = crate::store::parse::<HostSettings>(
            r#"{"snippets": {"find-big": {"title": "Find big files", "line": "du -sh *"}, "Bad Id": {}, "list": "ls"},
                "expansions": {"first": {"say": "| first {n} lines", "to": "| head -n {n}"}},
                "shell": {"expansions": false}}"#,
        );
        assert_eq!(loaded.value.snippets.keys().collect::<Vec<_>>(), ["find-big"]);
        assert_eq!(loaded.value.expansions["first"]["to"], "| head -n {n}");
        assert!(!loaded.value.shell.expansions);
        let paths: Vec<&str> = loaded.issues.iter().map(|i| i.path.as_str()).collect();
        assert!(paths.contains(&"snippets.Bad Id") && paths.contains(&"snippets.list"), "{paths:?}");
        assert!(!loaded.issues.iter().any(|i| i.message.contains("unknown")), "{:?}", loaded.issues);
        assert!(HostSettings::default().shell.expansions, "on by default");
        assert!(HostSettings::default().shell.expansion_hint, "the hint too");
        assert!(crate::store::is_known_key::<HostSettings>("snippets.mine.line"));
    }

    #[test]
    fn user_aliases() {
        let loaded = crate::store::parse::<HostSettings>(
            r#"{"aliases": {
                "gs": {"command": "git status", "group": " Git "},
                "..": {"command": "cd ..", "enabled": false},
                "bad name": {"command": "x"},
                "empty": {"command": "  "},
                "half": {"command": "ls", "enabled": "yes"}
            },
            "plugins": {"docker": {"disabled_aliases": ["di"]}}}"#,
        );
        let a = &loaded.value.aliases;
        assert_eq!(a["gs"].command, "git status");
        assert_eq!(a["gs"].group, "Git", "trimmed");
        assert!(a["gs"].enabled, "enabled by default");
        assert!(!a[".."].enabled);
        assert!(a["half"].enabled, "a bad value falls back, the alias stays");
        assert!(!a.contains_key("bad name") && !a.contains_key("empty"));
        assert_eq!(loaded.issues.len(), 3, "{:?}", loaded.issues);
        assert!(loaded.unknown.is_empty(), "alias names aren't unknown settings");
        assert!(loaded.value.plugins["docker"].disabled_aliases.contains("di"));
        let json = crate::store::to_json(&loaded.value, &loaded.unknown);
        assert!(json.contains("\"gs\": {\n      \"command\": \"git status\",\n      \"group\": \"Git\"\n    }"), "only what's set: {json}");
        let back = crate::store::parse::<HostSettings>(&json);
        assert_eq!(back.value, loaded.value, "{json}");
        assert!(crate::store::is_known_key::<HostSettings>("aliases.gs.command"));
        let set = crate::store::set_key::<HostSettings>("", "aliases.ll.command", "ls -l").unwrap();
        assert_eq!(set.value.aliases["ll"], UserAlias::new("ls -l"));
    }

    #[test]
    fn version_1_tool_switches_move_to_plugins() {
        let loaded = crate::store::parse::<HostSettings>(
            r#"{"version": 1,
                "shell": {"zsh": {"autosuggestions": false, "syntax_highlighting": false, "fzf": true, "user_rc": true}},
                "prompt": {"starship": false, "prefer_user_config": false, "two_line": false},
                "history": {"atuin_up_arrow": true, "size": 500},
                "plugins": {"starship": {"settings": {"other": 1}}, "eza": {"enabled": false}}}"#,
        );
        assert!(loaded.issues.is_empty(), "{:?}", loaded.issues);
        assert!(loaded.unknown.is_empty(), "{:?}", loaded.unknown);
        let s = &loaded.value;
        assert!(!s.plugin_enabled("autosuggestions"));
        assert!(!s.plugin_enabled("syntax-highlighting"));
        assert!(s.plugin_enabled("fzf"));
        assert!(!s.plugin_enabled("starship"));
        assert!(!s.plugin_bool("starship", "prefer_user_config", true));
        assert_eq!(s.plugins["starship"].settings["other"], 1, "existing plugin settings stay");
        assert!(!s.plugins.contains_key("atuin"), "Atuin's options moved, then went with it (version 3)");
        assert!(!s.plugin_enabled("eza"));
        assert!(s.shell.zsh.user_rc && !s.prompt.two_line && s.history.size == 500, "the rest is untouched");
        // Written back as the current version, without the old keys.
        let json = crate::store::to_json(&loaded.value, &loaded.unknown);
        assert!(json.contains(&format!("\"version\": {}", HostSettings::VERSION)), "{json}");
        assert!(!json.contains("syntax_highlighting") && !json.contains("atuin"), "{json}");
        // A version 2 file is left alone by v1 migration; old keys in it are unknown.
        let v2 = crate::store::parse::<HostSettings>(r#"{"version": 2, "prompt": {"starship": false}}"#);
        assert!(v2.value.plugin_enabled("starship"));
        assert_eq!(v2.unknown.len(), 1);
    }

    #[test]
    fn conflicting_vars_start_skipped() {
        use crate::store::{parse, to_json};
        let fresh = HostSettings::default();
        assert_eq!(fresh.shell.import.skip_vars, ImportSettings::CONFLICTING);
        assert!(!to_json(&fresh, &[]).contains("skip_vars"), "the default isn't written");
        let old = parse::<HostSettings>(r#"{"version": 4, "shell": {"import": {"skip_vars": ["PATH", "FZF_DEFAULT_OPTS"]}}}"#);
        assert!(old.issues.is_empty(), "{:?}", old.issues);
        let mut want: Vec<&str> = ImportSettings::CONFLICTING.to_vec();
        want.push("PATH");
        want.sort();
        assert_eq!(old.value.shell.import.skip_vars, want, "a stored list gets them too");
        let on = parse::<HostSettings>(r#"{"version": 5, "shell": {"import": {"skip_vars": ["PATH"]}}}"#);
        assert_eq!(on.value.shell.import.skip_vars, ["PATH"], "switched back on stays on");
        assert_eq!(parse::<HostSettings>(r#"{"version": 4}"#).value, fresh);
    }

    #[test]
    fn minimal_prompt_becomes_lean_from_v2_and_v3() {
        use crate::prompt::{ModuleSet, Symbols};
        for ver in [2, 3] {
            let loaded = crate::store::parse::<HostSettings>(&format!(
                r#"{{"version": {ver}, "prompt": {{"style": "minimal", "two_line": false}}}}"#
            ));
            assert!(loaded.issues.is_empty(), "v{ver}: {:?}", loaded.issues);
            let p = &loaded.value.prompt;
            assert_eq!((p.style, p.symbols, p.show), (crate::PromptStyle::Lean, Symbols::Text, ModuleSet::Essential));
            assert_eq!(p.modules["git_branch"].symbol.as_deref(), Some(""));
            assert!(!p.two_line, "the rest stays");
            let rich = crate::store::parse::<HostSettings>(&format!(r#"{{"version": {ver}, "prompt": {{"style": "rich"}}}}"#));
            assert_eq!(rich.value.prompt, crate::PromptSettings::default());
        }
    }

    #[test]
    fn a_clock_switched_on_keeps_its_seconds_from_v5() {
        use crate::prompt::TimeFormat;
        let on = crate::store::parse::<HostSettings>(r#"{"version": 5, "prompt": {"modules": {"time": {"enabled": true}}}}"#);
        assert!(on.issues.is_empty(), "{:?}", on.issues);
        assert_eq!(on.value.prompt.time_format, TimeFormat::Seconds);
        let off = crate::store::parse::<HostSettings>(r#"{"version": 5, "prompt": {"modules": {"time": {"color": "red"}}}}"#);
        assert_eq!(off.value.prompt.time_format, TimeFormat::Hours24, "a clock nobody sees takes the new default");
        let now = crate::store::parse::<HostSettings>(r#"{"version": 6, "prompt": {"modules": {"time": {"enabled": true}}}}"#);
        assert_eq!(now.value.prompt.time_format, TimeFormat::Hours24);
    }

    #[test]
    fn prompt_modules_are_an_open_map() {
        let loaded = crate::store::parse::<HostSettings>(
            r##"{"prompt": {"modules": {"rust": {"enabled": false, "color": "#ff8800"}, "nope": {"enabled": true},
                "time": {"color": "rainbow"}}, "colors": {"segment": "grey"}}}"##,
        );
        assert!(loaded.unknown.is_empty(), "{:?}", loaded.unknown);
        let p = &loaded.value.prompt;
        assert_eq!(p.modules["rust"].color.as_deref(), Some("#ff8800"));
        assert!(!p.modules.contains_key("nope") && !p.modules.contains_key("time"), "{:?}", p.modules);
        assert_eq!(p.colors.segment, "black");
        let issues: Vec<String> = loaded.issues.iter().map(ToString::to_string).collect();
        assert_eq!(issues.len(), 3, "{issues:?}");
        let json = crate::store::to_json(&loaded.value, &loaded.unknown);
        assert!(json.contains("\"rust\"") && !json.contains("\"time\""), "{json}");
    }

    #[test]
    fn version_2_drops_the_builtin_atuin() {
        let loaded = crate::store::parse::<HostSettings>(
            r#"{"version": 2, "plugins": {"atuin": {"enabled": false, "settings": {"up_arrow": true}}, "fzf": {"enabled": false}}}"#,
        );
        assert!(loaded.issues.is_empty() && loaded.unknown.is_empty(), "{:?} {:?}", loaded.issues, loaded.unknown);
        assert!(!loaded.value.plugins.contains_key("atuin"));
        assert!(!loaded.value.plugin_enabled("fzf"), "other plugins stay");
        // From version 3 on, `atuin` is the registry plugin's entry.
        let v3 = crate::store::parse::<HostSettings>(r#"{"version": 3, "plugins": {"atuin": {"settings": {"up_arrow": true}}}}"#);
        assert!(v3.value.plugin_bool("atuin", "up_arrow", false));
    }

    #[test]
    fn plugin_entries_stay_sparse() {
        let mut s = HostSettings::default();
        s.edit_plugin("fzf-tab", |p| p.enabled = false);
        assert!(!s.plugin_enabled("fzf-tab"));
        s.edit_plugin("fzf-tab", |p| p.enabled = true);
        assert!(s.plugins.is_empty(), "back to the default: no entry");
        s.edit_plugin("starship", |p| {
            p.settings.insert("prefer_user_config".into(), false.into());
        });
        assert!(!s.plugin_bool("starship", "prefer_user_config", true));
    }

    #[test]
    fn alias_names() {
        for ok in ["gs", "..", "...", "g+", "docker:ps", "a.b", "x_1", "c,d", "@x", "%"] {
            assert!(is_alias_name(ok), "{ok}");
            assert_eq!(alias_name_problem(ok), None);
        }
        for bad in ["", ".", "-x", "a b", "a=b", "a'b", "$x", "a;b", "a*", "~", "ö"] {
            assert!(!is_alias_name(bad), "{bad}");
            assert!(alias_name_problem(bad).is_some(), "{bad}");
        }
    }

    #[test]
    fn suffix_aliases() {
        let loaded = crate::store::parse::<HostSettings>(
            r#"{"suffix_aliases": {
                "md": {"command": "bat --paging=always", "group": " Docs "},
                "pdf": {"command": "zathura", "enabled": false},
                ".txt": {"command": "less"},
                "tar.gz": {"command": "tar tf"},
                "log": {"command": " "}
            },
            "plugins": {"open": {"disabled_suffix_aliases": ["png"]}}}"#,
        );
        let s = &loaded.value.suffix_aliases;
        assert_eq!(s.keys().map(String::as_str).collect::<Vec<_>>(), ["md", "pdf"], "{:?}", loaded.issues);
        assert_eq!(s["md"].group, "Docs", "trimmed");
        assert!(!s["pdf"].enabled);
        assert_eq!(loaded.issues.len(), 3, "{:?}", loaded.issues);
        assert!(loaded.unknown.is_empty(), "extensions aren't unknown settings: {:?}", loaded.unknown);
        assert!(loaded.value.plugins["open"].disabled_suffix_aliases.contains("png"));
        let json = crate::store::to_json(&loaded.value, &loaded.unknown);
        assert_eq!(crate::store::parse::<HostSettings>(&json).value, loaded.value, "{json}");
        assert!(!crate::store::to_json(&HostSettings::default(), &[]).contains("suffix"), "omitted when empty");
    }

    #[test]
    fn suffix_names() {
        for ok in ["md", "PDF", "c++", "tar-gz", "x_1", "7z"] {
            assert!(is_suffix_name(ok), "{ok}");
            assert_eq!(suffix_name_problem(ok), None);
        }
        for bad in ["", ".md", "tar.gz", "a b", "-x", "m*", "ö", "a/b"] {
            assert!(!is_suffix_name(bad), "{bad}");
            assert!(suffix_name_problem(bad).is_some(), "{bad}");
        }
        assert!(suffix_name_problem(".md").unwrap().contains("dot"));
    }

    #[test]
    fn correct_commands_defaults_off_and_saves_sparsely() {
        let def = HostSettings::default();
        assert!(!def.shell.correct_commands, "off by default");
        assert!(crate::store::is_known_key::<HostSettings>("shell.correct_commands"));
        let def_json = crate::store::to_json(&def, &[]);
        assert!(!def_json.contains("correct_commands"), "omitted when default: {def_json}");

        let loaded = crate::store::parse::<HostSettings>(r#"{"shell": {"correct_commands": true}}"#);
        assert!(loaded.issues.is_empty() && loaded.unknown.is_empty(), "{:?} {:?}", loaded.issues, loaded.unknown);
        assert!(loaded.value.shell.correct_commands);
        let saved = crate::store::to_json(&loaded.value, &loaded.unknown);
        assert!(saved.contains(r#""correct_commands": true"#), "{saved}");
    }

    #[test]
    fn editor_is_optional_trimmed_and_single_line() {
        let def = HostSettings::default();
        assert_eq!(def.shell.editor, None, "the environment's editor by default");
        assert!(crate::store::is_known_key::<HostSettings>("shell.editor"));
        assert!(!crate::store::to_json(&def, &[]).contains("editor"));

        let loaded = crate::store::parse::<HostSettings>(r#"{"shell": {"editor": "  code --wait "}}"#);
        assert!(loaded.issues.is_empty(), "{:?}", loaded.issues);
        assert_eq!(loaded.value.shell.editor.as_deref(), Some("code --wait"));
        assert!(crate::store::to_json(&loaded.value, &loaded.unknown).contains(r#""editor": "code --wait""#));

        let blank = crate::store::parse::<HostSettings>(r#"{"shell": {"editor": "  "}}"#);
        assert!(blank.issues.is_empty() && blank.value.shell.editor.is_none());
        let bad = crate::store::parse::<HostSettings>(r#"{"shell": {"editor": "vim\nrm -rf"}}"#);
        assert_eq!(bad.value.shell.editor, None);
        assert_eq!(bad.issues.len(), 1, "{:?}", bad.issues);
    }
}
