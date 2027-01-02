//! Plugins on a host: their settings, and getting more of them.

use std::collections::HashMap;

use goatty_config::HostSettings;
use goatty_plugin::api::{Available, Installed, Plan, Reply, Request, SecretValue, Step};
use goatty_plugin::manifest::{Setting, SettingKind};
use goatty_plugin::{Permission, schema};

use super::lists::sentence;
use super::{Setup, ask, platform};
use crate::CoreError;

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PluginOption {
    pub value: String,
    pub label: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Enum)]
pub enum PluginControl {
    Switch {
        on: bool,
    },
    Choice {
        value: String,
        options: Vec<PluginOption>,
    },
    Text {
        value: String,
        placeholder: String,
        path: bool,
    },
    Number {
        value: i64,
        min: Option<i64>,
        max: Option<i64>,
        step: i64,
        unit: String,
    },
    // `List` would hide Kotlin's own in the bindings.
    Several {
        items: Vec<String>,
        placeholder: String,
        path: bool,
    },
    /// It never leaves the host: only whether there is one.
    Secret {
        set: bool,
    },
}

/// A setting of a plugin, as its manifest describes it.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PluginSetting {
    pub id: String,
    pub label: String,
    pub help: String,
    pub group: Option<String>,
    pub advanced: bool,
    pub control: PluginControl,
    pub changed: bool,
}

/// A plugin that's on the host.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PluginCard {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub description: String,
    pub version: String,
    pub enabled: bool,
    /// It came with goatty.
    pub builtin: bool,
    /// It's in a signed registry.
    pub verified: bool,
    /// Installed from a folder, or from another of the user's computers.
    pub personal: bool,
    pub publisher: String,
    pub homepage: Option<String>,
    /// The newer version there is.
    pub update: Option<String>,
    pub incompatible: Option<String>,
    /// Programs it needs that aren't there.
    pub missing: Vec<String>,
    pub settings: Vec<PluginSetting>,
    /// What it brings, like `12 aliases`.
    pub brings: Vec<String>,
}

fn control(s: &Setting, v: &serde_json::Value) -> PluginControl {
    let hint = s.placeholder.clone().unwrap_or_default();
    match s.kind {
        SettingKind::Bool => PluginControl::Switch { on: v.as_bool().unwrap_or_default() },
        SettingKind::Choice => PluginControl::Choice {
            value: schema::plain_string(v),
            options: s
                .choices
                .iter()
                .map(|c| PluginOption {
                    value: c.value.clone(),
                    label: if c.label.is_empty() { sentence(&c.value).trim_end_matches('.').into() } else { c.label.clone() },
                })
                .collect(),
        },
        SettingKind::String | SettingKind::Path => {
            PluginControl::Text { value: schema::plain_string(v), placeholder: hint, path: s.kind == SettingKind::Path }
        }
        SettingKind::Integer => PluginControl::Number {
            value: v.as_i64().unwrap_or_default(),
            min: s.min,
            max: s.max,
            step: s.step.unwrap_or(1).max(1),
            unit: s.unit.clone().unwrap_or_default(),
        },
        SettingKind::List => PluginControl::Several {
            items: v.as_array().into_iter().flatten().map(schema::plain_string).collect(),
            placeholder: hint,
            path: s.separator.as_deref() == Some("path"),
        },
        SettingKind::Secret => PluginControl::Secret { set: false },
    }
}

/// Without the marks around names of commands.
fn unmarked(text: &str) -> String {
    text.replace('`', "")
}

fn count(n: usize, one: &str, many: &str) -> Option<String> {
    match n {
        0 => None,
        1 => Some(format!("1 {one}")),
        n => Some(format!("{n} {many}")),
    }
}

/// Something it uses isn't on the host.
pub(crate) fn card_misses(p: &Installed) -> bool {
    p.packages.iter().any(|k| k.state == goatty_plugin::api::PackageState::Missing)
}

