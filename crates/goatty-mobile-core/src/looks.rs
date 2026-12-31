//! How hosts look: the icon and color each host keeps for every goatty
//! (`goatty_net::look`, docs/pairing.md), and codes for adding a new device
//! to several hosts at once. A copy in `looks.json` covers hosts that are
//! off; what's chosen while a host can't be reached is sent when it connects.

use std::path::PathBuf;
use std::sync::Arc;

use goatty_client::Connection;
use goatty_client::tailnet::{MAX_SHARED_CODES, code_for_another};
use goatty_config::HostColor;
use goatty_net::api::Request;
use goatty_net::look::{self, HostLook, LookMsg};
use parking_lot::Mutex;

use crate::conn::{HostConn, Phase};
use crate::hosts::{Host, Way};
use crate::{App, CoreError, Ctx, Topic, tailnet};

/// An icon a host can have.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct HostIcon {
    /// Its drawable's name: `hard-drive`.
    pub name: String,
    pub label: String,
}

pub(crate) struct Looks {
    all: Mutex<look::Looks>,
    file: PathBuf,
    /// Held while the file is written, so the last state wins.
    saving: Mutex<()>,
}

impl Looks {
    pub fn load(file: PathBuf) -> Self {
        Self { all: Mutex::new(look::Looks::load(&file)), file, saving: Mutex::default() }
    }

    fn save(&self) {
        let _saving = self.saving.lock();
        let all = self.all.lock().clone();
        if let Err(e) = all.save(&self.file) {
            log::warn!("saving how hosts look: {e:#}");
        }
    }

    fn of(&self, host: &Host) -> Option<HostLook> {
        let all = self.all.lock();
        let by_key = || all.hosts.get(&host.tailnet.as_ref()?.key);
        all.named(&host.id).or_else(by_key).cloned()
    }

    /// The icon of `host`, and whether somebody chose it.
    pub fn icon(&self, host: &Host, os: Option<&str>) -> (String, bool) {
        let chosen = self.of(host).and_then(|l| l.icon());
        (chosen.unwrap_or_else(|| look::default_icon(os.unwrap_or_default())).to_string(), chosen.is_some())
    }

    /// The color `host` keeps for every goatty.
    pub fn color(&self, host: &Host) -> Option<HostColor> {
        self.of(host)?.color.as_deref().and_then(HostColor::parse)
    }
}

impl Ctx {
    /// Every saved way to the computer `host`, itself first.
    fn same_ids(&self, host: &str) -> Vec<String> {
        let mut ids: Vec<String> = self.hosts.lock().all().iter().map(|h| h.id.clone()).collect();
        ids.retain(|id| id != host && self.is_same(host, id));
        ids.insert(0, host.to_string());
        ids
    }

    /// The host `id` said how it looks. Returns the look to send it, when a
    /// newer one was chosen here meanwhile.
    fn heard_look(&self, id: &str, msg: &LookMsg) -> Option<HostLook> {
        let (changed, send) = self.looks.all.lock().heard(id, msg);
        if changed {
            self.looks.save();
            self.changed(Topic::Hosts);
            self.changed(Topic::Workspaces);
        }
        send
    }
}

impl HostConn {
    /// Hear how the host looks, now and later.
    pub(crate) fn watch_look(self: &Arc<Self>, conn: &Arc<Connection>) {
        let (me, link) = (Arc::downgrade(self), Arc::downgrade(conn));
        conn.watch_look(Arc::new(move |msg| {
            let Some(host) = me.upgrade() else { return };
            let (msg, link) = (msg.clone(), link.clone());
            // Not on the thread that reads the link: files, and an answer.
            host.in_background("goatty-look", move |h| {
                if let Some(look) = h.ctx.heard_look(&h.id, &msg)
                    && let Some(conn) = link.upgrade()
                {
                    send(&conn, look);
                }
            });
        }));
    }
}

fn send(conn: &Connection, look: HostLook) {
    if let Err(e) = conn.set_look(look) {
        log::info!("{} doesn't know its new look yet: {e:#}", conn.endpoint().label());
    }
}

