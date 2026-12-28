//! What the user decides, as signed entries. Like goatty's own
//! `goatty_shell::shared` on a computer, which makes the same ones.

use std::collections::{BTreeMap, BTreeSet};

use goatty_config::HostSettings;
use goatty_config::shared::{self, Entry, Hlc, Key, PluginPin, SharedDoc, Signer, Trust};
use goatty_plugin::api::Catalog;
use serde_json::Value;

/// Signs one after the other, each later than the last.
pub struct Pen<'a> {
    pub doc: &'a SharedDoc,
    pub trust: &'a Trust,
    pub me: &'a dyn Signer,
    at: Hlc,
    pub out: Vec<Entry>,
}

impl<'a> Pen<'a> {
    pub fn new(doc: &'a SharedDoc, trust: &'a Trust, me: &'a dyn Signer) -> Self {
        Self { doc, trust, me, at: doc.next_hlc(), out: Vec::new() }
    }

    /// `None` takes it out.
    pub fn sign(&mut self, key: &Key, value: Option<Value>) {
        self.out.push(self.doc.sign_entry(key, value, self.at, self.trust, self.me));
        self.at = shared::bump(self.at, 1);
    }

    fn add(&mut self, entries: Vec<Entry>) {
        self.at = shared::bump(self.at, entries.len());
        self.out.extend(entries);
    }

    /// The host follows from now on, or keeps its own.
    pub fn member(&mut self, host: &str, name: &str, follows: bool) {
        self.sign(&Key::Member(host.into()), Some(follows.into()));
        self.name(host, name);
    }

    pub fn name(&mut self, id: &str, name: &str) {
        if !name.is_empty() && self.doc.name(id, self.trust).as_deref() != Some(name) {
            self.sign(&Key::Name(id.into()), Some(name.into()));
        }
    }

    /// What was set on `host` stays its own. Unlike on a computer it gets
    /// what it lacks: a host without aliases has nothing to keep.
    pub fn keep_own(&mut self, host: &str, own: &HostSettings) {
        let set: BTreeSet<String> = set_there(own);
        let before = self.doc.overrides(host, self.trust);
        let mut new = shared::keep_as_overrides(self.doc, self.trust, host, own, self.at, self.me);
        let mut lacks = Vec::new();
        new.retain(|e| match e.parsed_key() {
            Some(Key::Override { path, .. }) if !set.contains(&path) && !e.deleted => {
                lacks.push(path);
                false
            }
            _ => true,
        });
        self.add(new);
        // It may have lacked them on purpose once, and left since.
        for path in lacks.into_iter().filter(|p| before.contains_key(p)) {
            self.sign(&Key::Override { host: host.into(), path }, None);
        }
    }

    /// `host` has nothing of its own anymore.
    pub fn drop_own(&mut self, host: &str) {
        for path in self.doc.overrides(host, self.trust).into_keys() {
            self.sign(&Key::Override { host: host.into(), path }, None);
        }
    }

    /// A changed setting, for everybody.
    pub fn share(&mut self, before: &HostSettings, after: &HostSettings) {
        self.add(shared::shared_entries_in(self.doc, self.trust, before, after, self.at, self.me));
    }

    /// A changed setting, for `host` only.
    pub fn only_on(&mut self, host: &str, before: &HostSettings, after: &HostSettings) {
        let there = self.doc.overrides(host, self.trust);
        let mut new = shared::override_entries(self.doc, self.trust, host, before, after, self.at, self.me);
        // Taking out what isn't there says nothing.
        new.retain(|e| !e.deleted || matches!(e.parsed_key(), Some(Key::Override { path, .. }) if there.contains_key(&path)));
        self.at = shared::bump(self.at, new.len());
        self.out.extend(new);
    }

    /// The first settings: those of one host.
    pub fn seed(&mut self, settings: &HostSettings, pins: BTreeMap<String, PluginPin>) {
        self.share(&HostSettings::default(), settings);
        for (id, pin) in pins {
            self.plugin(&id, Some(&pin));
        }
    }

    pub fn plugin(&mut self, id: &str, pin: Option<&PluginPin>) {
        self.sign(&Key::Plugin(id.into()), pin.and_then(|p| serde_json::to_value(p).ok()));
    }

    /// Take a plugin away from every host.
    pub fn remove_plugin(&mut self, id: &str) {
        if self.doc.plugins(self.trust).contains_key(id) {
            self.plugin(id, None);
        }
        if self.doc.personal(self.trust).contains_key(id) {
            self.sign(&Key::Personal(id.into()), None);
        }
    }

    /// What was changed on the host itself counts everywhere, or there only.
    pub fn settle_local(&mut self, host: &str, share: bool) {
        let values = self.doc.overrides(host, self.trust);
        for path in self.doc.local_changes(host, self.trust) {
            let Some(value) = values.get(&path) else { continue };
            let own = Key::Override { host: host.into(), path: path.clone() };
            if share {
                self.sign(&Key::Setting(path), value.clone());
                self.sign(&own, None);
            } else {
                self.sign(&own, Some(value.clone().unwrap_or(Value::Null)));
            }
        }
    }

    /// Of two answers for one setting, that of `device` counts. `key`: only this one.
    pub fn settle(&mut self, key: Option<&str>, device: &str) {
        for c in self.doc.conflicts(self.trust).into_iter().filter(|c| key.is_none_or(|k| k == c.key)) {
            let keep = c.entries.iter().find(|e| e.device == device);
            if let (Some(keep), Some(key)) = (keep, Key::parse(&c.key)) {
                self.sign(&key, keep.value().cloned());
            }
        }
    }
}

/// The plugins of a host that any other can get from the same place.
pub fn pins(catalog: &Catalog) -> BTreeMap<String, PluginPin> {
    let theirs = catalog.installed.iter().filter(|i| !i.builtin && i.source != "local" && i.verified);
    theirs
        .filter_map(|i| {
            let r = catalog.registries.iter().find(|r| r.name == i.source)?;
            let pin = PluginPin { version: i.version.clone(), registry: i.source.clone(), keys: r.keys.clone(), builtin: r.builtin };
            Some((i.id.clone(), pin))
        })
        .collect()
}

/// The devices whose settings a host uses, by those it believes.
pub fn authors(doc: &SharedDoc, roots: &[String]) -> BTreeSet<String> {
    let trust = doc.trust(&roots.iter().cloned().collect());
    let signed = doc.entries().filter(|e| trust.contains(&e.device) && !matches!(e.parsed_key(), Some(Key::Name(_))));
    let authors: BTreeSet<String> = signed.map(|e| e.device.clone()).collect();
    if authors.is_empty() { roots.iter().cloned().collect() } else { authors }
}

/// The paths of what `settings` sets, by goatty's names.
pub fn set_there(settings: &HostSettings) -> BTreeSet<String> {
    shared::changes(&HostSettings::default(), settings).into_iter().map(|(path, _)| path).collect()
}
