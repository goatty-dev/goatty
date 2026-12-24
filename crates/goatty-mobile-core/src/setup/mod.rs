//! How a host's shells are set up: goatty's host settings, and with them the
//! snippets, aliases, expansions and plugins it has.
//!
//! What the user changes is there at once ([`Held::draft`]) and saved a
//! moment later, several changes in one go. Only what was changed here is
//! written: the host's settings are read again before that, so what somebody
//! changed on a computer meanwhile stays.

mod api;
pub mod config;
pub mod filling;
pub mod lists;
pub mod look;
pub mod plugins;
pub mod status;

use std::collections::{BTreeMap, HashMap};
use std::path::PathBuf;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goatty_client::Connection;
use goatty_config::HostSettings;
use goatty_config::store::{self, Unknown};
use goatty_plugin::api::{HostSnippet, Installed, Origin, Reply, Request, SnippetList};
use goatty_plugin::manifest::{Manifest, Platform};
use parking_lot::Mutex;
use serde_json::Value;

use crate::conn::HostConn;
use crate::hosts::Way;
use crate::platform::Topic;
use crate::workspace::desk::spawn;
use crate::{CoreError, Ctx, files};

pub use config::HostConfig;
pub use lists::{AliasRow, ExpansionRow, SnippetRow};
pub use plugins::PluginCard;

/// How long after the last change it's saved.
const QUIET: Duration = Duration::from_millis(900);

/// The everyday snippets that come with goatty, for hosts without goattyd.
const BASICS: &str = include_str!("../../plugins/basics.toml");

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Enum)]
pub enum SetupState {
    /// Not connected.
    #[default]
    Away,
    Loading,
    /// There's no goattyd that could set anything up.
    Plain,
    Failed {
        why: String,
    },
    Ready,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Enum)]
pub enum Saving {
    #[default]
    Not,
    Now,
    /// New shells have it.
    Done,
    /// It's still here, to try again.
    Failed {
        why: String,
    },
}

/// A host's setup as the settings and the snippet picker show it.
#[derive(Debug, Clone, uniffi::Record)]
pub struct HostSetup {
    pub host_id: String,
    pub state: SetupState,
    pub saving: Saving,
    pub can_undo: bool,
    pub config: HostConfig,
    pub windows: bool,
    /// It follows the settings shared between the user's computers; what's
    /// changed here is for this host only.
    pub shared: bool,
    pub aliases: Vec<AliasRow>,
    /// Programs for files by the end of their name.
    pub suffix_aliases: Vec<AliasRow>,
    pub expansions: Vec<ExpansionRow>,
    pub snippets: Vec<SnippetRow>,
    pub plugins: Vec<PluginCard>,
    pub problems: Vec<String>,
}

pub(crate) struct Held {
    /// What the host said last.
    base: HostSettings,
    /// The same with what was changed here.
    draft: HostSettings,
    unknown: Vec<Unknown>,
}

#[derive(Default)]
struct Inner {
    state: SetupState,
    loading: bool,
    held: Option<Held>,
    lists: SnippetList,
    installed: Vec<Installed>,
    saving: Saving,
    /// When the changes are saved.
    due: Option<Instant>,
    saver: bool,
    /// Before and after the last changes.
    undo: Option<(HostSettings, HostSettings)>,
    shared: bool,
    problems: Vec<String>,
}

pub(crate) struct Setup {
    ctx: Arc<Ctx>,
    pub(crate) conn: Arc<HostConn>,
    inner: Mutex<Inner>,
}

/// Every host's, made when somebody asks.
#[derive(Default)]
pub(crate) struct Setups(Mutex<HashMap<String, Arc<Setup>>>);

impl Setups {
    pub fn of(&self, ctx: &Arc<Ctx>, conn: Arc<HostConn>) -> Arc<Setup> {
        self.0.lock().entry(conn.id.clone()).or_insert_with(|| Setup::new(ctx.clone(), conn)).clone()
    }

    pub fn all(&self) -> Vec<Arc<Setup>> {
        self.0.lock().values().cloned().collect()
    }

    pub fn forget(&self, host: &str) {
        if let Some(s) = self.0.lock().remove(host) {
            let _ = std::fs::remove_file(s.cache());
        }
    }
}

