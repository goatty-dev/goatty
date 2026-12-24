//! What the Sync page shows.

use std::collections::{BTreeMap, BTreeSet};

use goatty_config::shared::{Key, SharedDoc, Signer, Trust, flatten, short_id};

use super::wire::Status;
use super::{Seen, Sync, entries, words};
use crate::workspace::desk::Shared;

/// How a host stands.
#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Enum)]
pub enum Standing {
    /// It has the shared settings.
    Synced,
    /// It follows, but hasn't got everything yet.
    Waiting,
    /// It keeps its own: the user said so.
    Separate,
    /// Nobody decided.
    Undecided,
    /// It follows settings this phone takes no part in.
    Elsewhere,
    /// Not known, because it isn't connected.
    Away,
    /// Its goattyd can't share settings.
    TooOld,
}

/// One setting and what it is.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SharedValue {
    /// For the core.
    pub key: String,
    /// `Prompt: two line`.
    pub name: String,
    pub value: String,
    /// What it is on the other hosts.
    pub shared: String,
}

/// A plugin a host has to be asked about.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PluginToReview {
    pub plugin: String,
    pub why: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncHost {
    /// The computer's own id. Empty until it was asked.
    pub device: String,
    /// The saved host that leads there.
    pub host_id: Option<String>,
    pub name: String,
    pub standing: Standing,
    /// Whether it follows, as the user decided.
    pub follows: bool,
    pub connected: bool,
    pub busy: bool,
    /// In Unix seconds.
    pub synced: Option<u64>,
    pub problem: Option<String>,
    /// What's set for it only.
    pub own: Vec<SharedValue>,
    /// What was changed on the host itself.
    pub local: Vec<SharedValue>,
    pub reviews: Vec<PluginToReview>,
}

/// One of several answers for a setting.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ConflictSide {
    pub device: String,
    /// Who changed it.
    pub by: String,
    pub value: String,
    /// In Unix seconds.
    pub at: u64,
}

/// A setting that was changed on two devices that didn't know of each other.
/// Every host keeps what it has until somebody chooses.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncConflict {
    pub key: String,
    pub name: String,
    /// The only host it's about.
    pub host: Option<String>,
    pub sides: Vec<ConflictSide>,
}

/// A device whose changes don't count yet.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct NewDevice {
    pub device: String,
    pub name: String,
    pub changes: u32,
    /// The user doesn't want to be asked about it.
    pub ignored: bool,
}

/// A device whose changes count.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TrustedDevice {
    pub device: String,
    pub name: String,
    pub this_phone: bool,
}

/// Settings that some hosts share already, without this phone.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncOffer {
    /// A host that has them, to join.
    pub device: String,
    pub hosts: Vec<String>,
    /// Whose settings they are.
    pub by: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SyncView {
    /// This phone takes part.
    pub on: bool,
    pub busy: bool,
    pub offers: Vec<SyncOffer>,
    pub hosts: Vec<SyncHost>,
    pub conflicts: Vec<SyncConflict>,
    pub devices: Vec<NewDevice>,
    pub trusted: Vec<TrustedDevice>,
}

/// What would change if a device's settings counted.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TrustReview {
    pub name: String,
    /// Those it vouches for, which are trusted along with it.
    pub others: Vec<String>,
    /// Connected hosts that use its changes already: it signed in there.
    pub accepted_by: Vec<String>,
    pub changes: Vec<TrustedChange>,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct TrustedChange {
    pub name: String,
    pub host: Option<String>,
    pub here: String,
    pub theirs: String,
    /// It was changed on both sides.
    pub both: bool,
}

/// Everything a view is made of.
pub(super) struct Look<'a> {
    pub doc: &'a SharedDoc,
    pub trust: &'a Trust,
    pub me: Option<&'a str>,
    /// The saved hosts' own names, by the computer's id.
    pub names: &'a BTreeMap<String, String>,
}

