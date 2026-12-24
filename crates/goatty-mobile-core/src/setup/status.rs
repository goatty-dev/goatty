//! How a host's shells are doing: what they loaded, the versions of their
//! setup, and what could be taken over from the user's own files.

use goatty_client::Connection;
use goatty_config::{HostSettings, UserAlias};
use serde_json::{Value, json};

use super::lists::sentence;
use super::{Setup, first_line};
use crate::CoreError;

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum PartState {
    Fine,
    Off,
    /// Not there, and nothing's wrong with that.
    Optional,
    Missing,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ShellPart {
    pub name: String,
    pub detail: String,
    pub state: PartState,
    /// The plugin it's about.
    pub plugin: Option<String>,
}

/// What `goattyd` says about the shells it starts.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ShellReport {
    pub shell: String,
    pub managed: bool,
    /// How long a new shell takes to start.
    pub starts_in_ms: Option<u32>,
    pub parts: Vec<ShellPart>,
    pub problems: Vec<String>,
}

/// A version of the setup to go back to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct Generation {
    pub number: u32,
    /// In Unix seconds.
    pub created: u64,
    pub active: bool,
    pub name: Option<String>,
    /// What was different from the one before.
    pub changes: Vec<String>,
}

/// What tells goatty which conversation a coding agent has in a tab.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct AgentHook {
    pub agent: String,
    pub name: String,
    pub on: bool,
    /// It runs another goattyd than the one there now: turning it on again helps.
    pub outdated: bool,
    /// The agent's own file it's written to.
    pub file: String,
    pub note: Option<String>,
    /// Why goatty leaves that file alone.
    pub problem: Option<String>,
}

/// An alias of the user's own shell.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FoundAlias {
    pub name: String,
    pub command: String,
    pub suffix: bool,
    /// From the user's own files, not from something they load.
    pub own: bool,
}

fn text(v: &Value) -> String {
    v.as_str().unwrap_or_default().to_string()
}

fn texts(v: &Value) -> Vec<String> {
    v.as_array().into_iter().flatten().map(|t| t.as_str().map_or_else(|| t.to_string(), str::to_string)).collect()
}

/// What a version changed, in words: goatty's `history::Changes`.
fn changes(v: &Value) -> Vec<String> {
    if !v.is_object() {
        return vec![];
    }
    if v["base"].is_null() {
        return vec!["First setup".into()];
    }
    let mut out: Vec<String> = Vec::new();
    let mut switched = Vec::new();
    let settings = v["settings"].as_array().map(Vec::as_slice).unwrap_or_default();
    // A new look changes a dozen: then only where they are is said.
    let alone = |area: &str| settings.iter().filter(|c| c["key"].as_str().is_some_and(|k| k.split('.').next() == Some(area))).count() <= 2;
    let one = |area: &str, name: &str, rest: &str, new: &Value| {
        let what = rest.rsplit('.').next().unwrap_or(rest).replace('_', " ");
        let state = match new.as_str() {
            Some("on") => " on",
            Some("off") => " off",
            _ => "",
        };
        if alone(area) && !what.is_empty() { format!("{name}: {what}{state}") } else { name.to_string() }
    };
    for c in settings {
        let key = text(&c["key"]);
        let (area, rest) = key.split_once('.').unwrap_or((&key, ""));
        // An empty text stands for all of an entry.
        let (whole_old, whole_new) = (c["old"] == "", c["new"] == "");
        let entry = |what: &str| {
            let name = if whole_old || whole_new { rest } else { rest.rsplit_once('.').map_or(rest, |(name, _)| name) };
            format!(
                "{what} {name} {}",
                if whole_new {
                    "added"
                } else if whole_old {
                    "removed"
                } else {
                    "changed"
                }
            )
        };
        out.push(match area {
            "aliases" => entry("Alias"),
            "suffix_aliases" => entry("Ending"),
            "snippets" => entry("Snippet"),
            "expansions" => entry("Expansion"),
            "plugins" => {
                let id = rest.split('.').next().unwrap_or(rest);
                if rest.ends_with(".enabled") {
                    switched.push(id.to_string());
                    format!("{id} {}", c["new"].as_str().unwrap_or("on"))
                } else {
                    format!("{id} settings")
                }
            }
            "shell" if rest.starts_with("path") || rest.starts_with("import") => "Environment".into(),
            "restore" => "After a restart".into(),
            "wsl" => "WSL".into(),
            _ => one(area, sentence(&area.replace('_', " ")).trim_end_matches('.'), rest, &c["new"]),
        });
    }
    for (list, what) in [("plugins_added", "added"), ("plugins_removed", "removed")] {
        out.extend(texts(&v[list]).into_iter().filter(|p| !switched.contains(p)).map(|p| format!("{p} {what}")));
    }
    if let Some(version) = v["goatty"].as_str() {
        out.push(format!("goatty {version}"));
    }
    let mut seen = std::collections::HashSet::new();
    out.retain(|t| seen.insert(t.clone()));
    if out.len() > 4 {
        let more = out.len() - 3;
        out.truncate(3);
        out.push(format!("{more} more"));
    }
    out
}

