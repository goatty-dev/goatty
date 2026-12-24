//! The demo host's settings, snippets and plugins: enough to try everything
//! the settings have, with answers like goattyd's.

use std::collections::{BTreeMap, BTreeSet};

use goatty_config::{HostSettings, UserAlias, store};
use goatty_plugin::api::{
    Available, Catalog, Changed, HostExpansion, HostSnippet, Installed, Origin, Plan, Reply, Request, SecretStatus, SnippetList,
    Suggestions,
};
use goatty_plugin::manifest::{self, Manifest};
use goatty_plugin::snippets::{Item, Snippet};
use goatty_plugin::{permissions, schema};
use serde_json::{Value, json};

use crate::now_unix;
use crate::setup::{demo_basics, platform};

const PLUGINS: &[&str] = &[
    include_str!("../plugins/demo/suggestions.toml"),
    include_str!("../plugins/demo/git.toml"),
    include_str!("../plugins/demo/docker.toml"),
    include_str!("../plugins/demo/fzf.toml"),
    include_str!("../plugins/demo/fzf-tab.toml"),
];

struct Version {
    number: u32,
    at: u64,
    settings: HostSettings,
    /// As goattyd tells it.
    changes: Value,
}

pub struct Setup {
    settings: HostSettings,
    versions: Vec<Version>,
    active: u32,
    installed: BTreeSet<String>,
    /// Claude Code tells its conversation.
    hook: bool,
    secrets: BTreeSet<(String, String)>,
}

fn all() -> Vec<Manifest> {
    let read = |t: &&str| manifest::parse(t, None).inspect_err(|e| log::error!("a demo plugin: {e:?}")).ok();
    demo_basics().into_iter().chain(PLUGINS.iter().filter_map(read)).map(|m| m.for_platform(&platform(false))).collect()
}

/// Which settings differ, by entry where there are any.
fn compare(base: u32, old: &HostSettings, new: &HostSettings) -> Value {
    let of = |s: &HostSettings| serde_json::to_value(s).unwrap_or_default();
    let (old, new) = (of(old), of(new));
    let mut out = Vec::new();
    for (area, now) in new.as_object().into_iter().flatten() {
        let was = &old[area];
        let keys: BTreeSet<&String> = [was, now].into_iter().filter_map(Value::as_object).flat_map(|m| m.keys()).collect();
        for k in keys.into_iter().filter(|k| was.get(k) != now.get(k)) {
            let side = |v: &Value| v.get(k).map(|_| "");
            let both = was.get(k).is_some() && now.get(k).is_some();
            out.push(if both {
                json!({"key": format!("{area}.{k}.value"), "old": "1", "new": "2"})
            } else {
                json!({"key": format!("{area}.{k}"), "old": side(was), "new": side(now)})
            });
        }
    }
    json!({"base": base, "settings": out, "plugins_added": [], "plugins_removed": [], "files": 1, "goatty": null})
}

fn builtin(id: &str) -> bool {
    matches!(id, "basics" | "autosuggestions" | "fzf" | "fzf-tab")
}

impl Setup {
    pub fn new() -> Self {
        let mut settings = HostSettings::default();
        for (name, command, about) in
            [("ll", "ls -lah", "Everything, with sizes"), ("serve", "cargo run --release", ""), ("..", "cd ..", "")]
        {
            settings.aliases.insert(name.into(), UserAlias { description: about.into(), ..UserAlias::new(command) });
        }
        let own = json!({
            "title": "Weather for a city", "line": "cargo run -- {city}", "tags": ["weather"],
            "input": [{"id": "city", "label": "City", "placeholder": "berlin"}]
        });
        settings.snippets.insert("weather-for-a-city".into(), own);
        settings.expansions.insert("run-tests".into(), json!({"say": "run tests", "to": "cargo test", "position": "command"}));
        let first = Version {
            number: 1,
            at: now_unix().saturating_sub(86_400 * 3),
            settings: HostSettings::default(),
            changes: json!({"base": null}),
        };
        let second = Version {
            number: 2,
            at: now_unix().saturating_sub(7200),
            settings: settings.clone(),
            changes: compare(1, &HostSettings::default(), &settings),
        };
        let installed = ["basics", "autosuggestions", "fzf", "fzf-tab", "git-tools"].map(String::from).into();
        Self { settings, versions: vec![first, second], active: 2, installed, hook: false, secrets: BTreeSet::new() }
    }

    pub fn json(&self) -> String {
        store::to_json(&self.settings, &[])
    }

    pub fn generation(&self) -> Option<u32> {
        Some(self.active)
    }

    /// The shells' setup was built anew.
    fn built(&mut self, plugins: &str, id: &str) {
        let number = self.versions.last().map_or(1, |v| v.number + 1);
        let before = self.versions.iter().find(|v| v.number == self.active).map(|v| v.settings.clone()).unwrap_or_default();
        let mut changes = compare(self.active, &before, &self.settings);
        if !id.is_empty() {
            changes[plugins] = json!([id]);
        }
        self.versions.push(Version { number, at: now_unix(), settings: self.settings.clone(), changes });
        self.active = number;
    }

