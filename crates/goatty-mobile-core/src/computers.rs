//! One computer, saved several times: over SSH at home, over SSH in Tailscale,
//! and paired. They all lead to the same goattyd, so the app shows the
//! computer once, and treats the saved hosts as its ways.
//!
//! **What belongs together.** Every goattyd has a key, the one that pairing
//! pins. The app learns it when it connects ([`Catalog::learn`]). Before that
//! the address decides, as far as it says anything, and the SSH host key: a
//! paired computer whose SSH server shows the key that's saved for another
//! host is that host, whatever its address ([`Ctx::recognize`]). Another user on the same
//! computer has another goattyd and stays a host of its own, and so does a
//! host without goattyd ([`Way::Shell`]).
//!
//! **Which one first.** The one the user picked for the computer, then paired,
//! SSH in the same network, other SSH, SSH over Tailscale. Those that come
//! later start while the first is still at it ([`HEAD_START`]): a phone is on
//! another network every other hour, and an address at home that doesn't
//! answer takes long to say so. Whichever gets through first is used, and only
//! one is, so the others are let go of ([`Shared::keep_only`]).
//!
//! Each way keeps its own [`HostConn`](crate::conn::HostConn). When another
//! one takes over, the open workspace moves there with its tabs
//! ([`Shared::join`]).

use std::collections::HashMap;
use std::net::IpAddr;
use std::sync::Arc;
use std::time::{Duration, Instant};

use goatty_net::lan::is_private_lan_ip;
use parking_lot::Mutex;

use crate::conn::{FailureKind, HostView, Phase};
use crate::hosts::{Host, SSH_PORT, TailnetPeer, Way};
use crate::platform::Topic;
use crate::tailnet::{dial_ssh, is_tailnet_name};
use crate::workspace::catalog::Catalog;
use crate::workspace::desk::{Shared, spawn};
use crate::{Ctx, demo};

/// Before the next way is tried too. Enough for a login over a cellular
/// network that isn't at its best.
const HEAD_START: Duration = Duration::from_secs(3);
/// How long a link that dropped keeps the user from being asked for another way.
const LOST: Duration = Duration::from_secs(10);
/// When nothing came of it by then, it won't. Each way goes on by itself.
const GIVE_UP: Duration = Duration::from_secs(45);
/// A link that dropped is mostly back sooner than this.
const PATIENCE: Duration = Duration::from_secs(2);
/// The longest pause between two looks for another way.
const MOST_PAUSE: Duration = Duration::from_secs(300);

/// Domains home networks give their computers.
const LAN_DOMAINS: [&str; 5] = [".local", ".lan", ".home", ".home.arpa", ".fritz.box"];

/// How a way gets there, the better ones first.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Kind {
    Paired,
    SshNear,
    Ssh,
    SshTailscale,
}

fn normal(address: &str) -> String {
    address.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// Every address SSH uses for it.
fn addresses(host: &Host) -> impl Iterator<Item = (String, u16)> {
    std::iter::once((&host.address, host.port)).chain(host.routes.iter().map(|r| (&r.address, r.port))).map(|(a, p)| (normal(a), p))
}

impl Kind {
    fn of(host: &Host) -> Self {
        if host.way == Way::Tailscale {
            return Self::Paired;
        }
        if host.jump.is_some() {
            return Self::Ssh;
        }
        let kind = |address: &str| match address.parse::<IpAddr>() {
            _ if is_tailnet_name(address) => Self::SshTailscale,
            Ok(ip) if is_private_lan_ip(ip) => Self::SshNear,
            Err(_) if LAN_DOMAINS.iter().any(|d| address.ends_with(d)) => Self::SshNear,
            _ => Self::Ssh,
        };
        addresses(host).map(|(a, _)| kind(&a)).min().unwrap_or(Self::Ssh)
    }
}

/// goattyd's key at `host`, and whose it is, as far as they are known.
fn identity<'a>(host: &'a Host, catalog: &'a Catalog) -> (Option<&'a str>, Option<&'a str>) {
    let known = catalog.host(&host.id);
    let pinned = host.tailnet.as_ref().filter(|_| host.way == Way::Tailscale).map(|p| p.key.as_str()).filter(|k| !k.is_empty());
    (pinned.or_else(|| known?.key.as_deref()), known.and_then(|k| k.user.as_deref()))
}

