//! App-global multi-host workspace catalog (`workspaces.json`).
//!
//! Each `goattyd` keeps its own slice of a workspace (tabs, splits, detached
//! tabs, live sessions), keyed by a stable cross-host [`WorkspaceUid`]. This
//! store is the client's persistent memory of which workspaces exist, their
//! latest LWW name, which hosts participate in each workspace, and which
//! discovered peer hosts the user dismissed.
//!
//! Because this lives separately from `windows.json` (which only records which
//! workspace each open OS window shows), switching to a workspace that doesn't
//! include a host (making that host dormant) and quitting Goatty never forgets
//! that host's membership in other workspaces.
//!
//! State, not a setting: `$XDG_STATE_HOME/goatty/workspaces.json`. Atomic
//! writes under `workspaces.json.lock` off the UI thread, merged by `uid` so
//! multiple `goatty` processes never clobber each other.

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Weak, mpsc};

use goatty_client::Connection;
use goatty_proto::{WorkspaceId, WorkspaceInfo, WorkspacePeer, WorkspaceUid};
use gpui::{App, BorrowAppContext, Global};
use serde::{Deserialize, Serialize};

use super::reopen::SavedHost;

/// Current on-disk format version of `workspaces.json`.
pub const VERSION: u32 = 1;

/// On-disk catalog of multi-host workspaces.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SavedWorkspaces {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub workspaces: Vec<WorkspaceRecord>,
}

/// One logical multi-host workspace known to this goatty installation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WorkspaceRecord {
    pub uid: WorkspaceUid,
    pub name: String,
    /// Unix ms when `name` was last changed (LWW across hosts).
    #[serde(default)]
    pub name_updated_at: u64,
    /// Unix ms when last active (comparable across hosts).
    #[serde(default)]
    pub active: u64,
    /// Hosts that have (or had) tabs in this workspace, in join/tab order.
    #[serde(default)]
    pub hosts: Vec<SavedHost>,
    /// Peer keys dismissed by the user for this workspace (not shown as ghost pills).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dismissed_peers: Vec<String>,
}

/// A stable string key for identifying/dismissing a discovered [`WorkspacePeer`].
pub fn peer_key(peer: &WorkspacePeer) -> String {
    if !peer.host_id.is_empty() {
        format!("id:{}", peer.host_id)
    } else if let Some(dns) = &peer.tailnet_dns {
        format!("tailnet:{dns}")
    } else if let Some(ssh) = &peer.ssh_host {
        format!("ssh:{ssh}")
    } else {
        format!("label:{}", peer.label)
    }
}

/// A stale daemon workspace name that needs to be updated to match a newer LWW
/// name stored in the client catalog.
#[derive(Clone)]
pub struct StaleDaemonName {
    pub conn: Arc<Connection>,
    pub id: WorkspaceId,
    pub name: String,
    pub updated_at: u64,
}

/// A unified multi-host workspace view assembled from the persistent catalog
/// and every live daemon connection.
#[derive(Clone)]
pub struct WorkspaceSummary {
    pub uid: WorkspaceUid,
    pub name: String,
    pub name_updated_at: u64,
    pub active: u64,
    /// Connected daemons that currently have a slice for this workspace.
    pub live_members: Vec<(Arc<Connection>, WorkspaceInfo)>,
    /// All persisted hosts belonging to this workspace (including not-yet-connected ones).
    pub saved_hosts: Vec<SavedHost>,
    /// Deduplicated peers with tabs advertised by `live_members`, minus
    /// user-dismissed ones.
    pub peers: Vec<WorkspacePeer>,
}

impl WorkspaceSummary {
    /// The saved hosts to bring back with this workspace. None for Main:
    /// every goattyd has one under the same uid, so a host saved with it may
    /// only have been seen with a Main of its own (in another window, say).
    /// Which ones belong together is what its daemons say ([`Self::peers`]).
    pub fn returning_hosts(&self) -> &[SavedHost] {
        if self.uid.is_main() { &[] } else { &self.saved_hosts }
    }

    /// Whether this workspace has any tabs, running sessions, or saved hosts.
    pub fn is_empty(&self) -> bool {
        self.live_members.iter().all(|(_, w)| w.tabs == 0 && w.sessions.is_empty()) && self.saved_hosts.is_empty()
    }
}

