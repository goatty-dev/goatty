//! The saved computers.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::files;

pub const SSH_PORT: u16 = 22;

/// What a host is used through.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize, uniffi::Enum)]
#[serde(rename_all = "snake_case")]
pub enum Way {
    /// goattyd over SSH. Terminals survive a lost connection.
    #[default]
    Goattyd,
    /// Shells over SSH, for hosts without goattyd.
    Shell,
    /// goattyd without SSH, for paired hosts ([`Host::tailnet`]): over
    /// Tailscale, in the same network, or both. The saved file has this name
    /// from before the second one.
    Tailscale,
}

/// Another way to reach the same host.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Address {
    pub address: String,
    #[serde(default = "ssh_port")]
    pub port: u16,
}

/// A host the phone is paired with.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct TailnetPeer {
    /// Its MagicDNS name. This and `address` are empty for a host that is
    /// only reached in its own network.
    pub dns: String,
    /// Its address in the tailnet, at pairing.
    pub address: String,
    /// The IPv6 one, which nobody else uses.
    #[serde(default)]
    pub address6: String,
    pub port: u16,
    /// What it calls itself.
    pub name: String,
    /// Its goatty device key, pinned.
    pub key: String,
    /// When they were paired, in Unix seconds.
    pub paired: u64,
    /// Where it was last found in its own network; empty if it isn't open to
    /// that.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    #[uniffi(default = "")]
    pub lan: String,
    #[serde(default, skip_serializing_if = "is_zero")]
    #[uniffi(default = 0)]
    pub lan_port: u16,
    /// It encrypts by itself, so a connection to it that doesn't is refused.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[uniffi(default = false)]
    pub encrypted: bool,
}

impl TailnetPeer {
    pub fn on_tailnet(&self) -> bool {
        !self.dns.is_empty() || !self.address.is_empty()
    }

    pub fn on_lan(&self) -> bool {
        !self.lan.is_empty() && self.lan_port > 0
    }
}

/// A computer to connect to.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, uniffi::Record)]
pub struct Host {
    /// Made by the app; empty for a new one.
    #[uniffi(default = "")]
    pub id: String,
    /// What it's called in the app; the address if empty.
    #[serde(default)]
    pub name: String,
    pub address: String,
    #[serde(default = "ssh_port")]
    #[uniffi(default = 22)]
    pub port: u16,
    pub user: String,
    /// The key to log in with (a [`crate::keys::SshKey`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[uniffi(default = None)]
    pub key: Option<String>,
    /// Connect through this other saved computer.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[uniffi(default = None)]
    pub jump: Option<String>,
    /// The password is in the vault.
    #[serde(default)]
    #[uniffi(default = false)]
    pub has_password: bool,
    /// goattyd's path there, if it isn't found by itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[uniffi(default = None)]
    pub daemon: Option<String>,
    #[serde(default)]
    #[uniffi(default = 0)]
    pub last_used: u64,
    #[serde(default)]
    pub way: Way,
    /// Other addresses of the same host, the better ones first. They come
    /// after `address`, unless another one worked here the last time.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[uniffi(default = [])]
    pub routes: Vec<Address>,
    /// For [`Way::Shell`]: runs in the first terminal, `tmux new -A` for
    /// example.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[uniffi(default = None)]
    pub on_connect: Option<String>,
    /// For [`Way::Shell`]: programs there may ask for the phone's keys. Every
    /// use is asked for.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    #[uniffi(default = false)]
    pub forward_agent: bool,
    /// For [`Way::Tailscale`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    #[uniffi(default = None)]
    pub tailnet: Option<TailnetPeer>,
    /// The host keys its code named, checked at the first login instead of
    /// asking the user to compare one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    #[uniffi(default = [])]
    pub expected_keys: Vec<String>,
}

/// More addresses than anybody has for one host.
const MAX_ROUTES: usize = 8;