    pub fn set(&mut self, json: &str, apply: bool) -> Vec<String> {
        let new = store::parse::<HostSettings>(json);
        if apply && new.value != self.settings {
            self.settings = new.value;
            self.built("", "");
        }
        new.issues.iter().map(ToString::to_string).collect()
    }

    pub fn roll_back(&mut self, to: Option<u32>) -> bool {
        let to = to.unwrap_or(self.active.saturating_sub(1));
        let Some(v) = self.versions.iter().find(|v| v.number == to) else { return false };
        (self.settings, self.active) = (v.settings.clone(), to);
        true
    }

    fn installed(&self) -> Vec<Installed> {
        let one = |m: Manifest| {
            let secrets = m.settings.iter().filter(|s| s.kind == manifest::SettingKind::Secret);
            let set = |s: &manifest::Setting| self.secrets.contains(&(m.id.clone(), s.id.clone()));
            Installed {
                id: m.id.clone(),
                version: m.version.clone(),
                source: "goatty".into(),
                verified: true,
                enabled: self.settings.plugin_enabled(&m.id),
                incompatible: None,
                update: None,
                installed_unix: now_unix(),
                builtin: builtin(&m.id),
                packages: vec![],
                unavailable_commands: vec![],
                command_open_in: Installed::command_open_in_map(&m),
                suffix_aliases: m.suffix_aliases.clone(),
                secrets: secrets.map(|s| SecretStatus { setting: s.clone(), set: set(s) }).collect(),
                scripts: vec![],
                path: None,
                folder_changed: false,
                manifest: m,
            }
        };
        all().into_iter().filter(|m| self.installed.contains(&m.id)).map(one).collect()
    }

    fn available(&self) -> Vec<Available> {
        let one = |m: Manifest| Available {
            group: Some(if m.id == "git-tools" { "git" } else { "system" }.into()),
            permissions: permissions::describe(&m).into_iter().map(|g| g.permission).collect(),
            installed: self.installed.contains(&m.id).then(|| m.version.clone()),
            id: m.id,
            name: m.name,
            summary: m.summary,
            publisher: m.publisher,
            category: m.category,
            keywords: m.keywords,
            homepage: m.homepage,
            registry: "goatty".into(),
            version: m.version,
            incompatible: None,
            showcase: None,
        };
        all().into_iter().filter(|m| !builtin(&m.id)).map(one).collect()
    }

    fn snippets(&self) -> SnippetList {
        let mut list = SnippetList { expansions_on: self.settings.shell.expansions, ..SnippetList::default() };
        let mine = Origin { owner: String::new(), name: "Yours".into() };
        for (id, v) in &self.settings.snippets {
            if let (Ok(snippet), true) = Snippet::from_user_with_enabled(id, v) {
                list.snippets.push(HostSnippet { origin: mine.clone(), snippet, missing: vec![] });
            }
        }
        for m in self.installed().into_iter().filter(|p| p.enabled).map(|p| p.manifest) {
            let origin = Origin { owner: m.id.clone(), name: m.name.clone() };
            let has = |p: &String| !matches!(p.as_str(), "docker" | "ffmpeg" | "convert" | "magick");
            list.snippets.extend(m.snippets.into_iter().map(|s| HostSnippet {
                origin: origin.clone(),
                missing: s.programs().into_iter().filter(|p| !has(p)).collect(),
                snippet: s,
            }));
            list.expansions.extend(m.expansions.into_iter().map(|e| HostExpansion::new(origin.clone(), String::new(), e, true)));
        }
        list
    }

    fn plan(&self, id: &str) -> Option<Plan> {
        let m = all().into_iter().find(|m| m.id == id)?;
        let (values, _) = schema::resolve(&m, &BTreeMap::new());
        Some(Plan {
            permissions: permissions::describe(&m),
            aliases: goatty_plugin::alias::views(&m, &values).into_iter().map(|a| format!("{} → {}", a.name, a.expansion)).collect(), // ui-text: as a goattyd says it, only counted here
            requires: vec![],
            id: m.id,
            name: m.name,
            version: m.version,
            summary: m.summary,
            description: m.description,
            publisher: m.publisher,
            homepage: m.homepage,
            license: m.license,
            source: "goatty".into(),
            verified: true,
            builtin: false,
            replaces: None,
            downloads: vec![],
            env: vec![],
            files: vec![],
            shell_code: None,
            warnings: vec![],
            secrets: vec![],
            dependencies: vec![],
            digest: "demo".into(),
            previous: None,
            scripts: vec![],
        })
    }

