//! One shell setup on all of the user's computers: goatty's shared config.
//!
//! It's a set of signed entries that every host keeps a copy of. Hosts don't
//! talk to each other; whoever is connected to two of them carries over what
//! one lacks. The phone does that like goatty on a computer, but it has no
//! shells of its own: it takes part to change the settings, never to follow
//! them.
//!
//! * Nothing is written to a host before the user chose to take part, and
//!   then only to hosts that follow the same settings, and to those the user
//!   turned on here ([`access`]).
//! * What the user changes is signed with the phone's own key and kept here
//!   first, so a host that's off gets it the next time.
//! * Entries only count if they're signed by a device this phone trusts:
//!   itself, and those it vouched for ([`Sync::trust`]).

mod api;
pub mod entries;
#[cfg(test)]
mod tests;
pub mod view;
pub mod wire;
pub mod words;

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use goatty_config::HostSettings;
use goatty_config::shared::{SharedDoc, Signer, Trust, pages};
use goatty_net::identity::Identity;
use parking_lot::Mutex;
use serde::{Deserialize, Serialize};

use crate::platform::Topic;
use crate::workspace::desk::{Shared, spawn};
use crate::{CoreError, demo, files, now_unix, tailnet};
use entries::Pen;
use wire::{Peer, Request, Status};

/// The phone's key, for [`Signer`].
pub(crate) struct Me(Arc<Identity>);

impl Signer for Me {
    fn device(&self) -> String {
        self.0.public()
    }

    fn sign(&self, msg: &[u8]) -> String {
        self.0.sign(msg)
    }
}

/// What the user chose.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(default)]
struct Chosen {
    /// The phone's id, once it takes part.
    me: Option<String>,
    /// Hosts that were turned on here and haven't heard of it yet.
    invited: BTreeSet<String>,
    /// Devices whose changes aren't asked about again.
    ignored: BTreeSet<String>,
    /// Which saved host leads to which computer.
    ways: BTreeMap<String, String>,
}

#[derive(Default)]
struct Known {
    doc: SharedDoc,
    chosen: Chosen,
}

/// How one saved host stands.
#[derive(Default, Clone)]
struct Seen {
    status: Option<Status>,
    /// In Unix seconds.
    at: Option<u64>,
    error: Option<String>,
    busy: bool,
}

#[derive(Default)]
struct Link {
    /// One exchange at a time.
    work: Mutex<()>,
    queued: AtomicBool,
    seen: Mutex<Seen>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Access {
    /// Look, but change nothing.
    Read,
    Write,
    /// The host has to believe this phone first.
    Trust,
}

/// What this phone may do on a host. Like goatty on a computer: a host that
/// follows other settings, or none, is left alone.
fn access(doc: &SharedDoc, trust: &Trust, me: &str, invited: bool, s: &Status) -> Access {
    if invited {
        return if s.roots.iter().any(|r| r == me) { Access::Write } else { Access::Trust };
    }
    let knows_me = s.trusted.iter().any(|d| d == me);
    match (doc.member(&s.host, trust), s.member) {
        (Some(true), Some(true)) if knows_me => Access::Write,
        // It believes somebody this phone trusts: the same settings.
        (Some(true), Some(true)) if s.trusted.iter().any(|d| trust.contains(d)) => Access::Trust,
        // Turned off, and it hasn't heard of that yet.
        (Some(false), Some(true)) if knows_me => Access::Write,
        _ => Access::Read,
    }
}

/// How an exchange went.
struct Talk {
    status: Status,
    /// The host knew something this phone didn't.
    news: bool,
    /// It got something, so its settings may be others now.
    sent: bool,
}

pub(crate) struct Sync {
    doc_file: PathBuf,
    chosen_file: PathBuf,
    known: Mutex<Known>,
    /// Each entry is signed knowing all before it: a host only asks for
    /// what's later than the last it has.
    signing: Mutex<()>,
    links: Mutex<HashMap<String, Arc<Link>>>,
}

impl Sync {
    pub fn load(dir: &Path) -> Self {
        let (doc_file, chosen_file) = (dir.join("shared.json"), dir.join("shared-client.json"));
        let chosen: Chosen = files::load(&chosen_file);
        let doc = if chosen.me.is_some() { SharedDoc::load(&doc_file) } else { SharedDoc::default() };
        Self { doc_file, chosen_file, known: Mutex::new(Known { doc, chosen }), signing: Mutex::default(), links: Mutex::default() }
    }

    fn link(&self, host: &str) -> Arc<Link> {
        self.links.lock().entry(host.to_string()).or_default().clone()
    }

    fn seen(&self, host: &str) -> Seen {
        self.links.lock().get(host).map(|l| l.seen.lock().clone()).unwrap_or_default()
    }