fn has_goattyd(host: &Host) -> bool {
    host.way != Way::Shell && host.id != demo::ID
}

/// They were connected to, and it's not the same goattyd.
fn differ(a: &Host, b: &Host, catalog: &Catalog) -> bool {
    match (identity(a, catalog).0, identity(b, catalog).0) {
        (Some(x), Some(y)) => x != y && !catalog.is_twin(&a.id, &b.id),
        _ => false,
    }
}

/// Whether both lead to the same goattyd, as far as anyone can tell.
pub(crate) fn same(a: &Host, b: &Host, catalog: &Catalog) -> bool {
    if a.id == b.id {
        return true;
    }
    if !has_goattyd(a) || !has_goattyd(b) || differ(a, b, catalog) {
        return false;
    }
    let ((x, _), (y, _)) = (identity(a, catalog), identity(b, catalog));
    if catalog.is_twin(&a.id, &b.id) || x.is_some() && x == y {
        return true;
    }
    // Not connected to yet: the address, and who logs in there.
    let paired_at = |peer: &TailnetPeer, paired: &Host, ssh: &Host| {
        let theirs = [&peer.dns, &peer.address, &peer.address6, &peer.lan].map(|a| normal(a));
        ssh.jump.is_none()
            && identity(paired, catalog).1 == Some(ssh.user.as_str())
            && addresses(ssh).any(|(a, port)| port == SSH_PORT && !a.is_empty() && theirs.contains(&a))
    };
    match (&a.tailnet, &b.tailnet) {
        (Some(p), None) if a.way == Way::Tailscale => paired_at(p, a, b),
        (None, Some(p)) if b.way == Way::Tailscale => paired_at(p, b, a),
        _ if a.way == Way::Tailscale || b.way == Way::Tailscale => false,
        _ => a.user == b.user && a.jump == b.jump && addresses(a).any(|x| addresses(b).any(|y| x == y)),
    }
}

/// The places in `hosts` of the ways to each computer, in the order of the
/// list.
fn group(hosts: &[Host], catalog: &Catalog) -> Vec<Vec<usize>> {
    let mut out: Vec<Vec<usize>> = Vec::new();
    for (i, host) in hosts.iter().enumerate() {
        let mut mine = vec![i];
        // It may be what connects two that seemed to be strangers.
        let fits = |g: &[usize], mine: &[usize]| {
            g.iter().any(|&j| same(&hosts[j], host, catalog))
                && !g.iter().any(|&j| mine.iter().any(|&m| differ(&hosts[j], &hosts[m], catalog)))
        };
        out.retain(|g| {
            let fits = fits(g, &mine);
            if fits {
                mine.extend(g);
            }
            !fits
        });
        mine.sort_unstable();
        out.push(mine);
    }
    out.sort_unstable();
    out
}

/// What the user wants to see of several ways: the one in use, else what is
/// going on, else what they can do something about.
fn worth(phase: &Phase) -> u8 {
    match phase {
        Phase::Connected => 0,
        Phase::Installing { .. } => 1,
        Phase::Reconnecting { .. } => 2,
        Phase::Connecting => 3,
        Phase::NeedsUser { .. } => 4,
        Phase::NeedsDaemon { .. } => 5,
        Phase::Failed { kind: FailureKind::Network | FailureKind::Tailscale, .. } => 8,
        Phase::Failed { .. } => 6,
        Phase::Idle => 7,
    }
}