/// What turns `from` into `to`: the values at the paths that differ, `None`
/// for those that are gone.
fn difference(from: &Value, to: &Value) -> Vec<(Vec<String>, Option<Value>)> {
    fn walk(at: &mut Vec<String>, from: &Value, to: &Value, out: &mut Vec<(Vec<String>, Option<Value>)>) {
        if from == to {
            return;
        }
        let (Value::Object(a), Value::Object(b)) = (from, to) else {
            return out.push((at.clone(), Some(to.clone())));
        };
        for (k, old) in a {
            at.push(k.clone());
            match b.get(k) {
                Some(new) => walk(at, old, new, out),
                None => out.push((at.clone(), None)),
            }
            at.pop();
        }
        for (k, new) in b.iter().filter(|(k, _)| !a.contains_key(*k)) {
            at.push(k.clone());
            out.push((at.clone(), Some(new.clone())));
            at.pop();
        }
    }
    let mut out = Vec::new();
    walk(&mut Vec::new(), from, to, &mut out);
    out
}

fn put(root: &mut Value, path: &[String], value: Option<Value>) {
    let Some((last, parents)) = path.split_last() else { return };
    let mut at = root;
    for key in parents {
        let Value::Object(map) = at else { return };
        at = map.entry(key.clone()).or_insert_with(|| Value::Object(Default::default()));
    }
    if let Value::Object(map) = at {
        match value {
            Some(v) => drop(map.insert(last.clone(), v)),
            None => drop(map.remove(last)),
        }
    }
}

/// `onto` with everything that's different between `from` and `to`.
fn carry(from: &HostSettings, to: &HostSettings, onto: &HostSettings) -> HostSettings {
    let json = |s: &HostSettings| serde_json::to_value(s).unwrap_or_default();
    let mut out = json(onto);
    for (path, value) in difference(&json(from), &json(to)) {
        put(&mut out, &path, value);
    }
    serde_json::from_value(out).unwrap_or_else(|_| to.clone())
}

/// A plugin's answer, or the host's words for why not.
pub(crate) fn ask(conn: &Connection, request: &Request) -> Result<Reply, CoreError> {
    let json = serde_json::to_string(request).map_err(CoreError::failed)?;
    let reply = conn.plugin(json).map_err(first_line)?;
    serde_json::from_str(&reply).map_err(|e| CoreError::from(format!("The host answered something this app doesn't know: {e}")))
}

/// The host explains at length; one line is enough on a phone.
pub(crate) fn first_line(e: impl std::fmt::Display) -> CoreError {
    let text = format!("{e:#}");
    let line = text.lines().next().unwrap_or_default();
    if line.contains("unknown") && line.contains("request") {
        return CoreError::from("goattyd on this host is too old for this. Update it on the host's page.".to_string());
    }
    let mut chars = line.chars();
    let line: String = chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default();
    CoreError::from(if line.ends_with(['.', '!', '?']) { line } else { format!("{line}.") })
}

/// What a phone without goattyd on the other side can offer.
fn basics(windows: bool) -> SnippetList {
    let Ok(m) = goatty_plugin::manifest::parse(BASICS, None) else { return SnippetList::default() };
    let m = m.for_platform(&platform(windows));
    let origin = Origin { owner: m.id.clone(), name: m.name.clone() };
    let snippets = m.snippets.into_iter().map(|snippet| HostSnippet { origin: origin.clone(), snippet, missing: vec![] }).collect();
    SnippetList { snippets, ..SnippetList::default() }
}

pub(crate) fn platform(windows: bool) -> Platform {
    Platform::of_target(if windows { "x86_64-windows" } else { "x86_64-linux" })
}

/// As far as goatty's own plugins go, what's built in.
#[cfg(test)]
pub(crate) fn basics_manifest() -> Manifest {
    goatty_plugin::manifest::parse(BASICS, None).expect("goatty's own")
}

pub(crate) fn demo_basics() -> Option<Manifest> {
    goatty_plugin::manifest::parse(BASICS, None).ok().map(|m| m.for_platform(&platform(false)))
}

impl Setup {
    fn new(ctx: Arc<Ctx>, conn: Arc<HostConn>) -> Arc<Self> {
        let me = Self { ctx, conn, inner: Mutex::default() };
        // The snippets it had last time are there without waiting.
        let known: Option<SnippetList> = files::load(&me.cache());
        me.inner.lock().lists = known.unwrap_or_default();
        Arc::new(me)
    }

