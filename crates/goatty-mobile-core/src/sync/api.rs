//! What the user can do about shared settings.

use std::sync::Arc;

use goatty_config::shared::{Key, SharedDoc, Trust, TrustSide, changes};
use goatty_config::{HostSettings, store};
use goatty_plugin::api::{Reply, Request as PluginRequest};

use super::view::{SyncView, TrustReview};
use super::{entries, resolve, words};
use crate::setup::{ask, first_line};
use crate::workspace::desk::Shared;
use crate::{App, CoreError, Topic};

fn text(why: &str) -> CoreError {
    why.to_string().into()
}

impl Shared {
    /// The saved host that leads to the computer `device`, connected.
    fn way_to(&self, device: &str) -> Result<String, CoreError> {
        let ways = self.sync.known.lock().chosen.ways.clone();
        self.sync_reachable().into_iter().find(|h| ways.get(h).is_some_and(|d| d == device)).ok_or(CoreError::NotConnected)
    }

    fn settings_there(&self, host: &str) -> Result<HostSettings, CoreError> {
        let conn = self.conn(host).connection().ok_or(CoreError::NotConnected)?;
        let reply = conn.host_settings().map_err(first_line)?;
        Ok(store::parse::<HostSettings>(&reply.json).value)
    }

    /// The phone takes part from now on.
    fn take_part(&self) -> Result<super::Me, CoreError> {
        let me = self.sync_key()?;
        let id = goatty_config::shared::Signer::device(&me);
        self.sync.choose(|c| c.me = Some(id));
        Ok(me)
    }

    /// Give `device` what was decided, now that it may have it, and check
    /// that it follows.
    fn bring_in(self: &Arc<Self>, host: &str, device: &str) -> Result<(), CoreError> {
        self.sync.choose(|c| c.invited.insert(device.to_string()));
        let status = self.sync_exchange(host)?;
        self.sync_others(host);
        if status.member != Some(true) {
            return Err(text("The host didn't take it. Try again."));
        }
        match status.last_apply.and_then(|a| a.problem()) {
            Some(why) => Err(first_line(why)),
            None => Ok(()),
        }
    }
}

/// What `own` sets to something else than what all share.
pub(super) fn differences(doc: &SharedDoc, trust: &Trust, own: &HostSettings) -> Vec<String> {
    let diff = changes(&resolve(doc, trust, own), own);
    let set = entries::set_there(own);
    words::summary(diff.iter().map(|(p, _)| p.as_str()).filter(|p| set.contains(*p)))
}

#[uniffi::export]
impl App {
    /// The settings the user's hosts share. [`Topic::Setup`] tells when
    /// that changes.
    pub fn sync(&self) -> SyncView {
        self.core.sync_view()
    }

    /// Ask every connected host, in the background.
    pub fn sync_now(&self) {
        for host in self.core.sync_reachable() {
            self.core.sync_soon(&host);
        }
    }

    /// Take part in the settings `device` follows. Nothing changes on any
    /// host. This one and those below block.
    pub fn join_sync(&self, device: String) -> Result<(), CoreError> {
        let host = self.core.way_to(&device)?;
        let status = self.core.sync_exchange(&host)?;
        if status.member != Some(true) {
            return Err(text("This host doesn't share its settings anymore."));
        }
        let me = self.core.take_part()?;
        let name = self.core.ctx.device_name.clone();
        let sync = &self.core.sync;
        self.trust_authors(&me, &status.roots);
        sync.sign(&me, |pen| {
            let id = goatty_config::shared::Signer::device(&me);
            pen.name(&id, &name);
        });
        let joined = self.core.bring_in(&host, &device);
        if let Err(e @ CoreError::NotConnected) = joined {
            self.stop_sync();
            return Err(e);
        }
        self.sync_now();
        joined
    }

    /// Share the settings of `host` from now on.
    pub fn start_sync(&self, host: String) -> Result<(), CoreError> {
        let core = &self.core;
        let status = core.sync_exchange(&host)?;
        if status.member == Some(true) {
            return self.join_sync(status.host);
        }
        let settings = core.settings_there(&host)?;
        let conn = core.conn(&host).connection().ok_or(CoreError::NotConnected)?;
        let pins = match ask(&conn, &PluginRequest::Catalog { refresh: false })? {
            Reply::Catalog(c) => entries::pins(&c),
            _ => Default::default(),
        };
        let me = core.take_part()?;
        let name = core.ctx.device_name.clone();
        let label = core.host_label(&host);
        core.sync.sign(&me, |pen| {
            pen.seed(&settings, pins);
            pen.member(&status.host, &label, true);
            pen.name(&goatty_config::shared::Signer::device(&me), &name);
        });
        core.bring_in(&host, &status.host)
    }