/// Live workspace list heard from one connected daemon.
struct HostSnapshot {
    conn: Weak<Connection>,
    seq: u64,
    list: Vec<WorkspaceInfo>,
}

/// What the background writer thread does.
enum Write {
    Save(SavedWorkspaces),
    Flush(flume::Sender<()>),
}

/// The state file for this user (`$XDG_STATE_HOME/goatty/workspaces.json`).
pub fn state_file() -> Option<PathBuf> {
    goatty_config::color_history::state_dir_from(|k| std::env::var(k).ok()).map(|d| d.join("workspaces.json"))
}

struct FileLock(std::fs::File);

impl FileLock {
    fn new(path: &Path) -> std::io::Result<Self> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let f = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(path.with_extension("json.lock"))?;
        f.lock()?;
        Ok(Self(f))
    }
}

impl Drop for FileLock {
    fn drop(&mut self) {
        let _ = self.0.unlock();
    }
}

impl SavedWorkspaces {
    /// Load from disk (returns empty default if missing, unreadable, or newer version).
    pub fn load(path: &Path) -> Self {
        let Ok(bytes) = std::fs::read(path) else { return Self::default() };
        let Ok(loaded) = serde_json::from_slice::<Self>(&bytes) else { return Self::default() };
        if loaded.version != VERSION {
            log::info!("{} has format {} (this goatty reads {VERSION}); ignoring it", path.display(), loaded.version);
            return Self::default();
        }
        loaded
    }