    fn cache(&self) -> PathBuf {
        self.ctx.dir.join("snippets").join(format!("{}.json", self.conn.id))
    }

    pub(crate) fn changed(&self) {
        self.ctx.changed(Topic::Setup);
    }

    pub(crate) fn link(&self) -> Result<Arc<Connection>, CoreError> {
        self.conn.connection().filter(|c| c.is_connected()).ok_or(CoreError::NotConnected)
    }

    fn is_plain(&self) -> bool {
        self.ctx.hosts.lock().get(&self.conn.id).is_some_and(|h| h.way == Way::Shell)
    }

    pub(crate) fn windows(&self) -> bool {
        self.conn.connection().is_some_and(|c| c.host().os == "windows")
    }

    /// Read everything from the host again, in the background.
    pub fn load(self: &Arc<Self>) {
        {
            let mut i = self.inner.lock();
            if self.is_plain() {
                i.state = SetupState::Plain;
                if i.lists.snippets.is_empty() {
                    i.lists = basics(false);
                }
                drop(i);
                return self.changed();
            }
            if self.link().is_err() {
                i.state = SetupState::Away;
                drop(i);
                return self.changed();
            }
            if std::mem::replace(&mut i.loading, true) {
                return;
            }
            if i.held.is_none() {
                i.state = SetupState::Loading;
            }
        }
        self.changed();
        let me = self.clone();
        spawn("goatty-setup", move || {
            let read = me.read();
            let mut i = me.inner.lock();
            i.loading = false;
            if let Err(e) = read {
                log::info!("the setup of {}: {e}", me.conn.id);
                if i.held.is_none() {
                    i.state = if me.link().is_err() { SetupState::Away } else { SetupState::Failed { why: e.to_string() } };
                }
            }
            drop(i);
            me.changed();
        });
    }