fn shell(conn: &Connection, request: Value) -> Result<Value, CoreError> {
    let reply = conn.shell(request.to_string()).map_err(first_line)?;
    serde_json::from_str(&reply).map_err(CoreError::failed)
}

/// One of a shell's parts. The host's words are for a terminal; these say
/// the same without paths and names of protocols.
fn part(f: &Value) -> ShellPart {
    let id = text(&f["id"]);
    let state = &f["state"];
    let detail = text(&state["detail"]);
    let (kind, of) = id.split_once(':').unwrap_or((&id, ""));
    let version = state["managed"].as_str().map(|v| format!("Version {v}"));
    let (detail, state) = match (state["state"].as_str().unwrap_or_default(), kind) {
        ("loaded", "integration") => ("Finds commands, output and folders".into(), PartState::Fine),
        ("loaded", _) if version.is_some() => (version.unwrap_or_default(), PartState::Fine),
        ("loaded", _) if detail.contains("/share/goatty/") => ("Installed by goatty".into(), PartState::Fine),
        ("loaded", _) if detail.starts_with(['/', '~']) => ("The one of this computer".into(), PartState::Fine),
        ("loaded", _) => (detail, PartState::Fine),
        (_, "helper") => (
            match of {
                "fd" => "Optional, finds files faster",
                "bat" => "Optional, previews files",
                "eza" => "Optional, previews folders",
                _ => "Optional",
            }
            .into(),
            PartState::Optional,
        ),
        ("off", "rc") => ("Your files load it, goatty uses its own".into(), PartState::Off),
        ("off", _) => ("Turned off".into(), PartState::Off),
        (_, "import") => ("Nothing found in your files".into(), PartState::Off),
        _ => ("Not installed".into(), PartState::Missing),
    };
    let name = text(&f["name"]);
    ShellPart {
        // Programs are written as they are; only words begin with a capital.
        name: if matches!(kind, "expansions" | "aliases") { sentence(&name).trim_end_matches('.').into() } else { name },
        detail,
        state,
        plugin: match kind {
            "plugin" | "helper" => Some(of.to_string()),
            "integration" | "import" | "expansions" | "aliases" | "rc" => None,
            // goatty's own go by their plain id.
            _ => Some(id.clone()),
        },
    }
}

