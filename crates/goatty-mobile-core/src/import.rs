//! Taking over what a computer already has: hosts from `~/.ssh/config` and
//! host keys from `known_hosts`.

use std::collections::HashMap;

use goatty_ssh::{Config, ConfigHost, Skipped};

use crate::CoreError;
use crate::hosts::{self, Host, Hosts, Way};
use crate::keys::SshKey;

/// A host in a configuration file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FoundHost {
    /// Its name there.
    pub alias: String,
    pub address: String,
    pub port: u16,
    pub user: Option<String>,
    /// The names of the hosts on the way, the first one first.
    pub jumps: Vec<String>,
    /// The file name of its key on that computer.
    pub key_file: Option<String>,
    /// Runs on connect.
    pub command: Option<String>,
    /// Programs there may ask for the phone's keys.
    pub forward_agent: bool,
    /// It, or a jump host on its way, doesn't say which user.
    pub needs_user: bool,
    /// The app has this host already.
    pub known: bool,
    /// What the app can't take over, in the file's words.
    pub ignored: Vec<String>,
}

/// What a configuration file has.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct FoundHosts {
    pub hosts: Vec<FoundHost>,
    /// Other files it includes, whose hosts aren't here.
    pub includes: Vec<String>,
    /// Conditions (`Match`) that weren't looked at.
    pub conditions: u32,
}

/// Which key stands for a key file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KeyChoice {
    pub file: String,
    /// An [`SshKey`]'s id.
    pub key: String,
}

/// A host key on file.
#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct KnownHostKey {
    /// `host` or `[host]:port`. A name the file keeps secret starts with `|1|`.
    pub host: String,
    pub algorithm: String,
    pub fingerprint: String,
}

#[derive(Debug, Clone, PartialEq, Eq, uniffi::Record)]
pub struct ImportedHostKeys {
    pub added: u32,
    /// They were here already.
    pub known: u32,
    /// Another key is saved for these. The saved ones stay.
    pub conflicts: Vec<KnownHostKey>,
    /// Lines that couldn't be read.
    pub skipped: u32,
}

impl From<goatty_ssh::KnownHost> for KnownHostKey {
    fn from(k: goatty_ssh::KnownHost) -> Self {
        Self { host: k.host, algorithm: k.algorithm, fingerprint: k.fingerprint }
    }
}

fn file_name(path: &str) -> String {
    path.rsplit(['/', '\\']).next().unwrap_or(path).to_string()
}

fn port(h: &ConfigHost) -> u16 {
    h.port.unwrap_or(hosts::SSH_PORT)
}

fn same(saved: &Host, address: &str, port: u16, user: Option<&str>) -> bool {
    saved.way != Way::Tailscale && saved.address.eq_ignore_ascii_case(address) && saved.port == port && user.is_none_or(|u| u == saved.user)
}

fn needs_user(config: &Config, h: &ConfigHost, depth: usize) -> bool {
    let jump = |j: &String| match config.hosts.iter().find(|h| h.alias == *j) {
        Some(h) => depth < 8 && needs_user(config, h, depth + 1),
        None => hosts::parse_address(j).user.is_none(),
    };
    h.user.is_none() || h.jumps.iter().any(jump)
}

pub fn read(text: &str, saved: &Hosts) -> Result<FoundHosts, CoreError> {
    let config = Config::parse(text)?;
    let hosts = config.hosts.iter().map(|h| FoundHost {
        alias: h.alias.clone(),
        address: h.address.clone(),
        port: port(h),
        user: h.user.clone(),
        jumps: h.jumps.clone(),
        key_file: h.identity_files.first().map(|f| file_name(f)),
        command: h.command.clone(),
        forward_agent: h.forward_agent,
        needs_user: needs_user(&config, h, 0),
        known: saved.all().iter().any(|s| same(s, &h.address, port(h), h.user.as_deref())),
        ignored: h.ignored.clone(),
    });
    let hosts = hosts.collect();
    let includes = config.skipped.iter().filter_map(|s| if let Skipped::Include(f) = s { Some(f.clone()) } else { None }).collect();
    let conditions = config.skipped.iter().filter(|s| matches!(s, Skipped::Match(_))).count() as u32;
    Ok(FoundHosts { hosts, includes, conditions })
}

/// Which saved key a key file probably is: one named after it, or imported
/// from it.
pub fn guess_key(file: &str, keys: &[SshKey]) -> Option<String> {
    keys.iter().find(|k| k.name.eq_ignore_ascii_case(file)).map(|k| k.id.clone())
}

