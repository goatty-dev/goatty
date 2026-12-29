//! What the next `goatty` reopens (#252): every terminal window that was
//! open when goatty quit, with its tabs on every host, not only this
//! computer's.
//!
//! Each goattyd keeps its workspaces' tabs (#215), but only goatty knows
//! which goattyds a window had tabs on. So each window records here which
//! hosts it has tabs on, in tab order, with the workspace it shows on each
//! and the tab it had active there, its size and the host of its active
//! tab: what's this window's alone and not the workspace's. The next
//! `goatty` (without `--ssh`, `--new` or `--attach`, with
//! `workspace.on_launch` = `reattach`) opens one window per record whose
//! process is gone, connects to each host and joins that workspace there
//! (`AttachMode::Restore`; the most recently active one when it's gone).
//!
//! Like a browser's session restore: closing one window while others stay
//! open forgets it (its workspaces stay on their hosts); closing the last
//! window (quitting) keeps every window that was still open. That counts
//! every goatty process of this user: the last window of one process is
//! recorded as [`WindowRecord::closed`], and only while no other process has a
//! window open, or opens one later. A window whose tabs were all closed or
//! detached has nothing to record.
//!
//! State, not a setting: `$XDG_STATE_HOME/goatty/windows.json`. Several
//! goatty processes share the file: each one rewrites only its own records
//! (by pid, under a lock on `windows.json.lock`), and a record is reopened
//! only once its process is gone. Writes happen off the UI thread; quitting
//! waits (briefly) for the last one. Every write is on the disk before the
//! next one, so a power cut doesn't bring closed windows back.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc;

use goatty_client::Endpoint;
use goatty_proto::{WorkspaceId, WorkspaceUid};
use gpui::{App, Global, WindowId};
use serde::{Deserialize, Serialize};

use super::saved::SavedWindow;
use crate::hosts::HostRef;

/// v1 recorded window layouts from before workspaces; v2 recorded per-host
/// workspaces without a cross-host `WorkspaceUid`. v3 adds `workspace: WorkspaceUid`
/// so reopened windows know their multi-host workspace before connecting.
pub const VERSION: u32 = 3;

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub struct OpenWindows {
    #[serde(default)]
    pub version: u32,
    #[serde(default)]
    pub windows: Vec<WindowRecord>,
}

/// One terminal window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct WindowRecord {
    /// The goatty process that has (or had) it open.
    pub pid: u32,
    /// Which of that process's windows (random).
    pub key: u64,
    /// v3: the multi-host workspace this window shows.
    #[serde(default)]
    pub workspace: WorkspaceUid,
    /// The hosts it has tabs on in this workspace, in the order of their tabs.
    pub hosts: Vec<HostRecord>,
    /// Index into `hosts` of the active tab's host.
    #[serde(default)]
    pub active: usize,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub window: Option<SavedWindow>,
    /// It was closed, as the last window: reopened by the next launch unless
    /// a window opens before that.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub closed: bool,
}

/// A host a window has tabs on: the workspace it shows there, and the tab
/// it had active there (each window has its own).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostRecord {
    pub host: SavedHost,
    pub workspace: WorkspaceId,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub active_tab: Option<u64>,
}

/// A host as [`HostRef`] names it, in the file.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum SavedHost {
    Local,
    Ssh {
        host: String,
    },
    Tailnet {
        dns: String,
        name: String,
    },
    /// A WSL distribution of this computer.
    Wsl {
        distro: String,
    },
}

impl SavedHost {
    /// The host behind `endpoint`, when goatty can connect to it again by
    /// name (`--via` commands and a custom remote goattyd can't). A computer
    /// with several routes is saved as the one that names it.
    pub fn of(endpoint: &Endpoint) -> Option<Self> {
        Self::named(endpoint).map(|h| h.canonical())
    }

