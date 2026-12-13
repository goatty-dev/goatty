//! Bundled coding-agent skill (`SKILL.md`) and installer (`goattyd agent-skill`).
//!
//! Teaches coding agents how to use Goatty's CLI (`goatty` and `goattyd`) to
//! run persistent dev servers in visible panes, create toggleable snippets,
//! aliases, expansions, custom commands and shortcuts, and inspect/adjust
//! settings without hand-editing `host.json`.
//!
//! Supported targets:
//!
//! | Target | Path | Notes |
//! |---|---|---|
//! | `agents` | `~/.agents/skills/goatty/SKILL.md` | Shared standard (Codex, OpenCode, Copilot, Gemini, Pi, Goose…) |
//! | `claude` | `$CLAUDE_CONFIG_DIR/skills/goatty/SKILL.md` (`~/.claude/…`) | Claude Code |
//! | `codex` | `$CODEX_HOME/skills/goatty/SKILL.md` (`~/.codex/…`) | Codex |
//! | `copilot` | `$COPILOT_HOME/skills/goatty/SKILL.md` (`~/.copilot/…`) | Copilot CLI |
//! | `agy` | `~/.gemini/config/skills/goatty/SKILL.md` | Antigravity |
//! | `opencode` | `$OPENCODE_CONFIG_DIR/skills/goatty/SKILL.md` (`~/.config/opencode/…`) | OpenCode |
//! | `cursor` | `~/.cursor/skills/goatty/SKILL.md` | Cursor |
//! | `gemini` | `~/.gemini/skills/goatty/SKILL.md` | Gemini CLI |
//! | `pi` | `$PI_CODING_AGENT_DIR/skills/goatty/SKILL.md` (`~/.pi/agent/…`) | Pi |
//!
//! Also supports installing into any custom or project skills directory (`--dir`).

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};

/// The bundled Goatty agent skill document.
pub const SKILL_MD: &str = include_str!("../skill/SKILL.md");

/// Marker embedded in [`SKILL_MD`] so Goatty never overwrites or deletes a
/// user-authored `goatty/SKILL.md` unless explicitly forced.
pub const MANAGED_MARKER: &str = "<!-- goatty-managed-skill -->";

const SKILL_DIR_NAME: &str = "goatty";
const SKILL_FILE_NAME: &str = "SKILL.md";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Target {
    Agents,
    Claude,
    Codex,
    Copilot,
    Antigravity,
    OpenCode,
    Cursor,
    Gemini,
    Pi,
}

impl Target {
    pub const ALL: [Target; 9] = [
        Target::Agents,
        Target::Claude,
        Target::Codex,
        Target::Copilot,
        Target::Antigravity,
        Target::OpenCode,
        Target::Cursor,
        Target::Gemini,
        Target::Pi,
    ];

