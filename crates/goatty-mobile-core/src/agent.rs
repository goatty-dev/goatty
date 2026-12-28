//! Coding agents: which one runs in a pane, and what it says it's doing. From
//! goatty's desktop client (`goatty-app/src/agent`), so both call things the
//! same.

use goatty_term::{BlockedKind, ProgramStatus, StatusRecord, StatusState};

use crate::icons::{ProgramIcon, icon_for, is_shell};

/// The coding agents goatty knows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, uniffi::Enum)]
pub enum Agent {
    ClaudeCode,
    Codex,
    OpenCode,
    Antigravity,
    Gemini,
    Copilot,
    Cursor,
    Goose,
    Pi,
    Amp,
    Qwen,
}

impl Agent {
    /// The agent an OSC 7501 `app` names.
    pub fn from_app(app: &str) -> Option<Agent> {
        Some(match app.to_ascii_lowercase().as_str() {
            "claude-code" | "claude" | "claudecode" => Agent::ClaudeCode,
            "codex" | "codex-cli" | "openai-codex" => Agent::Codex,
            "opencode" => Agent::OpenCode,
            "agy" | "antigravity" | "antigravity-cli" => Agent::Antigravity,
            "gemini" | "gemini-cli" => Agent::Gemini,
            "copilot" | "copilot-cli" | "github-copilot" | "gh-copilot" => Agent::Copilot,
            "cursor-agent" | "cursor" => Agent::Cursor,
            "goose" => Agent::Goose,
            "pi" | "pi-coding-agent" => Agent::Pi,
            "amp" => Agent::Amp,
            "qwen" | "qwen-code" => Agent::Qwen,
            _ => return None,
        })
    }

    /// The agent a foreground program is.
    pub fn from_process(name: &str) -> Option<Agent> {
        Some(match name {
            "claude" => Agent::ClaudeCode,
            "codex" => Agent::Codex,
            "opencode" => Agent::OpenCode,
            "agy" => Agent::Antigravity,
            "gemini" => Agent::Gemini,
            "copilot" => Agent::Copilot,
            "cursor-agent" => Agent::Cursor,
            "goose" => Agent::Goose,
            "pi" => Agent::Pi,
            "amp" => Agent::Amp,
            "qwen" => Agent::Qwen,
            _ => return None,
        })
    }

    /// What people call it.
    pub fn name(self) -> &'static str {
        match self {
            Agent::ClaudeCode => "Claude Code",
            Agent::Codex => "Codex",
            Agent::OpenCode => "OpenCode",
            Agent::Antigravity => "Antigravity",
            Agent::Gemini => "Gemini CLI",
            Agent::Copilot => "Copilot",
            Agent::Cursor => "Cursor Agent",
            Agent::Goose => "Goose",
            Agent::Pi => "Pi",
            Agent::Amp => "Amp",
            Agent::Qwen => "Qwen Code",
        }
    }
}

/// Who runs in a pane.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Identity {
    Known(Agent),
    /// A program that reports its status but goatty doesn't know.
    Other(String),
}

impl Identity {
    fn from_app(app: &str) -> Self {
        Agent::from_app(app).map_or_else(|| Identity::Other(app.to_string()), Identity::Known)
    }

    /// From what the pane's programs reported and its foreground program.
    /// A finished agent's `done`/`error` record outlives it; once the shell
    /// is back in the foreground, the pane is the shell's again.
    pub fn of(status: &ProgramStatus, process: Option<&str>) -> Option<Identity> {
        let live = status.records.iter().any(|r| !matches!(r.state, StatusState::Done | StatusState::Error));
        let shell = process.is_some_and(is_shell);
        if let Some(app) = status.app().filter(|_| live || !shell) {
            return Some(Self::from_app(app));
        }
        process.and_then(Agent::from_process).map(Identity::Known)
    }

    pub fn name(&self) -> &str {
        match self {
            Identity::Known(a) => a.name(),
            Identity::Other(app) => app,
        }
    }
}