    /// Write atomically via `.tmp` + rename.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        use std::io::Write as _;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        text.push('\n');
        let tmp = path.with_extension("json.tmp");
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(text.as_bytes())?;
        // On the disk: a power cut mustn't bring closed workspaces back.
        goatty_config::store::replace_durably(f, &tmp, path)
    }

    fn save_locked(&self, path: &Path) -> std::io::Result<()> {
        let _lock = FileLock::new(path)?;
        if let Ok(bytes) = std::fs::read(path)
            && let Some(v) = serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|j| j["version"].as_u64())
            && v > u64::from(VERSION)
        {
            return Err(std::io::Error::other(format!("{} has format {v}, newer than this goatty's", path.display())));
        }
        let mut file = self.clone();
        file.version = VERSION;
        file.save(path)
    }

    /// Look up a workspace record by `uid`.
    pub fn get(&self, uid: WorkspaceUid) -> Option<&WorkspaceRecord> {
        self.workspaces.iter().find(|r| r.uid == uid)
    }

    /// Look up a mutable workspace record by `uid`.
    pub fn get_mut(&mut self, uid: WorkspaceUid) -> Option<&mut WorkspaceRecord> {
        self.workspaces.iter_mut().find(|r| r.uid == uid)
    }

    /// Ensure a record for `uid` exists with at least the given name/host.
    /// Returns `true` if the catalog changed.
    pub fn ensure(&mut self, uid: WorkspaceUid, name: &str, name_updated_at: u64, active: u64, host: Option<SavedHost>) -> bool {
        if uid.is_unset() {
            return false;
        }
        let before = self.workspaces.clone();
        match self.get_mut(uid) {
            Some(rec) => {
                if !name.is_empty() && (name_updated_at > rec.name_updated_at || rec.name.is_empty()) {
                    rec.name = name.to_string();
                    rec.name_updated_at = name_updated_at;
                }
                rec.active = rec.active.max(active);
                if let Some(h) = host
                    && !rec.hosts.iter().any(|o| o.is(&h))
                {
                    rec.hosts.push(h);
                }
            }
            None => {
                self.workspaces.push(WorkspaceRecord {
                    uid,
                    name: name.to_string(),
                    name_updated_at,
                    active,
                    hosts: host.into_iter().collect(),
                    dismissed_peers: Vec::new(),
                });
            }
        }
        self.workspaces != before
    }

    /// Apply a host's live workspace list to the catalog. Returns `(changed, stale_renames)`.
    pub fn ingest_host(&mut self, saved_host: Option<&SavedHost>, list: &[WorkspaceInfo]) -> (bool, Vec<(WorkspaceId, String, u64)>) {
        let before = self.workspaces.clone();
        let mut stale_renames = Vec::new();
        let mut seen_uids = HashSet::new();

        for w in list {
            if w.uid.is_unset() {
                continue;
            }
            seen_uids.insert(w.uid);
            let has_presence = w.tabs > 0 || !w.sessions.is_empty() || w.views > 0;

            match self.get_mut(w.uid) {
                Some(rec) => {
                    if w.name_updated_at > rec.name_updated_at || (rec.name.is_empty() && !w.name.is_empty()) {
                        rec.name = w.name.clone();
                        rec.name_updated_at = w.name_updated_at;
                    } else if rec.name_updated_at > w.name_updated_at && !rec.name.is_empty() && rec.name != w.name {
                        stale_renames.push((w.id, rec.name.clone(), rec.name_updated_at));
                    }
                    rec.active = rec.active.max(w.active);
                    if let Some(sh) = saved_host {
                        if has_presence {
                            // That it has tabs in its own Main doesn't bring
                            // it into this computer's (see `ensure`).
                            if !w.uid.is_main() && !rec.hosts.iter().any(|o| o.is(sh)) {
                                rec.hosts.push(sh.clone());
                            }
                        } else {
                            rec.hosts.retain(|h| !h.is(sh));
                        }
                    }
                }
                None => {
                    // Only create a catalog record if this slice actually has
                    // tabs/sessions/views, or is the canonical Main workspace.
                    if has_presence || w.uid.is_main() {
                        self.workspaces.push(WorkspaceRecord {
                            uid: w.uid,
                            name: w.name.clone(),
                            name_updated_at: w.name_updated_at,
                            active: w.active,
                            hosts: if has_presence && !w.uid.is_main() { saved_host.cloned().into_iter().collect() } else { Vec::new() },
                            dismissed_peers: Vec::new(),
                        });
                    }
                }
            }
        }

        // Any workspace that previously listed `saved_host` but is no longer
        // present on that host drops `saved_host` from its host list.
        if let Some(sh) = saved_host {
            for rec in &mut self.workspaces {
                if !seen_uids.contains(&rec.uid) {
                    rec.hosts.retain(|h| !h.is(sh));
                }
            }
        }

        (self.workspaces != before, stale_renames)
    }

    /// Rename `uid` with LWW timestamp `updated_at`.
    pub fn rename(&mut self, uid: WorkspaceUid, name: &str, updated_at: u64) -> bool {
        let Some(rec) = self.get_mut(uid) else { return false };
        if updated_at > 0 && updated_at < rec.name_updated_at {
            return false;
        }
        if rec.name == name && rec.name_updated_at == updated_at {
            return false;
        }
        rec.name = name.to_string();
        rec.name_updated_at = updated_at;
        true
    }

    /// Remove `uid` from the catalog (when closed).
    pub fn remove(&mut self, uid: WorkspaceUid) -> bool {
        let before = self.workspaces.len();
        self.workspaces.retain(|r| r.uid != uid);
        self.workspaces.len() != before
    }

    /// Remove `host` from workspace `uid`'s persisted host list (e.g. host
    /// explicitly detached or closed its last tab in `uid`).
    pub fn remove_host(&mut self, uid: WorkspaceUid, host: &SavedHost) -> bool {
        let Some(rec) = self.get_mut(uid) else { return false };
        let before = rec.hosts.len();
        rec.hosts.retain(|h| !h.is(host));
        rec.hosts.len() != before
    }

    /// Add `host` to workspace `uid`'s persisted host list.
    pub fn add_host(&mut self, uid: WorkspaceUid, host: SavedHost) -> bool {
        let Some(rec) = self.get_mut(uid) else { return false };
        if rec.hosts.iter().any(|o| o.is(&host)) {
            return false;
        }
        rec.hosts.push(host);
        true
    }

    /// Mark a peer as dismissed for `uid`.
    pub fn dismiss_peer(&mut self, uid: WorkspaceUid, key: String) -> bool {
        let Some(rec) = self.get_mut(uid) else { return false };
        if rec.dismissed_peers.contains(&key) {
            return false;
        }
        rec.dismissed_peers.push(key);
        true
    }

    /// Un-dismiss a peer for `uid` (e.g. if the user later connects to it).
    pub fn undismiss_peer(&mut self, uid: WorkspaceUid, key: &str) -> bool {
        let Some(rec) = self.get_mut(uid) else { return false };
        let before = rec.dismissed_peers.len();
        rec.dismissed_peers.retain(|k| k != key);
        rec.dismissed_peers.len() != before
    }

    /// Smallest `"Workspace N"` (N >= 2) not used in `self` or `extra_names`.
    pub fn next_name<'a>(&self, extra_names: impl Iterator<Item = &'a str> + Clone) -> String {
        (2..)
            .map(|n| format!("Workspace {n}"))
            .find(|cand| !self.workspaces.iter().any(|r| r.name == *cand) && !extra_names.clone().any(|t| t == cand))
            .expect("unbounded")
    }
}

