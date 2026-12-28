//! What's known about the hosts' workspaces and sessions, also of hosts that
//! aren't connected: the start screen shows it at once, with its age.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use goatty_client::remote;
use goatty_proto::{SessionInfo, WorkspaceInfo, WorkspacePeer, WorkspaceUid};
use serde::{Deserialize, Serialize};

use super::layout::Rect;
use super::saved::{Layout, SavedTab};
use crate::hosts::Host;
use crate::icons::ProgramIcon;
use crate::{agent, files};

/// A part of a tab's area; all from 0 to 1.
#[derive(Debug, Clone, Copy, PartialEq, uniffi::Record)]
pub struct Area {
    pub x: f32,
    pub y: f32,
    pub width: f32,
    pub height: f32,
}

impl From<Rect> for Area {
    fn from(r: Rect) -> Self {
        Self { x: r.x, y: r.y, width: r.w, height: r.h }
    }
}

impl From<Area> for Rect {
    fn from(a: Area) -> Self {
        Self { x: a.x, y: a.y, w: a.width, h: a.height }
    }
}

/// One host's part of a workspace.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct CardHost {
    pub host_id: String,
    pub tabs: u32,
    /// When that was read, in Unix seconds.
    pub at: u64,
}

/// A workspace on the start screen.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct WorkspaceCard {
    pub uid: String,
    pub name: String,
    pub hosts: Vec<CardHost>,
    pub tabs: u32,
    /// In Unix seconds.
    pub last_used: u64,
    /// The panes of one of its tabs.
    pub preview: Vec<Area>,
    /// A host has no other workspace, so it can't be closed there.
    pub only: bool,
}