    pub fn id(self) -> &'static str {
        match self {
            Target::Agents => "agents",
            Target::Claude => "claude",
            Target::Codex => "codex",
            Target::Copilot => "copilot",
            Target::Antigravity => "agy",
            Target::OpenCode => "opencode",
            Target::Cursor => "cursor",
            Target::Gemini => "gemini",
            Target::Pi => "pi",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Target::Agents => "Shared (.agents)",
            Target::Claude => "Claude Code",
            Target::Codex => "Codex",
            Target::Copilot => "Copilot CLI",
            Target::Antigravity => "Antigravity",
            Target::OpenCode => "OpenCode",
            Target::Cursor => "Cursor",
            Target::Gemini => "Gemini CLI",
            Target::Pi => "Pi",
        }
    }

    pub fn note(self) -> Option<&'static str> {
        match self {
            Target::Agents => Some("shared standard read by Codex, OpenCode, Copilot, Gemini, Pi…"),
            _ => None,
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        let lower = id.trim().to_ascii_lowercase();
        match lower.as_str() {
            "agents" | "shared" | "universal" => Some(Target::Agents),
            "claude" | "claude-code" => Some(Target::Claude),
            "codex" => Some(Target::Codex),
            "copilot" | "copilot-cli" => Some(Target::Copilot),
            "agy" | "antigravity" => Some(Target::Antigravity),
            "opencode" => Some(Target::OpenCode),
            "cursor" => Some(Target::Cursor),
            "gemini" | "gemini-cli" => Some(Target::Gemini),
            "pi" => Some(Target::Pi),
            _ => None,
        }
    }

    pub fn all_ids() -> String {
        Self::ALL.iter().map(|t| t.id()).collect::<Vec<_>>().join(", ")
    }

    /// Root config directory whose existence indicates this agent is set up here.
    pub fn root_dir(self, ctx: &Ctx<'_>) -> PathBuf {
        let from = |var: &str| (ctx.var)(var).filter(|v| !v.is_empty()).map(PathBuf::from);
        match self {
            Target::Agents => ctx.home.join(".agents"),
            Target::Claude => from("CLAUDE_CONFIG_DIR").unwrap_or_else(|| ctx.home.join(".claude")),
            Target::Codex => from("CODEX_HOME").unwrap_or_else(|| ctx.home.join(".codex")),
            Target::Copilot => from("COPILOT_HOME").unwrap_or_else(|| ctx.home.join(".copilot")),
            Target::Antigravity => ctx.home.join(".gemini").join("config"),
            Target::OpenCode => from("OPENCODE_CONFIG_DIR")
                .or_else(|| from("XDG_CONFIG_HOME").map(|d| d.join("opencode")))
                .unwrap_or_else(|| ctx.home.join(".config").join("opencode")),
            Target::Cursor => ctx.home.join(".cursor"),
            Target::Gemini => ctx.home.join(".gemini"),
            Target::Pi => from("PI_CODING_AGENT_DIR").unwrap_or_else(|| ctx.home.join(".pi").join("agent")),
        }
    }

    /// Skills directory for this target (`<root>/skills`).
    pub fn skills_dir(self, ctx: &Ctx<'_>) -> PathBuf {
        self.root_dir(ctx).join("skills")
    }

    /// Final path of Goatty's `SKILL.md` for this target.
    pub fn skill_file(self, ctx: &Ctx<'_>) -> PathBuf {
        skill_file_in(&self.skills_dir(ctx))
    }
}

/// Final `SKILL.md` path inside an arbitrary `skills_dir` (`<skills_dir>/goatty/SKILL.md`).
pub fn skill_file_in(skills_dir: &Path) -> PathBuf {
    skills_dir.join(SKILL_DIR_NAME).join(SKILL_FILE_NAME)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum State {
    Off,
    On,
    /// Installed by an older Goatty build; reinstalling updates it.
    Outdated,
    /// A `goatty/SKILL.md` exists that wasn't written by Goatty (left alone unless `--force`).
    Custom,
}

impl State {
    pub fn label(self) -> &'static str {
        match self {
            State::Off => "off",
            State::On => "on",
            State::Outdated => "outdated",
            State::Custom => "custom",
        }
    }
}

/// Status of Goatty's skill for one target on this host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Entry {
    pub target: Target,
    pub id: String,
    pub name: String,
    /// Whether the target's config folder already exists on this host.
    pub detected: bool,
    pub state: State,
    /// Human-readable file path (with `~/`).
    pub file: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub note: Option<String>,
}

/// Host context for detecting and installing agent skills.
pub struct Ctx<'a> {
    pub home: &'a Path,
    pub var: &'a dyn Fn(&str) -> Option<String>,
}

impl Ctx<'_> {
    pub fn show(&self, path: &Path) -> String {
        match path.strip_prefix(self.home) {
            Ok(rest) => format!("~/{}", rest.to_string_lossy().replace('\\', "/")),
            Err(_) => path.display().to_string(),
        }
    }
}

/// Inspect the state of `file` against the bundled [`SKILL_MD`].
pub fn inspect_file(file: &Path) -> State {
    let Ok(existing) = std::fs::read_to_string(file) else {
        return State::Off;
    };
    let norm = |s: &str| s.replace("\r\n", "\n");
    if norm(&existing) == norm(SKILL_MD) {
        State::On
    } else if existing.contains(MANAGED_MARKER) {
        State::Outdated
    } else {
        State::Custom
    }
}