pub(crate) fn card(h: &HostSettings, p: &Installed, windows: bool) -> PluginCard {
    let m = &p.manifest;
    let here = platform(windows);
    let config = h.plugins.get(&p.id).cloned().unwrap_or_default();
    let (values, _) = schema::resolve(m, &config.settings);
    let row = |s: &Setting, control| PluginSetting {
        id: s.id.clone(),
        label: s.label.clone(),
        help: unmarked(&s.help),
        group: s.group.clone(),
        advanced: s.advanced,
        control,
        changed: config.settings.contains_key(&s.id),
    };
    let plain = m.settings.iter().filter(|s| s.kind != SettingKind::Secret && here.allows(&s.os, &s.shells));
    let secrets = p.secrets.iter().map(|s| row(&s.setting, PluginControl::Secret { set: s.set }));
    let settings = secrets.chain(plain.map(|s| row(s, control(s, &values[&s.id])))).collect();
    let missing = p.packages.iter().filter(|k| k.state == goatty_plugin::api::PackageState::Missing).map(|k| k.id.clone()).collect();
    let brings = [
        count(m.aliases.len(), "alias", "aliases"),
        count(m.commands.len(), "command", "commands"),
        count(m.snippets.len(), "snippet", "snippets"),
        count(m.expansions.len(), "expansion", "expansions"),
    ];
    PluginCard {
        id: p.id.clone(),
        name: m.name.clone(),
        summary: unmarked(&m.summary),
        description: unmarked(&m.description),
        version: p.version.clone(),
        enabled: h.plugin_enabled(&p.id),
        builtin: p.builtin,
        verified: p.verified,
        personal: p.personal(),
        publisher: m.publisher.clone(),
        homepage: m.homepage.clone(),
        update: p.update.clone(),
        incompatible: p.incompatible.as_deref().map(sentence),
        missing,
        settings,
        brings: brings.into_iter().flatten().collect(),
    }
}

/// What a setting is set to. A list has its entries, all others one text.
fn value(s: &Setting, given: &[String]) -> Result<serde_json::Value, String> {
    if s.kind == SettingKind::List {
        let v: serde_json::Value = given.iter().map(|g| g.trim()).filter(|g| !g.is_empty()).collect::<Vec<_>>().into();
        schema::check_value(s, &v)?;
        return Ok(v);
    }
    schema::parse_input(s, given.first().map(String::as_str).unwrap_or_default())
}

/// Set a plugin's setting; `None`: back to its default.
pub(crate) fn set(h: &mut HostSettings, p: &Installed, id: &str, given: Option<&[String]>) -> Result<(), String> {
    let s = p.manifest.setting(id).ok_or("This setting isn't there anymore.")?;
    let v = given.map(|g| value(s, g)).transpose().map_err(|e| sentence(&e))?;
    h.edit_plugin(&p.id, |c| match v {
        Some(v) if v != schema::default_value(s) => drop(c.settings.insert(id.into(), v)),
        _ => drop(c.settings.remove(id)),
    });
    Ok(())
}

// ---- getting more ----

/// A plugin that could be installed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PluginOffer {
    pub id: String,
    pub name: String,
    pub summary: String,
    pub publisher: String,
    /// Where it belongs in the gallery.
    pub group: String,
    pub version: String,
    /// Why it can't be installed on this host.
    pub incompatible: Option<String>,
    pub words: Vec<String>,
}

fn group(a: &Available) -> String {
    goatty_plugin::showcase::group_label(a.group.as_deref()).to_string()
}

/// A step of what installing does, in words.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlanItem {
    pub title: String,
    pub meaning: String,
    pub details: Vec<String>,
    /// It runs code of the plugin's.
    pub serious: bool,
}

/// A file of the plugin's to read before it's installed.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PlanCode {
    pub name: String,
    pub text: String,
}

/// What installing (or updating) does, for the user to agree to.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PluginPlan {
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub publisher: String,
    pub homepage: Option<String>,
    pub license: Option<String>,
    pub verified: bool,
    /// The version it replaces.
    pub replaces: Option<String>,
    /// To download, in bytes.
    pub download: u64,
    pub items: Vec<PlanItem>,
    /// Other plugins that come with it.
    pub also: Vec<String>,
    pub code: Vec<PlanCode>,
    /// Programs it needs that goatty doesn't bring.
    pub requires: Vec<String>,
    pub warnings: Vec<String>,
    /// What was agreed to, for [`crate::App::install_plugin`].
    pub digest: String,
}