/// Process-global multi-host workspace store.
pub struct Store {
    saved: SavedWorkspaces,
    /// Live workspace lists per connection key (`conn.key()`). Weak refs so
    /// the store never pins closed or detached connections alive.
    live: HashMap<usize, HostSnapshot>,
    writer: Option<mpsc::Sender<Write>>,
}

impl Global for Store {}

impl Default for Store {
    fn default() -> Self {
        let saved = state_file().map(|p| SavedWorkspaces::load(&p)).unwrap_or_default();
        Self { saved, live: HashMap::new(), writer: None }
    }
}

impl Store {
    fn writer(&mut self) -> &mpsc::Sender<Write> {
        self.writer.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel::<Write>();
            let _ = std::thread::Builder::new().name("workspaces-writer".into()).spawn(move || {
                let path = state_file();
                let mut pending: Option<SavedWorkspaces> = None;
                while let Ok(first) = rx.recv() {
                    let mut flushes = Vec::new();
                    for w in std::iter::once(first).chain(rx.try_iter()) {
                        match w {
                            Write::Save(s) => pending = Some(s),
                            Write::Flush(done) => flushes.push(done),
                        }
                    }
                    if let (Some(data), Some(path)) = (pending.take(), &path)
                        && let Err(e) = data.save_locked(path)
                    {
                        log::warn!("saving {}: {e}", path.display());
                    }
                    for done in flushes {
                        let _ = done.send(());
                    }
                }
            });
            if let Ok(mut w) = WRITER.lock() {
                *w = Some(tx.clone());
            }
            tx
        })
    }

    fn persist(&mut self) {
        let snapshot = self.saved.clone();
        let _ = self.writer().send(Write::Save(snapshot));
    }

    fn prune_dead_live(&mut self) {
        self.live.retain(|_, snap| snap.conn.strong_count() > 0);
    }

    /// Record a workspace list heard from `conn` (version `seq`). Returns any
    /// stale daemon workspace names that should be updated via LWW.
    pub fn ingest_host_list(&mut self, conn: &Arc<Connection>, seq: u64, list: &[WorkspaceInfo]) -> Vec<StaleDaemonName> {
        self.prune_dead_live();
        let key = conn.key();
        if let Some(existing) = self.live.get(&key)
            && seq != 0
            && seq < existing.seq
        {
            return Vec::new();
        }
        self.live.insert(key, HostSnapshot { conn: Arc::downgrade(conn), seq, list: list.to_vec() });
        let saved_host = SavedHost::of(conn.endpoint());
        let (changed, stale) = self.saved.ingest_host(saved_host.as_ref(), list);
        if changed {
            self.persist();
        }
        stale.into_iter().map(|(id, name, updated_at)| StaleDaemonName { conn: conn.clone(), id, name, updated_at }).collect()
    }

    /// Optimistically update a single workspace's name in the cached live list
    /// for `conn`, so UI reflects renames before the daemon broadcast arrives.
    pub fn note_local_rename(&mut self, conn: &Arc<Connection>, id: WorkspaceId, name: &str, updated_at: u64) {
        if let Some(snap) = self.live.get_mut(&conn.key())
            && let Some(w) = snap.list.iter_mut().find(|w| w.id == id)
        {
            w.name = name.to_string();
            w.name_updated_at = updated_at;
        }
    }

    /// Look up the last heard workspace list for `conn`.
    pub fn host_list(&self, conn: &Arc<Connection>) -> Vec<WorkspaceInfo> {
        self.live.get(&conn.key()).map(|s| s.list.clone()).unwrap_or_default()
    }

    /// Find the slice for `uid` on `conn`, if known.
    pub fn find_on_conn(&self, conn: &Arc<Connection>, uid: WorkspaceUid) -> Option<WorkspaceInfo> {
        self.live.get(&conn.key())?.list.iter().find(|w| w.uid == uid).cloned()
    }

    /// Every live connection currently known to the store.
    pub fn live_conns(&self) -> Vec<Arc<Connection>> {
        let mut out: Vec<Arc<Connection>> = Vec::new();
        for snap in self.live.values() {
            if let Some(c) = snap.conn.upgrade()
                && !out.iter().any(|existing| Arc::ptr_eq(existing, &c))
            {
                out.push(c);
            }
        }
        out
    }

    /// Look up a persisted record by `uid`.
    pub fn record(&self, uid: WorkspaceUid) -> Option<&WorkspaceRecord> {
        self.saved.get(uid)
    }

    /// Ensure `uid` exists in the catalog with its name and optional host.
    pub fn ensure(&mut self, uid: WorkspaceUid, name: &str, name_updated_at: u64, active: u64, host: Option<SavedHost>) {
        if self.saved.ensure(uid, name, name_updated_at, active, host) {
            self.persist();
        }
    }

    /// Rename `uid` in the catalog.
    pub fn rename(&mut self, uid: WorkspaceUid, name: &str, updated_at: u64) {
        if self.saved.rename(uid, name, updated_at) {
            self.persist();
        }
    }

    /// Remove `uid` from the catalog.
    pub fn remove(&mut self, uid: WorkspaceUid) {
        if self.saved.remove(uid) {
            self.persist();
        }
    }

    /// Remove `host` from `uid` in the catalog.
    pub fn remove_host(&mut self, uid: WorkspaceUid, host: &SavedHost) {
        if self.saved.remove_host(uid, host) {
            self.persist();
        }
    }

    /// Add `host` to `uid` in the catalog.
    pub fn add_host(&mut self, uid: WorkspaceUid, host: SavedHost) {
        if self.saved.add_host(uid, host) {
            self.persist();
        }
    }

    /// Record recent activity on `uid`.
    pub fn touch_active(&mut self, uid: WorkspaceUid, active: u64) {
        if let Some(rec) = self.saved.get_mut(uid)
            && active > rec.active
        {
            rec.active = active;
            self.persist();
        }
    }

    /// Dismiss a discovered peer for `uid`.
    pub fn dismiss_peer(&mut self, uid: WorkspaceUid, key: String) {
        if self.saved.dismiss_peer(uid, key) {
            self.persist();
        }
    }

    /// Un-dismiss a peer for `uid`.
    pub fn undismiss_peer(&mut self, uid: WorkspaceUid, key: &str) {
        if self.saved.undismiss_peer(uid, key) {
            self.persist();
        }
    }

    /// Next free `"Workspace N"` name across the catalog and all live daemons.
    pub fn next_workspace_name(&self) -> String {
        let extra: Vec<&str> = self.live.values().flat_map(|s| s.list.iter().map(|w| w.name.as_str())).collect();
        self.saved.next_name(extra.iter().copied())
    }

    /// Build the unified list of multi-host workspaces across the catalog and
    /// all live connections. Empty workspaces are omitted unless `keep` matches
    /// their `uid`.
    pub fn summaries(&self, keep: Option<WorkspaceUid>) -> Vec<WorkspaceSummary> {
        let mut out: Vec<WorkspaceSummary> = Vec::new();

        // Start with persisted catalog records in order (stable switcher ordering).
        for rec in &self.saved.workspaces {
            out.push(WorkspaceSummary {
                uid: rec.uid,
                name: rec.name.clone(),
                name_updated_at: rec.name_updated_at,
                active: rec.active,
                live_members: Vec::new(),
                saved_hosts: once_each(&rec.hosts),
                peers: Vec::new(),
            });
        }

        // Merge in live slices from every active connection.
        let mut live_conns: Vec<(Arc<Connection>, &[WorkspaceInfo])> =
            self.live.values().filter_map(|s| s.conn.upgrade().map(|c| (c, s.list.as_slice()))).collect();
        // Keep local connection first, then stable by connection key.
        live_conns.sort_by_key(|(c, _)| (!c.endpoint().is_local(), c.key()));

        for (conn, list) in live_conns {
            for w in list {
                if w.uid.is_unset() {
                    continue;
                }
                let entry = match out.iter_mut().find(|s| s.uid == w.uid) {
                    Some(s) => s,
                    None => {
                        out.push(WorkspaceSummary {
                            uid: w.uid,
                            name: w.name.clone(),
                            name_updated_at: w.name_updated_at,
                            active: w.active,
                            live_members: Vec::new(),
                            saved_hosts: Vec::new(),
                            peers: Vec::new(),
                        });
                        out.last_mut().expect("just pushed")
                    }
                };
                if w.name_updated_at > entry.name_updated_at || entry.name.is_empty() {
                    entry.name = w.name.clone();
                    entry.name_updated_at = w.name_updated_at;
                }
                entry.active = entry.active.max(w.active);
                if !entry.live_members.iter().any(|(c, m)| Arc::ptr_eq(c, &conn) && m.id == w.id) {
                    entry.live_members.push((conn.clone(), w.clone()));
                }
            }
        }

        // Collect deduplicated peers per workspace, excluding dismissed peers.
        for s in &mut out {
            let dismissed: &[String] = self.saved.get(s.uid).map(|r| r.dismissed_peers.as_slice()).unwrap_or(&[]);
            for (_, w) in &s.live_members {
                for p in w.peers.iter().filter(|p| p.tabs > 0) {
                    let key = peer_key(p);
                    if dismissed.iter().any(|d| d == &key) {
                        continue;
                    }
                    if !s.peers.iter().any(|existing| existing.same_host(p)) {
                        s.peers.push(p.clone());
                    }
                }
            }
        }

        // Retain workspaces that have content, or are currently shown (`keep`).
        out.retain(|s| Some(s.uid) == keep || !s.is_empty());
        out
    }

    /// Look up one summary by `uid`.
    pub fn summary(&self, uid: WorkspaceUid) -> Option<WorkspaceSummary> {
        self.summaries(Some(uid)).into_iter().find(|s| s.uid == uid)
    }
}

