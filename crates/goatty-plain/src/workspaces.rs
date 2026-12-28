//! Workspaces, as goattyd keeps them (`goatty-daemon/src/workspaces.rs`),
//! for the one client there is. They last as long as the [`PlainHost`]
//! (`crate::PlainHost`).

use std::collections::{HashMap, HashSet};
use std::time::{SystemTime, UNIX_EPOCH};

use goatty_proto::{SaveOutcome, SessionId, ViewId, WorkspaceId, WorkspaceInfo, WorkspaceLayout, WorkspacePeer, WorkspaceUid};

const MAX_JSON: usize = 256 << 10;
const MAX_NAME: usize = 64;
const MAX_PEERS: usize = 32;
const MAIN: &str = "Main";

/// Which sessions still run.
type Alive<'a> = &'a dyn Fn(SessionId) -> bool;

struct Record {
    uid: WorkspaceUid,
    name: String,
    name_updated_at: u64,
    json: String,
    sessions: Vec<SessionId>,
    tabs: u32,
    revision: u64,
    /// When it was last shown or saved, in Unix ms.
    active: u64,
    peers: Vec<WorkspacePeer>,
    views: HashSet<ViewId>,
}

/// What a save did.
pub(crate) struct Saved {
    pub outcome: SaveOutcome,
    /// Another window of the client shows it too, and needs this.
    pub others: Option<WorkspaceLayout>,
    /// The list changed.
    pub list: bool,
}

#[derive(Default)]
pub(crate) struct Workspaces {
    /// Ids count up, so their order is the order of making.
    map: HashMap<WorkspaceId, Record>,
    last_id: WorkspaceId,
    last_ms: u64,
    version: u64,
}

fn clean_name(name: &str) -> Option<String> {
    let name: String = name.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
    let name = name.trim().to_string();
    (!name.is_empty()).then_some(name)
}

impl Record {
    fn info(&self, id: WorkspaceId, alive: Alive<'_>) -> WorkspaceInfo {
        WorkspaceInfo {
            id,
            uid: self.uid,
            name: self.name.clone(),
            name_updated_at: self.name_updated_at,
            revision: self.revision,
            tabs: self.tabs,
            sessions: self.sessions.iter().copied().filter(|&s| alive(s)).collect(),
            views: self.views.len() as u32,
            active: self.active,
            peers: self.peers.clone(),
        }
    }

    fn layout(&self, id: WorkspaceId, alive: Alive<'_>) -> WorkspaceLayout {
        WorkspaceLayout {
            id,
            revision: self.revision,
            json: self.json.clone(),
            sessions: self.sessions.iter().copied().filter(|&s| alive(s)).collect(),
        }
    }

    /// The newer name counts.
    fn take_name(&mut self, name: Option<&str>, at: u64) {
        if let Some(name) = name.and_then(clean_name).filter(|_| at > self.name_updated_at) {
            (self.name, self.name_updated_at) = (name, at);
        }
    }
}

impl Workspaces {
    fn now_ms(&mut self) -> u64 {
        let wall = SystemTime::now().duration_since(UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64);
        self.last_ms = wall.max(self.last_ms + 1);
        self.last_ms
    }

    pub fn version(&self) -> u64 {
        self.version
    }

    fn add(&mut self, uid: WorkspaceUid, name: String, name_updated_at: u64) -> WorkspaceId {
        let active = self.now_ms();
        self.last_id += 1;
        self.version += 1;
        let record = Record {
            uid,
            name,
            name_updated_at,
            json: String::new(),
            sessions: vec![],
            tabs: 0,
            revision: 0,
            active,
            peers: vec![],
            views: HashSet::new(),
        };
        self.map.insert(self.last_id, record);
        self.last_id
    }

    fn ensure_one(&mut self) {
        if self.map.is_empty() {
            self.add(WorkspaceUid::MAIN, MAIN.into(), 0);
        }
    }

    /// Drop those whose shells all ended and that nobody looks at, but never
    /// the last one, and not `keep`.
    fn prune(&mut self, keep: Option<WorkspaceId>, alive: Alive<'_>) -> bool {
        let dead = |id: WorkspaceId, r: &Record| Some(id) != keep && r.views.is_empty() && !r.sessions.iter().any(|&s| alive(s));
        let mut ids: Vec<_> = self.map.iter().filter(|(id, r)| dead(**id, r)).map(|(&id, _)| id).collect();
        ids.sort_unstable();
        if ids.len() == self.map.len() {
            ids.pop();
        }
        for id in &ids {
            self.map.remove(id);
        }
        self.version += u64::from(!ids.is_empty());
        !ids.is_empty()
    }