/// `whole`: a plugin that has all it needs.
fn report(v: &Value, whole: impl Fn(&str) -> bool) -> ShellReport {
    let unmanaged = v["unmanaged"].as_str().map(sentence);
    let startup = &v["startup"];
    let list = |v: &Value| v.as_array().cloned().unwrap_or_default();
    let mut problems: Vec<String> = unmanaged.into_iter().collect();
    problems.extend(texts(&v["settings_issues"]).iter().map(|p| sentence(p)));
    problems.extend(v["startup_error"].as_str().map(sentence));
    problems.extend(startup["stderr"].as_str().map(str::trim).filter(|t| !t.is_empty()).map(str::to_string));
    ShellReport {
        shell: text(&v["program"]),
        managed: v["managed"].as_bool().unwrap_or_default(),
        starts_in_ms: startup["ms"].as_u64().map(|ms| ms as u32),
        parts: list(&startup["features"])
            .iter()
            // An optional one that's there is a plugin of its own, or the computer's.
            .filter(|f| !(f["id"].as_str().is_some_and(|i| i.starts_with("helper:")) && f["state"]["state"] == "loaded"))
            .map(part)
            // One that only brings snippets has no program that could be missing.
            .filter(|p| p.state != PartState::Missing || !p.plugin.as_deref().is_some_and(&whole))
            .collect(),
        problems,
    }
}

/// What became of installing something: the host says it line by line.
fn installed(v: &Value) -> Result<(), CoreError> {
    match v["failed"].as_u64() {
        Some(0) => Ok(()),
        _ => Err(sentence(&texts(&v["lines"]).join(" ")).into()),
    }
}

/// The agents that are set up on the host.
fn hooks(v: &Value) -> Vec<AgentHook> {
    let said = |v: &Value| v.as_str().map(|t| sentence(&t.replace('`', "")));
    let all = v["hooks"].as_array().into_iter().flatten();
    all.filter(|h| h["available"] == true || h["state"] != "off")
        .map(|h| AgentHook {
            agent: text(&h["agent"]),
            name: text(&h["name"]),
            on: h["state"] != "off",
            outdated: h["state"] == "outdated",
            file: text(&h["file"]),
            note: said(&h["note"]),
            problem: said(&h["problem"]),
        })
        .collect()
}

fn found(v: &Value, s: &HostSettings) -> Vec<FoundAlias> {
    let all = v["harvest"]["aliases"].as_array().cloned().unwrap_or_default();
    let mut out: Vec<FoundAlias> = all
        .iter()
        .filter(|a| a["kind"] != "global")
        .map(|a| FoundAlias {
            name: text(&a["name"]),
            command: text(&a["value"]),
            suffix: a["kind"] == "suffix",
            own: a["own"].as_bool().unwrap_or_default(),
        })
        .filter(|a| {
            let have = if a.suffix { &s.suffix_aliases } else { &s.aliases };
            !have.contains_key(&a.name) && super::lists::alias_problem(s, a.suffix, None, &a.name).is_none()
        })
        .collect();
    out.sort_by_key(|a| !a.own);
    out
}

/// Add aliases that were found.
pub(crate) fn take_over(s: &mut HostSettings, aliases: Vec<FoundAlias>) {
    for a in aliases {
        let all = if a.suffix { &mut s.suffix_aliases } else { &mut s.aliases };
        all.entry(a.name).or_insert_with(|| UserAlias::new(a.command));
    }
}

/// Every one of these blocks.
impl Setup {
    pub(crate) fn shell_report(&self) -> Result<ShellReport, CoreError> {
        let all = self.installed();
        let whole = |id: &str| all.iter().any(|p| p.id == id && !super::plugins::card_misses(p));
        Ok(report(&shell(&*self.link()?, json!({"op": "status"}))?, whole))
    }

    /// Newest first.
    pub(crate) fn generations(&self) -> Result<Vec<Generation>, CoreError> {
        let conn = self.link()?;
        let mut out: Vec<Generation> = match shell(&conn, json!({"op": "generations"})) {
            Ok(v) => {
                let list = v["list"].as_array().cloned().unwrap_or_default();
                let one = |g: &Value| Generation {
                    number: g["number"].as_u64().unwrap_or_default() as u32,
                    created: g["created_unix"].as_u64().unwrap_or_default(),
                    active: g["active"].as_bool().unwrap_or_default(),
                    name: g["name"].as_str().map(str::to_string),
                    changes: changes(&g["changes"]),
                };
                list.iter().map(one).collect()
            }
            // An older goattyd knows only their numbers.
            Err(_) => {
                let one = |g: goatty_proto::GenerationInfo| Generation {
                    number: g.number,
                    created: g.created_unix,
                    active: g.active,
                    name: None,
                    changes: vec![],
                };
                conn.generations().map_err(first_line)?.into_iter().map(one).collect()
            }
        };
        out.sort_by_key(|g| std::cmp::Reverse(g.number));
        Ok(out)
    }

