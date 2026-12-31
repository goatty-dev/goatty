//! The keys of hosts the user confirmed, in an OpenSSH `known_hosts` file.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use data_encoding::BASE64;
use hmac::{Hmac, KeyInit, Mac};
use parking_lot::Mutex;
use russh::keys::{Algorithm, PublicKey};
use sha1::Sha1;

use crate::config::wild;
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
    /// An imported file says never to trust this key again.
    Revoked,
}

/// What [`HostKeys::import`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Imported {
    pub added: u32,
    /// Were saved already.
    pub known: u32,
    /// Another key is saved for these: left as it was.
    pub conflicts: Vec<KnownHost>,
    /// Certificate authorities, patterns for many hosts, unreadable lines.
    pub skipped: u32,
}

/// A line of a `known_hosts` file with a key.
struct Entry<'a> {
    marker: Option<&'a str>,
    /// Names separated by commas, or one hashed name.
    hosts: &'a str,
    key: Result<PublicKey>,
}

fn entry(line: &str) -> Option<Entry<'_>> {
    let line = line.trim();
    if line.is_empty() || line.starts_with('#') {
        return None;
    }
    let mut words = line.split_ascii_whitespace();
    let mut hosts = words.next()?;
    let marker = hosts.strip_prefix('@');
    if marker.is_some() {
        hosts = words.next()?;
    }
    // Without the comment: it can be anything.
    let key = [words.next().unwrap_or_default(), words.next().unwrap_or_default()].join(" ");
    Some(Entry { marker, hosts, key: PublicKey::from_openssh(&key).map_err(|e| Error::Key(e.to_string())) })
}

/// Whether `name` (`host` or `[host]:port`) is among an entry's hosts.
fn names(hosts: &str, name: &str) -> bool {
    let mut found = false;
    for h in hosts.split(',') {
        if let Some(hashed) = h.strip_prefix("|1|") {
            let is = || {
                let (salt, hash) = hashed.split_once('|')?;
                let (salt, hash) = (BASE64.decode(salt.as_bytes()).ok()?, BASE64.decode(hash.as_bytes()).ok()?);
                Hmac::<Sha1>::new_from_slice(&salt).ok()?.chain_update(name).verify_slice(&hash).ok()
            };
            found |= is().is_some();
        } else {
            found |= h.eq_ignore_ascii_case(name);
        }
    }
    found
}

/// [`names`] for `@revoked`, where patterns count too: `*.corp`, `!box.corp`.
fn covers(hosts: &str, name: &str) -> bool {
    let mut found = false;
    for h in hosts.split(',') {
        match h.strip_prefix('!') {
            Some(not) if wild(not, name) => return false,
            Some(_) => {}
            None => found |= names(h, name) || wild(h, name),
        }
    }
    found
}

/// A name as it's written into the file. Host names ignore case, hashes don't.
fn lower(name: &str) -> String {
    if name.starts_with("|1|") { name.to_string() } else { name.to_ascii_lowercase() }
}

impl HostKeys {
    pub fn new(path: impl Into<PathBuf>) -> Self {
        Self { path: Arc::new(path.into()), lock: Arc::default() }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }

    fn read(&self) -> Result<String> {
        match std::fs::read_to_string(&*self.path) {
            Ok(t) => Ok(t),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(String::new()),
            // Never as if nothing were known: then every key would be new.
            Err(e) => Err(Error::Key(format!("couldn't read the saved host keys: {e}"))),
        }
    }