    pub fn plugin(&mut self, request: &str) -> Result<String, String> {
        let request: Request = serde_json::from_str(request).map_err(|_| "unknown plugin request".to_string())?;
        let changed = |line: String, s: &Self| {
            Reply::Changed(Changed { lines: vec![line], generation: Some(s.active), reload: true, unneeded: vec![] })
        };
        let reply = match request {
            Request::Catalog { .. } => {
                Reply::Catalog(Catalog { installed: self.installed(), available: self.available(), ..Catalog::default() })
            }
            Request::Installed => Reply::Installed { installed: self.installed(), issues: vec![] },
            Request::Plan { id, .. } => Reply::Plan(Box::new(self.plan(&id).ok_or("there's no such plugin")?)),
            Request::Install { id, .. } => {
                self.installed.insert(id.clone());
                self.built("plugins_added", &id);
                changed(format!("Installed {id}"), self)
            }
            Request::Uninstall { id } => {
                self.installed.remove(&id);
                self.built("plugins_removed", &id);
                changed(format!("Removed {id}"), self)
            }
            Request::Snippets => Reply::Snippets(self.snippets()),
            Request::Suggest { input, .. } | Request::CommandSuggest { input, .. } => Reply::Suggestions(suggest(&input)),
            Request::Installs | Request::CancelInstall { .. } => Reply::Installs { installs: vec![] },
            Request::Updates => Reply::Updates { updates: vec![] },
            Request::SetSecret { id, key, value } => {
                let set = value.is_some();
                if set {
                    self.secrets.insert((id, key))
                } else {
                    self.secrets.remove(&(id, key))
                };
                Reply::Secret { set }
            }
            Request::Reload { .. } | Request::Bundle { .. } => return Err("the demo has no plugins of its own".into()),
        };
        serde_json::to_string(&reply).map_err(|e| e.to_string())
    }

    pub fn shell(&mut self, request: &str) -> Result<String, String> {
        let request: Value = serde_json::from_str(request).map_err(|e| e.to_string())?;
        let feature =
            |name: &str, detail: &str| json!({"id": name, "name": name, "state": {"state": "loaded", "detail": "", "managed": detail}});
        let reply = match request["op"].as_str().unwrap_or_default() {
            "status" => json!({
                "kind": "status", "program": "/usr/bin/zsh", "managed": true, "unmanaged": null,
                "config_dir": "~/.local/share/goatty/current/zsh", "settings_issues": [], "startup_error": null,
                "startup": {"ms": 74, "stderr": "", "features": [
                    feature("Starship", "1.23"), feature("Suggestions", "0.7.1"), feature("Syntax colors", "0.8.0")
                ]}
            }),
            "generations" => {
                let one = |v: &Version| {
                    json!({
                        "number": v.number, "created_unix": v.at, "active": v.number == self.active, "name": null, "changes": v.changes
                    })
                };
                json!({"kind": "generations", "list": self.versions.iter().map(one).collect::<Vec<_>>()})
            }
            "import" => json!({"kind": "import", "enabled": true, "harvest": {"aliases": [
                {"name": "gc", "value": "git commit", "kind": "regular", "own": true},
                {"name": "k", "value": "kubectl", "kind": "regular", "own": true}
            ]}}),
            "agent_hooks" => {
                match request["action"].as_str() {
                    Some("install") => self.hook = true,
                    Some("remove") => self.hook = false,
                    _ => {}
                }
                json!({"kind": "agent_hooks", "hooks": [{
                    "agent": "claude", "name": "Claude Code", "available": true, "state": if self.hook { "on" } else { "off" },
                    "file": "~/.claude/settings.json"
                }]})
            }
            _ => return Err("the demo doesn't do that".into()),
        };
        Ok(reply.to_string())
    }
}

fn suggest(input: &str) -> Suggestions {
    let item = |(value, detail): &(&str, &str)| Item { value: (*value).into(), label: None, detail: Some((*detail).into()) };
    let items: &[(&str, &str)] = match input {
        "branch" | "from" => &[("main", "2 hours ago"), ("snow", "yesterday"), ("fix-rounding", "3 days ago")],
        "container" => &[("web", "nginx, up 3 days"), ("db", "postgres, up 3 days")],
        "pid" | "process" => &[("4182", "cargo"), ("977", "node")],
        _ => &[("README.md", "file"), ("Cargo.toml", "file"), ("src", "folder")],
    };
    Suggestions { items: items.iter().map(item).collect(), ..Suggestions::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_demos_plugins_are_fine() {
        for text in PLUGINS {
            assert_eq!(manifest::parse(text, None).err().map(|e| format!("{e:?}")), None);
        }
        assert_eq!(all().len(), PLUGINS.len() + 1);
        let mut s = Setup::new();
        let list: Reply = serde_json::from_str(&s.plugin(r#"{"op":"snippets"}"#).unwrap()).unwrap();
        let Reply::Snippets(list) = list else { panic!() };
        let from = |owner: &str| list.snippets.iter().filter(|s| s.origin.owner == owner).count();
        assert_eq!(
            (from(""), from("git-tools")),
            (1, 2),
            "{:?}",
            Snippet::from_user("a", &s.settings.snippets["weather-for-a-city"]).err()
        );
        s.plugin(r#"{"op":"install","id":"docker","version":null,"approved":"demo"}"#).unwrap();
        assert!(s.installed().iter().any(|p| p.id == "docker"));
        assert!(s.roll_back(Some(1)) && s.settings.aliases.is_empty());
    }
}