    fn named(endpoint: &Endpoint) -> Option<Self> {
        match endpoint {
            Endpoint::Local => Some(SavedHost::Local),
            Endpoint::Ssh(t) if t.remote_daemon.is_none() => Some(SavedHost::Ssh { host: t.host.clone() }),
            Endpoint::Tailnet(t) => Some(SavedHost::Tailnet { dns: t.dns.clone(), name: t.name.clone() }),
            Endpoint::Wsl(t) if t.remote_daemon.is_none() => Some(SavedHost::Wsl { distro: t.host.clone() }),
            _ => None,
        }
    }

    /// The host its computer is known by now (`crate::routes`).
    pub fn canonical(&self) -> Self {
        match crate::routes::canonical(self.host_ref()) {
            HostRef::Local => SavedHost::Local,
            HostRef::Ssh(host) => SavedHost::Ssh { host },
            HostRef::Tailnet { dns, name } => SavedHost::Tailnet { dns, name },
            HostRef::Wsl(distro) => SavedHost::Wsl { distro },
        }
    }

    /// Whether both are the same computer.
    pub fn is(&self, other: &Self) -> bool {
        self == other || self.canonical() == other.canonical()
    }

    pub fn host_ref(&self) -> HostRef {
        match self {
            SavedHost::Local => HostRef::Local,
            SavedHost::Ssh { host } => HostRef::Ssh(host.clone()),
            SavedHost::Tailnet { dns, name } => HostRef::Tailnet { dns: dns.clone(), name: name.clone() },
            SavedHost::Wsl { distro } => HostRef::Wsl(distro.clone()),
        }
    }
}

impl WindowRecord {
    /// Hosts that turned out to be one computer since the record was
    /// written become one host. Reads the computers if nothing did yet.
    fn merge_hosts(self) -> Self {
        if self.hosts.iter().any(|h| matches!(h.host, SavedHost::Ssh { .. } | SavedHost::Tailnet { .. })) {
            crate::routes::load();
        }
        self.merge_by(SavedHost::canonical)
    }

    /// One host for all that `canonical` gives the same name.
    fn merge_by(mut self, canonical: impl Fn(&SavedHost) -> SavedHost) -> Self {
        let active = self.hosts.get(self.active).map(|h| canonical(&h.host));
        let mut hosts: Vec<HostRecord> = Vec::with_capacity(self.hosts.len());
        for mut h in std::mem::take(&mut self.hosts) {
            h.host = canonical(&h.host);
            match hosts.iter_mut().find(|o| o.host == h.host) {
                Some(o) => o.active_tab = o.active_tab.or(h.active_tab),
                None => hosts.push(h),
            }
        }
        self.active = active.and_then(|a| hosts.iter().position(|h| h.host == a)).unwrap_or(0);
        self.hosts = hosts;
        self
    }
}

impl OpenWindows {
    /// The file as it is (a newer or damaged one reads as empty).
    #[cfg(test)]
    pub fn load(path: &Path) -> Self {
        let loaded: Self = std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        if loaded.version != VERSION {
            log::info!("{} has format {} (this goatty reads {VERSION}); ignoring it", path.display(), loaded.version);
            return Self::default();
        }
        loaded
    }