    /// Next to it and then moved, so a crash never loses what was there.
    fn write<'a>(&self, lines: impl Iterator<Item = &'a str>) -> Result<()> {
        if let Some(dir) = self.path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let tmp = self.path.with_extension("tmp");
        let mut f = std::io::BufWriter::new(std::fs::File::create(&tmp)?);
        for l in lines {
            writeln!(f, "{l}")?;
        }
        f.into_inner().map_err(|e| e.into_error())?.sync_all()?;
        std::fs::rename(&tmp, &*self.path)?;
        Ok(())
    }

    fn saved(&self, host: &str, port: u16) -> Result<Vec<PublicKey>> {
        let name = entry_name(host, port);
        let text = self.read()?;
        Ok(text.lines().filter_map(entry).filter(|e| e.marker.is_none() && names(e.hosts, &name)).filter_map(|e| e.key.ok()).collect())
    }

    pub(crate) fn check(&self, host: &str, port: u16, key: &PublicKey) -> Result<Check> {
        let _guard = self.lock.lock();
        let name = entry_name(host, port);
        let revoked = |e: &Entry<'_>| {
            e.marker == Some("revoked") && covers(e.hosts, &name) && e.key.as_ref().is_ok_and(|k| k.key_data() == key.key_data())
        };
        if self.read()?.lines().filter_map(entry).any(|e| revoked(&e)) {
            return Ok(Check::Revoked);
        }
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

    /// Whether a key is saved for this host.
    pub fn knows(&self, host: &str, port: u16) -> bool {
        let _guard = self.lock.lock();
        self.saved(host, port).is_ok_and(|k| !k.is_empty())
    }

    /// Whether the SSH server at the other end of `stream` has a key that's
    /// saved for this host, so both are one computer. Nobody logs in. Blocks.
    pub fn is_at(&self, host: &str, port: u16, stream: std::net::TcpStream) -> bool {
        let saved = {
            let _guard = self.lock.lock();
            self.saved(host, port).unwrap_or_default()
        };
        !saved.is_empty() && crate::login::shows_one_of(saved, stream)
    }

    /// The key types saved for a host: ask it for one of those, so it doesn't
    /// show a key the user never saw.
    pub(crate) fn algorithms(&self, host: &str, port: u16) -> Vec<Algorithm> {
        let _guard = self.lock.lock();
        self.saved(host, port).unwrap_or_default().iter().map(PublicKey::algorithm).collect()
    }

    pub(crate) fn add(&self, host: &str, port: u16, key: &PublicKey) -> Result<()> {
        let _guard = self.lock.lock();
        let line = own_line(&entry_name(host, port), key)?;
        let text = self.read()?;
        self.write(text.lines().chain([line.as_str()])).map_err(|e| Error::Key(format!("couldn't save the host key: {e}")))
    }

    /// Forget every key of a host (the user decided so after a key change, or
    /// removed the host). Returns whether there was one.
    pub fn forget(&self, host: &str, port: u16) -> Result<bool> {
        let _guard = self.lock.lock();
        let name = entry_name(host, port);
        let text = self.read()?;
        let mut found = false;
        let mut keep = Vec::new();
        for l in text.lines() {
            match entry(l).filter(|e| e.marker.is_none() && names(e.hosts, &name)) {
                None => keep.push(l.to_string()),
                Some(e) => {
                    found = true;
                    // An imported line can be for other names too.
                    let others: Vec<&str> = e.hosts.split(',').filter(|h| !names(h, &name)).collect();
                    if let (false, Ok(key)) = (others.is_empty(), &e.key) {
                        keep.push(own_line(&others.join(","), key)?);
                    }
                }
            }
        }
        if found {
            self.write(keep.iter().map(String::as_str))?;
        }
        Ok(found)
    }

    /// Forget one line of [`Self::list`].
    pub fn remove(&self, hosts: &str, key: &str) -> Result<()> {
        let _guard = self.lock.lock();
        let text = self.read()?;
        let is = |l: &str| entry(l).is_some_and(|e| e.marker.is_none() && e.hosts == hosts && e.key.is_ok_and(|k| fingerprint(&k) == key));
        self.write(text.lines().filter(|l| !is(l)))
    }

    pub fn list(&self) -> Vec<KnownHost> {
        let _guard = self.lock.lock();
        self.read()
            .unwrap_or_default()
            .lines()
            .filter_map(entry)
            .filter(|e| e.marker.is_none())
            .filter_map(|e| Some(known(e.hosts, &e.key.ok()?)))
            .collect()
    }

    /// The file itself, as `ssh` on a computer reads it.
    pub fn export(&self) -> Result<String> {
        let _guard = self.lock.lock();
        self.read()
    }

    /// Add the hosts of another `known_hosts` file. What is saved here wins:
    /// a file from anywhere must not replace a key the user confirmed.
    pub fn import(&self, text: &str) -> Result<Imported> {
        let _guard = self.lock.lock();
        let ours = self.read()?;
        // Grows by what is taken over: the file may contradict itself.
        let mut ours: Vec<Entry<'_>> = ours.lines().filter_map(entry).filter(|e| e.key.is_ok()).collect();
        let key_of = |e: &Entry<'_>| e.key.as_ref().ok().map(|k| k.key_data().clone());
        let mut done = Imported::default();
        let mut new: Vec<String> = Vec::new();
        for e in text.trim_start_matches('\u{feff}').lines().filter_map(entry) {
            let Ok(key) = &e.key else {
                done.skipped += 1;
                continue;
            };
            if e.marker == Some("revoked") {
                if ours.iter().any(|o| o.marker == e.marker && key_of(o) == key_of(&e) && o.hosts.eq_ignore_ascii_case(e.hosts)) {
                    done.known += 1
                } else {
                    let hosts: Vec<String> = e.hosts.split(',').map(lower).collect();
                    done.added += 1;
                    new.push(format!("@revoked {}", own_line(&hosts.join(","), key)?));
                    ours.push(e);
                }
                continue;
            }
            if e.marker.is_some() || e.hosts.contains(['*', '?', '!']) {
                done.skipped += 1;
                continue;
            }
            let same = |o: &&Entry<'_>, name: &str| {
                // A hashed name shows only whether it's one of ours.
                o.marker.is_none()
                    && if name.starts_with("|1|") { o.hosts.split(',').any(|h| h == name || names(name, h)) } else { names(o.hosts, name) }
            };
            let mut add = Vec::new();
            for name in e.hosts.split(',') {
                let name = lower(name);
                let mut saved = ours.iter().filter(|o| same(o, &name)).filter_map(|o| o.key.as_ref().ok()).peekable();
                let some = saved.peek().is_some();
                let (mut known_already, mut conflict) = (false, false);
                for k in saved {
                    known_already |= k.key_data() == key.key_data();
                    conflict |= k.algorithm() == key.algorithm() && k.key_data() != key.key_data();
                }
                if known_already {
                    done.known += 1;
                } else if some && conflict {
                    done.conflicts.push(known(&name, key));
                } else {
                    add.push(name);
                }
            }
            if !add.is_empty() {
                done.added += add.len() as u32;
                new.push(own_line(&add.join(","), key)?);
                ours.push(e);
            }
        }
        if !new.is_empty() {
            let text = self.read()?;
            self.write(text.lines().chain(new.iter().map(String::as_str)))?;
        }
        Ok(done)
    }
}