/// A host that could let a new device in.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct SharableHost {
    pub id: String,
    pub name: String,
    /// See [`crate::conn::HostView::icon`].
    pub icon: String,
    pub color: u32,
    /// It gives this phone codes for other devices.
    pub allowed: bool,
    /// Why not, or what to know, for people.
    pub note: Option<String>,
}

/// One code for several hosts.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct SharedCode {
    /// For a new device to scan or paste. It pairs with each host once.
    pub text: String,
    /// The hosts it pairs with.
    pub names: Vec<String>,
    /// Those that gave no code, and why.
    pub failed: Vec<String>,
}

/// How pairing with one of the hosts in a code went.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct PairedHost {
    /// The saved host; missing if it didn't work.
    pub id: Option<String>,
    pub name: String,
    pub problem: Option<String>,
}

/// Every icon a host can have.
#[uniffi::export]
pub fn host_icons() -> Vec<HostIcon> {
    look::ICONS.iter().map(|(n, l)| HostIcon { name: (*n).into(), label: (*l).into() }).collect()
}

/// The most hosts that fit into one code.
#[uniffi::export]
pub fn max_shared_hosts() -> u32 {
    MAX_SHARED_CODES as u32
}

/// Run `f` for every one at once.
fn each<A: Sync, B: Send>(all: &[A], f: impl Fn(&A) -> B + Sync) -> Vec<B> {
    std::thread::scope(|s| {
        let running: Vec<_> = all.iter().map(|a| s.spawn(|| f(a))).collect();
        running.into_iter().filter_map(|t| t.join().ok()).collect()
    })
}

#[uniffi::export]
impl App {
    /// The icon of a host in every goatty, one of [`host_icons`]; `None`: the
    /// usual one of its system.
    pub fn set_host_icon(&self, id: String, icon: Option<String>) -> Result<(), CoreError> {
        if icon.as_deref().is_some_and(|i| !look::is_icon(i)) {
            return Err("There's no such icon.".to_string().into());
        }
        self.choose_look(&id, |l| (icon.clone(), l.color.clone()));
        Ok(())
    }

    /// The connected hosts, and whether each lets this phone add devices.
    /// Blocks.
    pub fn sharable_hosts(&self) -> Vec<SharableHost> {
        let connected = |v: &crate::conn::HostView| v.front && v.host.way != Way::Shell && v.phase == Phase::Connected;
        let views: Vec<_> = self.hosts().into_iter().filter(connected).collect();
        each(&views, |v| {
            let name = v.host.label().to_string();
            let status = self.conn_in_use(&v.host.id).tailscale(&Request::Status);
            let (allowed, note) = match status {
                Ok(s) if !s.may_share => (false, Some(format!("Allow it on {name}, in its settings under Network."))),
                Ok(s) if !s.on && !s.lan.as_ref().is_some_and(|l| l.on) => {
                    (false, Some("It isn't open to other devices yet. Turn that on under Pairing and devices.".into()))
                }
                Ok(_) => (true, None),
                Err(e) => (false, Some(e.to_string())),
            };
            SharableHost { id: v.host.id.clone(), name, icon: v.icon.clone(), color: v.color, allowed, note }
        })
    }

    /// Open pairing on these hosts and put their codes into one. Blocks.
    pub fn share_hosts(&self, ids: Vec<String>) -> Result<SharedCode, CoreError> {
        let ids: Vec<String> = ids.into_iter().take(MAX_SHARED_CODES).collect();
        let codes = each(&ids, |id| {
            let name = self.core.ctx.hosts.lock().get(id).map(|h| h.label().to_string()).unwrap_or_default();
            let conn = self.conn_in_use(id).connection();
            (name, conn.ok_or_else(|| anyhow::anyhow!("it isn't connected")).and_then(|c| code_for_another(&c)))
        });
        let mut out = SharedCode { text: String::new(), names: vec![], failed: vec![] };
        for (name, code) in codes {
            match code {
                Ok(c) => {
                    if !out.text.is_empty() {
                        out.text.push('\n');
                    }
                    out.text.push_str(&c);
                    out.names.push(name);
                }
                Err(e) => out.failed.push(format!("{name}: {e:#}")),
            }
        }
        if out.names.is_empty() {
            return Err(CoreError::Failed { why: out.failed.join("\n") });
        }
        Ok(out)
    }