    /// Whether the list changed with it.
    pub fn session_ended(&mut self, id: SessionId, alive: Alive<'_>) -> bool {
        let listed = self.map.values().any(|r| r.sessions.contains(&id));
        self.version += u64::from(listed);
        self.prune(None, alive) || listed
    }

    pub fn list(&mut self, alive: Alive<'_>) -> Vec<WorkspaceInfo> {
        self.prune(None, alive);
        self.ensure_one();
        let mut list: Vec<_> = self.map.iter().map(|(&id, r)| r.info(id, alive)).collect();
        list.sort_by_key(|i| i.id);
        list
    }

    /// Show workspace `id`, or the one used last.
    pub fn join(&mut self, view: ViewId, id: Option<WorkspaceId>, alive: Alive<'_>) -> (WorkspaceInfo, WorkspaceLayout) {
        self.leave(view);
        self.prune(id, alive);
        self.ensure_one();
        let newest = || self.map.iter().max_by_key(|(_, r)| r.active).map(|(&id, _)| id).unwrap_or_default();
        let id = id.filter(|id| self.map.contains_key(id)).unwrap_or_else(newest);
        self.show(view, id, alive)
    }

    fn show(&mut self, view: ViewId, id: WorkspaceId, alive: Alive<'_>) -> (WorkspaceInfo, WorkspaceLayout) {
        let now = self.now_ms();
        self.version += 1;
        let r = self.map.get_mut(&id).expect("callers looked it up");
        r.views.insert(view);
        r.active = now;
        (r.info(id, alive), r.layout(id, alive))
    }

    /// Make one, or join the one that has `uid` already.
    pub fn create(
        &mut self,
        view: ViewId,
        uid: Option<WorkspaceUid>,
        name: Option<&str>,
        name_updated_at: u64,
        alive: Alive<'_>,
    ) -> (WorkspaceInfo, WorkspaceLayout) {
        self.leave(view);
        self.ensure_one();
        let uid = uid.filter(|u| !u.is_unset());
        let known = uid.and_then(|uid| self.map.iter().find(|(_, r)| r.uid == uid)).map(|(&id, _)| id);
        let id = match known {
            Some(id) => {
                if let Some(r) = self.map.get_mut(&id) {
                    r.take_name(name, name_updated_at);
                }
                id
            }
            None => {
                let at = if name_updated_at > 0 { name_updated_at } else { self.now_ms() };
                let name = name.and_then(clean_name).unwrap_or_else(|| self.free_name());
                self.add(uid.unwrap_or_else(WorkspaceUid::random), name, at)
            }
        };
        self.show(view, id, alive)
    }

    fn free_name(&self) -> String {
        let taken = |n: &String| self.map.values().any(|r| r.name == *n);
        (2..).map(|n| format!("Workspace {n}")).find(|n| !taken(n)).unwrap_or_default()
    }

    pub fn leave(&mut self, view: ViewId) -> bool {
        let left = self.map.values_mut().any(|r| r.views.remove(&view));
        self.version += u64::from(left);
        left
    }

    /// The client is gone.
    pub fn nobody_looks(&mut self) {
        self.map.values_mut().for_each(|r| r.views.clear());
        self.version += 1;
    }

    /// Take a new layout, if it was made from the newest one.
    #[allow(clippy::too_many_arguments)]
    pub fn save(
        &mut self,
        view: ViewId,
        id: WorkspaceId,
        base: u64,
        tabs: u32,
        sessions: Vec<SessionId>,
        json: String,
        alive: Alive<'_>,
    ) -> Result<Saved, String> {
        if json.len() > MAX_JSON {
            return Err(format!("a workspace layout of {} bytes is too large", json.len()));
        }
        let now = self.now_ms();
        let only = self.map.len() == 1;
        let Some(r) = self.map.get_mut(&id) else { return Ok(Saved { outcome: SaveOutcome::Gone, others: None, list: false }) };
        if r.revision != base {
            return Ok(Saved { outcome: SaveOutcome::Conflict(r.layout(id, alive)), others: None, list: false });
        }
        r.revision += 1;
        let outcome = SaveOutcome::Saved { revision: r.revision };
        if !only && !sessions.iter().any(|&s| alive(s)) {
            // Its last tab was closed.
            self.map.remove(&id);
            self.version += 1;
            return Ok(Saved { outcome, others: None, list: true });
        }
        let list = r.tabs != tabs || r.sessions != sessions;
        (r.json, r.sessions, r.tabs, r.active) = (json, sessions, tabs, now);
        let others = r.views.iter().any(|&v| v != view).then(|| r.layout(id, alive));
        self.version += u64::from(list);
        Ok(Saved { outcome, others, list })
    }