fn ssh_port() -> u16 {
    SSH_PORT
}

fn is_zero(n: &u16) -> bool {
    *n == 0
}

impl Host {
    /// A host with goattyd over SSH. It isn't saved yet.
    pub fn new(address: &str, port: u16, user: &str) -> Self {
        Self {
            id: String::new(),
            name: String::new(),
            address: address.into(),
            port,
            user: user.into(),
            key: None,
            jump: None,
            has_password: false,
            daemon: None,
            last_used: 0,
            way: Way::Goattyd,
            routes: vec![],
            on_connect: None,
            forward_agent: false,
            tailnet: None,
            expected_keys: vec![],
        }
    }

    pub fn label(&self) -> &str {
        if self.name.is_empty() { &self.address } else { &self.name }
    }

    pub fn password_secret(id: &str) -> String {
        format!("password:{id}")
    }

    /// Tidy what was typed; `Err` says what's wrong.
    pub fn check(&mut self) -> Result<(), String> {
        for s in [&mut self.name, &mut self.address, &mut self.user] {
            *s = s.trim().to_string();
        }
        let tidy = |s: Option<String>| s.map(|s| s.trim().to_string()).filter(|s| !s.is_empty());
        self.daemon = tidy(self.daemon.take());
        self.on_connect = tidy(self.on_connect.take());
        if self.way == Way::Tailscale {
            let peer = self.tailnet.as_ref().ok_or("Pair with this host first.")?;
            self.address = [&peer.dns, &peer.address, &peer.lan].into_iter().find(|a| !a.is_empty()).cloned().unwrap_or_default();
            (self.key, self.jump) = (None, None);
            self.routes.clear();
            return Ok(());
        }
        check_address(&self.address)?;
        let mut seen = vec![(self.address.to_lowercase(), self.port)];
        for mut r in std::mem::take(&mut self.routes) {
            r.address = r.address.trim().to_string();
            if r.address.is_empty() {
                continue;
            }
            check_address(&r.address)?;
            if r.port == 0 {
                return Err("The port is a number from 1 to 65535.".into());
            }
            let name = (r.address.to_lowercase(), r.port);
            if !seen.contains(&name) {
                seen.push(name);
                self.routes.push(r);
            }
        }
        if self.routes.len() > MAX_ROUTES {
            return Err("That's too many addresses for one host.".into());
        }
        if self.on_connect.as_ref().is_some_and(|c| c.contains(char::is_control)) {
            return Err("The command on connect is one line.".into());
        }
        if self.user.is_empty() {
            return Err("Enter your user name on that host.".into());
        }
        if self.user.contains(char::is_control) {
            return Err("The user name has characters that don't belong there.".into());
        }
        if self.port == 0 {
            return Err("The port is a number from 1 to 65535.".into());
        }
        Ok(())
    }
}

fn check_address(address: &str) -> Result<(), String> {
    if address.is_empty() {
        return Err("Enter the host's address.".into());
    }
    if address.contains(|c: char| c.is_whitespace() || c == '/' || c == '@' || c.is_control()) {
        return Err("The address can't contain spaces, / or @.".into());
    }
    Ok(())
}

/// `user@host:port`, `ssh://user@host:port`, `ssh -p 2222 user@host` or just a
/// host: what people paste into an address field.
#[derive(Debug, Clone, Default, PartialEq, Eq, uniffi::Record)]
pub struct ParsedAddress {
    pub user: Option<String>,
    pub address: String,
    pub port: Option<u16>,
}