    pub(crate) fn roll_back(&self, number: u32) -> Result<(), CoreError> {
        let conn = self.link()?;
        let before = conn.host_settings().map_err(first_line)?;
        let r = conn.rollback(Some(number)).map_err(first_line)?;
        if let Some(device) = self.shared_as() {
            // Else the next change of the shared settings would undo it.
            let of = |json: &str| goatty_config::store::parse::<HostSettings>(json).value;
            self.core()?.sync_sign(Some(&self.conn.id), |pen| pen.only_on(&device, &of(&before.json), &of(&r.json)))?;
        }
        self.replaced(&r.json, r.issues);
        Ok(())
    }

    /// New settings for shells that run already. Returns how many.
    pub(crate) fn reload_shells(&self) -> Result<u32, CoreError> {
        self.link()?.reload_shells().map_err(first_line)
    }

    /// Put what one of goatty's own plugins uses on the host.
    pub(crate) fn install_tool(&self, plugin: &str) -> Result<(), CoreError> {
        let conn = self.link()?;
        installed(&shell(&conn, json!({"op": "install", "tools": [plugin]}))?)?;
        self.after_install(&conn);
        Ok(())
    }

    /// The coding agents there; `change` turns one's hook on or off first.
    pub(crate) fn agent_hooks(&self, change: Option<(String, bool)>) -> Result<Vec<AgentHook>, CoreError> {
        let request = match change {
            None => json!({"op": "agent_hooks", "action": "status"}),
            Some((agent, on)) => json!({"op": "agent_hooks", "action": if on { "install" } else { "remove" }, "agent": agent}),
        };
        let v = shell(&*self.link()?, request)?;
        match v["unavailable"].as_str() {
            Some(why) => Err(sentence(why).into()),
            None => Ok(hooks(&v)),
        }
    }

    /// The app offers to install what's missing: new shells don't have to say it.
    pub(crate) fn tools_offered(&self) -> Result<(), CoreError> {
        shell(&*self.link()?, json!({"op": "offered"})).map(|_| ())
    }