    pub fn rename(&mut self, id: WorkspaceId, name: &str, updated_at: u64) -> Result<bool, String> {
        let name = clean_name(name).ok_or("a workspace needs a name")?;
        let now = if updated_at == 0 { self.now_ms() } else { updated_at };
        let r = self.map.get_mut(&id).ok_or("that workspace is gone")?;
        if now < r.name_updated_at || (r.name == name && r.name_updated_at == now) {
            return Ok(false);
        }
        (r.name, r.name_updated_at) = (name, now);
        self.version += 1;
        Ok(true)
    }

    pub fn set_peers(&mut self, id: WorkspaceId, mut peers: Vec<WorkspacePeer>) -> Result<bool, String> {
        peers.truncate(MAX_PEERS);
        let r = self.map.get_mut(&id).ok_or("that workspace is gone")?;
        let changed = r.peers != peers;
        r.peers = peers;
        self.version += u64::from(changed);
        Ok(changed)
    }

    pub fn close(&mut self, id: WorkspaceId) -> Result<bool, String> {
        if self.map.len() == 1 && self.map.contains_key(&id) {
            return Err("the host's only workspace can't be closed".into());
        }
        self.map.remove(&id).ok_or("that workspace is gone")?;
        self.version += 1;
        Ok(true)
    }

    pub fn get(&self, id: WorkspaceId, alive: Alive<'_>) -> Option<WorkspaceLayout> {
        self.map.get(&id).map(|r| r.layout(id, alive))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ALL: Alive<'static> = &|_| true;
    const NONE: Alive<'static> = &|_| false;

    #[test]
    fn a_life() {
        let mut w = Workspaces::default();
        let (main, layout) = w.join(1, None, ALL);
        assert_eq!((main.name.as_str(), main.uid, layout.json.as_str()), (MAIN, WorkspaceUid::MAIN, ""));
        let save = |w: &mut Workspaces, base, json: &str| w.save(1, main.id, base, 1, vec![5], json.into(), ALL).unwrap();
        assert_eq!(save(&mut w, 0, "a").outcome, SaveOutcome::Saved { revision: 1 });
        let SaveOutcome::Conflict(now) = save(&mut w, 0, "b").outcome else { panic!() };
        assert_eq!((now.revision, now.json.as_str()), (1, "a"));

        let (second, _) = w.create(1, None, None, 0, ALL);
        assert_eq!(second.name, "Workspace 2");
        assert!(w.close(main.id).unwrap());
        assert!(w.close(second.id).is_err(), "the last one stays");
        assert!(w.rename(second.id, " x ", 0).unwrap());
        assert_eq!(w.list(ALL)[0].name, "x");
    }

    #[test]
    fn ended_ones_go() {
        let mut w = Workspaces::default();
        let (main, _) = w.join(1, None, ALL);
        w.save(1, main.id, 0, 1, vec![5], "a".into(), ALL).unwrap();
        let (second, _) = w.create(1, None, Some("two"), 0, ALL);
        assert!(w.session_ended(5, NONE));
        assert_eq!(w.list(NONE).iter().map(|i| i.id).collect::<Vec<_>>(), [second.id]);
        w.nobody_looks();
        assert_eq!(w.list(NONE).len(), 1);
    }

    #[test]
    fn the_same_uid_is_the_same_workspace() {
        let mut w = Workspaces::default();
        let uid = WorkspaceUid::random();
        let (a, _) = w.create(1, Some(uid), Some("a"), 5, ALL);
        let (b, _) = w.create(2, Some(uid), Some("b"), 6, ALL);
        assert_eq!((a.id, b.name.as_str(), b.views), (b.id, "b", 2));
    }
}