#[uniffi::export]
pub fn parse_address(text: &str) -> ParsedAddress {
    let mut out = ParsedAddress::default();
    let text = text.trim();
    let mut target = "";
    if let Some(args) = text.strip_prefix("ssh ") {
        let mut words = args.split_whitespace();
        while let Some(w) = words.next() {
            match w {
                "-p" => out.port = words.next().and_then(|p| p.parse().ok()),
                "-l" => out.user = words.next().map(str::to_string),
                // These take a value too.
                "-i" | "-o" | "-J" | "-F" | "-L" | "-R" | "-D" => {
                    words.next();
                }
                w if w.starts_with("-p") => out.port = w[2..].parse().ok(),
                w if w.starts_with('-') => {}
                w => {
                    target = w;
                    break;
                }
            }
        }
    } else {
        target = text;
    }
    let target = target.strip_prefix("ssh://").unwrap_or(target).trim_end_matches('/');
    let host = match target.rsplit_once('@') {
        Some((user, host)) => {
            out.user = Some(user.to_string()).filter(|u| !u.is_empty());
            host
        }
        None => target,
    };
    // `[::1]:22`, `host:22`; a bare IPv6 address has several colons.
    let (host, port) = match host.strip_prefix('[').and_then(|h| h.split_once(']')) {
        Some((host, rest)) => (host, rest.strip_prefix(':')),
        None if host.matches(':').count() == 1 => host.split_once(':').map_or((host, None), |(h, p)| (h, Some(p))),
        None => (host, None),
    };
    out.address = host.to_string();
    out.port = port.and_then(|p| p.parse().ok()).or(out.port).filter(|&p| p != 0);
    out
}

pub struct Hosts {
    path: PathBuf,
    list: Vec<Host>,
}

impl Hosts {
    pub fn load(path: PathBuf) -> Self {
        Self { list: files::load(&path), path }
    }

    pub fn all(&self) -> &[Host] {
        &self.list
    }

    pub fn get(&self, id: &str) -> Option<&Host> {
        self.list.iter().find(|h| h.id == id)
    }

    /// Add or change a host; returns its id.
    pub fn put(&mut self, mut host: Host) -> Result<String, String> {
        host.check()?;
        if host.jump.as_ref().is_some_and(|j| !self.reaches(j, &host.id)) {
            return Err("That jump host leads back to this host.".into());
        }
        if host.jump.as_ref().and_then(|j| self.get(j)).is_some_and(|j| j.way == Way::Tailscale) {
            return Err("A jump host needs SSH. That one is only reached over Tailscale.".into());
        }
        if host.id.is_empty() {
            host.id = crate::new_id();
        }
        let id = host.id.clone();
        match self.list.iter_mut().find(|h| h.id == id) {
            Some(slot) => *slot = host,
            None => self.list.push(host),
        }
        self.save()?;
        Ok(id)
    }

    /// Move a host in the list.
    pub fn shift(&mut self, id: &str, by: i32) -> Result<(), String> {
        let Some(at) = self.list.iter().position(|h| h.id == id) else { return Ok(()) };
        let to = (at as i64 + i64::from(by)).clamp(0, self.list.len() as i64 - 1) as usize;
        let host = self.list.remove(at);
        self.list.insert(to, host);
        self.save()
    }

    /// Whether jumping through `from` works for host `avoid`: every hop is
    /// saved and none is `avoid`.
    pub(crate) fn reaches(&self, from: &str, avoid: &str) -> bool {
        let mut next = Some(from);
        for _ in 0..=self.list.len() {
            let Some(id) = next else { return true };
            if id == avoid {
                return false;
            }
            let Some(h) = self.get(id) else { return false };
            next = h.jump.as_deref();
        }
        false
    }

    pub fn edit(&mut self, id: &str, f: impl FnOnce(&mut Host)) {
        if let Some(h) = self.list.iter_mut().find(|h| h.id == id) {
            f(h);
            if let Err(e) = self.save() {
                log::error!("saving hosts: {e}");
            }
        }
    }

    pub fn remove(&mut self, id: &str) -> Result<(), String> {
        if let Some(h) = self.list.iter().find(|h| h.jump.as_deref() == Some(id)) {
            return Err(format!("{} connects through it. Change that first.", h.label()));
        }
        self.list.retain(|h| h.id != id);
        self.save()
    }