    /// Whether this phone takes part.
    pub fn joined(&self) -> bool {
        self.known.lock().chosen.me.is_some()
    }

    /// The settings and who counts, as they are now.
    fn now(&self) -> (SharedDoc, Trust) {
        let known = self.known.lock();
        (known.doc.clone(), Self::trust(&known))
    }

    fn trust(known: &Known) -> Trust {
        known.doc.trust(&known.chosen.me.iter().cloned().collect())
    }

    fn choose<T>(&self, f: impl FnOnce(&mut Chosen) -> T) -> T {
        let (out, chosen) = {
            let mut known = self.known.lock();
            (f(&mut known.chosen), known.chosen.clone())
        };
        if let Err(e) = files::save(&self.chosen_file, &chosen) {
            log::warn!("keeping what was chosen about shared settings: {e}");
        }
        out
    }

    fn keep(&self) {
        let known = self.known.lock();
        if known.chosen.me.is_some()
            && let Err(e) = known.doc.save(&self.doc_file)
        {
            log::warn!("keeping the shared settings: {e}");
        }
    }

    /// Sign what `f` writes and keep it. The hosts get it with the next
    /// exchange.
    fn sign(&self, me: &dyn Signer, f: impl FnOnce(&mut Pen<'_>)) {
        let _one = self.signing.lock();
        let (doc, trust) = self.now();
        let mut pen = Pen::new(&doc, &trust, me);
        f(&mut pen);
        let new = pen.out;
        self.known.lock().doc.merge(new);
        self.keep();
    }

    /// Learn what the host has, and give it what it lacks if it may have it.
    fn talk(&self, host: &str, peer: &dyn Peer, name: &str) -> Result<Talk, CoreError> {
        let mut status = peer.status(&Request::Status)?;
        let known = self.known.lock().doc.clone();
        let new = wire::pull(peer, &known)?;
        let news = {
            let mut known = self.known.lock();
            let trust = Self::trust(&known);
            let me = known.chosen.me.clone();
            known.doc.merge_trusted(new.entries().cloned(), &trust, me.as_deref()) > 0
        };
        if self.known.lock().chosen.ways.get(host) != Some(&status.host) {
            self.choose(|c| c.ways.insert(host.to_string(), status.host.clone()));
        }
        if news {
            self.keep();
        }
        let (doc, trust, me, invited) = {
            let known = self.known.lock();
            let Some(me) = known.chosen.me.clone() else { return Ok(Talk { status, news, sent: false }) };
            (known.doc.clone(), Self::trust(&known), me, known.chosen.invited.contains(&status.host))
        };
        let access = access(&doc, &trust, &me, invited, &status);
        if access == Access::Read {
            return Ok(Talk { status, news, sent: false });
        }
        if access == Access::Trust {
            peer.ask(&Request::Trust { device: me, name: name.into() })?;
        }
        let missing = doc.newer_than(&status.have);
        let mut sent = !missing.is_empty();
        if sent {
            for page in pages(missing, wire::PAGE_BYTES) {
                status = peer.status(&Request::Push { entries: page })?;
            }
        } else {
            // It has everything, but may not have used it: the last try
            // failed, or its goattyd is new.
            let again = match &status.last_apply {
                Some(a) if !a.ok => Some(Request::Push { entries: vec![] }),
                None if status.member == Some(true) => Some(Request::Apply),
                _ => (access == Access::Trust).then_some(Request::Push { entries: vec![] }),
            };
            if let Some(again) = again {
                status = peer.status(&again)?;
                sent = true;
            }
        }
        if invited && status.member == Some(true) {
            self.choose(|c| c.invited.remove(&status.host));
        }
        Ok(Talk { status, news, sent })
    }

    /// Take no part anymore, and forget what was shared.
    fn stop(&self) {
        {
            let mut known = self.known.lock();
            known.doc = SharedDoc::default();
        }
        self.choose(|c| (c.me, c.invited, c.ignored) = Default::default());
        let _ = std::fs::remove_file(&self.doc_file);
        self.links.lock().values().for_each(|l| l.seen.lock().status = None);
    }

    /// The saved host is gone.
    pub fn forget(&self, host: &str) {
        self.links.lock().remove(host);
        self.choose(|c| c.ways.remove(host));
    }
}

/// Where a changed setting of a host goes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Place {
    /// Into the host's own file. `follows`: it shares settings this phone
    /// takes no part in.
    Own { follows: bool },
    /// The host, by its id, follows the same settings as this phone.
    Shared { device: String },
}

impl Shared {
    pub(crate) fn sync_key(&self) -> Result<Me, CoreError> {
        Ok(Me(tailnet::identity(&self.ctx)?))
    }