    /// Aliases of the user's own shell that goatty doesn't have.
    pub(crate) fn found_aliases(&self) -> Result<Vec<FoundAlias>, CoreError> {
        let v = shell(&*self.link()?, json!({"op": "import", "refresh": false}))?;
        Ok(found(&v, &self.settings().unwrap_or_default()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// As goattyd 0.4.6 answers.
    #[test]
    fn a_version_says_what_changed() {
        let of = |settings: Value, added: Value| {
            changes(&json!({"base": 31, "settings": settings, "plugins_added": added, "plugins_removed": [], "files": 2, "goatty": null}))
        };
        let c = |key: &str, old: Value, new: Value| json!({"key": key, "old": old, "new": new});
        assert_eq!(of(json!([c("snippets.zz-tmp", json!(""), Value::Null)]), json!([])), ["Snippet zz-tmp removed"]);
        assert_eq!(
            of(json!([c("aliases...", Value::Null, json!("")), c("aliases.ll.command", json!("ls"), json!("ls -l"))]), json!([])),
            ["Alias .. added", "Alias ll changed"]
        );
        let prompt = json!([c("prompt.style", json!("rich"), json!("lean")), c("prompt.two_line", json!("on"), json!("off"))]);
        assert_eq!(of(prompt, json!(["bat"])), ["Prompt: style", "Prompt: two line off", "bat added"]);
        let look: Vec<Value> = ["style", "tails", "heads"].iter().map(|k| c(&format!("prompt.{k}"), json!("a"), json!("b"))).collect();
        assert_eq!(of(json!(look), json!([])), ["Prompt"]);
        assert_eq!(of(json!([c("plugins.fzf.enabled", json!("on"), json!("off"))]), json!(["fzf"])), ["fzf off"]);
        assert_eq!(of(json!([]), json!(["a", "b", "c", "d", "e"])), ["a added", "b added", "c added", "2 more"]);
        assert_eq!(changes(&json!({"base": null})), ["First setup"]);
        assert!(changes(&Value::Null).is_empty(), "not known");
    }

    #[test]
    fn reads_the_hosts_answers() {
        let r = report(
            &json!({
                "kind": "status", "program": "/usr/bin/zsh", "managed": true, "unmanaged": null, "settings_issues": [],
                "startup": {"ms": 84, "stderr": "", "features": [
                    {"id": "autosuggestions", "name": "Autosuggestions", "state": {"state": "loaded", "detail": "~/x/y.zsh", "managed": "0.7.1"}},
                    {"id": "plugin:fzf", "name": "fzf", "state": {"state": "missing"}},
                    {"id": "basics", "name": "Basics", "state": {"state": "missing"}},
                    {"id": "helper:bat", "name": "bat", "state": {"state": "missing"}},
                    {"id": "expansions", "name": "expansions", "state": {"state": "loaded", "detail": "10 rules", "managed": null}}
                ]},
                "startup_error": null
            }),
            |id| id == "basics",
        );
        assert_eq!((r.starts_in_ms, r.problems.len()), (Some(84), 0));
        let parts: Vec<_> = r.parts.iter().map(|p| (p.name.as_str(), p.detail.as_str(), p.state)).collect();
        assert_eq!(
            parts,
            [
                ("Autosuggestions", "Version 0.7.1", PartState::Fine),
                ("fzf", "Not installed", PartState::Missing),
                ("bat", "Optional, previews files", PartState::Optional),
                ("Expansions", "10 rules", PartState::Fine)
            ]
        );
        assert_eq!(r.parts[2].plugin.as_deref(), Some("bat"));

        assert!(installed(&json!({"kind": "installed", "lines": ["Installed fzf 0.74.5."], "failed": 0})).is_ok());
        let e = installed(&json!({"kind": "installed", "lines": ["fzf: no route to host"], "failed": 1})).unwrap_err();
        assert_eq!(e.to_string(), "Fzf: no route to host.");

        let h = hooks(&json!({"kind": "agent_hooks", "hooks": [
            {"agent": "claude", "name": "Claude Code", "available": true, "state": "off", "file": "~/.claude/settings.json"},
            {"agent": "codex", "name": "Codex", "available": true, "state": "outdated", "file": "~/.codex/hooks.json", "note": "asks once"},
            {"agent": "copilot", "name": "Copilot CLI", "available": false, "state": "off", "file": "~/.copilot/settings.json"}
        ]}));
        assert_eq!(
            h.iter().map(|h| (h.agent.as_str(), h.on, h.outdated)).collect::<Vec<_>>(),
            [("claude", false, false), ("codex", true, true)]
        );

        let mut s = HostSettings::default();
        s.aliases.insert("ll".into(), UserAlias::new("ls -l"));
        let v = json!({"harvest": {"aliases": [
            {"name": "ll", "value": "ls -la", "kind": "regular", "own": true},
            {"name": "gst", "value": "git status", "kind": "regular", "own": false},
            {"name": "G", "value": "| grep", "kind": "global", "own": true},
            {"name": "dc", "value": "docker compose", "kind": "regular", "own": true}
        ]}});
        let f = found(&v, &s);
        assert_eq!(f.iter().map(|a| a.name.as_str()).collect::<Vec<_>>(), ["dc", "gst"]);
        take_over(&mut s, f);
        assert_eq!((s.aliases["ll"].command.as_str(), s.aliases["dc"].command.as_str()), ("ls -l", "docker compose"));
    }
}