    /// The hosts on the way to `id`, itself last.
    pub fn route(&self, id: &str) -> Vec<Host> {
        let mut out = Vec::new();
        let mut next = Some(id.to_string());
        while let Some(h) = next.and_then(|id| self.get(&id)).filter(|_| out.len() < 8) {
            out.push(h.clone());
            next = h.jump.clone();
        }
        out.reverse();
        out
    }

    fn save(&self) -> Result<(), String> {
        files::save(&self.path, &self.list).map_err(|e| format!("Couldn't save: {e}"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(address: &str) -> Host {
        Host::new(address, 22, "me")
    }

    #[test]
    fn other_addresses_are_tidied() {
        let route = |a: &str| Address { address: a.into(), port: 22 };
        let mut h = Host { routes: vec![route(" 10.0.0.1 "), route("Box"), route(""), route("10.0.0.1")], ..host("box") };
        h.check().unwrap();
        assert_eq!(h.routes, [route("10.0.0.1")]);
        assert!(Host { routes: vec![route("a b")], ..host("box") }.check().is_err());
        assert!(Host { on_connect: Some("a\nb".into()), ..host("box") }.check().is_err());
    }

    #[test]
    fn hosts_from_before_still_load() {
        let h: Host = serde_json::from_str(r#"{"id":"1","address":"box","user":"me"}"#).unwrap();
        assert_eq!((h.way, h.routes.len(), h.forward_agent), (Way::Goattyd, 0, false));
        let text = serde_json::to_string(&h).unwrap();
        assert!(!text.contains("routes") && !text.contains("tailnet"), "{text}");
    }

    #[test]
    fn addresses_people_paste() {
        let p = |t: &str| {
            let a = parse_address(t);
            (a.user.unwrap_or_default(), a.address, a.port.unwrap_or(0))
        };
        let is = |u: &str, a: &str, port: u16| (u.to_string(), a.to_string(), port);
        assert_eq!(p("devbox"), is("", "devbox", 0));
        assert_eq!(p(" me@devbox.lan:2222 "), is("me", "devbox.lan", 2222));
        assert_eq!(p("ssh://me@devbox:22/"), is("me", "devbox", 22));
        assert_eq!(p("ssh -i ~/.ssh/id -p 2222 me@devbox"), is("me", "devbox", 2222));
        assert_eq!(p("ssh -l me devbox -v"), is("me", "devbox", 0));
        assert_eq!(p("fe80::1"), is("", "fe80::1", 0));
        assert_eq!(p("me@[fe80::1]:23"), is("me", "fe80::1", 23));
    }

    #[test]
    fn hosts_are_checked_and_saved() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("hosts.json");
        let mut hosts = Hosts::load(path.clone());
        assert!(hosts.put(host(" ")).is_err());
        assert!(hosts.put(host("a b")).is_err());
        let id = hosts.put(host(" devbox ")).unwrap();
        assert_eq!(Hosts::load(path).get(&id).unwrap().address, "devbox");
    }

    #[test]
    fn jump_hosts() {
        let dir = tempfile::tempdir().unwrap();
        let mut hosts = Hosts::load(dir.path().join("hosts.json"));
        let gate = hosts.put(host("gate")).unwrap();
        let inner = hosts.put(Host { jump: Some(gate.clone()), ..host("inner") }).unwrap();
        assert_eq!(hosts.route(&inner).iter().map(|h| h.address.as_str()).collect::<Vec<_>>(), ["gate", "inner"]);
        let mut looped = hosts.get(&gate).unwrap().clone();
        looped.jump = Some(inner.clone());
        assert!(hosts.put(looped).is_err(), "a circle");
        assert!(hosts.remove(&gate).is_err(), "still used");
        hosts.remove(&inner).unwrap();
        hosts.remove(&gate).unwrap();
        assert!(hosts.all().is_empty());
    }
}