impl Look<'_> {
    pub fn name(&self, id: &str) -> String {
        if self.me == Some(id) {
            return "This phone".into();
        }
        let said = || self.doc.all_for(&Key::Name(id.to_string()).to_string()).find_map(|e| e.value()?.as_str().map(str::to_string));
        let known = self.names.get(id).cloned().or_else(|| self.doc.name(id, self.trust)).or_else(said);
        known.filter(|n| !n.is_empty()).unwrap_or_else(|| format!("Device {}", short_id(id)))
    }

    fn host_of(&self, key: &str) -> Option<String> {
        match Key::parse(key)? {
            Key::Override { host, .. } => Some(self.name(&host)),
            _ => None,
        }
    }

    pub fn standing(&self, seen: &Seen, connected: bool, device: &str) -> Standing {
        let status = seen.status.as_ref();
        let decided = self.me.and_then(|_| self.doc.member(device, self.trust));
        let elsewhere = status.is_some_and(|s| s.member == Some(true)) && decided != Some(true);
        match decided {
            Some(true) => {
                let fine = status.is_some_and(|s| {
                    let applied = s.last_apply.as_ref().is_none_or(|a| a.problem().is_none());
                    s.member == Some(true) && applied && self.doc.newer_than(&s.have).is_empty()
                });
                if connected && fine && seen.error.is_none() { Standing::Synced } else { Standing::Waiting }
            }
            Some(false) => Standing::Separate,
            None if elsewhere => Standing::Elsewhere,
            None if connected && status.is_some() => Standing::Undecided,
            None => Standing::Away,
        }
    }

    pub fn conflicts(&self) -> Vec<SyncConflict> {
        let one = |c: goatty_config::shared::Conflict| SyncConflict {
            name: words::name(&c.key),
            host: self.host_of(&c.key),
            sides: c
                .entries
                .iter()
                .map(|e| ConflictSide {
                    device: e.device.clone(),
                    by: self.name(&e.device),
                    value: words::value(&c.key, e.value()),
                    at: e.hlc.ms / 1000,
                })
                .collect(),
            key: c.key,
        };
        self.doc.conflicts(self.trust).into_iter().map(one).collect()
    }

    pub fn devices(&self, ignored: &BTreeSet<String>) -> Vec<NewDevice> {
        let new = self.doc.untrusted(self.trust);
        new.into_iter()
            .map(|(id, n)| NewDevice { name: self.name(&id), changes: n as u32, ignored: ignored.contains(&id), device: id })
            .collect()
    }

    /// Whose changes count, this phone first.
    pub fn trusted(&self) -> Vec<TrustedDevice> {
        let one = |d: &String| TrustedDevice { device: d.clone(), name: self.name(d), this_phone: self.me == Some(d.as_str()) };
        let mut all: Vec<TrustedDevice> = self.trust.devices.iter().map(one).collect();
        all.sort_by_key(|d| (!d.this_phone, d.name.to_lowercase()));
        all
    }

    pub fn own(&self, host: &str) -> (Vec<SharedValue>, Vec<SharedValue>) {
        let local: BTreeSet<String> = self.doc.local_changes(host, self.trust).into_iter().collect();
        let (all, usual) = (self.doc.settings(self.trust), defaults());
        let value = |(path, v): (String, Option<serde_json::Value>)| SharedValue {
            shared: words::value("", all.get(&path).or_else(|| usual.get(&path))),
            name: words::path_name(&path),
            value: words::value("", v.as_ref()),
            key: path,
        };
        let shared = |path: &str| goatty_config::HostSettings::scope(path) == goatty_config::shared::Scope::Shared;
        let all = self.doc.overrides(host, self.trust).into_iter().filter(|(p, _)| shared(p)).map(value);
        all.partition(|v| !local.contains(&v.key))
    }

    pub fn review(&self, device: &str) -> TrustReview {
        let p = self.doc.trust_preview(self.trust, device);
        TrustReview {
            name: self.name(device),
            others: p.devices.iter().filter(|d| *d != device).map(|d| self.name(d)).collect(),
            accepted_by: vec![],
            changes: p
                .changes
                .iter()
                .map(|c| TrustedChange {
                    name: words::name(&c.key),
                    host: self.host_of(&c.key),
                    here: words::value(&c.key, c.here.as_ref()),
                    theirs: words::value(&c.key, c.theirs.as_ref()),
                    both: c.conflict,
                })
                .collect(),
        }
    }

    /// Hosts that share settings without this phone, those with the same in
    /// one. `phone`: its own key, which may have taken part before.
    pub fn offers<'s>(&self, hosts: impl Iterator<Item = &'s Status>, phone: Option<&str>) -> Vec<SyncOffer> {
        let mut out: Vec<(BTreeSet<String>, SyncOffer)> = Vec::new();
        for s in hosts.filter(|s| s.member == Some(true)) {
            let authors = entries::authors(self.doc, &s.roots);
            let name = self.name(&s.host);
            match out.iter_mut().find(|(a, _)| !a.is_disjoint(&authors)) {
                Some((a, o)) => {
                    o.hosts.push(name);
                    a.extend(authors);
                }
                None => out.push((authors, SyncOffer { device: s.host.clone(), hosts: vec![name], by: vec![] })),
            }
        }
        let by = |a: BTreeSet<String>| {
            let names: BTreeSet<String> = a.iter().filter(|d| Some(d.as_str()) != phone).map(|d| self.name(d)).collect();
            names.into_iter().collect()
        };
        out.into_iter().map(|(a, o)| SyncOffer { by: by(a), ..o }).collect()
    }
}

/// What every setting is that nobody set.
fn defaults() -> BTreeMap<String, serde_json::Value> {
    flatten(&serde_json::to_value(goatty_config::HostSettings::default()).unwrap_or_default())
}