    /// The codes from [`Self::share_hosts`] stop working. Blocks.
    pub fn stop_sharing(&self, ids: Vec<String>) {
        each(&ids, |id| {
            let _ = self.conn_in_use(id).tailscale(&Request::ClosePairing);
        });
    }

    /// Pair with every host whose code is in `text`, save them and connect.
    /// Blocks.
    pub fn pair_with_codes(&self, text: String) -> Vec<PairedHost> {
        let codes = goatty_net::pairing::PairToken::find_all(&text);
        let pair = |code: &String| {
            let name = goatty_net::pairing::PairToken::decode(code).map(|t| t.display_name().to_string()).unwrap_or_default();
            match tailnet::pair_with_code(&self.core.ctx, code).and_then(|peer| self.paired(peer)) {
                Ok(id) => PairedHost { id: Some(id), name, problem: None },
                Err(e) => PairedHost { id: None, name, problem: Some(e.to_string()) },
            }
        };
        codes.iter().map(pair).collect()
    }
}

impl App {
    /// Choose how a host looks, from how it looks now: here, and there if
    /// it's connected.
    pub(crate) fn choose_look(&self, id: &str, new: impl Fn(&HostLook) -> (Option<String>, Option<String>)) {
        let ctx = self.core.ctx.clone();
        let ids = ctx.same_ids(id);
        let look = {
            let key = ctx.hosts.lock().get(id).and_then(|h| h.tailnet.as_ref().map(|p| p.key.clone()));
            let mut all = ctx.looks.all.lock();
            if let Some(key) = key.filter(|_| !all.names.contains_key(id)) {
                all.names.insert(id.to_string(), key);
            }
            let name = ids.iter().find(|i| all.names.contains_key(*i)).unwrap_or(&ids[0]).clone();
            let old = all.named(&name).cloned().unwrap_or_default();
            let (icon, color) = new(&old);
            all.choose(&name, icon, color)
        };
        let conn = self.conn_in_use(id);
        conn.in_background("goatty-look", move |h| {
            h.ctx.looks.save();
            if let Some(c) = h.connection() {
                send(&c, look);
            }
        });
        ctx.changed(Topic::Hosts);
        ctx.changed(Topic::Workspaces);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::TailnetPeer;

    #[test]
    fn a_host_looks_the_same_by_every_way_that_leads_to_it() {
        let dir = tempfile::tempdir().unwrap();
        let looks = Looks::load(dir.path().join("looks.json"));
        let ssh = Host { id: "1".into(), ..Host::new("box", 22, "me") };
        let peer = TailnetPeer { key: "k".into(), ..TailnetPeer::default() };
        let paired = Host { id: "2".into(), tailnet: Some(peer), ..Host::new("", 22, "") };
        assert_eq!(looks.icon(&ssh, Some("macos")), ("command".into(), false));
        assert_eq!(looks.icon(&ssh, None), ("monitor".into(), false));
        let look = HostLook { icon: Some("server".into()), color: Some("red".into()), updated_ms: 5 };
        looks.all.lock().heard("1", &LookMsg { key: "k".into(), look });
        for host in [&ssh, &paired] {
            assert_eq!(looks.icon(host, Some("linux")), ("server".into(), true));
            assert_eq!(looks.color(host), Some(HostColor::Ansi(1)));
        }
        looks.save();
        assert_eq!(Looks::load(dir.path().join("looks.json")).icon(&ssh, None).0, "server");
    }

    #[test]
    fn every_icon_has_a_name_to_show() {
        let icons = host_icons();
        assert!(icons.iter().all(|i| !i.label.is_empty() && look::is_icon(&i.name)));
        assert!(look::is_icon(look::default_icon("linux")) && look::is_icon(look::default_icon("")));
    }
}
