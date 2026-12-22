//! The keys of hosts the user confirmed, in an OpenSSH `known_hosts` file.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use parking_lot::Mutex;
use russh::keys::known_hosts::{known_host_keys_path, learn_known_hosts_path};
use russh::keys::{Algorithm, PublicKey};

use crate::keys::fingerprint;
use crate::{Error, Result};

/// A `known_hosts` file. Clones share it.
#[derive(Debug, Clone)]
pub struct HostKeys {
    path: Arc<PathBuf>,
    /// One writer at a time.
    lock: Arc<Mutex<()>>,
}

/// A saved host key, for a list in the app.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct KnownHost {
    /// As in the file: `host`, or `[host]:port` for another port than 22.
    pub host: String,
    pub algorithm: String,
    pub fingerprint: String,
}

#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Check {
    Known,
    /// Nothing saved for this host.
    Unknown,
    /// Only keys of other types are saved: asking again is right, but the
    /// user should know that this host was confirmed before.
    OtherTypes,
    Changed {
        saved: String,
    },
}

impl HostKeys {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: Arc::new(path.into()), lock: Arc::default() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn saved(&self, host: &str, port: u16) -> Result<Vec<PublicKey>> {
        let keys =
            known_host_keys_path(host, port, &*self.path).map_err(|e| Error::Key(format!("couldn't read the saved host keys: {e}")))?;
        Ok(keys.into_iter().map(|(_, k)| k).collect())
    }

    pub(crate) fn check(&self, host: &str, port: u16, key: &PublicKey) -> Result<Check> {
        let _guard = self.lock.lock();
        let saved = self.saved(host, port)?;
        // Comments don't matter.
        if saved.iter().any(|k| k.key_data() == key.key_data()) {
            return Ok(Check::Known);
        }
        Ok(match saved.iter().find(|k| k.algorithm() == key.algorithm()) {
            Some(k) => Check::Changed { saved: fingerprint(k) },
            None if saved.is_empty() => Check::Unknown,
            None => Check::OtherTypes,
        })
    }

    /// The key types saved for a host: ask it for one of those, so it doesn't
    /// show a key the user never saw.
    pub(crate) fn algorithms(&self, host: &str, port: u16) -> Vec<Algorithm> {
        let _guard = self.lock.lock();
        self.saved(host, port).unwrap_or_default().iter().map(PublicKey::algorithm).collect()
    }

    pub(crate) fn add(&self, host: &str, port: u16, key: &PublicKey) -> Result<()> {
        let _guard = self.lock.lock();
        let key = PublicKey::new(key.key_data().clone(), "");
        learn_known_hosts_path(host, port, &key, &*self.path).map_err(|e| Error::Key(format!("couldn't save the host key: {e}")))
    }

    /// Forget every key of a host (the user decided so after a key change, or
    /// removed the host). Returns whether there was one.
    pub fn forget(&self, host: &str, port: u16) -> Result<bool> {
        let _guard = self.lock.lock();
        let name = entry_name(host, port);
        let text = match std::fs::read_to_string(&*self.path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
            Err(e) => return Err(e.into()),
        };
        let keep: Vec<&str> = text.lines().filter(|l| l.split(' ').next() != Some(name.as_str())).collect();
        if keep.len() == text.lines().count() {
            return Ok(false);
        }
        // Written next to it and moved, so a crash never loses the others.
        let tmp = self.path.with_extension("tmp");
        let mut f = std::fs::File::create(&tmp)?;
        for l in keep {
            writeln!(f, "{l}")?;
        }
        f.sync_all()?;
        std::fs::rename(&tmp, &*self.path)?;
        Ok(true)
    }

    pub fn list(&self) -> Vec<KnownHost> {
        let _guard = self.lock.lock();
        let text = std::fs::read_to_string(&*self.path).unwrap_or_default();
        text.lines()
            .filter_map(|l| {
                let (host, key) = l.split_once(' ')?;
                let key = PublicKey::from_openssh(key.trim()).ok()?;
                Some(KnownHost { host: host.into(), algorithm: key.algorithm().as_str().into(), fingerprint: fingerprint(&key) })
            })
            .collect()
    }
}

fn entry_name(host: &str, port: u16) -> String {
    if port == 22 { host.to_string() } else { format!("[{host}]:{port}") }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{KeyKind, SoftwareKey};

    #[test]
    fn check_add_forget() {
        let dir = tempfile::tempdir().unwrap();
        let keys = HostKeys::new(dir.path().join("known_hosts"));
        let key = |k| SoftwareKey::generate(k, "host comment").unwrap().0.public_key().clone();
        let (a, b, c) = (key(KeyKind::Ed25519), key(KeyKind::Ed25519), key(KeyKind::EcdsaP256));

        assert_eq!(keys.check("box", 22, &a).unwrap(), Check::Unknown);
        keys.add("box", 22, &a).unwrap();
        keys.add("box", 2222, &b).unwrap();
        assert_eq!(keys.check("box", 22, &a).unwrap(), Check::Known);
        assert_eq!(keys.check("box", 2222, &b).unwrap(), Check::Known);
        assert_eq!(keys.check("box", 22, &b).unwrap(), Check::Changed { saved: fingerprint(&a) });
        assert_eq!(keys.check("box", 22, &c).unwrap(), Check::OtherTypes);
        assert_eq!(keys.algorithms("box", 22), [Algorithm::Ed25519]);
        assert_eq!(keys.list().iter().map(|h| h.host.as_str()).collect::<Vec<_>>(), ["box", "[box]:2222"]);

        assert!(keys.forget("box", 22).unwrap());
        assert!(!keys.forget("box", 22).unwrap());
        assert_eq!(keys.check("box", 22, &b).unwrap(), Check::Unknown);
        assert_eq!(keys.check("box", 2222, &b).unwrap(), Check::Known);
    }
}