impl Ctx {
    /// The saved hosts by computer: each one's ways, in the order of the list.
    pub(crate) fn computers(&self, hosts: &[Host]) -> Vec<Vec<String>> {
        let ids = |g: Vec<usize>| g.into_iter().map(|i| hosts[i].id.clone()).collect();
        if !self.settings.read().mobile.merge_ways {
            return hosts.iter().map(|h| vec![h.id.clone()]).collect();
        }
        group(hosts, &self.catalog.lock()).into_iter().map(ids).collect()
    }

    /// The ways to the computer that `id` leads to, in the order they are
    /// tried. Never empty.
    pub(crate) fn ways_to(&self, id: &str) -> Vec<String> {
        let hosts = self.hosts.lock().all().to_vec();
        let ways = self.computers(&hosts).into_iter().find(|g| g.iter().any(|w| w == id));
        self.in_order(ways.unwrap_or_else(|| vec![id.to_string()]), &hosts)
    }

    fn in_order(&self, mut ways: Vec<String>, hosts: &[Host]) -> Vec<String> {
        if ways.len() > 1 {
            let first = self.settings.read().mobile.first_ways.clone();
            let kind = |id: &String| hosts.iter().find(|h| h.id == *id).map(Kind::of);
            ways.sort_by_key(|id| (!first.contains(id), kind(id)));
        }
        ways
    }

    /// `user`'s goattyd on `paired` answers: find the saved SSH hosts that
    /// lead to the same computer and user, by the SSH host key saved for them.
    /// For those that weren't connected to yet (imported ones). True if there
    /// are some. Blocks.
    pub(crate) fn recognize(&self, paired: &Host, user: &str) -> bool {
        let Some(peer) = paired.tailnet.as_ref().filter(|p| !p.key.is_empty()) else { return false };
        let mut hosts = self.hosts.lock().all().to_vec();
        {
            let catalog = self.catalog.lock();
            hosts.retain(|h| h.way == Way::Goattyd && h.id != demo::ID && h.jump.is_none() && h.port == SSH_PORT && h.user == user);
            hosts.retain(|h| identity(h, &catalog).0.is_none());
        }
        hosts.retain(|h| self.host_keys.knows(&h.address, h.port));
        let mut news = false;
        for h in hosts {
            let Some(stream) = dial_ssh(self, peer) else { break };
            if !self.host_keys.is_at(&h.address, h.port, stream) {
                continue;
            }
            // Meanwhile it may have been changed, or connected to.
            let now = self.hosts.lock().get(&h.id).cloned();
            let still = now.is_some_and(|n| (&n.address, n.port, &n.user, n.way) == (&h.address, h.port, &h.user, h.way));
            let mut catalog = self.catalog.lock();
            if still && identity(&h, &catalog).0.is_none() {
                news |= catalog.learn(&h.id, &peer.key, Some(user));
            }
        }
        news
    }

    /// Of those that lead to the same goattyd only the first.
    pub(crate) fn one_of_each(&self, ids: Vec<String>) -> Vec<String> {
        let hosts: Vec<Host> = {
            let all = self.hosts.lock();
            ids.iter().filter_map(|id| all.get(id).cloned()).collect()
        };
        let catalog = self.catalog.lock();
        let mut out: Vec<&Host> = Vec::new();
        for h in &hosts {
            if !out.iter().any(|o| same(o, h, &catalog)) {
                out.push(h);
            }
        }
        out.into_iter().map(|h| h.id.clone()).collect()
    }

    /// Whether both saved hosts lead to the same goattyd, shown as one or not.
    pub(crate) fn is_same(&self, a: &str, b: &str) -> bool {
        let (a, b) = {
            let hosts = self.hosts.lock();
            let (Some(a), Some(b)) = (hosts.get(a), hosts.get(b)) else { return a == b };
            (a.clone(), b.clone())
        };
        same(&a, &b, &self.catalog.lock())
    }
}

/// Someone wants to get to a computer.
struct Search {
    n: u64,
    ways: Vec<String>,
    /// The user may be asked something for it.
    loud: bool,
}