/// The icon for a pane.
pub fn icon(status: &ProgramStatus, process: Option<&str>) -> ProgramIcon {
    match Identity::of(status, process) {
        Some(Identity::Known(agent)) => ProgramIcon::Agent { agent },
        Some(Identity::Other(_)) => ProgramIcon::Bot,
        None => process.map_or(ProgramIcon::Terminal, icon_for),
    }
}

/// The icon for a session that isn't open here.
pub fn icon_of_process(process: Option<&str>) -> ProgramIcon {
    icon(&ProgramStatus::default(), process)
}

/// Who a report is from: its own `app`, else the pane's agent.
pub fn who(record: &StatusRecord, status: &ProgramStatus, process: Option<&str>) -> Option<Identity> {
    match &record.app {
        Some(app) => Some(Identity::from_app(app)),
        None => Identity::of(status, process),
    }
}

/// The headline of a notification about `record`.
pub fn headline(who: Option<&Identity>, state: StatusState, kind: Option<BlockedKind>) -> String {
    let who = who.map_or("A program", Identity::name);
    match (state, kind) {
        (StatusState::Blocked, Some(BlockedKind::Permission)) => format!("{who} needs your permission"),
        (StatusState::Blocked, Some(BlockedKind::Question)) => format!("{who} has a question"),
        (StatusState::Blocked, Some(BlockedKind::Auth)) => format!("{who} needs you to sign in"),
        (StatusState::Blocked, None) => format!("{who} is waiting for you"),
        (StatusState::Error, _) => format!("{who} failed"),
        _ => format!("{who} is done"),
    }
}

/// A report's own words, cleaned and shortened.
pub fn details(record: &StatusRecord, max: usize) -> Option<String> {
    let text = match (&record.title, &record.msg) {
        (Some(t), Some(m)) => format!("{t}: {m}"),
        (Some(t), None) => t.clone(),
        (None, Some(m)) => m.clone(),
        (None, None) => return None,
    };
    Some(clean(&text, max)).filter(|t| !t.is_empty())
}

/// `text` from a program without control, bidi or zero-width characters, on
/// one line, at most `max` characters.
pub fn clean(text: &str, max: usize) -> String {
    let kept: String = text
        .chars()
        .map(|c| if c.is_control() { ' ' } else { c })
        .filter(|&c| !matches!(c, '\u{200b}'..='\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2060}'..='\u{2069}' | '\u{061c}' | '\u{feff}'))
        .collect();
    let line = kept.split_whitespace().collect::<Vec<_>>().join(" ");
    if line.chars().count() <= max { line } else { line.chars().take(max).collect::<String>().trim_end().to_string() }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(app: Option<&str>, state: StatusState) -> StatusRecord {
        StatusRecord { id: String::new(), app: app.map(Into::into), state, kind: None, progress: None, title: None, msg: None, seq: 1 }
    }

    #[test]
    fn agents_are_known_by_report_or_program() {
        let none = ProgramStatus::default();
        assert_eq!(icon(&none, Some("claude")), ProgramIcon::Agent { agent: Agent::ClaudeCode });
        assert_eq!(icon(&none, None), ProgramIcon::Terminal);
        let of = |app, state, process| {
            icon(&ProgramStatus { records: vec![record(Some(app), state)], ..ProgramStatus::default() }, Some(process))
        };
        assert_eq!(of("codex", StatusState::Working, "node"), ProgramIcon::Agent { agent: Agent::Codex });
        assert_eq!(of("my-bot", StatusState::Working, "node"), ProgramIcon::Bot);
        assert_eq!(of("codex", StatusState::Done, "zsh"), ProgramIcon::Terminal, "it's the shell's again");
    }

    #[test]
    fn notifications_say_who_and_what() {
        let who = Identity::Known(Agent::ClaudeCode);
        assert_eq!(headline(Some(&who), StatusState::Blocked, Some(BlockedKind::Permission)), "Claude Code needs your permission");
        assert_eq!(headline(None, StatusState::Done, None), "A program is done");
        assert_eq!(clean(" Build \u{202e}finished\n\u{7} now ", 100), "Build finished now");
        assert_eq!(clean("abc def", 4), "abc");
    }
}
