//! What the phone says about its network, and how much each host used of it.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

use parking_lot::{Condvar, Mutex};
use serde::{Deserialize, Serialize};

use crate::files;

/// A phone may be wrong about having no network: try anyway after this long.
const TRY_ANYWAY: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq, uniffi::Record)]
pub struct NetworkState {
    pub online: bool,
    /// Data costs something here.
    pub metered: bool,
    pub cellular: bool,
}

pub struct Network {
    /// With a count of the reasons to try again right away.
    state: Mutex<(NetworkState, u64)>,
    news: Condvar,
}

impl Default for Network {
    fn default() -> Self {
        // Until the phone says something: don't stand in the way.
        Self { state: Mutex::new((NetworkState { online: true, metered: false, cellular: false }, 0)), news: Condvar::new() }
    }
}

impl Network {
    pub fn get(&self) -> NetworkState {
        self.state.lock().0
    }

    pub fn set(&self, new: NetworkState) {
        self.state.lock().0 = new;
        self.news.notify_all();
    }

    pub fn metered(&self) -> bool {
        self.get().metered
    }

    /// Whoever waits tries now, or finds that it isn't wanted anymore.
    pub fn nudge(&self) {
        self.state.lock().1 += 1;
        self.news.notify_all();
    }

    /// Connecting without a network only costs battery: wait for one.
    pub fn wait(&self, over: impl Fn() -> bool) {
        let until = Instant::now() + TRY_ANYWAY;
        let mut state = self.state.lock();
        let nudges = state.1;
        while !state.0.online && state.1 == nudges && !over() {
            if self.news.wait_until(&mut state, until).timed_out() {
                return;
            }
        }
    }
}

/// Bytes, without what SSH adds to them.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
#[serde(default)]
pub struct DataUse {
    pub received: u64,
    pub sent: u64,
    /// The part of both that went over the cellular network.
    pub cellular: u64,
    /// Since when it's counted, in Unix seconds.
    pub since: u64,
}

impl DataUse {
    fn and(self, other: Self) -> Self {
        Self {
            received: self.received + other.received,
            sent: self.sent + other.sent,
            cellular: self.cellular + other.cellular,
            since: self.since.min(other.since),
        }
    }
}

/// `usage.json`.
pub struct Usage {
    path: PathBuf,
    hosts: Mutex<(BTreeMap<String, DataUse>, bool)>,
}

impl Usage {
    pub fn load(path: PathBuf) -> Self {
        Self { hosts: Mutex::new((files::load(&path), false)), path }
    }

    pub fn add(&self, host: &str, received: usize, sent: usize, cellular: bool) {
        let mut hosts = self.hosts.lock();
        hosts.1 = true;
        if !hosts.0.contains_key(host) {
            hosts.0.insert(host.to_string(), DataUse { since: crate::now_unix(), ..DataUse::default() });
        }
        if let Some(u) = hosts.0.get_mut(host) {
            u.received += received as u64;
            u.sent += sent as u64;
            u.cellular += if cellular { (received + sent) as u64 } else { 0 };
        }
    }

    /// What went over these ways to one computer.
    pub fn of(&self, ways: &[String]) -> DataUse {
        let hosts = self.hosts.lock();
        ways.iter().filter_map(|w| hosts.0.get(w)).copied().reduce(DataUse::and).unwrap_or_default()
    }

    pub fn forget(&self, host: &str) {
        let mut hosts = self.hosts.lock();
        hosts.1 |= hosts.0.remove(host).is_some();
    }

    pub fn save(&self) {
        let list = {
            let mut hosts = self.hosts.lock();
            if !std::mem::take(&mut hosts.1) {
                return;
            }
            hosts.0.clone()
        };
        if let Err(e) = files::save(&self.path, &list) {
            log::warn!("saving the data use: {e}");
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, Ordering};

    use super::*;

    #[test]
    fn waiting_ends_with_a_network_or_when_nobody_wants_it() {
        let n = Arc::new(Network::default());
        n.wait(|| false);
        let off = NetworkState { online: false, metered: false, cellular: false };
        for end in 0..3 {
            n.set(off);
            let over = Arc::new(AtomicBool::new(false));
            let (n2, over2) = (n.clone(), over.clone());
            let t = std::thread::spawn(move || n2.wait(|| over2.load(Ordering::Acquire)));
            std::thread::sleep(Duration::from_millis(30));
            assert!(!t.is_finished());
            match end {
                0 => n.set(NetworkState { online: true, ..off }),
                1 => n.nudge(),
                _ => {
                    over.store(true, Ordering::Release);
                    n.nudge();
                }
            }
            t.join().unwrap();
        }
    }

    #[test]
    fn data_is_counted_per_host() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("usage.json");
        let u = Usage::load(path.clone());
        u.add("a", 100, 20, false);
        u.add("a", 1, 2, true);
        u.save();
        let u = Usage::load(path);
        let a = u.of(&["a".into()]);
        assert_eq!((a.received, a.sent, a.cellular), (101, 22, 3));
        assert!(a.since > 0);
        u.forget("a");
        assert_eq!(u.of(&["a".into()]), DataUse::default());
    }
}