    /// Where settings of `host` go.
    pub(crate) fn sync_place(&self, host: &str) -> Place {
        // Not asked yet since the app started: what was decided counts.
        let said = self.sync.seen(host).status.map(|s| s.member == Some(true));
        let follows = said == Some(true);
        let known = self.sync.known.lock();
        let device = known.chosen.ways.get(host).filter(|_| known.chosen.me.is_some() && said != Some(false));
        match device {
            Some(d) if known.doc.member(d, &Sync::trust(&known)) == Some(true) => Place::Shared { device: d.clone() },
            _ => Place::Own { follows },
        }
    }

    /// Settings as all hosts share them, with what only `machine` has.
    pub(crate) fn sync_resolve(&self, machine: &HostSettings) -> HostSettings {
        let (doc, trust) = self.sync.now();
        resolve(&doc, &trust, machine)
    }

    /// Whether all hosts that share have the plugin.
    pub(crate) fn sync_has_plugin(&self, id: &str) -> bool {
        let (doc, trust) = self.sync.now();
        doc.plugins(&trust).contains_key(id) || doc.personal(&trust).contains_key(id)
    }

    /// Exchange with one host, now. Blocks.
    pub(crate) fn sync_exchange(self: &Arc<Self>, host: &str) -> Result<Status, CoreError> {
        let link = self.sync.link(host);
        let _one = link.work.lock();
        self.exchange_with(host, &link)
    }

    fn exchange_with(self: &Arc<Self>, host: &str, link: &Link) -> Result<Status, CoreError> {
        let conn = self.conn(host).connection().filter(|c| c.is_connected()).ok_or(CoreError::NotConnected)?;
        if host == demo::ID || !conn.shares_config() {
            return Err("goattyd on this host is too old to share settings. Update it on the host's page.".to_string().into());
        }
        link.seen.lock().busy = true;
        self.ctx.changed(Topic::Setup);
        let talk = self.sync.talk(host, &*conn, &self.ctx.device_name);
        {
            let mut seen = link.seen.lock();
            seen.busy = false;
            match &talk {
                Ok(t) => *seen = Seen { status: Some(t.status.clone()), at: Some(now_unix()), error: None, busy: false },
                Err(e) => seen.error = Some(e.to_string()),
            }
        }
        if let Ok(t) = &talk {
            if t.news {
                // What one knows, the others may lack.
                self.sync_others(host);
            }
            self.setups.hear(host, t.news, t.sent);
        }
        self.ctx.changed(Topic::Setup);
        talk.map(|t| t.status)
    }

    /// Exchange with one host in the background.
    pub(crate) fn sync_soon(self: &Arc<Self>, host: &str) {
        let link = self.sync.link(host);
        if link.queued.swap(true, Ordering::AcqRel) {
            return;
        }
        let (me, host) = (self.clone(), host.to_string());
        spawn("goatty-sync", move || {
            let _one = link.work.lock();
            link.queued.store(false, Ordering::Release);
            if let Err(e) = me.exchange_with(&host, &link) {
                log::info!("the shared settings of {host}: {e}");
            }
        });
    }

    /// The hosts that can be asked now, one way to each.
    pub(crate) fn sync_reachable(&self) -> Vec<String> {
        let linked = |h: &String| self.conn(h).connection().is_some_and(|c| c.is_connected() && c.shares_config());
        self.one_way(None).into_iter().filter(|h| h != demo::ID && linked(h)).collect()
    }

    pub(crate) fn sync_others(self: &Arc<Self>, but: &str) {
        if self.sync.joined() {
            self.sync_reachable().iter().filter(|h| *h != but).for_each(|h| self.sync_soon(h));
        }
    }

    /// Sign something and tell every host that's connected. `first`: wait
    /// for this one and say what became of it.
    pub(crate) fn sync_sign(self: &Arc<Self>, first: Option<&str>, f: impl FnOnce(&mut Pen<'_>)) -> Result<(), CoreError> {
        self.sync.sign(&self.sync_key()?, f);
        self.sync_others(first.unwrap_or_default());
        let Some(host) = first else {
            self.setups.hear("", true, false);
            self.ctx.changed(Topic::Setup);
            return Ok(());
        };
        // The pages of other hosts show the same settings.
        self.setups.hear("", true, false);
        let status = self.sync_exchange(host)?;
        match status.last_apply.and_then(|a| a.problem()) {
            Some(why) => Err(crate::setup::first_line(why)),
            None => Ok(()),
        }
    }
}

/// The shared settings. A plugin they don't mention, which only `machine`
/// has, keeps what it's set to there.
pub(crate) fn resolve(doc: &SharedDoc, trust: &Trust, machine: &HostSettings) -> HostSettings {
    let mut out = doc.resolve(None, trust, machine).value;
    let shared = doc.plugins(trust);
    for (id, there) in &machine.plugins {
        if !shared.contains_key(id) {
            out.plugins.entry(id.clone()).or_insert_with(|| there.clone());
        }
    }
    out
}