#[derive(Default)]
struct Pause {
    until: Option<Instant>,
    tries: u32,
}

#[derive(Default)]
pub(crate) struct Searches {
    /// And how many there were.
    now: Mutex<(u64, Vec<Search>)>,
    /// Before the next look for another way than this one.
    pauses: Mutex<HashMap<String, Pause>>,
}

impl Searches {
    fn overlaps(s: &Search, ways: &[String]) -> bool {
        s.ways.iter().any(|w| ways.contains(w))
    }

    /// Whether somebody looks for one of `ways`.
    fn is_on(&self, ways: &[String]) -> bool {
        self.now.lock().1.iter().any(|s| Self::overlaps(s, ways))
    }

    fn goes_on(&self, n: u64) -> bool {
        self.now.lock().1.iter().any(|s| s.n == n)
    }

    /// `None`: there is one already that does as well.
    fn begin(&self, ways: &[String], loud: bool, instead: bool) -> Option<u64> {
        let mut now = self.now.lock();
        if !instead && now.1.iter().any(|s| Self::overlaps(s, ways) && (s.loud || !loud)) {
            return None;
        }
        now.1.retain(|s| !Self::overlaps(s, ways));
        now.0 += 1;
        let n = now.0;
        now.1.push(Search { n, ways: ways.to_vec(), loud });
        Some(n)
    }

    fn end(&self, n: u64) {
        self.now.lock().1.retain(|s| s.n != n);
    }

    /// The phone is on another network: what didn't work may do now.
    pub fn hurry(&self) {
        self.pauses.lock().clear();
    }
}

impl Shared {
    fn phase_of(&self, id: &str) -> Phase {
        self.conns.lock().get(id).cloned().map(|c| c.phase()).unwrap_or_default()
    }

    fn is_up(&self, id: &str) -> bool {
        matches!(self.phase_of(id), Phase::Connected | Phase::Installing { .. })
    }

    /// The way to `id`'s computer that is in use.
    pub fn way_in_use(&self, id: &str) -> Option<String> {
        self.ctx.ways_to(id).into_iter().find(|w| self.is_up(w))
    }

    /// Connect to the computer that `id` leads to, over the first way that
    /// works. `loud`: the user wants it, and may be asked something. Returns
    /// at once.
    pub fn reach(self: &Arc<Self>, id: &str, loud: bool) {
        let ways = self.ctx.ways_to(id);
        if ways.len() < 2 {
            let conn = self.conn(id);
            return if loud { conn.connect() } else { conn.connect_quietly() };
        }
        // What was up before and isn't is looked after already.
        let busy = |w: &String| if loud { self.is_up(w) } else { !matches!(self.phase_of(w), Phase::Idle | Phase::Failed { .. }) };
        if !ways.iter().any(busy) {
            self.search(ways, loud, false);
        }
    }

    /// Go over `way`, whichever is in use now. That one stays until this one
    /// is there.
    pub fn switch_to(self: &Arc<Self>, way: &str) {
        self.stop_searches(&self.ctx.ways_to(way));
        self.search(vec![way.to_string()], true, true);
    }

    fn search(self: &Arc<Self>, ways: Vec<String>, loud: bool, instead: bool) {
        let Some(n) = self.searches.begin(&ways, loud, instead) else { return };
        self.ctx.changed(Topic::Hosts);
        let me = self.clone();
        spawn("goatty-ways", move || {
            me.try_all(n, &ways, loud);
            me.searches.end(n);
            me.ctx.changed(Topic::Hosts);
        });
    }

