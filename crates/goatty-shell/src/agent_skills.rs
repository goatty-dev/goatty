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
//!
//! goattyd updates the skill at the targets above when it starts
//! ([`update_outdated`]), so agents learn the CLI of the goattyd they talk to.
//! It only replaces a file that some goatty wrote and nobody changed since: its
//! hash is one of [`SHIPPED`]. A file the user edited is theirs and stays.

use std::path::{Path, PathBuf};

use anyhow::{Context, Result, bail};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// The bundled Goatty agent skill document.
pub const SKILL_MD: &str = include_str!("../skill/SKILL.md");

/// Marker embedded in [`SKILL_MD`] that tells people reading the file it's
/// goatty's. Whether goatty may replace a file is decided by [`SHIPPED`].
pub const MANAGED_MARKER: &str = "<!-- goatty-managed-skill -->";

/// SHA-256 (hex, after CRLF → LF) of every `SKILL.md` goatty has shipped,
/// oldest first. A file with one of these hashes is goatty's and unchanged, so
/// a newer goatty may replace it; any other file is the user's. An older
/// goatty doesn't know a newer skill's hash, so it never downgrades one.
/// After editing `skill/SKILL.md`, append its new hash (the
/// `bundled_skill_is_listed_as_shipped` test prints it) and keep the old ones.
pub const SHIPPED: &[&str] = &[
    "88a1e03c9efede2bcd83d81f67a8f0ea97f9788b7566dcdb94216b31cd1dd176",
    "5a9aad8b290fd0267f17256e29e4d53426af514581c1e5a6e1bfaa5707dfa107",
    "dfcf22b22ac84f6f352eb0a87477db75f0a1ca084f8fd3fc794f9d190a0652bc",
    "bb974b625e1f4093d13c2366ce8eee04aa0acb4a8c2a1468d0675d57cc120f6f",
    "5dd164688cd03a72146d73a63624ef4fe85c2e6d47c5d07d87dbf9654c52b472",
    "a856a90a347a8048330864c4b735fa65b2fb943d026f3468dca8b0597484e37e",
];

fn normalized(s: &str) -> String {
    s.replace("\r\n", "\n")
}