fn known(host: &str, key: &PublicKey) -> KnownHost {
    KnownHost { host: host.into(), algorithm: key.algorithm().as_str().into(), fingerprint: fingerprint(key) }
}

/// A line for the file, without the key's comment.
fn own_line(hosts: &str, key: &PublicKey) -> Result<String> {
    let key = PublicKey::new(key.key_data().clone(), "").to_openssh().map_err(|e| Error::Key(e.to_string()))?;
    Ok(format!("{hosts} {}", key.trim()))
}

/// As people write a host, to how its key is saved: names ignore case, and
/// brackets are only around IPv6 addresses to set the port apart.
pub fn tidy(host: &str) -> String {
    host.trim().trim_start_matches('[').trim_end_matches(']').to_ascii_lowercase()
}

fn entry_name(host: &str, port: u16) -> String {
    let host = tidy(host);
    if port == 22 { host } else { format!("[{host}]:{port}") }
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

    #[test]
    fn import_and_export() {
        let dir = tempfile::tempdir().unwrap();
        let keys = HostKeys::new(dir.path().join("new/known_hosts"));
        let key = |k| SoftwareKey::generate(k, "c").unwrap().0.public_key().clone();
        let (a, b, c, d) = (key(KeyKind::Ed25519), key(KeyKind::Ed25519), key(KeyKind::Ed25519), key(KeyKind::EcdsaP256));
        let text = |k: &PublicKey| k.to_openssh().unwrap();
        keys.add("box", 22, &a).unwrap();

        // `ssh-keygen -H` of "nas", as OpenSSH writes it.
        let mut mac = Hmac::<Sha1>::new_from_slice(b"01234567890123456789").unwrap();
        mac.update(b"nas");
        let hashed = format!("|1|{}|{}", BASE64.encode(b"01234567890123456789"), BASE64.encode(&mac.finalize().into_bytes()));
        let file = format!(
            "# comment\r\n\nBox,10.0.0.5 {} me@pc\nbox {}\n[web]:2222\t{}\n{hashed} {}\n@cert-authority *.corp {}\n*.lan {}\n@revoked * {}\nbroken ssh-ed25519 AAAA\n",
            text(&a),
            text(&b),
            text(&b),
            text(&c),
            text(&a),
            text(&a),
            text(&d)
        );
        let done = keys.import(&file).unwrap();
        assert_eq!((done.added, done.known, done.skipped), (4, 1, 3), "{done:?}");
        assert_eq!(done.conflicts, [known("box", &b)]);
        assert_eq!(keys.check("box", 22, &a).unwrap(), Check::Known);
        assert!(matches!(keys.check("box", 22, &b).unwrap(), Check::Changed { .. }), "a file can't replace a confirmed key");
        assert_eq!(keys.check("10.0.0.5", 22, &a).unwrap(), Check::Known);
        assert_eq!(keys.check("web", 2222, &b).unwrap(), Check::Known);
        assert_eq!(keys.check("nas", 22, &c).unwrap(), Check::Known);
        assert_eq!(keys.check("other", 22, &d).unwrap(), Check::Revoked);

        // Again: nothing new. And what we export, another phone can read.
        let again = keys.import(&file).unwrap();
        assert_eq!((again.added, again.known), (0, 5), "{again:?}");
        let other = HostKeys::new(dir.path().join("other"));
        assert_eq!(other.import(&keys.export().unwrap()).unwrap().added, 5);
        assert_eq!(other.check("nas", 22, &c).unwrap(), Check::Known);

        assert!(keys.forget("nas", 22).unwrap());
        assert_eq!(keys.check("nas", 22, &c).unwrap(), Check::Unknown);
    }

    #[test]
    fn revoked_keys_and_contradictions() {
        let dir = tempfile::tempdir().unwrap();
        let keys = HostKeys::new(dir.path().join("known_hosts"));
        let key = || SoftwareKey::generate(KeyKind::Ed25519, "").unwrap().0.public_key().clone();
        let (a, b, c) = (key(), key(), key());
        let text = |k: &PublicKey| k.to_openssh().unwrap();
        let mut mac = Hmac::<Sha1>::new_from_slice(b"01234567890123456789").unwrap();
        mac.update(b"nas");
        let hashed = format!("|1|{}|{}", BASE64.encode(b"01234567890123456789"), BASE64.encode(&mac.finalize().into_bytes()));

        // For one hashed name, then for a pattern, then everywhere.
        keys.import(&format!("@revoked {hashed} {}\n@revoked *.corp,!ok.corp {}", text(&a), text(&b))).unwrap();
        assert_eq!(keys.check("nas", 22, &a).unwrap(), Check::Revoked);
        assert_eq!(keys.check("box.corp", 22, &b).unwrap(), Check::Revoked);
        assert_eq!(keys.check("ok.corp", 22, &b).unwrap(), Check::Unknown);
        assert_eq!(keys.check("box", 22, &a).unwrap(), Check::Unknown);
        assert_eq!(keys.import(&format!("@revoked * {}", text(&a))).unwrap().added, 1);
        assert_eq!(keys.check("box", 22, &a).unwrap(), Check::Revoked);

        // Two keys for one host in the same file: only the first counts.
        let done = keys.import(&format!("web {}\nweb {}\nweb {}", text(&b), text(&c), text(&b))).unwrap();
        assert_eq!((done.added, done.known, done.conflicts.len()), (1, 1, 1), "{done:?}");
        assert!(matches!(keys.check("web", 22, &c).unwrap(), Check::Changed { .. }));

        // However the address is written.
        keys.add("::1", 2222, &c).unwrap();
        assert!(keys.forget("[::1]", 2222).unwrap() && keys.forget("WEB", 22).unwrap());

        keys.add("one", 22, &c).unwrap();
        keys.add("two", 22, &c).unwrap();
        let one = keys.list().remove(0);
        keys.remove(&one.host, &one.fingerprint).unwrap();
        assert_eq!(keys.list().iter().map(|k| k.host.as_str()).collect::<Vec<_>>(), ["two"]);
    }

    #[test]
    fn forgetting_one_name_keeps_the_others_of_its_line() {
        let dir = tempfile::tempdir().unwrap();
        let keys = HostKeys::new(dir.path().join("known_hosts"));
        let a = SoftwareKey::generate(KeyKind::Ed25519, "").unwrap().0.public_key().clone();
        keys.import(&format!("box,10.0.0.5 {}", a.to_openssh().unwrap())).unwrap();
        assert!(keys.forget("box", 22).unwrap());
        assert_eq!(keys.check("box", 22, &a).unwrap(), Check::Unknown);
        assert_eq!(keys.check("10.0.0.5", 22, &a).unwrap(), Check::Known);
    }

    #[test]
    fn an_unreadable_file_is_an_error() {
        let dir = tempfile::tempdir().unwrap();
        let keys = HostKeys::new(dir.path());
        let a = SoftwareKey::generate(KeyKind::Ed25519, "").unwrap().0.public_key().clone();
        assert!(keys.check("box", 22, &a).is_err(), "not: a host nobody has seen");
    }
}
