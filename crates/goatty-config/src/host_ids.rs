//! Which goattyd each SSH host led to, so goatty can tell that several of
//! the user's hosts are ways to the same one: its host key (the device key
//! tailnet pairing pins too), learned whenever goatty is connected.
//!
//! State, not a setting: `$XDG_STATE_HOME/goatty/host-ids.json`. Loading
//! never fails; a missing or damaged file means nothing was learned.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

/// Where an SSH host led.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SshId {
    /// The goattyd's host key.
    pub key: String,
    /// The address ssh connected to at the time. The key counts only while
    /// the host still means that address in the ssh configuration.
    pub target: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct HostIds {
    /// By what ssh is given.
    #[serde(default)]
    pub ssh: BTreeMap<String, SshId>,
    /// The user each goattyd runs as, by its host key.
    #[serde(default)]
    pub users: BTreeMap<String, String>,
    /// SSH addresses (port 22) that are a paired computer's, by its goattyd's
    /// host key: both show the same SSH host key.
    #[serde(default)]
    pub addresses: BTreeMap<String, String>,
}

impl HostIds {
    pub fn load(path: &Path) -> Self {
        std::fs::read(path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let mut text = serde_json::to_string_pretty(self).map_err(std::io::Error::other)?;
        text.push('\n');
        crate::store::write_text(path, &text).map(drop)
    }

    /// The goattyd `host` led to, if it still means `target`.
    pub fn key(&self, host: &str, target: &str) -> Option<&str> {
        self.ssh.get(host).filter(|id| id.target == target).map(|id| id.key.as_str())
    }
}

/// The state file for this user. `None` without `$HOME`.
pub fn state_file() -> Option<PathBuf> {
    crate::color_history::state_dir_from(|k| std::env::var(k).ok()).map(|d| d.join("host-ids.json"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_key_counts_for_the_address_it_was_learned_at() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("state/host-ids.json");
        let mut ids = HostIds::load(&path);
        assert_eq!(ids, HostIds::default());
        ids.ssh.insert("box".into(), SshId { key: "k1".into(), target: "me@10.0.0.5:22".into() });
        ids.users.insert("k1".into(), "me".into());
        ids.save(&path).unwrap();
        let ids = HostIds::load(&path);
        assert_eq!(ids.key("box", "me@10.0.0.5:22"), Some("k1"));
        assert_eq!(ids.key("box", "me@10.0.0.6:22"), None);
        assert_eq!(ids.key("pi", "me@10.0.0.5:22"), None);
        std::fs::write(&path, "garbage").unwrap();
        assert_eq!(HostIds::load(&path), HostIds::default());
    }
}