/// `hosts` with each computer once, as it's known now.
fn once_each(hosts: &[SavedHost]) -> Vec<SavedHost> {
    let mut out: Vec<SavedHost> = Vec::with_capacity(hosts.len());
    for h in hosts.iter().map(SavedHost::canonical) {
        if !out.contains(&h) {
            out.push(h);
        }
    }
    out
}

/// The writer of this process, for [`wait_written`].
static WRITER: std::sync::Mutex<Option<mpsc::Sender<Write>>> = std::sync::Mutex::new(None);

/// The app is over: wait for the last write, like [`super::reopen::wait_written`].
pub fn wait_written() {
    let writer = WRITER.lock().ok().and_then(|mut w| w.take());
    if let Some(writer) = writer {
        let (tx, rx) = flume::bounded(1);
        if writer.send(Write::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(3));
        }
    }
}

/// Initialize the global store and flush pending writes on quit.
pub fn init(cx: &mut App) {
    cx.default_global::<Store>();
    cx.on_app_quit(|cx| {
        let done = cx.try_global::<Store>().and_then(|s| s.writer.as_ref()).map(|writer| {
            let (tx, rx) = flume::bounded(1);
            let _ = writer.send(Write::Flush(tx));
            rx
        });
        async move {
            if let Some(rx) = done {
                let _ = rx.recv_async().await;
            }
        }
    })
    .detach();
}