fn sha256_hex(s: &str) -> String {
    Sha256::digest(s.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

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
    /// Written by an older goatty and unchanged since; installing (or the next
    /// goattyd start) updates it.
    Outdated,
    /// A `goatty/SKILL.md` goatty didn't write, or one the user changed since
    /// (left alone unless `--force`).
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

/// Inspect the state of `file` against the bundled [`SKILL_MD`] and the
/// skills goatty shipped before ([`SHIPPED`]).
pub fn inspect_file(file: &Path) -> State {
    let Ok(existing) = std::fs::read_to_string(file) else {
        return State::Off;
    };
    let existing = normalized(&existing);
    if existing == normalized(SKILL_MD) {
        State::On
    } else if SHIPPED.contains(&sha256_hex(&existing).as_str()) {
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
        bail!("{} isn't goatty's or was changed since goatty wrote it; pass --force to replace it", file.display());
    }
    if before == State::On {
        return Ok((file, State::On));
    }
    let dir = file.parent().context("skill file has no parent dir")?;
    std::fs::create_dir_all(dir).with_context(|| format!("create {}", dir.display()))?;
    let tmp = dir.join(".SKILL.md.tmp");
    std::fs::write(&tmp, normalized(SKILL_MD)).with_context(|| format!("write {}", tmp.display()))?;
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
        State::Custom => bail!("{} isn't goatty's or was changed since goatty wrote it; leaving it untouched", file.display()),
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

/// Update goatty's skill at every target where an older goatty wrote it and
/// nobody changed it since ([`State::Outdated`]). goattyd runs this when it
/// starts. Only files under `ctx.home`, and not symlinks: a daemon with a
/// sandboxed `HOME` never writes to a real config dir that an inherited
/// `CLAUDE_CONFIG_DIR` points at, and a link into a dotfiles repo stays a link.
/// Skills installed with `--dir` aren't tracked, so they aren't updated here.
/// Returns what was updated and what failed.
pub fn update_outdated(ctx: &Ctx<'_>) -> Vec<(Target, Result<PathBuf>)> {
    Target::ALL
        .into_iter()
        .filter_map(|target| {
            let file = target.skill_file(ctx);
            let linked = std::fs::symlink_metadata(&file).is_ok_and(|m| m.file_type().is_symlink());
            if !file.starts_with(ctx.home) || linked || inspect_file(&file) != State::Outdated {
                return None;
            }
            Some((target, install_target(ctx, target, false).map(|(path, _)| path)))
        })
        .collect()
}

/// [`update_outdated`] for this host's home and environment, logged.
pub fn update_outdated_here() {
    let Some(home) = crate::dirs::Dirs::home_dir() else { return };
    let ctx = Ctx { home: &home, var: &|k| std::env::var(k).ok() };
    for (target, result) in update_outdated(&ctx) {
        match result {
            Ok(path) => log::info!("updated the goatty skill for {} ({})", target.name(), path.display()),
            Err(e) => log::warn!("couldn't update the goatty skill for {}: {e:#}", target.name()),
        }
    }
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

    /// The skill goatty v0.4.5 shipped.
    const V0_4_5: &str = include_str!("../tests/fixtures/skill-v0.4.5.md");

    fn ctx(home: &Path) -> Ctx<'_> {
        Ctx { home, var: &|_| None }
    }

    fn write(file: &Path, content: &str) {
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, content).unwrap();
    }

    #[test]
    fn bundled_skill_is_listed_as_shipped() {
        let hash = sha256_hex(&normalized(SKILL_MD));
        assert!(
            SHIPPED.last() == Some(&hash.as_str()),
            "skill/SKILL.md changed: append \"{hash}\" to agent_skills::SHIPPED (keep the old hashes)"
        );
        let unique: std::collections::HashSet<_> = SHIPPED.iter().collect();
        assert_eq!(unique.len(), SHIPPED.len());
    }

    #[test]
    fn shipped_skills_are_outdated_and_edited_ones_are_custom() {
        let tmp = tempfile::tempdir().unwrap();
        let file = skill_file_in(tmp.path());
        write(&file, V0_4_5);
        assert_eq!(inspect_file(&file), State::Outdated);
        write(&file, &normalized(V0_4_5).replace('\n', "\r\n"));
        assert_eq!(inspect_file(&file), State::Outdated);
        // Still carries the marker, but the user changed it: it's theirs now.
        write(&file, &format!("{V0_4_5}\n- always use --tab\n"));
        assert_eq!(inspect_file(&file), State::Custom);
        assert!(install_in(tmp.path(), false).is_err());
        assert!(remove_in(tmp.path()).is_err());
        install_in(tmp.path(), true).unwrap();
        assert_eq!(inspect_file(&file), State::On);
    }

    #[test]
    fn update_outdated_replaces_only_unchanged_old_skills_under_home() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path().join("home");
        let elsewhere = tmp.path().join("elsewhere");
        let var = |k: &str| (k == "CODEX_HOME").then(|| elsewhere.to_string_lossy().into_owned());
        let c = Ctx { home: &home, var: &var };

        let old = Target::Claude.skill_file(&c);
        write(&old, V0_4_5);
        let edited = Target::Cursor.skill_file(&c);
        write(&edited, &format!("{V0_4_5}\nmine\n"));
        let current = Target::Agents.skill_file(&c);
        write(&current, SKILL_MD);
        let outside = Target::Codex.skill_file(&c);
        assert!(!outside.starts_with(&home));
        write(&outside, V0_4_5);

        let updated: Vec<_> = update_outdated(&c).into_iter().map(|(t, r)| (t, r.unwrap())).collect();
        assert_eq!(updated, vec![(Target::Claude, old.clone())]);
        assert_eq!(inspect_file(&old), State::On);
        assert_eq!(std::fs::read_to_string(&edited).unwrap(), format!("{V0_4_5}\nmine\n"));
        assert_eq!(inspect_file(&outside), State::Outdated);
        assert!(update_outdated(&c).is_empty());
    }

    #[cfg(unix)]
    #[test]
    fn update_outdated_leaves_symlinked_skills_alone() {
        let tmp = tempfile::tempdir().unwrap();
        let home = tmp.path();
        let c = ctx(home);
        let real = home.join("dotfiles").join("SKILL.md");
        write(&real, V0_4_5);
        let file = Target::Claude.skill_file(&c);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&real, &file).unwrap();
        assert_eq!(inspect_file(&file), State::Outdated);
        assert!(update_outdated(&c).is_empty());
        assert!(std::fs::symlink_metadata(&file).unwrap().file_type().is_symlink());
        assert_eq!(std::fs::read_to_string(&real).unwrap(), V0_4_5);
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

        // A skill an older goatty shipped is Outdated and updated without --force.
        std::fs::write(&path, V0_4_5).unwrap();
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