    /// Written to a temporary file and renamed over it (no backups: it's
    /// rewritten on every change of a window's hosts).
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
        goatty_config::store::replace_durably(f, &tmp, path)
    }

    /// Load, change and save the file at `path`, holding the lock that
    /// keeps other goatty processes from doing the same meanwhile.
    fn edit<T>(path: &Path, f: impl FnOnce(&mut Self) -> T) -> std::io::Result<T> {
        let _lock = FileLock::new(path)?;
        // Read once, under the lock: a file that can't be read is never
        // replaced (it'd lose the other processes' windows).
        let (mut file, had_current_file) = match std::fs::read(path) {
            Ok(bytes) => {
                let version = serde_json::from_slice::<serde_json::Value>(&bytes).ok().and_then(|j| j["version"].as_u64());
                if let Some(v) = version.filter(|&v| v > u64::from(VERSION)) {
                    // A newer goatty's file: leave it alone.
                    return Err(std::io::Error::other(format!("{} has format {v}, newer than this goatty's", path.display())));
                }
                // Damaged, or from before workspaces (v1): start over.
                match serde_json::from_slice::<Self>(&bytes).ok().filter(|f| f.version == VERSION) {
                    Some(parsed) => (parsed, true),
                    None => (Self::default(), false),
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Self::default(), false),
            Err(e) => return Err(e),
        };
        let before = file.windows.clone();
        let out = f(&mut file);
        if had_current_file && file.windows == before {
            return Ok(out);
        }
        file.version = VERSION;
        file.save(path)?;
        Ok(out)
    }

    /// Take out the records of processes `alive` says are gone; the rest
    /// stay. Records without hosts are dropped.
    fn take_dead(&mut self, alive: impl Fn(u32) -> bool) -> Vec<WindowRecord> {
        let (dead, live): (Vec<_>, Vec<_>) = std::mem::take(&mut self.windows).into_iter().partition(|w| !alive(w.pid));
        self.windows = live;
        dead.into_iter().filter(|w| !w.hosts.is_empty()).collect()
    }

    /// Reserve the records of processes `alive` says are gone for process
    /// `pid` (they become its records, so no other goatty reopens them, and
    /// they survive if it exits before reopening them). Returns them.
    fn reserve_dead(&mut self, pid: u32, alive: impl Fn(u32) -> bool) -> Vec<WindowRecord> {
        let mut taken = self.take_dead(alive);
        for w in &mut taken {
            w.pid = pid;
            w.closed = false;
        }
        self.windows.extend(taken.iter().cloned());
        taken
    }

    fn keys_of(&self, pid: u32) -> Vec<u64> {
        self.windows.iter().filter(|w| w.pid == pid).map(|w| w.key).collect()
    }

    /// Replace process `pid`'s records with `mine`. A window closed as its
    /// process's last one is only kept while no process has one open.
    fn replace_own(&mut self, pid: u32, mine: impl IntoIterator<Item = WindowRecord>, alive: impl Fn(u32) -> bool) {
        self.version = VERSION;
        self.windows.retain(|w| w.pid != pid);
        let others_open = self.windows.iter().any(|w| !w.closed && alive(w.pid));
        self.windows.extend(mine.into_iter().filter(|w| !w.hosts.is_empty()));
        if others_open || self.windows.iter().any(|w| w.pid == pid && !w.closed) {
            self.windows.retain(|w| !w.closed);
        }
    }
}

/// An exclusive advisory lock on `<path>.lock`, released when dropped.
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

/// The state file for this user. `None` without `$HOME`.
pub fn state_file() -> Option<PathBuf> {
    goatty_config::color_history::state_dir_from(|k| std::env::var(k).ok()).map(|d| d.join("windows.json"))
}