/// Status of every known agent target on this host.
pub fn status(ctx: &Ctx<'_>) -> Vec<Entry> {
    Target::ALL
        .into_iter()
        .map(|target| {
            let root = target.root_dir(ctx);
            let file = target.skill_file(ctx);
            let state = inspect_file(&file);
            let detected = root.is_dir() || state != State::Off;
            Entry {
                target,
                id: target.id().into(),
                name: target.name().into(),
                detected,
                state,
                file: ctx.show(&file),
                note: target.note().map(str::to_owned),
            }
        })
        .collect()
}

/// Install the bundled skill into `skills_dir` (`<skills_dir>/goatty/SKILL.md`).
/// Refuses to overwrite an unmanaged `SKILL.md` unless `force` is true.
pub fn install_in(skills_dir: &Path, force: bool) -> Result<(PathBuf, State)> {
    let file = skill_file_in(skills_dir);
    let before = inspect_file(&file);
    if before == State::Custom && !force {
        bail!("{} exists and wasn't installed by goatty; pass --force to replace it", file.display());
    }
    if before == State::On {
        return Ok((file, State::On));
    }
    let dir = file.parent().context("skill file has no parent dir")?;
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let tmp = dir.join(".SKILL.md.tmp");
    let content = SKILL_MD.replace("\r\n", "\n");
    std::fs::write(&tmp, content).with_context(|| format!("write {}", tmp.display()))?;
    std::fs::rename(&tmp, &file).with_context(|| format!("replace {}", file.display()))?;
    Ok((file, before))
}

/// Install the bundled skill for `target`.
pub fn install_target(ctx: &Ctx<'_>, target: Target, force: bool) -> Result<(PathBuf, State)> {
    install_in(&target.skills_dir(ctx), force)
}

/// Remove Goatty's skill from `skills_dir` (`<skills_dir>/goatty/SKILL.md`).
/// Refuses to delete an unmanaged `SKILL.md`. Returns `true` if removed.
pub fn remove_in(skills_dir: &Path) -> Result<bool> {
    let file = skill_file_in(skills_dir);
    match inspect_file(&file) {
        State::Off => Ok(false),
        State::Custom => bail!("{} wasn't installed by goatty; leaving it untouched", file.display()),
        State::On | State::Outdated => {
            std::fs::remove_file(&file).with_context(|| format!("remove {}", file.display()))?;
            if let Some(dir) = file.parent() {
                let _ = std::fs::remove_dir(dir); // only succeeds when empty
            }
            Ok(true)
        }
    }
}

/// Remove Goatty's skill for `target`.
pub fn remove_target(ctx: &Ctx<'_>, target: Target) -> Result<bool> {
    remove_in(&target.skills_dir(ctx))
}

/// What the settings window asks of a host (`setup::Request::AgentSkills`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Action {
    Status,
    Install,
    Remove,
}

/// Where the skill is installed on a host, after an [`Action`].
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct HostStatus {
    pub entries: Vec<Entry>,
}