/// Adds hosts of a configuration one by one, with the jump hosts they need.
struct Adding<'a> {
    config: &'a Config,
    saved: &'a mut Hosts,
    /// For hosts without a user of their own.
    user: &'a str,
    keys: HashMap<&'a str, &'a str>,
    /// By alias, so that nothing is added twice.
    done: HashMap<String, String>,
    added: Vec<String>,
}

impl Adding<'_> {
    /// The id of the saved host for `alias`. `depth`: how many jumps deep.
    fn host(&mut self, alias: &str, depth: usize) -> Result<String, String> {
        if let Some(id) = self.done.get(alias) {
            return Ok(id.clone());
        }
        let h = self.config.hosts.iter().find(|h| h.alias == alias).ok_or_else(|| format!("{alias} isn't in the file."))?;
        let user = h.user.clone().unwrap_or_else(|| self.user.to_string());
        let jump = self.jumps(&h.jumps, depth)?;
        let key = h.identity_files.iter().find_map(|f| self.keys.get(file_name(f).as_str())).map(ToString::to_string);
        let host = Host {
            name: if h.alias == h.address { String::new() } else { h.alias.clone() },
            key,
            jump,
            on_connect: h.command.clone(),
            forward_agent: h.forward_agent,
            ..Host::new(&h.address, port(h), &user)
        };
        let id = self.put(host).map_err(|e| format!("{alias}: {e}"))?;
        self.done.insert(alias.to_string(), id.clone());
        Ok(id)
    }

    fn put(&mut self, host: Host) -> Result<String, String> {
        let known = self.saved.all().iter().find(|s| same(s, &host.address, host.port, Some(&host.user)));
        if let Some(known) = known {
            return Ok(known.id.clone());
        }
        let id = self.saved.put(host)?;
        self.added.push(id.clone());
        Ok(id)
    }

    /// The last of the jump hosts, each connected through the one before.
    fn jumps(&mut self, jumps: &[String], depth: usize) -> Result<Option<String>, String> {
        if depth > 8 {
            return Err("The jump hosts lead in a circle.".into());
        }
        let mut last: Option<String> = None;
        for j in jumps {
            let id = if self.config.hosts.iter().any(|h| h.alias == *j) {
                self.host(j, depth + 1)?
            } else {
                let a = hosts::parse_address(j);
                let user = a.user.as_deref().unwrap_or(self.user);
                self.put(Host::new(&a.address, a.port.unwrap_or(hosts::SSH_PORT), user))?
            };
            // A jump host that has its own way keeps it.
            let own = self.saved.get(&id).is_some_and(|h| h.jump.is_some());
            if let Some(before) = last.take().filter(|b| !own && *b != id) {
                // Hosts that were here before stay as they are.
                if !self.added.contains(&id) {
                    return Err(format!(
                        "{j} is saved already and connects directly, but this needs a jump host before it. Change that first."
                    ));
                }
                if !self.saved.reaches(&before, &id) {
                    return Err("The jump hosts lead in a circle.".into());
                }
                self.saved.edit(&id, |h| h.jump = Some(before));
            }
            last = Some(id);
        }
        Ok(last)
    }
}