/// Is goatty process `pid` still running?
fn alive(pid: u32) -> bool {
    if pid == std::process::id() {
        return true;
    }
    #[cfg(unix)]
    {
        let Ok(raw) = libc::pid_t::try_from(pid) else { return false };
        // SAFETY: signal 0 sends nothing; kill only checks that the process
        // exists and may be signalled.
        let exists = unsafe { libc::kill(raw, 0) } == 0 || std::io::Error::last_os_error().raw_os_error() == Some(libc::EPERM);
        if !exists {
            return false;
        }
        // A reused pid is some other program.
        if Path::new("/proc/self").exists() {
            return std::fs::read_to_string(format!("/proc/{pid}/comm")).is_ok_and(|comm| comm.trim() == "goatty");
        }
        // No /proc (macOS): ask ps for the program's name.
        std::process::Command::new("ps")
            .args(["-o", "comm=", "-p", &pid.to_string()])
            .output()
            .is_ok_and(|o| String::from_utf8_lossy(&o.stdout).trim().rsplit('/').next() == Some("goatty"))
    }
    #[cfg(windows)]
    {
        use windows_sys::Win32::Foundation::{CloseHandle, FALSE, STILL_ACTIVE};
        use windows_sys::Win32::System::Threading::{
            GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION, QueryFullProcessImageNameW,
        };

        // SAFETY: plain Win32 call; handle is validated and closed before return.
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, FALSE, pid) };
        if handle.is_null() {
            return false;
        }
        let mut exit_code = 0u32;
        // SAFETY: `handle` is open and `exit_code` is a valid out-pointer.
        let still_running = unsafe { GetExitCodeProcess(handle, &raw mut exit_code) } != 0 && exit_code == STILL_ACTIVE as u32;
        let is_goatty = if still_running {
            let mut buf = [0u16; 1024];
            let mut len = buf.len() as u32;
            // SAFETY: `handle` is open and `buf` has space for `len` u16 units.
            if unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &raw mut len) } != 0 && len > 0 {
                let image = String::from_utf16_lossy(&buf[..len as usize]);
                image.rsplit(['\\', '/']).next().is_some_and(|name| name.eq_ignore_ascii_case("goatty.exe"))
            } else {
                false
            }
        } else {
            false
        };
        // SAFETY: `handle` is owned exclusively by this scope.
        unsafe {
            CloseHandle(handle);
        }
        is_goatty
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = pid;
        false
    }
}

/// The windows to reopen at launch: the records of goatty processes that
/// are gone, reserved for this one (so a second `goatty` doesn't reopen
/// them too; each stays in the file until its window records itself).
pub fn take_for_launch() -> Vec<WindowRecord> {
    let Some(path) = state_file() else { return Vec::new() };
    if !path.exists() {
        return Vec::new();
    }
    match OpenWindows::edit(&path, |file| file.reserve_dead(std::process::id(), alive)) {
        Ok(taken) => {
            if !taken.is_empty() {
                log::info!("reopening {} window(s) from the last run", taken.len());
            }
            taken.into_iter().map(WindowRecord::merge_hosts).collect()
        }
        Err(e) => {
            log::warn!("reading {}: {e}", path.display());
            Vec::new()
        }
    }
}

/// Drop the records of goatty processes that are gone, unread: goatty was
/// set not to reopen windows (`workspace.on_launch`), so they'd only pile up.
pub fn forget_dead() {
    let Some(path) = state_file() else { return };
    if path.exists()
        && let Err(e) = OpenWindows::edit(&path, |file| drop(file.take_dead(alive)))
    {
        log::warn!("saving {}: {e}", path.display());
    }
}

/// What the writer thread is asked to do.
enum Write {
    Records(Vec<WindowRecord>),
    /// Answer once everything before it is written.
    Flush(flume::Sender<()>),
}

/// This process's terminal windows and their records.
#[derive(Default)]
pub struct Windows {
    records: HashMap<WindowId, WindowRecord>,
    /// Records of the last run's windows being reopened (by key), written
    /// until their new window records itself.
    reserved: Vec<WindowRecord>,
    /// The terminal windows open now.
    open: Vec<WindowId>,
    /// goatty is quitting: windows closing now stay recorded.
    quitting: bool,
    writer: Option<mpsc::Sender<Write>>,
}

impl Global for Windows {}