fn plan_of(p: Plan) -> PluginPlan {
    let mut items: Vec<PlanItem> = Vec::new();
    for one in p.all() {
        for g in &one.permissions {
            let details = g.details.iter().cloned();
            match items.iter_mut().find(|i| i.title == g.title) {
                Some(i) => i.details.extend(details),
                None => items.push(PlanItem {
                    title: g.title.to_string(),
                    meaning: g.meaning.to_string(),
                    details: details.collect(),
                    serious: g.permission == Permission::ShellCode || g.permission == Permission::Network,
                }),
            }
        }
    }
    let code = p.all().flat_map(|one| {
        let shell = one.shell_code.iter().map(|(name, text)| PlanCode { name: name.clone(), text: text.clone() });
        shell.chain(one.scripts.iter().map(|s| PlanCode { name: s.name.clone(), text: s.code.clone() }))
    });
    PluginPlan {
        code: code.collect(),
        items,
        download: p.download_size(),
        also: p.dependencies.iter().map(|d| d.name.clone()).collect(),
        requires: p.all().flat_map(|one| one.requires.clone()).collect(),
        warnings: p.all().flat_map(|one| one.warnings.iter().map(|w| sentence(&unmarked(w)))).collect(),
        id: p.id,
        name: p.name,
        version: p.version,
        description: unmarked(if p.description.is_empty() { &p.summary } else { &p.description }),
        publisher: p.publisher,
        homepage: p.homepage,
        license: p.license,
        verified: p.verified,
        replaces: p.replaces,
        digest: p.digest,
    }
}

/// How far an installation is.
#[derive(Debug, Clone, PartialEq, uniffi::Enum)]
pub enum PluginProgress {
    Waiting,
    Downloading { program: String, done: u64, total: u64 },
    Activating,
    Done,
    Failed { why: String },
    Cancelled,
}

fn progress(step: &Step) -> PluginProgress {
    match step {
        Step::Waiting => PluginProgress::Waiting,
        Step::Downloading { package, bytes, total, .. } => {
            PluginProgress::Downloading { program: package.clone(), done: *bytes, total: *total }
        }
        Step::Activating => PluginProgress::Activating,
        Step::Done(_) => PluginProgress::Done,
        Step::Failed { error } => PluginProgress::Failed { why: super::first_line(error).to_string() },
        Step::Cancelled => PluginProgress::Cancelled,
    }
}

impl Setup {
    /// Every one of these blocks.
    pub(crate) fn offers(&self, refresh: bool) -> Result<Vec<PluginOffer>, CoreError> {
        let Reply::Catalog(c) = ask(&*self.link()?, &Request::Catalog { refresh })? else { return Ok(vec![]) };
        let offline = c.available.is_empty().then(|| c.registries.iter().find_map(|r| r.error.clone())).flatten();
        if let Some(why) = offline {
            return Err(super::first_line(why));
        }
        // What's there already is in the list of the installed ones.
        let mut available = c.available;
        available.retain(|a| a.installed.is_none());
        available.sort_by_key(|a| (goatty_plugin::showcase::group_rank(a.group.as_deref()), a.name.to_lowercase()));
        let offer = |a: Available| PluginOffer {
            group: group(&a),
            words: a.keywords,
            id: a.id,
            name: a.name,
            summary: unmarked(&a.summary),
            publisher: a.publisher,
            version: a.version,
            incompatible: a.incompatible.as_deref().map(sentence),
        };
        Ok(available.into_iter().map(offer).collect())
    }

    pub(crate) fn plan(&self, id: String) -> Result<PluginPlan, CoreError> {
        match ask(&*self.link()?, &Request::Plan { id, version: None })? {
            Reply::Plan(p) => Ok(plan_of(*p)),
            _ => Err("The host didn't say what this does.".to_string().into()),
        }
    }