/// Do `action` for `target` (needed for install and remove), then report every
/// target. Never replaces a `goatty/SKILL.md` goatty didn't write.
pub fn apply(ctx: &Ctx<'_>, action: Action, target: Option<Target>) -> Result<HostStatus> {
    match (action, target) {
        (Action::Status, _) => {}
        (Action::Install, Some(t)) => {
            install_target(ctx, t, false)?;
        }
        (Action::Remove, Some(t)) => {
            remove_target(ctx, t)?;
        }
        (Action::Install | Action::Remove, None) => bail!("name the coding agent"),
    }
    Ok(HostStatus { entries: status(ctx) })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ctx(home: &Path) -> Ctx<'_> {
        Ctx { home, var: &|_| None }
    }

    #[test]
    fn bundled_skill_has_frontmatter_and_marker() {
        let normalized = SKILL_MD.replace("\r\n", "\n");
        assert!(normalized.starts_with("---\nname: goatty\n"));
        assert!(normalized.contains(MANAGED_MARKER));
        assert!(normalized.contains("goatty run"));
        assert!(normalized.contains("goattyd snippet import -"));
    }

    #[test]
    fn install_update_and_remove_lifecycle() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        std::fs::create_dir_all(home.join(".claude")).unwrap();
        std::fs::create_dir_all(home.join(".cursor")).unwrap();
        let c = ctx(home);

        let st = status(&c);
        assert!(st.iter().find(|e| e.target == Target::Claude).unwrap().detected);
        assert!(st.iter().find(|e| e.target == Target::Cursor).unwrap().detected);
        assert!(!st.iter().find(|e| e.target == Target::Codex).unwrap().detected);

        // Install into Claude Code.
        let (path, prev) = install_target(&c, Target::Claude, false).unwrap();
        assert_eq!(prev, State::Off);
        assert_eq!(inspect_file(&path), State::On);

        // Reinstalling is a clean no-op.
        let (_, prev2) = install_target(&c, Target::Claude, false).unwrap();
        assert_eq!(prev2, State::On);

        // Older goatty-managed skill is detected as Outdated and updated without --force.
        std::fs::write(&path, format!("{MANAGED_MARKER}\n# old version\n")).unwrap();
        assert_eq!(inspect_file(&path), State::Outdated);
        let (_, prev3) = install_target(&c, Target::Claude, false).unwrap();
        assert_eq!(prev3, State::Outdated);
        assert_eq!(inspect_file(&path), State::On);

        // Unmanaged custom skill is protected unless --force.
        let cursor_file = Target::Cursor.skill_file(&c);
        std::fs::create_dir_all(cursor_file.parent().unwrap()).unwrap();
        std::fs::write(&cursor_file, "# my custom skill\n").unwrap();
        assert_eq!(inspect_file(&cursor_file), State::Custom);
        assert!(install_target(&c, Target::Cursor, false).is_err());
        assert!(remove_target(&c, Target::Cursor).is_err());
        install_target(&c, Target::Cursor, true).unwrap();
        assert_eq!(inspect_file(&cursor_file), State::On);

        // Remove cleans up file and empty `goatty/` directory.
        assert!(remove_target(&c, Target::Claude).unwrap());
        assert!(!path.exists());
        assert!(!path.parent().unwrap().exists());
    }

    #[test]
    fn custom_dir_install_and_remove() {
        let tmp = tempfile::tempdir().unwrap();
        let skills = tmp.path().join("project").join(".agents").join("skills");
        let (file, prev) = install_in(&skills, false).unwrap();
        assert_eq!(prev, State::Off);
        assert_eq!(file, skills.join("goatty").join("SKILL.md"));
        assert_eq!(inspect_file(&file), State::On);
        assert!(remove_in(&skills).unwrap());
        assert!(!file.exists());
    }

    #[test]
    fn target_ids_parse_and_aliases_work() {
        for t in Target::ALL {
            assert_eq!(Target::from_id(t.id()), Some(t));
        }
        assert_eq!(Target::from_id("claude-code"), Some(Target::Claude));
        assert_eq!(Target::from_id("antigravity"), Some(Target::Antigravity));
        assert_eq!(Target::from_id("shared"), Some(Target::Agents));
        assert_eq!(Target::from_id("unknown"), None);
    }

    #[test]
    fn apply_installs_and_removes_one_target_and_reports_all() {
        let tmp = tempfile::tempdir().unwrap();
        let c = ctx(tmp.path());
        let on = |st: &HostStatus, t: Target| st.entries.iter().find(|e| e.target == t).unwrap().state;
        let st = apply(&c, Action::Install, Some(Target::Agents)).unwrap();
        assert_eq!(on(&st, Target::Agents), State::On);
        assert_eq!(on(&st, Target::Claude), State::Off);
        assert!(apply(&c, Action::Install, None).is_err());
        let st = apply(&c, Action::Remove, Some(Target::Agents)).unwrap();
        assert_eq!(on(&st, Target::Agents), State::Off);
        assert_eq!(apply(&c, Action::Status, None).unwrap(), st);
    }
}