/// Save the hosts called `aliases` and the jump hosts they need. Returns the
/// ids of the new ones.
pub fn add(text: &str, aliases: &[String], user: &str, keys: &[KeyChoice], saved: &mut Hosts) -> Result<Vec<String>, CoreError> {
    let config = Config::parse(text)?;
    let keys = keys.iter().map(|k| (k.file.as_str(), k.key.as_str())).collect();
    let mut adding = Adding { config: &config, saved, user: user.trim(), keys, done: HashMap::new(), added: vec![] };
    for alias in aliases {
        if let Err(e) = adding.host(alias, 0) {
            // All or nothing: half an import is hard to understand. The last
            // ones go first, since the earlier ones may be their jump hosts.
            let added = std::mem::take(&mut adding.added);
            for id in added.iter().rev() {
                adding.saved.edit(id, |h| h.jump = None);
            }
            for id in added.iter().rev() {
                let _ = adding.saved.remove(id);
            }
            return Err(e.into());
        }
    }
    Ok(adding.added)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CONFIG: &str = "
Host gate
  HostName gate.example
  User ops
Host inner
  HostName 10.0.0.5
  ProxyJump gate,second@hop2:2200
  IdentityFile ~/.ssh/work_key
Host plain
  RemoteCommand tmux new -A
Host broken
  HostName a/b
Host *
  ForwardAgent no
Include other
";

    fn hosts() -> (Hosts, tempfile::TempDir) {
        let dir = tempfile::tempdir().unwrap();
        (Hosts::load(dir.path().join("hosts.json")), dir)
    }

    fn names(list: &[&str]) -> Vec<String> {
        list.iter().map(ToString::to_string).collect()
    }

    #[test]
    fn what_is_in_a_file() {
        let (mut saved, _dir) = hosts();
        add(CONFIG, &names(&["gate"]), "me", &[], &mut saved).unwrap();
        let found = read(CONFIG, &saved).unwrap();
        assert_eq!(found.includes, ["other"]);
        let by = |alias: &str| found.hosts.iter().find(|h| h.alias == alias).unwrap();
        assert!(by("gate").known && !by("inner").known);
        assert_eq!(by("inner").key_file.as_deref(), Some("work_key"));
        assert_eq!(by("plain").command.as_deref(), Some("tmux new -A"));
    }

    #[test]
    fn hosts_come_with_their_way() {
        let (mut saved, _dir) = hosts();
        let keys = [KeyChoice { file: "work_key".into(), key: "k1".into() }];
        let added = add(CONFIG, &names(&["inner", "gate", "plain"]), "me", &keys, &mut saved).unwrap();
        assert_eq!(added.len(), 4, "the second jump host came along");
        let inner = saved.all().iter().find(|h| h.name == "inner").unwrap().clone();
        let way: Vec<_> = saved.route(&inner.id).iter().map(|h| format!("{}@{}:{}", h.user, h.address, h.port)).collect();
        assert_eq!(way, ["ops@gate.example:22", "second@hop2:2200", "me@10.0.0.5:22"]);
        assert_eq!(inner.key.as_deref(), Some("k1"));
        // Again: nothing new.
        assert!(add(CONFIG, &names(&["inner"]), "me", &[], &mut saved).unwrap().is_empty());
    }

    #[test]
    fn a_failed_import_leaves_nothing() {
        let (mut saved, _dir) = hosts();
        let e = add(CONFIG, &names(&["inner", "broken"]), "me", &[], &mut saved).unwrap_err().to_string();
        assert!(e.starts_with("broken:"), "{e}");
        assert!(saved.all().is_empty());
        assert!(add(CONFIG, &names(&["gate", "plain"]), "", &[], &mut saved).is_err(), "no user name");
        assert!(saved.all().is_empty());
    }

    #[test]
    fn circles() {
        let (mut saved, _dir) = hosts();
        let text = "Host a\n ProxyJump b\nHost b\n ProxyJump a\n";
        assert!(add(text, &names(&["a"]), "me", &[], &mut saved).is_err());
        assert!(saved.all().is_empty());
        // One that only shows with two jumps in a row.
        let text = "Host j2\nHost j1\n ProxyJump j2\nHost inner\n ProxyJump j1,j2\n";
        assert!(add(text, &names(&["inner"]), "me", &[], &mut saved).is_err());
        assert!(saved.all().is_empty());
    }

    #[test]
    fn saved_hosts_stay_as_they_are() {
        let (mut saved, _dir) = hosts();
        let hop2 = saved.put(Host::new("hop2", 2200, "second")).unwrap();
        assert!(add(CONFIG, &names(&["inner"]), "me", &[], &mut saved).is_err());
        assert_eq!((saved.all().len(), saved.get(&hop2).unwrap().jump.clone()), (1, None));
    }

    #[test]
    fn who_needs_a_user() {
        let (saved, _dir) = hosts();
        let text = "Host a\n User x\n ProxyJump gate.example\nHost b\n User x\n ProxyJump me@gate.example\nHost c\n User x\n ProxyJump a\n ForwardAgent yes\nHost d\n User x\n ForwardAgent /run/agent\n";
        let found = read(text, &saved).unwrap().hosts;
        assert_eq!(found.iter().map(|h| h.needs_user).collect::<Vec<_>>(), [true, false, true, false]);
        assert_eq!(found.iter().map(|h| h.forward_agent).collect::<Vec<_>>(), [false, false, true, false]);
        assert_eq!(found[3].ignored, ["ForwardAgent"]);
    }
}