impl Windows {
    fn writer(&mut self) -> &mpsc::Sender<Write> {
        self.writer.get_or_insert_with(|| {
            let (tx, rx) = mpsc::channel::<Write>();
            let _ = std::thread::Builder::new().name("reopen-writer".into()).spawn(move || {
                let path = state_file();
                let mut pending: Option<Vec<WindowRecord>> = None;
                while let Ok(first) = rx.recv() {
                    // Only the newest records matter; flushes wait for them.
                    let mut flushes = Vec::new();
                    for w in std::iter::once(first).chain(rx.try_iter()) {
                        match w {
                            Write::Records(r) => pending = Some(r),
                            Write::Flush(done) => flushes.push(done),
                        }
                    }
                    if let (Some(mine), Some(path)) = (pending.take(), &path)
                        && let Err(e) = OpenWindows::edit(path, |file| file.replace_own(std::process::id(), mine, alive))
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

    /// Window `id` closed. True when that changes what's recorded.
    fn close(&mut self, id: WindowId) -> bool {
        if !self.open.contains(&id) {
            return false;
        }
        self.open.retain(|&o| o != id);
        if self.quitting {
            return false;
        }
        if self.open.is_empty() {
            // The last one: the next launch reopens it, unless another
            // goatty has a window open (`OpenWindows::replace_own`).
            return self.records.get_mut(&id).is_some_and(|r| !std::mem::replace(&mut r.closed, true));
        }
        self.records.remove(&id).is_some()
    }

    /// Write this process's records, off the UI thread, in order.
    fn write(&mut self) {
        let mine: Vec<WindowRecord> = self.records.values().chain(self.reserved.iter()).cloned().collect();
        let _ = self.writer().send(Write::Records(mine));
    }
}

/// Before goatty quits (the windows still open stay recorded): wait, at
/// most until GPUI's quit timeout, for the last write.
pub fn init(cx: &mut App) {
    cx.on_app_quit(|cx| {
        let w = cx.default_global::<Windows>();
        w.quitting = true;
        let done = w.writer.as_ref().map(|writer| {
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

/// A terminal window opened.
pub fn window_opened(cx: &mut App, id: WindowId) {
    let w = cx.default_global::<Windows>();
    if !w.open.contains(&id) {
        w.open.push(id);
    }
    // A window that closed as the last one (the settings window kept goatty
    // running) isn't the last one any more.
    let before = w.records.len();
    let open = w.open.clone();
    w.records.retain(|id, _| open.contains(id));
    if w.records.len() != before {
        w.write();
    }
}

/// Window `record` is being reopened: it stays recorded until that window
/// records itself (with the same key).
pub fn reserve(cx: &mut App, record: WindowRecord) {
    let w = cx.default_global::<Windows>();
    w.reserved.retain(|r| r.key != record.key);
    w.reserved.push(record);
}

/// Window `id` (record key `key`) has tabs on these hosts now (`None`: none
/// it could reopen). Written when it changed.
pub fn update(cx: &mut App, id: WindowId, key: u64, record: Option<WindowRecord>) {
    let w = cx.default_global::<Windows>();
    if w.quitting || !w.open.contains(&id) {
        return;
    }
    let reserved = w.reserved.len();
    w.reserved.retain(|r| r.key != key);
    let changed = w.reserved.len() != reserved;
    let changed = changed
        | match record {
            Some(r) => w.records.insert(id, r.clone()).as_ref() != Some(&r),
            None => w.records.remove(&id).is_some(),
        };
    if changed {
        w.write();
    }
}

/// Terminal window `id` closed: forgotten unless it was the last one of any
/// goatty (then goatty either quits or enters warm standby, and the next
/// launch reopens it).
pub fn window_closed(cx: &mut App, id: WindowId) {
    if !cx.has_global::<Windows>() {
        return;
    }
    let w = cx.global_mut::<Windows>();
    if w.close(id) {
        w.write();
    }
}

/// The writer of this process, for [`wait_written`].
static WRITER: std::sync::Mutex<Option<mpsc::Sender<Write>>> = std::sync::Mutex::new(None);

/// The app is over: wait for the last write. GPUI gives quitting less time
/// than a busy disk may need, and the old file would bring back windows that
/// were closed.
pub fn wait_written() {
    let writer = WRITER.lock().ok().and_then(|mut w| w.take());
    if let Some(writer) = writer {
        let (tx, rx) = flume::bounded(1);
        if writer.send(Write::Flush(tx)).is_ok() {
            let _ = rx.recv_timeout(std::time::Duration::from_secs(3));
        }
    }
}

/// The keys of this process's windows the file still has: another goatty
/// opening a window drops the one closed here last. `None` when the file
/// can't tell. Reads the file, so not on the UI thread.
pub fn recorded_keys() -> Option<Vec<u64>> {
    let file: OpenWindows = serde_json::from_slice(&std::fs::read(state_file()?).ok()?).ok()?;
    (file.version == VERSION).then(|| file.keys_of(std::process::id()))
}

/// Whether this process has no window open that it would reopen (one of
/// `goatty -e` isn't).
pub fn none_open(cx: &App) -> bool {
    cx.try_global::<Windows>().is_none_or(|w| w.open.is_empty())
}

/// Take the saved record(s) of the last closed window(s) while this process
/// is in zero-window warm standby, moving them to `reserved` until the
/// reopened window records itself. `recorded`: [`recorded_keys`].
pub fn take_standby_records(cx: &mut App, recorded: Option<&[u64]>) -> Vec<WindowRecord> {
    let Some(w) = cx.try_global::<Windows>() else { return Vec::new() };
    if !w.open.is_empty() {
        return Vec::new();
    }
    let w = cx.global_mut::<Windows>();
    let records: Vec<WindowRecord> = w
        .records
        .drain()
        .map(|(_, r)| WindowRecord { closed: false, ..r })
        .filter(|r| !r.hosts.is_empty() && recorded.is_none_or(|keys| keys.contains(&r.key)))
        .collect();
    if !records.is_empty() {
        for r in &records {
            w.reserved.retain(|e| e.key != r.key);
            w.reserved.push(r.clone());
        }
    }
    records.into_iter().map(WindowRecord::merge_hosts).collect()
}

/// A record's process key: random per window.
pub fn new_key() -> u64 {
    super::saved::new_id()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rec(pid: u32, hosts: &[(SavedHost, WorkspaceId)]) -> WindowRecord {
        WindowRecord {
            pid,
            key: pid as u64 * 10,
            workspace: WorkspaceUid::MAIN,
            hosts: hosts.iter().map(|(h, w)| HostRecord { host: h.clone(), workspace: *w, active_tab: None }).collect(),
            active: 0,
            window: None,
            closed: false,
        }
    }

    fn pids(file: &OpenWindows) -> Vec<u32> {
        file.windows.iter().map(|w| w.pid).collect()
    }

    fn closed(pid: u32) -> WindowRecord {
        WindowRecord { closed: true, ..rec(pid, &[(SavedHost::Local, 1)]) }
    }

    #[test]
    fn a_window_closed_while_another_goatty_has_one_open_is_forgotten() {
        let open = |pid| rec(pid, &[(SavedHost::Local, 1)]);
        let mut file = OpenWindows::default();
        file.replace_own(1, [open(1)], |_| true);
        file.replace_own(2, [open(2)], |_| true);
        // Process 1's last window closes while process 2 has one.
        file.replace_own(1, [closed(1)], |_| true);
        assert_eq!(pids(&file), [2]);
        // The power goes: only 2's window comes back.
        assert_eq!(file.reserve_dead(3, |_| false).len(), 1);
    }

    #[test]
    fn the_last_window_closed_comes_back_unless_one_opens_first() {
        let open = |pid| rec(pid, &[(SavedHost::Local, 1)]);
        let mut file = OpenWindows::default();
        file.replace_own(1, [open(1)], |_| true);
        file.replace_own(1, [closed(1)], |_| true);
        let taken = file.clone().reserve_dead(2, |_| false);
        assert_eq!(taken.len(), 1);
        assert!(!taken[0].closed, "it's open again");
        // A window of another process, whether 1 is in standby or gone.
        for one_runs in [true, false] {
            let mut file = file.clone();
            file.replace_own(2, [open(2)], |pid| pid == 2 || one_runs);
            assert_eq!(pids(&file), [2]);
            assert!(file.keys_of(1).is_empty(), "standby doesn't reopen it");
        }
        // Another one's closed window isn't an open one, and the windows of
        // a goatty that quit with them open aren't either.
        file.replace_own(2, [closed(2)], |_| true);
        assert_eq!(pids(&file), [1, 2]);
        let mut file = OpenWindows::default();
        file.replace_own(1, [open(1)], |_| true);
        file.replace_own(2, [closed(2)], |pid| pid == 2);
        assert_eq!(pids(&file), [1, 2]);
    }

    #[test]
    fn closing_windows_of_one_process() {
        let (a, b) = (WindowId::from(1), WindowId::from(2));
        let mut w = Windows { open: vec![a, b], ..Default::default() };
        w.records.insert(a, rec(1, &[(SavedHost::Local, 1)]));
        w.records.insert(b, rec(1, &[(SavedHost::Local, 1)]));
        assert!(w.close(a));
        assert!(!w.records.contains_key(&a), "others stay open: forgotten");
        assert!(!w.records[&b].closed);
        assert!(w.close(b));
        assert!(w.records[&b].closed, "the last one");
        assert!(!w.close(b));
        // Quitting closes windows that stay recorded as open.
        let mut w = Windows { open: vec![a], quitting: true, ..Default::default() };
        w.records.insert(a, rec(1, &[(SavedHost::Local, 1)]));
        assert!(!w.close(a));
        assert!(!w.records[&a].closed);
    }

    #[test]
    fn json_format() {
        let mut r = rec(7, &[(SavedHost::Local, 1), (SavedHost::Ssh { host: "prod".into() }, 2)]);
        r.hosts.push(HostRecord {
            host: SavedHost::Tailnet { dns: "pi.ts.net".into(), name: "pi".into() },
            workspace: 3,
            active_tab: Some(9),
        });
        r.active = 1;
        let file = OpenWindows { version: VERSION, windows: vec![r] };
        let json = serde_json::to_string(&file).unwrap();
        assert!(json.contains(r#"{"host":{"kind":"ssh","host":"prod"},"workspace":2}"#), "{json}");
        assert!(json.contains(r#""workspace":3,"active_tab":9"#), "{json}");
        assert!(!json.contains("closed"), "{json}");
        assert!(json.contains(r#"{"kind":"local"}"#) && json.contains(r#""kind":"tailnet","dns":"pi.ts.net","name":"pi""#), "{json}");
        assert_eq!(serde_json::from_str::<OpenWindows>(&json).unwrap(), file);
    }

    #[test]
    fn processes_keep_their_own_records_and_dead_ones_are_taken_once() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/windows.json");
        let mut file = OpenWindows::load(&path);
        assert_eq!(file, OpenWindows::default());
        file.replace_own(1, [rec(1, &[(SavedHost::Local, 5)]), rec(1, &[])], |_| true);
        file.replace_own(2, [rec(2, &[(SavedHost::Ssh { host: "box".into() }, 6)])], |_| true);
        file.save(&path).unwrap();
        let mut file = OpenWindows::load(&path);
        assert_eq!(file.windows.len(), 2, "a window without hosts isn't recorded");
        // Process 1 updates its windows; 2's stay.
        file.replace_own(1, [rec(1, &[(SavedHost::Local, 8)])], |_| true);
        assert_eq!(file.windows.iter().map(|w| (w.pid, w.hosts[0].workspace)).collect::<Vec<_>>(), [(2, 6), (1, 8)]);
        // Process 2 is still running: only 1's window is reopened, by 3,
        // which holds it now (so nobody else reopens it, and it's kept if 3
        // exits before its window records itself).
        let taken = file.reserve_dead(3, |pid| pid == 2 || pid == 3);
        assert_eq!(taken.iter().map(|w| (w.pid, w.key)).collect::<Vec<_>>(), [(3, 10)]);
        assert_eq!(file.windows.iter().map(|w| w.pid).collect::<Vec<_>>(), [2, 3]);
        assert!(file.reserve_dead(4, |pid| pid == 2 || pid == 3).is_empty());
        assert_eq!(file.reserve_dead(4, |pid| pid == 2).len(), 1, "3 exited first");
        assert!(file.take_dead(|_| true).is_empty());
    }

    #[test]
    fn hosts_that_are_one_computer_become_one() {
        let ssh = |h: &str| SavedHost::Ssh { host: h.into() };
        let mut r = rec(1, &[(SavedHost::Local, 1), (ssh("lan"), 2), (ssh("other"), 3), (ssh("box"), 4)]);
        r.hosts[3].active_tab = Some(9);
        r.active = 3;
        let merged = r.merge_by(|h| if *h == ssh("lan") { ssh("box") } else { h.clone() });
        let hosts: Vec<_> = merged.hosts.iter().map(|h| (h.host.clone(), h.workspace, h.active_tab)).collect();
        assert_eq!(hosts, [(SavedHost::Local, 1, None), (ssh("box"), 2, Some(9)), (ssh("other"), 3, None)]);
        assert_eq!(merged.active, 1);
    }

    #[test]
    fn unreadable_or_newer_files_are_ignored() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("windows.json");
        std::fs::write(&path, "garbage").unwrap();
        assert_eq!(OpenWindows::load(&path), OpenWindows::default());
        std::fs::write(&path, r#"{"version":99,"windows":[{"pid":1,"key":1,"hosts":[{"host":{"kind":"local"},"workspace":1}]}]}"#).unwrap();
        assert_eq!(OpenWindows::load(&path), OpenWindows::default());
        // ... and not overwritten.
        assert!(OpenWindows::edit(&path, |f| f.replace_own(1, [], |_| true)).is_err());
        assert!(std::fs::read_to_string(&path).unwrap().contains(r#""version":99"#));
        // A file from before workspaces (window layouts) is dropped.
        std::fs::write(&path, r#"{"version":1,"windows":[{"pid":1,"key":1,"hosts":[{"host":{"kind":"local"},"layout":1}]}]}"#).unwrap();
        assert_eq!(OpenWindows::load(&path), OpenWindows::default());
        assert!(OpenWindows::edit(&path, |f| f.take_dead(|_| false)).unwrap().is_empty());
    }

    #[test]
    fn hosts_from_endpoints() {
        assert_eq!(SavedHost::of(&Endpoint::Local), Some(SavedHost::Local));
        let mut t = goatty_client::SshTarget::new("prod");
        assert_eq!(SavedHost::of(&Endpoint::Ssh(t.clone())), Some(SavedHost::Ssh { host: "prod".into() }));
        assert_eq!(SavedHost::Ssh { host: "prod".into() }.host_ref(), HostRef::Ssh("prod".into()));
        let wsl = SavedHost::of(&Endpoint::wsl("Ubuntu", None)).unwrap();
        assert_eq!(wsl.host_ref(), HostRef::Wsl("Ubuntu".into()));
        assert_eq!(serde_json::to_string(&wsl).unwrap(), r#"{"kind":"wsl","distro":"Ubuntu"}"#);
        t.remote_daemon = Some("/opt/goattyd".into());
        assert_eq!(SavedHost::of(&Endpoint::Ssh(t)), None);
        assert!(alive(std::process::id()));
    }

    #[test]
    fn edit_skips_write_when_unchanged() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("windows.json");
        let file = OpenWindows { version: VERSION, windows: vec![rec(std::process::id(), &[(SavedHost::Local, 1)])] };
        file.save(&path).unwrap();
        // Set mtime into the past so any rewrite changes it observably.
        let past = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(past).unwrap();

        let taken = OpenWindows::edit(&path, |f| f.reserve_dead(std::process::id(), |_| true)).unwrap();
        assert!(taken.is_empty());
        assert_eq!(std::fs::metadata(&path).unwrap().modified().unwrap(), past, "unchanged file must not be rewritten");
    }
}