/// Something that runs without being in a tab.
#[derive(Debug, Clone, PartialEq, uniffi::Record)]
pub struct RunningCard {
    pub host_id: String,
    pub session: u64,
    pub name: Option<String>,
    pub title: String,
    pub process: Option<String>,
    pub cwd: Option<String>,
    pub icon: ProgramIcon,
    /// Unix seconds; 0: unknown.
    pub created: u64,
    /// The tab detached from this workspace.
    pub workspace: Option<String>,
    pub tab: Option<u64>,
    pub panes: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnownWorkspace {
    pub id: u64,
    pub uid: WorkspaceUid,
    pub name: String,
    #[serde(default)]
    pub name_updated_at: u64,
    /// Unix milliseconds.
    #[serde(default)]
    pub active: u64,
    #[serde(default)]
    pub revision: u64,
    pub layout: Layout,
    #[serde(default)]
    pub peers: Vec<WorkspacePeer>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct KnownSession {
    pub id: u64,
    pub title: String,
    #[serde(default)]
    pub process: Option<String>,
    #[serde(default)]
    pub cwd: Option<String>,
    #[serde(default)]
    pub pid: Option<u32>,
    #[serde(default)]
    pub created: u64,
}

impl KnownSession {
    /// No two computers have one with all of these.
    fn is(&self, other: &Self) -> bool {
        self.pid.is_some() && (self.id, self.pid, self.created) == (other.id, other.pid, other.created)
    }
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct KnownHost {
    pub at: u64,
    pub workspaces: Vec<KnownWorkspace>,
    pub sessions: Vec<KnownSession>,
    /// Other saved hosts that lead to the same goattyd: one computer over
    /// SSH and over Tailscale.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub twins: BTreeSet<String>,
    /// The key of the goattyd it leads to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    /// Whose goattyd that is.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<String>,
}

/// `workspaces.json`.
pub struct Catalog {
    path: PathBuf,
    hosts: BTreeMap<String, KnownHost>,
    written: u64,
    dirty: bool,
}

/// Whether a peer another client told about is this saved host.
pub fn is_peer(peer: &WorkspacePeer, host: &Host) -> bool {
    // `me@studio` isn't `admin@studio`.
    let user = peer.ssh_host.as_deref().and_then(|s| s.rsplit_once('@')).map(|(user, _)| user);
    if user.is_some_and(|u| u != host.user) {
        return false;
    }
    let same = |a: &str| a.eq_ignore_ascii_case(&host.address) || (!host.name.is_empty() && a.eq_ignore_ascii_case(&host.name));
    let dns = |d: &str| same(d) || d.split('.').next().is_some_and(same);
    peer.ssh_host.as_deref().is_some_and(|s| same(s.rsplit('@').next().unwrap_or(s)))
        || peer.tailnet_dns.as_deref().is_some_and(dns)
        || same(&peer.label)
}

impl Catalog {
    pub fn load(path: PathBuf) -> Self {
        Self { hosts: files::load(&path), path, written: 0, dirty: false }
    }

    pub fn host(&self, host: &str) -> Option<&KnownHost> {
        self.hosts.get(host)
    }

    /// The workspaces whose layout has to be read again.
    pub fn outdated(&self, host: &str, list: &[WorkspaceInfo]) -> Vec<u64> {
        let known = |w: &WorkspaceInfo| {
            let known = self.hosts.get(host).and_then(|h| h.workspaces.iter().find(|k| k.id == w.id));
            known.is_some_and(|k| k.revision == w.revision && k.layout.sessions().iter().all(|s| w.sessions.contains(s)))
        };
        list.iter().filter(|w| !known(w)).map(|w| w.id).collect()
    }

    /// What a host says now. `layouts`: the ones that were outdated. True if
    /// anything changed but the time.
    pub fn update(
        &mut self,
        host: &str,
        now: u64,
        sessions: &[SessionInfo],
        list: &[WorkspaceInfo],
        layouts: &HashMap<u64, Layout>,
    ) -> bool {
        let old = self.hosts.remove(host).unwrap_or_default();
        let layout = |id| layouts.get(&id).or_else(|| old.workspaces.iter().find(|k| k.id == id).map(|k| &k.layout)).cloned();
        let workspaces = list.iter().map(|w| KnownWorkspace {
            id: w.id,
            uid: w.uid,
            name: w.name.clone(),
            name_updated_at: w.name_updated_at,
            active: w.active,
            revision: w.revision,
            layout: layout(w.id).unwrap_or_default(),
            peers: w.peers.clone(),
        });
        let sessions = sessions.iter().map(|s| KnownSession {
            id: s.id,
            title: s.title.clone(),
            process: s.process.clone(),
            cwd: s.cwd.clone(),
            pid: s.pid,
            created: s.created_unix,
        });
        let (workspaces, sessions) = (workspaces.collect(), sessions.collect());
        let new = KnownHost { at: now, workspaces, sessions, ..old.clone() };
        let mut changed = (&new.workspaces, &new.sessions) != (&old.workspaces, &old.sessions);
        let (mut twins, mut strangers) = (vec![], vec![]);
        for (id, other) in &self.hosts {
            if other.sessions.iter().any(|a| new.sessions.iter().any(|b| a.is(b))) {
                twins.push(id.clone());
            } else if new.key.is_some() && new.key == other.key {
                // The key says more than sessions that came and went between
                // two looks.
            } else if now < other.at + 60 && !other.sessions.is_empty() && !new.sessions.is_empty() {
                strangers.push(id.clone());
            }
        }
        self.hosts.insert(host.to_string(), new);
        for id in twins {
            changed |= self.set_twins(host, &id, true);
        }
        for id in strangers {
            changed |= self.set_twins(host, &id, false);
        }
        if changed || now > self.written + 60 {
            self.save(now);
        }
        changed
    }

    /// What the open workspace shows is known before anybody lists it.
    pub fn follow(&mut self, host: &str, new: KnownWorkspace) {
        let known = self.hosts.entry(host.to_string()).or_default();
        match known.workspaces.iter_mut().find(|w| w.id == new.id) {
            Some(w) => {
                let new = KnownWorkspace { active: w.active, peers: std::mem::take(&mut w.peers), ..new };
                self.dirty |= !w.layout.same(&new.layout) || w.name != new.name;
                *w = new;
            }
            None => {
                self.dirty = true;
                known.workspaces.push(new);
            }
        }
    }

    pub fn save_if_changed(&mut self) {
        if self.dirty {
            self.save(crate::now_unix());
        }
    }

    /// `host` leads to `user`'s goattyd with this key. True if that's news.
    pub fn learn(&mut self, host: &str, key: &str, user: Option<&str>) -> bool {
        let known = self.hosts.entry(host.to_string()).or_default();
        let user = user.filter(|u| !u.is_empty()).map(str::to_string).or_else(|| known.user.clone());
        let mut changed = known.key.as_deref() != Some(key) || known.user != user;
        (known.key, known.user) = (Some(key.to_string()), user);
        let others = self.hosts.iter().filter(|(id, _)| *id != host);
        let others: Vec<_> = others.filter_map(|(id, h)| Some((id.clone(), h.key.as_deref()? == key))).collect();
        for (id, same) in others {
            changed |= self.set_twins(host, &id, same);
        }
        self.dirty |= changed;
        changed
    }

    /// It may lead somewhere else from now on.
    pub fn unlearn(&mut self, host: &str) {
        if let Some(h) = self.hosts.get_mut(host) {
            (h.key, h.user) = (None, None);
            for twin in std::mem::take(&mut h.twins) {
                if let Some(t) = self.hosts.get_mut(&twin) {
                    t.twins.remove(host);
                }
            }
            self.dirty = true;
        }
    }

    /// Whether both lead to the same goattyd.
    pub fn is_twin(&self, a: &str, b: &str) -> bool {
        self.hosts.get(a).is_some_and(|h| h.twins.contains(b))
    }

    /// Returns whether that's news.
    pub fn set_twins(&mut self, a: &str, b: &str, on: bool) -> bool {
        if a == b || self.is_twin(a, b) == on {
            return false;
        }
        for (a, b) in [(a, b), (b, a)] {
            let twins = &mut self.hosts.entry(a.to_string()).or_default().twins;
            if on {
                twins.insert(b.to_string())
            } else {
                twins.remove(b)
            };
        }
        self.dirty = true;
        true
    }

    pub fn forget(&mut self, host: &str) {
        for h in self.hosts.values_mut() {
            h.twins.remove(host);
        }
        if self.hosts.remove(host).is_some() {
            self.save(crate::now_unix());
        }
    }

    fn save(&mut self, now: u64) {
        (self.written, self.dirty) = (now, false);
        if let Err(e) = files::save(&self.path, &self.hosts) {
            log::warn!("saving the workspaces: {e}");
        }
    }

    /// Every host's part of workspace `uid`.
    pub fn parts(&self, uid: WorkspaceUid) -> Vec<(&String, &KnownWorkspace)> {
        self.hosts.iter().flat_map(|(h, k)| k.workspaces.iter().filter(move |w| w.uid == uid).map(move |w| (h, w))).collect()
    }

    /// The newest name of workspace `uid`, and since when it has it.
    pub fn name(&self, uid: WorkspaceUid) -> Option<(String, u64)> {
        let newest = self.parts(uid).into_iter().map(|(_, w)| w).max_by_key(|w| w.name_updated_at)?;
        Some((newest.name.clone(), newest.name_updated_at))
    }

    /// A free name for a new one.
    pub fn next_name(&self) -> String {
        let taken: HashSet<&str> = self.hosts.values().flat_map(|h| h.workspaces.iter().map(|w| w.name.as_str())).collect();
        (2..).map(|n| format!("Workspace {n}")).find(|n| !taken.contains(n.as_str())).unwrap_or_default()
    }

    /// The workspaces with something in them, in the order they were made.
    pub fn order(&self) -> Vec<WorkspaceUid> {
        let mut out = Vec::new();
        for w in self.hosts.values().flat_map(|h| &h.workspaces) {
            if !w.layout.tabs.is_empty() && !out.contains(&w.uid) {
                out.push(w.uid);
            }
        }
        out
    }

    /// The workspaces with something in them, last used first.
    pub fn cards(&self) -> Vec<WorkspaceCard> {
        let mut uids: Vec<WorkspaceUid> = self.hosts.values().flat_map(|h| h.workspaces.iter().map(|w| w.uid)).collect();
        uids.sort_unstable();
        uids.dedup();
        let card = |uid: WorkspaceUid| {
            let parts: Vec<_> = self.parts(uid).into_iter().filter(|(_, w)| !w.layout.tabs.is_empty()).collect();
            let last = parts.iter().map(|(_, w)| *w).max_by_key(|w| w.active)?;
            let preview = last.layout.tabs.iter().max_by_key(|t| t.tree.leaves().len())?;
            let host = |(h, w): &(&String, &KnownWorkspace)| CardHost {
                host_id: (*h).clone(),
                tabs: w.layout.tabs.len() as u32,
                at: self.hosts.get(*h).map_or(0, |k| k.at),
            };
            Some(WorkspaceCard {
                uid: uid_text(uid),
                name: self.name(uid)?.0,
                tabs: parts.iter().map(|(_, w)| w.layout.tabs.len() as u32).sum(),
                last_used: last.active / 1000,
                preview: areas(preview),
                only: parts.iter().any(|(h, _)| self.hosts.get(*h).is_some_and(|k| k.workspaces.len() == 1)),
                hosts: parts.iter().map(host).collect(),
            })
        };
        let mut cards: Vec<_> = uids.into_iter().filter_map(card).collect();
        cards.sort_by(|a, b| b.last_used.cmp(&a.last_used).then_with(|| a.uid.cmp(&b.uid)));
        cards
    }

    /// Detached tabs, and sessions in no workspace at all.
    pub fn running(&self) -> Vec<RunningCard> {
        let mut out = Vec::new();
        for (host_id, known) in &self.hosts {
            let find = |s: u64| known.sessions.iter().find(|k| k.id == s);
            let card = |s: &KnownSession, tab: Option<(&KnownWorkspace, &SavedTab)>| RunningCard {
                host_id: host_id.clone(),
                session: s.id,
                name: tab.and_then(|(_, t)| t.name.clone()),
                title: s.title.clone(),
                process: s.process.clone(),
                cwd: s.cwd.clone(),
                icon: agent::icon_of_process(s.process.as_deref()),
                created: s.created,
                workspace: tab.map(|(w, _)| uid_text(w.uid)),
                tab: tab.map(|(_, t)| t.id),
                panes: tab.map_or(1, |(_, t)| t.sessions().len() as u32),
            };
            let mut inside = HashSet::new();
            for w in &known.workspaces {
                inside.extend(w.layout.sessions());
                let mut detached: Vec<&SavedTab> = w.layout.detached.iter().collect();
                detached.sort_by_key(|t| std::cmp::Reverse(t.detached_at));
                out.extend(detached.into_iter().filter_map(|t| Some(card(find(*t.sessions().first()?)?, Some((w, t))))));
            }
            out.extend(known.sessions.iter().filter(|s| !inside.contains(&s.id)).map(|s| card(s, None)));
        }
        out
    }
}

/// "main", or 32 hex digits.
pub fn uid_text(uid: WorkspaceUid) -> String {
    uid.to_string()
}

pub fn areas(tab: &SavedTab) -> Vec<Area> {
    let mut out: Vec<Area> = tab.tree.layout(Rect::FULL).0.into_iter().map(|(_, r)| r.into()).collect();
    out.extend(tab.floating.iter().map(|f| Area::from(f.rect())));
    out
}

/// Whether goattyd there knows workspaces that several hosts share.
pub fn has_workspaces(version: &str) -> bool {
    !remote::is_older_version(version, "0.4.0")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::workspace::layout::{Direction, Node};

    fn session(id: u64, process: &str) -> SessionInfo {
        SessionInfo {
            id,
            pid: None,
            title: format!("title {id}"),
            cwd: None,
            cols: 80,
            rows: 24,
            attached: 0,
            created_unix: 0,
            process: Some(process.into()),
        }
    }

    fn tab(id: u64, tree: Node) -> SavedTab {
        SavedTab { id, name: None, tree, floating: vec![], plain: None, detached_at: None }
    }

    fn info(id: u64, uid: WorkspaceUid, name: &str, at: u64, layout: &Layout) -> WorkspaceInfo {
        WorkspaceInfo {
            id,
            uid,
            name: name.into(),
            name_updated_at: at,
            revision: 1,
            tabs: layout.tabs.len() as u32,
            sessions: layout.sessions(),
            views: 0,
            active: at * 1000,
            peers: vec![],
        }
    }

    #[test]
    fn hosts_share_a_workspace_and_a_restart_keeps_it() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspaces.json");
        let mut c = Catalog::load(path.clone());
        let mut split = Node::Leaf(1);
        split.split(1, 2, Direction::Right);
        let here = Layout::new(vec![tab(1, split)], vec![SavedTab { detached_at: Some(3), ..tab(2, Node::Leaf(3)) }]);
        let there = Layout::new(vec![tab(5, Node::Leaf(1)), tab(6, Node::Leaf(2))], vec![]);
        let uid = WorkspaceUid::random();
        let list = [info(7, uid, "old name", 10, &here), info(8, WorkspaceUid::MAIN, "Main", 1, &Layout::default())];
        assert_eq!(c.outdated("a", &list), [7, 8]);
        let sessions = [session(1, "zsh"), session(2, "vim"), session(3, "claude"), session(4, "htop")];
        assert!(c.update("a", 100, &sessions, &list, &[(7, here.clone())].into()));
        assert!(!c.update("a", 101, &sessions, &list, &HashMap::new()), "the same again");
        assert!(c.outdated("a", &list[..1]).is_empty());
        c.update("b", 90, &[session(1, "zsh"), session(2, "zsh")], &[info(9, uid, "new name", 20, &there)], &[(9, there)].into());

        let c = Catalog::load(path);
        let cards = c.cards();
        assert_eq!(cards.len(), 1, "an empty workspace isn't worth a card");
        let card = &cards[0];
        assert_eq!((card.name.as_str(), card.tabs, card.last_used, card.only), ("new name", 3, 20, true));
        assert_eq!(card.hosts, [CardHost { host_id: "a".into(), tabs: 1, at: 101 }, CardHost { host_id: "b".into(), tabs: 2, at: 90 }]);
        assert_eq!(card.uid.parse::<WorkspaceUid>().unwrap(), uid);
        let running = c.running();
        assert_eq!(running.iter().map(|r| (r.session, r.tab)).collect::<Vec<_>>(), [(3, Some(2)), (4, None)]);
        assert_eq!(c.next_name(), "Workspace 2");
    }

    #[test]
    fn two_ways_to_one_goattyd_are_recognized() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Catalog::load(dir.path().join("w.json"));
        let of = |pid| SessionInfo { pid: Some(pid), created_unix: 5, ..session(1, "zsh") };
        c.update("ssh", 100, &[of(10)], &[], &HashMap::new());
        c.update("tailnet", 101, &[of(10)], &[], &HashMap::new());
        c.update("other", 102, &[of(11)], &[], &HashMap::new());
        assert!(c.is_twin("ssh", "tailnet") && c.is_twin("tailnet", "ssh") && !c.is_twin("ssh", "other"));
        // Long after one was used last, its sessions say nothing.
        c.update("tailnet", 1000, &[of(12)], &[], &HashMap::new());
        assert!(c.is_twin("ssh", "tailnet"));
        // Its address leads somewhere else now.
        c.update("ssh", 1001, &[of(13)], &[], &HashMap::new());
        assert!(!c.is_twin("ssh", "tailnet"));
        c.set_twins("ssh", "tailnet", true);
        c.forget("ssh");
        assert!(!c.is_twin("tailnet", "ssh"));
    }

    #[test]
    fn a_goattyds_key_tells_who_it_is() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("w.json");
        let mut c = Catalog::load(path.clone());
        assert!(c.learn("paired", "k1", None) && c.learn("ssh", "k1", Some("me")) && c.learn("nas", "k2", Some("me")));
        assert!(c.is_twin("ssh", "paired") && c.is_twin("paired", "ssh") && !c.is_twin("ssh", "nas"));
        assert!(!c.learn("ssh", "k1", Some("me")), "known already");
        // Two looks, and what ran at the first is over at the second.
        let of = |pid| SessionInfo { pid: Some(pid), created_unix: 5, ..session(1, "zsh") };
        c.update("ssh", 100, &[of(10)], &[], &HashMap::new());
        c.update("paired", 101, &[of(11)], &[], &HashMap::new());
        assert!(c.is_twin("ssh", "paired"));
        c.save_if_changed();
        let mut c = Catalog::load(path);
        assert!(c.is_twin("ssh", "paired") && c.host("ssh").unwrap().user.as_deref() == Some("me"));
        assert!(c.learn("ssh", "k2", Some("me")), "another computer has its address now");
        assert!(!c.is_twin("ssh", "paired") && c.is_twin("nas", "ssh"));
        c.unlearn("ssh");
        assert!(!c.is_twin("nas", "ssh") && c.host("ssh").unwrap().key.is_none());
    }