impl Sync {
    /// The saved hosts' names by the computer's id.
    fn names(&self, label: impl Fn(&str) -> String) -> BTreeMap<String, String> {
        let known = self.known.lock();
        // A computer with two ways has the name of the first.
        known.chosen.ways.iter().rev().map(|(host, device)| (device.clone(), label(host))).filter(|(_, l)| !l.is_empty()).collect()
    }
}

impl Shared {
    pub(super) fn sync_look<T>(&self, f: impl FnOnce(&Look<'_>, &BTreeSet<String>) -> T) -> T {
        let names = self.sync.names(|h| self.host_label(h));
        let (doc, trust) = self.sync.now();
        let chosen = self.sync.known.lock().chosen.clone();
        f(&Look { doc: &doc, trust: &trust, me: chosen.me.as_deref(), names: &names }, &chosen.ignored)
    }

    pub(crate) fn sync_knows(&self, host: &str) -> bool {
        self.sync.seen(host).status.is_some()
    }

    /// How many hosts follow.
    pub(crate) fn sync_count(&self) -> u32 {
        let known = self.sync.known.lock();
        known.doc.members(&Sync::trust(&known)).values().filter(|f| **f).count() as u32
    }

    /// Hosts that count the changes of `device`, whatever this phone thinks of it.
    pub(super) fn sync_accepting(&self, device: &str) -> Vec<String> {
        let trusts = |h: &String| self.sync.seen(h).status.is_some_and(|s| s.member == Some(true) && s.trusted.iter().any(|d| d == device));
        self.sync_reachable().into_iter().filter(trusts).map(|h| self.host_label(&h)).collect()
    }

    /// How many shared settings are different on `host`.
    pub(crate) fn sync_own(&self, host: &str) -> u32 {
        let Some(device) = self.sync.known.lock().chosen.ways.get(host).cloned() else { return 0 };
        self.sync_look(|l, _| l.own(&device)).0.len() as u32
    }

    pub(crate) fn sync_view(&self) -> SyncView {
        let ways = self.sync.known.lock().chosen.ways.clone();
        // One way to each computer: the one that's connected, if any.
        let mut saved: Vec<String> = self.one_way(None);
        saved.retain(|h| h != crate::demo::ID && self.ctx.hosts.lock().get(h).is_some_and(|h| h.way != crate::hosts::Way::Shell));
        self.sync_look(|look, ignored| {
            let mut hosts: Vec<SyncHost> = Vec::new();
            let mut statuses = Vec::new();
            for id in saved {
                let conn = self.conn(&id).connection().filter(|c| c.is_connected());
                let seen = self.sync.seen(&id);
                let device = ways.get(&id).cloned().unwrap_or_default();
                if !device.is_empty() && hosts.iter().any(|h| h.device == device) {
                    continue;
                }
                let old = conn.as_ref().is_some_and(|c| !c.shares_config());
                let (own, local) = if device.is_empty() { Default::default() } else { look.own(&device) };
                hosts.push(SyncHost {
                    standing: if old { Standing::TooOld } else { look.standing(&seen, conn.is_some(), &device) },
                    follows: look.me.is_some() && look.doc.member(&device, look.trust) == Some(true),
                    name: self.host_label(&id),
                    connected: conn.is_some(),
                    busy: seen.busy,
                    synced: seen.at,
                    problem: seen
                        .error
                        .clone()
                        .filter(|_| conn.is_some() && !old)
                        .or_else(|| seen.status.as_ref()?.last_apply.as_ref()?.problem().map(|p| crate::setup::first_line(p).to_string())),
                    own,
                    local,
                    reviews: seen
                        .status
                        .iter()
                        .flat_map(|s| &s.needs_review)
                        .map(|r| PluginToReview { plugin: r.id.clone(), why: crate::setup::first_line(&r.reason).to_string() })
                        .collect(),
                    device,
                    host_id: Some(id),
                });
                statuses.extend(seen.status.filter(|_| conn.is_some()));
            }
            // Those only other devices reach.
            for (device, follows) in look.doc.members(look.trust).into_iter().filter(|(_, f)| *f && look.me.is_some()) {
                if hosts.iter().any(|h| h.device == device) {
                    continue;
                }
                let (own, local) = look.own(&device);
                hosts.push(SyncHost {
                    host_id: None,
                    name: look.name(&device),
                    standing: Standing::Away,
                    follows,
                    connected: false,
                    busy: false,
                    synced: None,
                    problem: None,
                    own,
                    local,
                    reviews: vec![],
                    device,
                });
            }
            hosts.sort_by_key(|h| (h.host_id.is_none(), h.name.to_lowercase()));
            let on = look.me.is_some();
            SyncView {
                on,
                busy: hosts.iter().any(|h| h.busy),
                offers: if on || statuses.is_empty() {
                    vec![]
                } else {
                    look.offers(statuses.iter(), self.sync_key().ok().map(|k| k.device()).as_deref())
                },
                conflicts: look.conflicts(),
                devices: if on { look.devices(ignored) } else { vec![] },
                trusted: if on { look.trusted() } else { vec![] },
                hosts,
            }
        })
    }
}