    fn try_all(&self, n: u64, ways: &[String], loud: bool) {
        // Two at once don't both ask: the later ones only when nothing came
        // of the others.
        let mut unasked = Vec::new();
        for (i, way) in ways.iter().enumerate() {
            let alone = !ways[..i].iter().any(|w| self.is_busy(w));
            let conn = self.conn(way);
            if loud && alone {
                conn.connect();
            } else {
                conn.connect_quietly();
                unasked.push(way);
            }
            let limit = (i + 1 < ways.len()).then_some(HEAD_START);
            if !self.wait_for_one(n, &ways[..=i], &unasked, limit) {
                return;
            }
        }
        for way in unasked.into_iter().filter(|_| loud) {
            if !matches!(self.phase_of(way), Phase::Idle | Phase::Failed { kind: FailureKind::Denied, .. }) {
                continue;
            }
            self.conn(way).connect();
            if !self.wait_for_one(n, std::slice::from_ref(way), &[], None) {
                return;
            }
        }
    }

    fn is_busy(&self, id: &str) -> bool {
        matches!(self.phase_of(id), Phase::Connecting | Phase::Reconnecting { .. })
    }

    /// Wait until `limit`, or for all of `ways` to fail. `false`: there's no
    /// use in going on, because one got through, or the user has to look at
    /// something, or doesn't want it anymore. Nobody was asked for `quiet`.
    fn wait_for_one(&self, n: u64, ways: &[String], quiet: &[&String], limit: Option<Duration>) -> bool {
        let mut since = Instant::now();
        loop {
            if !self.searches.goes_on(n) {
                return false;
            }
            let mut busy = false;
            for way in ways {
                let loud = !quiet.contains(&way);
                match self.phase_of(way) {
                    Phase::Connected | Phase::Installing { .. } | Phase::NeedsDaemon { .. } => return false,
                    // They took back a question.
                    Phase::Idle if loud => return false,
                    // Another way would only ask for the same password.
                    Phase::Failed { kind: FailureKind::Denied, .. } if loud && self.conn(way).has_asked() => return false,
                    // What is lost may never come back.
                    Phase::Reconnecting { .. } if since.elapsed() > LOST => {}
                    Phase::Connecting | Phase::Reconnecting { .. } => busy = true,
                    _ => {}
                }
            }
            if !busy {
                return true;
            }
            // While somebody types a password, time doesn't count.
            if self.ctx.questions.list().iter().any(|q| ways.contains(&q.host_id)) {
                since = Instant::now();
            }
            if since.elapsed() > limit.unwrap_or(GIVE_UP) {
                return limit.is_some();
            }
            std::thread::sleep(Duration::from_millis(50));
        }
    }

    /// Nobody wants to get there anymore. What only started for it ends too.
    pub fn stop_searches(&self, ways: &[String]) {
        let ended: Vec<Search> = {
            let mut now = self.searches.now.lock();
            let (ended, kept) = std::mem::take(&mut now.1).into_iter().partition(|s| Searches::overlaps(s, ways));
            now.1 = kept;
            ended
        };
        for way in ended.iter().flat_map(|s| &s.ways).filter(|w| self.phase_of(w) == Phase::Connecting) {
            self.conn(way).disconnect();
        }
    }

    /// Of all the ways to its computer, only `up` stays: one is enough, and
    /// what's open over another one moves here.
    pub fn keep_only(self: &Arc<Self>, up: &str) {
        let ways = self.ctx.ways_to(up);
        if ways.len() < 2 || !self.is_up(up) {
            return;
        }
        self.searches.pauses.lock().retain(|id, _| !ways.contains(id));
        let others: Vec<String> = ways.into_iter().filter(|w| w != up).collect();
        for way in others.iter().filter(|w| self.phase_of(w) != Phase::Idle) {
            self.conn(way).disconnect();
        }
        if let Some(goal) = self.desk.lock().goal.as_mut().filter(|g| others.contains(&g.host)) {
            goal.host = up.to_string();
        }
    }

    /// Two ways that are up turned out to lead to one computer.
    pub fn merge_links(self: &Arc<Self>, host: &str) {
        let up: Vec<String> = self.ctx.ways_to(host).into_iter().filter(|w| self.is_up(w)).collect();
        if up.len() > 1 {
            self.keep_only(&up[0]);
        }
    }

