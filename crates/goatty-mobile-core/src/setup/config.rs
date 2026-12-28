//! The settings of a host's shells that are a value each. Lists of things
//! (aliases, plugins) have their own functions, the prompt too.

use goatty_config::{HistorySettings, HostSettings, ImportFrom, UserAlias, normalize_path_entry};

/// Whose startup files goatty takes folders and variables from.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum StartupFiles {
    /// The login shell's.
    Auto,
    Zsh,
    Bash,
    PowerShell,
}

impl From<ImportFrom> for StartupFiles {
    fn from(f: ImportFrom) -> Self {
        match f {
            ImportFrom::Auto => Self::Auto,
            ImportFrom::Zsh => Self::Zsh,
            ImportFrom::Bash => Self::Bash,
            ImportFrom::PowerShell => Self::PowerShell,
        }
    }
}

impl From<StartupFiles> for ImportFrom {
    fn from(f: StartupFiles) -> Self {
        match f {
            StartupFiles::Auto => Self::Auto,
            StartupFiles::Zsh => Self::Zsh,
            StartupFiles::Bash => Self::Bash,
            StartupFiles::PowerShell => Self::PowerShell,
        }
    }
}

/// See goatty's `host.json` for what each means.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostConfig {
    /// goatty's own shell setup, not the user's.
    pub managed: bool,
    pub program: Option<String>,
    pub editor: Option<String>,
    pub integration: bool,
    pub correct_commands: bool,
    pub highlight_paste: bool,
    /// `.zshenv` and `.zprofile`.
    pub user_env: bool,
    /// `.zshrc`, or PowerShell's `$PROFILE`.
    pub user_rc: bool,

    /// Folders for `PATH`.
    pub path: Vec<String>,
    pub import: bool,
    pub import_from: StartupFiles,
    /// Variables that aren't taken over.
    pub skip_vars: Vec<String>,

    pub history_size: u32,
    pub history_no_duplicates: bool,
    pub history_no_space: bool,
    pub history_shared: bool,

    pub expansions: bool,
    pub expansion_hint: bool,

    pub restore_sessions: bool,
    pub restore_agents: bool,
    pub restore_programs: Vec<String>,

    /// WSL ends when nothing runs there.
    pub wsl_release: bool,
    pub wsl_idle_minutes: u32,
}

impl HostConfig {
    pub fn of(s: &HostSettings) -> Self {
        let (sh, h) = (&s.shell, &s.history);
        Self {
            managed: sh.managed,
            program: sh.program.clone(),
            editor: sh.editor.clone(),
            integration: sh.zsh.integration && sh.powershell.integration,
            correct_commands: sh.correct_commands,
            highlight_paste: sh.zsh.highlight_paste,
            user_env: sh.zsh.user_env,
            user_rc: sh.zsh.user_rc || sh.powershell.user_profile,
            path: sh.path.clone(),
            import: sh.import.enabled,
            import_from: sh.import.from.into(),
            skip_vars: sh.import.skip_vars.clone(),
            history_size: h.size,
            history_no_duplicates: h.ignore_duplicates,
            history_no_space: h.ignore_space,
            history_shared: h.share_between_sessions,
            expansions: sh.expansions,
            expansion_hint: sh.expansion_hint,
            restore_sessions: s.restore.sessions,
            restore_agents: s.restore.agents,
            restore_programs: s.restore.programs.clone(),
            wsl_release: s.wsl.release_when_idle,
            wsl_idle_minutes: s.wsl.idle_minutes,
        }
    }

    /// Write what's different from now. `windows`: which shell's switches
    /// the two that both have are about.
    pub fn put(self, s: &mut HostSettings, windows: bool) {
        let was = Self::of(s);
        let text = |t: Option<String>| t.map(|t| t.trim().to_string()).filter(|t| !t.is_empty());
        let sh = &mut s.shell;
        sh.managed = self.managed;
        sh.program = text(self.program);
        sh.editor = text(self.editor);
        if self.integration != was.integration {
            (sh.zsh.integration, sh.powershell.integration) = (self.integration, self.integration);
        }
        if self.user_rc != was.user_rc {
            if windows || !self.user_rc {
                sh.powershell.user_profile = self.user_rc;
            }
            if !windows || !self.user_rc {
                sh.zsh.user_rc = self.user_rc;
            }
        }
        sh.correct_commands = self.correct_commands;
        sh.zsh.highlight_paste = self.highlight_paste;
        sh.zsh.user_env = self.user_env;
        sh.path = self.path.iter().map(|p| normalize_path_entry(p)).collect();
        sh.import.enabled = self.import;
        sh.import.from = self.import_from.into();
        sh.import.skip_vars = self.skip_vars;
        sh.expansions = self.expansions;
        sh.expansion_hint = self.expansion_hint;
        s.history.size = self.history_size.clamp(HistorySettings::MIN_SIZE, HistorySettings::MAX_SIZE);
        s.history.ignore_duplicates = self.history_no_duplicates;
        s.history.ignore_space = self.history_no_space;
        s.history.share_between_sessions = self.history_shared;
        s.restore.sessions = self.restore_sessions;
        s.restore.agents = self.restore_agents;
        s.restore.programs = self.restore_programs;
        s.wsl.release_when_idle = self.wsl_release;
        s.wsl.idle_minutes = self.wsl_idle_minutes;
    }
}

/// One of the user's aliases, to change it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AliasDraft {
    /// For a suffix alias, how the file's name ends: `md`.
    pub name: String,
    pub command: String,
    pub description: String,
    pub group: String,
    pub enabled: bool,
}

impl AliasDraft {
    pub(crate) fn alias(&self) -> UserAlias {
        UserAlias {
            command: self.command.trim().into(),
            group: self.group.trim().into(),
            description: self.description.trim().into(),
            enabled: self.enabled,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn there_and_back() {
        let mut s = HostSettings::default();
        let mut c = HostConfig::of(&s);
        c.clone().put(&mut s, false);
        assert_eq!(s, HostSettings::default());
        c.history_size = 12;
        c.editor = Some("  nano ".into());
        c.path = vec!["~/bin/".into()];
        c.user_rc = true;
        c.put(&mut s, false);
        assert_eq!((s.history.size, s.shell.editor.as_deref()), (100, Some("nano")));
        assert_eq!(s.shell.path, ["~/bin"]);
        assert!(s.shell.zsh.user_rc && !s.shell.powershell.user_profile);
        assert!(HostConfig::of(&s).user_rc);
    }
}