    #[test]
    fn a_session_that_ended_is_news() {
        let dir = tempfile::tempdir().unwrap();
        let mut c = Catalog::load(dir.path().join("w.json"));
        let layout = Layout::new(vec![tab(1, Node::Leaf(1)), tab(2, Node::Leaf(2))], vec![]);
        let mut w = info(7, WorkspaceUid::MAIN, "Main", 1, &layout);
        c.update("a", 1, &[], std::slice::from_ref(&w), &[(7, layout)].into());
        w.sessions = vec![1];
        assert_eq!(c.outdated("a", &[w]), [7]);
    }

    #[test]
    fn peers_are_found_among_the_saved_hosts() {
        let host = Host { id: "x".into(), name: "Studio".into(), ..Host::new("studio.tail1.ts.net", 22, "me") };
        let peer = |label: &str, dns: Option<&str>, ssh: Option<&str>| WorkspacePeer {
            host_id: String::new(),
            label: label.into(),
            tailnet_dns: dns.map(Into::into),
            ssh_host: ssh.map(Into::into),
            tabs: 1,
        };
        assert!(is_peer(&peer("x", None, Some("me@studio.tail1.ts.net")), &host));
        assert!(is_peer(&peer("x", Some("studio.other.ts.net"), None), &host));
        assert!(is_peer(&peer("studio", None, None), &host));
        assert!(!is_peer(&peer("laptop", None, Some("laptop")), &host));
        assert!(!is_peer(&peer("studio", None, Some("admin@studio.tail1.ts.net")), &host), "another user's");
    }
}