/// Ingest a daemon's workspace list into the global store, notifying observers
/// and returning any stale daemon names that should be pushed back.
pub fn ingest_host_list(cx: &mut App, conn: &Arc<Connection>, seq: u64, list: &[WorkspaceInfo]) -> Vec<StaleDaemonName> {
    cx.update_default_global::<Store, _>(|s, _| s.ingest_host_list(conn, seq, list))
}

/// Push stale daemon workspace renames in the background (LWW convergence).
pub fn push_stale_renames(cx: &App, stale: Vec<StaleDaemonName>) {
    if stale.is_empty() {
        return;
    }
    cx.background_executor()
        .spawn(async move {
            for s in stale {
                if let Err(e) = s.conn.rename_workspace(s.id, s.name, s.updated_at) {
                    log::info!("converging workspace name on {}: {e:#}", s.conn.endpoint().label());
                }
            }
        })
        .detach();
}

#[cfg(test)]
mod tests {
    use super::*;

    fn info(id: WorkspaceId, uid: WorkspaceUid, name: &str, name_updated_at: u64, tabs: u32, active: u64) -> WorkspaceInfo {
        WorkspaceInfo {
            id,
            uid,
            name: name.into(),
            name_updated_at,
            revision: 1,
            tabs,
            sessions: if tabs > 0 { vec![1] } else { vec![] },
            views: u32::from(tabs > 0),
            active,
            peers: Vec::new(),
        }
    }