    fn read(&self) -> Result<(), CoreError> {
        let conn = self.link()?;
        let reply = conn.host_settings().map_err(first_line)?;
        self.take(&reply.json, reply.issues);
        self.changed();
        self.read_lists(&conn);
        if conn.shares_config() {
            let on = conn.shared(r#"{"op":"status"}"#.into()).ok().and_then(|r| serde_json::from_str::<Value>(&r).ok());
            let on = on.is_some_and(|v| status::follows(&v));
            self.inner.lock().shared = on;
        }
        Ok(())
    }

    /// The host's settings are `json` now.
    fn take(&self, json: &str, issues: Vec<String>) {
        let fresh = store::parse::<HostSettings>(json);
        let mut i = self.inner.lock();
        let draft = match &i.held {
            Some(h) if h.base != h.draft => carry(&h.base, &h.draft, &fresh.value),
            _ => fresh.value.clone(),
        };
        i.held = Some(Held { base: fresh.value, draft, unknown: fresh.unknown });
        i.problems = issues;
        i.state = SetupState::Ready;
    }

    /// Snippets and plugins.
    pub(crate) fn read_lists(&self, conn: &Connection) {
        match ask(conn, &Request::Snippets) {
            Ok(Reply::Snippets(list)) => {
                if self.conn.id != crate::demo::ID {
                    if let Some(dir) = self.cache().parent() {
                        let _ = std::fs::create_dir_all(dir);
                    }
                    if let Err(e) = files::save(&self.cache(), &Some(&list)) {
                        log::info!("keeping the snippets: {e}");
                    }
                }
                self.inner.lock().lists = list;
            }
            Ok(_) => {}
            Err(e) => log::info!("the snippets of {}: {e}", self.conn.id),
        }
        let installed = match ask(conn, &Request::Installed) {
            Ok(Reply::Installed { installed, .. }) => Some(installed),
            // Older ones know only the whole catalog.
            _ => match ask(conn, &Request::Catalog { refresh: false }) {
                Ok(Reply::Catalog(c)) => Some(c.installed),
                _ => None,
            },
        };
        if let Some(installed) = installed {
            self.inner.lock().installed = installed;
        }
        self.changed();
    }

    /// Something was installed or removed: its settings and the lists.
    pub(crate) fn after_install(&self, conn: &Connection) {
        match conn.host_settings() {
            Ok(r) => self.take(&r.json, r.issues),
            Err(e) => log::info!("the settings of {}: {e:#}", self.conn.id),
        }
        self.read_lists(conn);
    }

    /// Change the settings; they're saved in a moment.
    pub fn edit(self: &Arc<Self>, f: impl FnOnce(&mut HostSettings)) -> Result<(), CoreError> {
        {
            let mut i = self.inner.lock();
            let held = i.held.as_mut().ok_or(CoreError::NotConnected)?;
            let before = held.draft.clone();
            f(&mut held.draft);
            if held.draft == before {
                return Ok(());
            }
            // One undo for everything that's saved together.
            let after = held.draft.clone();
            let first = match (&i.undo, i.due.is_some()) {
                (Some((first, _)), true) => first.clone(),
                _ => before,
            };
            i.undo = Some((first, after));
        }
        self.save_soon(QUIET);
        Ok(())
    }

    fn save_soon(self: &Arc<Self>, wait: Duration) {
        let start = {
            let mut i = self.inner.lock();
            i.due = Some(Instant::now() + wait);
            i.saving = Saving::Now;
            !std::mem::replace(&mut i.saver, true)
        };
        self.changed();
        if start {
            let me = self.clone();
            spawn("goatty-setup-save", move || me.keep_saving());
        }
    }

    fn keep_saving(&self) {
        loop {
            let left = {
                let mut i = self.inner.lock();
                let Some(due) = i.due else {
                    i.saver = false;
                    return;
                };
                let left = due.saturating_duration_since(Instant::now());
                if left.is_zero() {
                    i.due = None;
                }
                left
            };
            if !left.is_zero() {
                std::thread::sleep(left);
                continue;
            }
            let saved = self.save();
            let mut i = self.inner.lock();
            // Changed again meanwhile: that's not saved yet.
            i.saving = match (saved, i.due) {
                (_, Some(_)) => Saving::Now,
                (Ok(()), None) => Saving::Done,
                (Err(e), None) => Saving::Failed { why: e.to_string() },
            };
            drop(i);
            self.changed();
        }
    }

    fn save(&self) -> Result<(), CoreError> {
        let conn = self.link()?;
        let fresh = conn.host_settings().map_err(first_line)?;
        self.take(&fresh.json, fresh.issues);
        let (value, json) = {
            let i = self.inner.lock();
            let h = i.held.as_ref().ok_or(CoreError::NotConnected)?;
            if h.base == h.draft {
                return Ok(());
            }
            (h.draft.clone(), store::to_json(&h.draft, &h.unknown))
        };
        let done = conn.set_host_settings(json, true).map_err(first_line)?;
        if !done.applied {
            return Err(done.issues.first().map_or_else(|| "The host didn't take it.".to_string().into(), first_line));
        }
        {
            let mut i = self.inner.lock();
            i.problems = done.issues;
            if let Some(h) = &mut i.held {
                h.base = value;
            }
        }
        // What plugins bring depends on it.
        self.read_lists(&conn);
        Ok(())
    }

    /// Save what couldn't be saved.
    pub fn retry(self: &Arc<Self>) {
        self.save_soon(Duration::ZERO);
    }

    /// As it was before the last changes. What was changed elsewhere stays.
    pub fn undo(self: &Arc<Self>) {
        {
            let mut i = self.inner.lock();
            let Some((before, after)) = i.undo.take() else { return };
            let Some(h) = &mut i.held else { return };
            h.draft = carry(&after, &before, &h.draft);
        }
        self.save_soon(Duration::ZERO);
    }

    /// The message about the last save was seen.
    pub fn seen(&self) {
        let mut i = self.inner.lock();
        if i.saving == Saving::Done {
            (i.saving, i.undo) = (Saving::Not, None);
            drop(i);
            self.changed();
        }
    }

    /// Forget what's held: the host changed it in one go (a rollback).
    pub(crate) fn replaced(&self, json: &str, issues: Vec<String>) {
        {
            let mut i = self.inner.lock();
            (i.held, i.undo, i.due) = (None, None, None);
        }
        self.take(json, issues);
        if let Ok(conn) = self.link() {
            self.read_lists(&conn);
        }
        self.changed();
    }

    /// The settings with everything changed here.
    pub fn settings(&self) -> Option<HostSettings> {
        self.inner.lock().held.as_ref().map(|h| h.draft.clone())
    }

    pub(crate) fn snippet(&self, owner: &str, id: &str) -> Option<HostSnippet> {
        self.snippets().into_iter().find(|(s, _)| s.origin.owner == owner && s.snippet.id == id).map(|(s, _)| s)
    }

    /// Every snippet, and whether it's on: the user's own as they are here,
    /// the plugins' as the host listed them.
    fn snippets(&self) -> Vec<(HostSnippet, bool)> {
        let i = self.inner.lock();
        let Some(h) = &i.held else { return i.lists.snippets.iter().map(|s| (s.clone(), true)).collect() };
        let missing: BTreeMap<&str, &Vec<String>> =
            i.lists.snippets.iter().filter(|s| s.origin.mine()).map(|s| (s.snippet.id.as_str(), &s.missing)).collect();
        let mine = h.draft.snippets.iter().filter_map(|(id, v)| {
            let (s, on) = goatty_plugin::snippets::Snippet::from_user_with_enabled(id, v);
            let origin = Origin { owner: String::new(), name: "Yours".into() };
            Some((
                HostSnippet { origin, snippet: s.ok()?, missing: missing.get(id.as_str()).map(|m| (*m).clone()).unwrap_or_default() },
                on,
            ))
        });
        let theirs =
            i.lists.snippets.iter().filter(|s| !s.origin.mine() && h.draft.plugin_enabled(&s.origin.owner)).map(|s| (s.clone(), true));
        mine.chain(theirs).collect()
    }

    pub(crate) fn lists(&self) -> SnippetList {
        self.inner.lock().lists.clone()
    }

    pub(crate) fn installed(&self) -> Vec<Installed> {
        self.inner.lock().installed.clone()
    }

    pub fn view(&self) -> HostSetup {
        let windows = self.windows();
        let snippets = lists::snippet_rows(&self.ctx, &self.conn.id, self.snippets());
        let i = self.inner.lock();
        let empty = HostSettings::default();
        let settings = i.held.as_ref().map_or(&empty, |h| &h.draft);
        let away = i.state == SetupState::Ready && self.link().is_err();
        HostSetup {
            host_id: self.conn.id.clone(),
            state: if away { SetupState::Away } else { i.state.clone() },
            saving: i.saving.clone(),
            can_undo: i.undo.is_some(),
            config: HostConfig::of(settings),
            windows,
            shared: i.shared,
            aliases: lists::aliases(settings, &i.installed),
            suffix_aliases: lists::suffix_aliases(settings, &i.installed),
            expansions: lists::expansions(settings, &i.lists),
            snippets,
            plugins: i.installed.iter().map(|p| plugins::card(settings, p, windows)).collect(),
            problems: i.problems.clone(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use goatty_config::UserAlias;

    #[test]
    fn only_what_changed_here_is_carried_over() {
        let mut base = HostSettings::default();
        base.aliases.insert("ll".into(), UserAlias::new("ls -l"));
        base.aliases.insert("gone".into(), UserAlias::new("true"));
        let mut draft = base.clone();
        draft.history.size = 5000;
        draft.aliases.remove("gone");
        draft.aliases.insert("gs".into(), UserAlias::new("git status"));
        // Meanwhile somebody else changed other things.
        let mut fresh = base.clone();
        fresh.prompt.two_line = !fresh.prompt.two_line;
        fresh.aliases.insert("la".into(), UserAlias::new("ls -a"));

        let out = carry(&base, &draft, &fresh);
        assert_eq!(out.history.size, 5000);
        assert_eq!(out.prompt.two_line, fresh.prompt.two_line);
        assert_eq!(out.aliases.keys().collect::<Vec<_>>(), ["gs", "la", "ll"]);
        // And back again.
        let undone = carry(&draft, &base, &out);
        assert_eq!(undone, fresh);
    }

    #[test]
    fn goattys_own_snippets_are_there_without_goattyd() {
        let list = basics(false);
        assert!(list.snippets.len() > 30, "{}", list.snippets.len());
        assert!(list.snippets.iter().all(|s| !s.snippet.id.ends_with("-windows")));
        assert!(!basics_manifest().expansions.is_empty());
    }

    #[test]
    fn the_hosts_words_are_short() {
        assert_eq!(first_line("no such plugin\nmore").to_string(), "No such plugin.");
        assert!(first_line("unknown plugin request").to_string().contains("too old"));
    }
}