    /// For a computer whose link is gone for a while: maybe there's another
    /// way. The old one keeps trying meanwhile.
    pub fn look_for_other_ways(self: &Arc<Self>) {
        let conns: Vec<_> = self.conns.lock().values().cloned().collect();
        for conn in conns.into_iter().filter(|c| c.is_lost_for(PATIENCE)) {
            let ways: Vec<String> = self.ctx.ways_to(&conn.id);
            if ways.len() < 2 || ways.iter().any(|w| self.is_up(w)) || self.searches.is_on(&ways) || !self.ctx.network.get().online {
                continue;
            }
            {
                let mut pauses = self.searches.pauses.lock();
                let p = pauses.entry(conn.id.clone()).or_default();
                if p.until.is_some_and(|t| t > Instant::now()) {
                    continue;
                }
                let pause = Duration::from_secs(5 << p.tries.min(6)).min(MOST_PAUSE);
                p.tries += 1;
                p.until = Some(Instant::now() + pause);
            }
            self.search(ways.into_iter().filter(|w| *w != conn.id).collect(), false, false);
        }
    }

    /// Say in `views` which of them are one computer, and which one of those
    /// to show.
    pub fn mark_computers(&self, hosts: &[Host], views: &mut [HostView]) {
        let first = self.ctx.settings.read().mobile.first_ways.clone();
        for ways in self.ctx.computers(hosts) {
            let lead = ways[0].clone();
            let searched = ways.len() > 1 && self.searches.is_on(&ways);
            let ordered = self.ctx.in_order(ways, hosts);
            let worth = |id: &String| views.iter().find(|v| v.host.id == *id).map(|v| worth(&v.phase));
            // Else the one that was used, which is what's known of the computer.
            let used = |id: &String| hosts.iter().find(|h| h.id == *id).map(|h| std::cmp::Reverse(h.last_used));
            let front = ordered.iter().min_by_key(|id| (worth(id), used(id))).cloned();
            for v in views.iter_mut().filter(|v| ordered.contains(&v.host.id)) {
                v.computer = lead.clone();
                v.picked = ordered.len() > 1 && first.contains(&v.host.id);
                v.front = Some(&v.host.id) == front.as_ref();
                // Between one way and the next there's no failure to show.
                if v.front && searched && matches!(v.phase, Phase::Idle | Phase::Failed { .. }) {
                    v.phase = Phase::Connecting;
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::hosts::Address;

    fn ssh(id: &str, address: &str) -> Host {
        Host { id: id.into(), ..Host::new(address, 22, "me") }
    }

    fn paired(id: &str, key: &str) -> Host {
        let peer = TailnetPeer {
            dns: format!("{id}.tail1.ts.net"),
            address: "100.64.0.9".into(),
            lan: "192.168.1.5".into(),
            lan_port: 7422,
            key: key.into(),
            ..TailnetPeer::default()
        };
        Host { way: Way::Tailscale, tailnet: Some(peer), user: String::new(), ..ssh(id, "") }
    }

    fn groups(hosts: &[Host], catalog: &Catalog) -> Vec<String> {
        group(hosts, catalog).into_iter().map(|g| g.into_iter().map(|i| hosts[i].id.as_str()).collect::<Vec<_>>().join("+")).collect()
    }

    fn catalog() -> (tempfile::TempDir, Catalog) {
        let dir = tempfile::tempdir().unwrap();
        let c = Catalog::load(dir.path().join("w.json"));
        (dir, c)
    }

    #[test]
    fn a_learned_key_tells_what_belongs_together() {
        let (_dir, mut c) = catalog();
        let hosts = [ssh("lan", "192.168.1.5"), ssh("nas", "192.168.1.6"), ssh("ts", "box.tail1.ts.net"), paired("box", "k1")];
        assert_eq!(groups(&hosts, &c), ["lan", "nas", "ts", "box"], "nobody knows yet who logs in at a paired host");
        c.learn("lan", "k1", Some("me"));
        c.learn("nas", "k2", Some("me"));
        assert_eq!(groups(&hosts, &c), ["lan+box", "nas", "ts"]);
        // Whose goattyd the paired one is makes its addresses worth something.
        c.learn("box", "k1", Some("me"));
        assert_eq!(groups(&hosts, &c), ["lan+ts+box", "nas"]);
        // A key counts more than an address.
        c.learn("ts", "k3", Some("me"));
        assert_eq!(groups(&hosts, &c), ["lan+box", "nas", "ts"]);
    }

    #[test]
    fn one_address_is_one_computer_until_a_key_says_otherwise() {
        let (_dir, mut c) = catalog();
        let mut code = ssh("code", "192.168.1.5");
        code.routes = vec![Address { address: "Box.example.".into(), port: 22 }];
        let hosts = [
            ssh("a", "192.168.1.5"),
            ssh("b", "box.example"),
            code,
            Host { user: "root".into(), ..ssh("root", "192.168.1.5") },
            Host { port: 2222, ..ssh("port", "192.168.1.5") },
            Host { way: Way::Shell, ..ssh("shell", "192.168.1.5") },
            Host { jump: Some("a".into()), ..ssh("inner", "192.168.1.5") },
        ];
        assert_eq!(groups(&hosts, &c), ["a+b+code", "root", "port", "shell", "inner"], "the code has both addresses");
        c.learn("a", "k1", Some("me"));
        c.learn("b", "k2", Some("me"));
        c.learn("inner", "k1", Some("me"));
        let now = groups(&hosts, &c);
        assert!(!now.iter().any(|g| g.contains('a') && g.contains('b')), "{now:?}");
        assert!(now.iter().any(|g| g.starts_with('a') && g.contains("inner")), "{now:?}");
    }

    #[test]
    fn the_better_ways_come_first() {
        let kind = |a: &str| Kind::of(&ssh("x", a));
        assert_eq!(Kind::of(&paired("x", "k")), Kind::Paired);
        for near in ["192.168.1.5", "10.0.0.1", "box.lan", "box.fritz.box", "fd00::1"] {
            assert_eq!(kind(near), Kind::SshNear, "{near}");
        }
        for far in ["100.64.0.1", "box.tail1.ts.net", "fd7a:115c:a1e0::1"] {
            assert_eq!(kind(far), Kind::SshTailscale, "{far}");
        }
        for other in ["box", "example.com", "8.8.8.8"] {
            assert_eq!(kind(other), Kind::Ssh, "{other}");
        }
        let both = Host { routes: vec![Address { address: "10.0.0.1".into(), port: 22 }], ..ssh("x", "box.tail1.ts.net") };
        assert_eq!(Kind::of(&both), Kind::SshNear);
        assert_eq!(Kind::of(&Host { jump: Some("j".into()), ..ssh("x", "10.0.0.1") }), Kind::Ssh);
    }

    #[test]
    fn a_search_makes_way_for_one_that_may_ask() {
        let s = Searches::default();
        let ways = |w: &[&str]| w.iter().map(|w| w.to_string()).collect::<Vec<_>>();
        let quiet = s.begin(&ways(&["a", "b"]), false, false).unwrap();
        assert!(s.begin(&ways(&["b"]), false, false).is_none(), "one is enough");
        let loud = s.begin(&ways(&["a", "b"]), true, false).unwrap();
        assert!(!s.goes_on(quiet) && s.goes_on(loud));
        assert!(s.begin(&ways(&["a", "b"]), true, false).is_none());
        let picked = s.begin(&ways(&["b"]), true, true).unwrap();
        assert!(!s.goes_on(loud) && s.is_on(&ways(&["b", "c"])) && !s.is_on(&ways(&["a"])));
        s.end(picked);
        assert!(!s.is_on(&ways(&["b"])));
    }
}