    /// Install what [`Self::plan`] showed; [`Self::installs`] tells how far
    /// it is meanwhile.
    pub(crate) fn install(&self, plan: PluginPlan) -> Result<(), CoreError> {
        let conn = self.link()?;
        let before = self.installed();
        ask(&conn, &Request::Install { id: plan.id, version: Some(plan.version), approved: plan.digest })?;
        self.after_install(&conn);
        if !self.is_for_all() {
            return Ok(());
        }
        // With what it needed along with it.
        let had = |id: &str, version: &str| before.iter().any(|p| p.id == id && p.version == version);
        let Reply::Catalog(c) = ask(&conn, &Request::Catalog { refresh: false })? else { return Ok(()) };
        let mut new = crate::sync::entries::pins(&c);
        new.retain(|id, pin| !had(id, &pin.version));
        self.core()?.sync_sign(None, |pen| new.iter().for_each(|(id, pin)| pen.plugin(id, Some(pin))))
    }

    pub(crate) fn installs(&self) -> Result<HashMap<String, PluginProgress>, CoreError> {
        match ask(&*self.link()?, &Request::Installs)? {
            Reply::Installs { installs } => Ok(installs.iter().map(|i| (i.id.clone(), progress(&i.step))).collect()),
            _ => Ok(HashMap::new()),
        }
    }

    pub(crate) fn cancel_install(&self, id: String) -> Result<(), CoreError> {
        ask(&*self.link()?, &Request::CancelInstall { id }).map(|_| ())
    }

    pub(crate) fn uninstall(&self, id: String) -> Result<(), CoreError> {
        let conn = self.link()?;
        let all = self.is_for_all();
        let core = self.core()?;
        if !all && self.shared_as().is_some() && core.sync_has_plugin(&id) {
            // The next exchange would bring it back.
            return Err("Your hosts share this plugin. Turn it off here, or remove it from all of them.".to_string().into());
        }
        ask(&conn, &Request::Uninstall { id: id.clone() })?;
        self.after_install(&conn);
        if all && core.sync_has_plugin(&id) {
            core.sync_sign(None, |pen| pen.remove_plugin(&id))?;
        }
        Ok(())
    }

    /// Keep a plugin's secret on the host; `None` forgets it.
    pub(crate) fn set_secret(&self, id: String, key: String, value: Option<String>) -> Result<(), CoreError> {
        if let Some(v) = &value {
            schema::check_secret(v).map_err(|e| CoreError::from(sentence(&e)))?;
        }
        let conn = self.link()?;
        ask(&conn, &Request::SetSecret { id, key, value: value.map(SecretValue) })?;
        self.read_lists(&conn);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn installed() -> Installed {
        let text = r#"
schema = 1
id = "demo"
name = "Demo"
version = "1.0.0"
summary = "For the tests"
description = "Shows what settings look like."
publisher = "goatty"
license = "MIT"
[compat]
goatty = ">=0.1.0"
[[setting]]
id = "icons"
label = "Icons"
type = "choice"
default = "auto"
choices = [{ value = "auto", label = "Automatic" }, { value = "never", label = "Never" }]
[[setting]]
id = "depth"
label = "Depth"
type = "integer"
default = 2
min = 1
max = 9
"#;
        let manifest = goatty_plugin::manifest::parse(text, None).unwrap_or_else(|e| panic!("{e:?}"));
        serde_json::from_value(serde_json::json!({
            "id": "demo", "version": "1.0.0", "source": "goatty", "verified": true, "manifest": manifest,
            "enabled": true, "incompatible": null, "update": null, "installed_unix": 0
        }))
        .unwrap()
    }

    #[test]
    fn settings_come_from_the_manifest() {
        let (p, mut h) = (installed(), HostSettings::default());
        let set = |h: &mut HostSettings, id: &str, v: Option<&str>| {
            let v = v.map(|v| vec![v.to_string()]);
            super::set(h, &p, id, v.as_deref())
        };
        set(&mut h, "icons", Some("never")).unwrap();
        set(&mut h, "depth", Some("4")).unwrap();
        let c = card(&h, &p, false);
        assert!(matches!(&c.settings[0].control, PluginControl::Choice { value, options } if value == "never" && options.len() == 2));
        assert!(matches!(&c.settings[1].control, PluginControl::Number { value: 4, max: Some(9), .. }));
        assert!(set(&mut h, "depth", Some("12")).is_err());
        assert!(set(&mut h, "icons", Some("sometimes")).is_err());
        // What's as by default isn't kept.
        set(&mut h, "depth", Some("2")).unwrap();
        set(&mut h, "icons", None).unwrap();
        assert_eq!(h, HostSettings::default());
    }
}