    /// The phone takes no part anymore. The hosts go on sharing.
    pub fn stop_sync(&self) {
        self.core.sync.stop();
        self.core.setups.all().iter().for_each(|s| s.load(false));
        self.core.ctx.changed(Topic::Setup);
    }

    /// What was set on a host that isn't what all share, before it follows.
    pub fn sync_differences(&self, device: String) -> Result<Vec<String>, CoreError> {
        let host = self.core.way_to(&device)?;
        let own = self.core.settings_there(&host)?;
        let (doc, trust) = self.core.sync.now();
        Ok(differences(&doc, &trust, &own))
    }

    /// The host follows the shared settings from now on. `keep`: what was set
    /// there stays that way, and it gets the rest.
    pub fn follow_sync(&self, device: String, keep: bool) -> Result<(), CoreError> {
        let core = &self.core;
        let Ok(host) = core.way_to(&device) else {
            // Said for later: it hears of it from whoever reaches it.
            core.sync.choose(|c| c.invited.insert(device.clone()));
            return core.sync_sign(None, |pen| pen.member(&device, "", true));
        };
        let status = core.sync_exchange(&host)?;
        let me = core.sync_key()?;
        let own = if keep { Some(core.settings_there(&host)?) } else { None };
        if status.member == Some(true) {
            // It follows others: both become one, and where they differ the user is asked.
            self.trust_authors(&me, &status.roots);
        }
        let label = core.host_label(&host);
        core.sync.sign(&me, |pen| {
            pen.member(&device, &label, true);
            match &own {
                Some(own) => pen.keep_own(&device, own),
                // Also what it had of its own before it left.
                None => pen.drop_own(&device),
            }
        });
        core.bring_in(&host, &device)
    }

    /// The host keeps what it has now, for itself.
    pub fn leave_sync(&self, device: String) -> Result<(), CoreError> {
        let core = &self.core;
        core.sync.choose(|c| c.invited.remove(&device));
        let host = core.way_to(&device).ok();
        core.sync.sign(&core.sync_key()?, |pen| pen.member(&device, "", false));
        core.sync_others(host.as_deref().unwrap_or_default());
        if let Some(host) = host {
            core.sync_exchange(&host)?;
        }
        core.ctx.changed(Topic::Setup);
        Ok(())
    }

    /// Of several answers for a setting, that of `device` counts. Without a
    /// `key`: for all it has one for.
    pub fn settle_conflict(&self, key: Option<String>, device: String) -> Result<(), CoreError> {
        self.core.sync_sign(None, |pen| pen.settle(key.as_deref(), &device))
    }

    /// What was changed on a host itself: for all of them, or only there.
    pub fn settle_local(&self, device: String, share: bool) -> Result<(), CoreError> {
        self.core.sync_sign(None, |pen| pen.settle_local(&device, share))
    }

    /// The host uses the shared value of `key` ([`super::view::SharedValue`]) again.
    pub fn drop_own(&self, device: String, key: String) -> Result<(), CoreError> {
        self.core.sync_sign(None, |pen| pen.sign(&Key::Override { host: device, path: key }, None))
    }

    pub fn review_device(&self, device: String) -> TrustReview {
        let mut review = self.core.sync_look(|l, _| l.review(&device));
        review.accepted_by = self.core.sync_accepting(&device);
        review
    }

    /// Its changes count from now on. `theirs`: also where they differ from
    /// what's shared now, else that stays.
    pub fn trust_device(&self, device: String, theirs: bool) -> Result<(), CoreError> {
        let side = if theirs { TrustSide::Theirs } else { TrustSide::Here };
        self.core.sync.choose(|c| c.ignored.remove(&device));
        self.core.sync_sign(None, |pen| {
            let new = pen.doc.trust_entries(pen.trust, &device, side, pen.me);
            pen.out.extend(new);
        })
    }

    /// Don't ask about it, or do again.
    pub fn ignore_device(&self, device: String, ignore: bool) {
        self.core.sync.choose(|c| if ignore { c.ignored.insert(device) } else { c.ignored.remove(&device) });
        self.core.ctx.changed(Topic::Setup);
    }
}

impl App {
    /// This phone believes those whose settings a host uses.
    fn trust_authors(&self, me: &super::Me, roots: &[String]) {
        let (doc, _) = self.core.sync.now();
        let own = goatty_config::shared::Signer::device(me);
        let authors = entries::authors(&doc, roots);
        self.core.sync.sign(me, |pen| {
            for d in authors.iter().filter(|d| **d != own && !pen.trust.contains(d)).cloned().collect::<Vec<_>>() {
                pen.sign(&Key::Trust(d), Some(true.into()));
            }
        });
    }
}