    #[test]
    fn json_round_trip_and_lww_convergence() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("workspaces.json");

        let api_uid = WorkspaceUid::random();
        let local = SavedHost::Local;
        let devbox = SavedHost::Ssh { host: "devbox".into() };

        let mut catalog = SavedWorkspaces::default();
        // Local has Main + api (renamed to "billing" at t=2000).
        let (changed, stale) =
            catalog.ingest_host(Some(&local), &[info(1, WorkspaceUid::MAIN, "Main", 0, 2, 100), info(2, api_uid, "billing", 2000, 1, 500)]);
        assert!(changed);
        assert!(stale.is_empty());

        // Save and reload from disk.
        catalog.save_locked(&path).unwrap();
        let mut reloaded = SavedWorkspaces::load(&path);
        assert_eq!(reloaded.workspaces.len(), 2);

        // Devbox connects with stale name "api" (t=1000) for the same uid!
        let (changed, stale) = reloaded.ingest_host(Some(&devbox), &[info(7, api_uid, "api", 1000, 3, 400)]);
        assert!(changed, "devbox added to billing's hosts");
        assert_eq!(stale, vec![(7, "billing".to_string(), 2000)]);
        let billing = reloaded.get(api_uid).unwrap();
        assert_eq!(billing.name, "billing");
        assert_eq!(billing.hosts, vec![local.clone(), devbox.clone()]);

        // Devbox later closes all tabs in billing (no longer in devbox's list):
        // devbox is dropped from billing's hosts, while local stays!
        let (changed, _) = reloaded.ingest_host(Some(&devbox), &[info(8, WorkspaceUid::MAIN, "Main", 0, 1, 600)]);
        assert!(changed);
        assert_eq!(reloaded.get(api_uid).unwrap().hosts, vec![local.clone()]);
        // Each has a Main of its own; only showing them together joins them.
        assert!(reloaded.get(WorkspaceUid::MAIN).unwrap().hosts.is_empty());
        assert!(reloaded.ensure(WorkspaceUid::MAIN, "Main", 0, 700, Some(devbox.clone())));
        reloaded.ingest_host(Some(&devbox), &[info(8, WorkspaceUid::MAIN, "Main", 0, 1, 800)]);
        assert_eq!(reloaded.get(WorkspaceUid::MAIN).unwrap().hosts, vec![devbox.clone()]);
        reloaded.ingest_host(Some(&devbox), &[info(8, WorkspaceUid::MAIN, "Main", 0, 0, 900)]);
        assert!(reloaded.get(WorkspaceUid::MAIN).unwrap().hosts.is_empty(), "its last tab closed");
    }

    #[test]
    fn next_name_skips_catalog_and_live_names() {
        let mut catalog = SavedWorkspaces::default();
        catalog.ensure(WorkspaceUid::MAIN, "Main", 0, 1, None);
        catalog.ensure(WorkspaceUid::random(), "Workspace 2", 10, 2, None);
        assert_eq!(catalog.next_name(["Workspace 3"].into_iter()), "Workspace 4");
    }

    #[test]
    fn independent_default_names_never_collide_by_uid() {
        let mut catalog = SavedWorkspaces::default();
        let uid_a = WorkspaceUid::random();
        let uid_b = WorkspaceUid::random();
        let host_a = SavedHost::Ssh { host: "host-a".into() };
        let host_b = SavedHost::Ssh { host: "host-b".into() };

        catalog.ingest_host(Some(&host_a), &[info(1, uid_a, "Workspace 2", 100, 2, 100)]);
        catalog.ingest_host(Some(&host_b), &[info(1, uid_b, "Workspace 2", 100, 1, 200)]);
        assert_eq!(catalog.workspaces.len(), 2, "distinct UIDs must stay separate workspaces");
    }
}
