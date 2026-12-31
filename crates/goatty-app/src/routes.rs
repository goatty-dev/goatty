//! One computer, several ways to reach it.
//!
//! A computer can be in the host list more than once: SSH to its address on
//! the local network, SSH to its Tailscale name, an alias from
//! `~/.ssh/config`, and paired over the tailnet. They all lead to the same
//! goattyd, so goatty shows it once and treats the entries as its routes
//! ([`Computer`]). `hosts::pool` connects over the first route that works,
//! also when a link comes back after the network changed, and shares one
//! connection whichever route was asked for.
//!
//! **What belongs together.** Every goattyd has a host key (the device key
//! pairing pins), and goatty remembers which key each SSH host led to
//! (`goatty_config::host_ids`). Until it has connected to a host, its address
//! decides: two hosts with the same address, port and user, or an address
//! of a computer that LAN or Tailscale discovery knows, or one whose SSH
//! server has the same host key as a paired computer's ([`recognize`]: a
//! server's public address says nothing about its tailnet one). A learned key
//! always wins over an address. Another user on the same computer has another
//! goattyd and stays a host of its own, and so do hosts set to plain SSH
//! and hosts behind a `ProxyJump` until their key is known. Whose goattyd a
//! paired one is shows on the first connection; until then the only account
//! the SSH hosts use there is taken for it ([`Route::assumed`]).
//!
//! **Which one first.** The route picked for that computer
//! (`ssh.first_routes`), then the kind the user prefers
//! (`ssh.prefer_route`), then paired, SSH on the local network, other SSH
//! hosts, SSH over Tailscale.
//!
//! The first route in listing order names the computer (its tab group,
//! color, saved windows), so changing the preferred route doesn't rename it.
//!
//! The computers are kept in a process-wide [`Book`], because the pool looks
//! them up off the UI thread; [`rebuild`] renews it when the hosts, the
//! settings or the learned keys change.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::net::IpAddr;
use std::sync::Arc;
use std::time::Duration;

use goatty_client::ssh_config::{self, ConfigHost};
use goatty_client::ssh_keys;
use goatty_client::tailnet::Discovery;
use goatty_client::{Connection, Endpoint, RemoteProblem};
use goatty_config::host_ids::{self, HostIds, SshId};
use goatty_config::{ClientSettings, RoutePreference, SshSettings};
use goatty_net::pairing::KnownHost;
use goatty_net::{lan, tailscale};
use gpui::App;
use parking_lot::Mutex;

use crate::hosts::{self, HostList, HostRef, pool};
use crate::settings::AppSettings;
use crate::tailnet::TailnetList;
use crate::toast::{self, Toast};

/// How a route gets there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Kind {
    Paired,
    SshLan,
    Ssh,
    SshTailscale,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    pub host: HostRef,
    pub kind: Kind,
    /// Earlier ids of a paired host, still found in saved windows.
    aliases: Vec<String>,
    /// An SSH host whose account isn't known to be the paired goattyd's yet:
    /// asked for by itself, it's connected to as it is ([`plan`]).
    assumed: bool,
}

impl Route {
    /// `ssh:<host>` or `tailnet:<name>`, as `ssh.first_routes` has it.
    pub fn id(&self) -> String {
        pool::key(&self.host.endpoint()).unwrap_or_default()
    }

    pub fn label(&self) -> String {
        match &self.host {
            HostRef::Ssh(host) => format!("SSH to {host}"),
            _ => "Paired, without SSH".into(),
        }
    }

    /// The network it uses, as far as its address tells.
    pub fn network(&self) -> Option<&'static str> {
        match self.kind {
            Kind::SshLan => Some("Local network"),
            Kind::SshTailscale => Some("Tailscale"),
            Kind::Paired | Kind::Ssh => None,
        }
    }
}

/// A computer (one user's goattyd on it) with more than one route.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Computer {
    /// Its goattyd's host key, once known.
    pub key: Option<String>,
    /// The name the user gave one of its hosts, else the first route's.
    pub label: String,
    /// In listing order: the first one names the computer.
    pub routes: Vec<Route>,
    /// Indices into `routes`, in the order they are tried.
    order: Vec<usize>,
    /// The user picked the first one for this computer.
    pub picked: bool,
}

impl Computer {
    pub fn lead(&self) -> &Route {
        &self.routes[0]
    }

    /// The routes in the order they are tried.
    pub fn ordered(&self) -> impl Iterator<Item = &Route> {
        self.order.iter().map(|&i| &self.routes[i])
    }

    /// Whether goatty is paired with it.
    pub fn is_paired(&self) -> bool {
        self.routes.iter().any(|r| r.kind == Kind::Paired)
    }

    /// Whether the user picked `route` for this computer.
    pub fn is_picked(&self, route: &Route) -> bool {
        self.picked && self.ordered().next() == Some(route)
    }

    fn endpoints(&self) -> Vec<Endpoint> {
        self.ordered().map(|r| r.host.endpoint()).collect()
    }

    /// The route `endpoint` stands for.
    pub fn route(&self, endpoint: &Endpoint) -> Option<&Route> {
        self.routes.iter().find(|r| r.host.endpoint().same(endpoint))
    }
}

/// The computers with more than one route.
#[derive(Debug, Default, PartialEq, Eq)]
struct Book {
    computers: Vec<Arc<Computer>>,
    /// By route id, aliases included.
    by_id: HashMap<String, usize>,
}

#[derive(Default)]
struct State {
    /// `None` until something asked for it or [`rebuild`] ran.
    book: Option<Arc<Book>>,
    /// `None` until read.
    ids: Option<HostIds>,
    /// What [`recognize`] compared last.
    recognized: Option<Compared>,
}

/// SSH addresses to recognize, and the paired computers that are up: their
/// goattyd's host key and an address.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Compared {
    addresses: BTreeSet<String>,
    computers: BTreeMap<String, String>,
}

/// Held while `host-ids.json` is written, so the last state wins without the
/// UI thread waiting for the disk on [`STATE`].
static SAVING: Mutex<()> = Mutex::new(());

static STATE: Mutex<State> = Mutex::new(State { book: None, ids: None, recognized: None });

// ---- grouping (pure) ----------------------------------------------------------

/// Where an SSH host's configuration says it is.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Address {
    user: Option<String>,
    host: String,
    port: u16,
    proxied: bool,
}

impl Address {
    /// `host` as ssh is given it (an alias, `host`, `user@host` or
    /// `ssh://user@host:port`), with what `~/.ssh/config` says about it.
    fn of(host: &str, config: &[ConfigHost]) -> Self {
        let find = |name: &str| config.iter().find(|c| c.alias == name);
        let url = host.strip_prefix("ssh://");
        let rest = url.unwrap_or(host).trim_end_matches('/');
        let (user, rest) = match rest.rsplit_once('@') {
            Some((u, h)) if find(host).is_none() => (Some(u.to_owned()), h),
            _ => (None, rest),
        };
        let (name, port) = if url.is_some() { tailscale::parse_host_port(rest) } else { (rest.to_owned(), None) };
        let c = find(&name);
        Self {
            user: user.or_else(|| c.and_then(|c| c.user.clone())),
            host: normal(c.and_then(|c| c.hostname.as_deref()).unwrap_or(&name)),
            port: port.or_else(|| c.and_then(|c| c.port)).unwrap_or(22),
            proxied: c.is_some_and(|c| c.proxied),
        }
    }

    /// What a learned key is tied to (`SshId::target`).
    fn target(&self) -> String {
        let user = self.user.as_deref().unwrap_or_default();
        format!("{user}@{}:{}{}", self.host, self.port, if self.proxied { " proxied" } else { "" })
    }

    fn kind(&self) -> Kind {
        match self.host.parse::<IpAddr>() {
            Ok(ip) if tailscale::is_tailnet_ip(&ip) => Kind::SshTailscale,
            Ok(ip) if lan::is_private_lan_ip(ip) => Kind::SshLan,
            Ok(_) => Kind::Ssh,
            Err(_) if self.host.ends_with(".ts.net") => Kind::SshTailscale,
            Err(_) if LAN_DOMAINS.iter().any(|d| self.host.ends_with(d)) => Kind::SshLan,
            Err(_) => Kind::Ssh,
        }
    }
}

/// Domains home networks give their computers.
const LAN_DOMAINS: [&str; 5] = [".local", ".lan", ".home", ".home.arpa", ".fritz.box"];

fn normal(name: &str) -> String {
    name.trim().trim_end_matches('.').to_ascii_lowercase()
}

/// A computer LAN discovery, Tailscale or pairing knows, by all its addresses.
#[derive(Debug, Default)]
struct Machine {
    key: Option<String>,
    /// Full names and addresses.
    names: Vec<String>,
    /// Names without a domain.
    short: Vec<String>,
}

/// An address only one computer can have: a full DNS name or a tailnet IP
/// (the router gives a LAN address to somebody else tomorrow).
fn is_unique(name: &str) -> bool {
    match name.parse::<IpAddr>() {
        Ok(ip) => tailscale::is_tailnet_ip(&ip),
        Err(_) => name.contains('.') && !LAN_DOMAINS.iter().any(|d| name.ends_with(d)),
    }
}

#[derive(Default)]
struct Machines(Vec<Machine>);

impl Machines {
    fn new(known: &[&KnownHost], discovery: Option<&Discovery>) -> Self {
        let mut out = Self::default();
        // Live addresses first, then the ones from when a host was paired.
        for d in discovery.into_iter().flat_map(|d| &d.devices).map(|f| &f.device) {
            let node = d.tailscale.as_ref().map(|t| &t.node);
            let names = d.lan.iter().map(|l| l.addr.as_str()).chain(node.into_iter().flat_map(node_names));
            out.add(Some(&d.key), names, &d.name);
        }
        for h in known {
            let names = [h.dns.as_str(), &h.addr, &h.addr6, h.lan_addr.as_deref().unwrap_or_default()];
            out.add(Some(&h.key), names.into_iter().filter(|n| !n.starts_with("lan:")), &h.name);
        }
        for n in discovery.and_then(|d| d.tailscale.running()).into_iter().flat_map(|s| &s.peers) {
            out.add(None, node_names(n), &n.name);
        }
        out
    }

    fn add<'a>(&mut self, key: Option<&str>, names: impl Iterator<Item = &'a str>, short: &str) {
        let names: Vec<String> = names.map(normal).filter(|n| !n.is_empty()).collect();
        let mut shorts: Vec<String> = vec![normal(short)];
        shorts.extend(names.iter().filter(|n| n.ends_with(".ts.net")).filter_map(|n| n.split('.').next()).map(str::to_owned));
        let same = |m: &Machine| match (m.key.as_deref(), key) {
            (Some(a), Some(b)) => a == b,
            _ => m.names.iter().any(|n| is_unique(n) && names.contains(n)),
        };
        let m = match self.0.iter().position(same) {
            Some(i) => &mut self.0[i],
            None => {
                self.0.push(Machine::default());
                self.0.last_mut().expect("just pushed")
            }
        };
        m.key = m.key.take().or_else(|| key.map(str::to_owned));
        m.names.extend(names);
        m.short.extend(shorts);
    }

    fn with_key(&self, key: &str) -> Option<usize> {
        self.0.iter().position(|m| m.key.as_deref() == Some(key))
    }

    /// The one computer `host` means; `None` when it could be several.
    fn find(&self, host: &str) -> Option<usize> {
        let bare = LAN_DOMAINS.iter().find_map(|d| host.strip_suffix(d)).unwrap_or(host);
        let one = |hit: &dyn Fn(&Machine) -> bool| {
            let mut it = self.0.iter().enumerate().filter(|(_, m)| hit(m)).map(|(i, _)| i);
            it.next().filter(|_| it.next().is_none())
        };
        one(&|m| m.names.iter().any(|n| n == host)).or_else(|| {
            (!bare.is_empty() && !bare.contains('.') && !bare.contains(':')).then(|| one(&|m| m.short.iter().any(|n| n == bare))).flatten()
        })
    }
}

fn node_names(n: &tailscale::Node) -> impl Iterator<Item = &str> {
    std::iter::once(n.dns.as_str()).chain(n.addrs.iter().map(String::as_str))
}

/// What tells one goattyd from another.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Identity {
    Key(String),
    /// Not connected to yet: an address and who logs in there.
    At {
        place: String,
        user: Option<String>,
        port: u16,
    },
}

struct Input<'a> {
    ssh: &'a ClientSettings,
    config: &'a [ConfigHost],
    known: &'a [KnownHost],
    discovery: Option<&'a Discovery>,
    ids: &'a HostIds,
    /// Who ssh logs in as when nothing says otherwise.
    me: Option<String>,
}

fn build(input: &Input<'_>) -> Book {
    let ssh = &input.ssh.ssh;
    if !ssh.merge_routes {
        return Book::default();
    }
    let changed = |h: &KnownHost| {
        input.discovery.is_some_and(|d| d.devices.iter().any(|f| f.key_changed && f.known_dns.as_deref() == Some(h.dns.as_str())))
    };
    // A paired host whose key changed can't be connected to until it's paired again.
    let known: Vec<&KnownHost> = input.known.iter().filter(|h| !changed(h)).collect();
    let machines = Machines::new(&known, input.discovery);

    struct SshRoute {
        host: String,
        name: Option<String>,
        addr: Address,
        machine: Option<usize>,
        at: Option<Identity>,
        learned: Option<String>,
    }
    let routes: Vec<SshRoute> = hosts::entries(input.ssh, input.config)
        .into_iter()
        .filter(|e| !e.plain)
        .map(|e| {
            let addr = Address::of(&e.host, input.config);
            let by_ssh_key = || input.ids.addresses.get(&addr.host).filter(|_| addr.port == 22).and_then(|k| machines.with_key(k));
            let machine = machines.find(&addr.host).or_else(by_ssh_key);
            let place = machine.map_or_else(|| addr.host.clone(), |i| format!("#{i}"));
            let user = addr.user.clone().or_else(|| input.me.clone());
            SshRoute {
                at: (!addr.proxied).then_some(Identity::At { place, user, port: addr.port }),
                learned: input.ids.key(&e.host, &addr.target()).map(str::to_owned),
                name: (e.label != e.host).then_some(e.label),
                host: e.host,
                addr,
                machine,
            }
        })
        .collect();
    // A key learned at one address goes for every host at that address.
    let mut keys_at: HashMap<&Identity, Option<&str>> = HashMap::new();
    for r in &routes {
        if let (Some(at), Some(key)) = (&r.at, r.learned.as_deref()) {
            keys_at.entry(at).and_modify(|k| *k = k.filter(|k| *k == key)).or_insert(Some(key));
        }
    }
    // Whether `user` is the only one the SSH hosts log in as on computer `m`.
    // Root is mostly a second account, next to the one goattyd runs as.
    let only_user = |m: usize, user: &Option<String>| {
        let mut there = routes.iter().filter(|r| r.machine == Some(m)).filter_map(|r| r.at.as_ref());
        user.as_deref().is_some_and(|u| u != "root") && there.all(|at| matches!(at, Identity::At { user: u, port: 22, .. } if u == user))
    };
    // With whether the account is only assumed to be the goattyd's.
    let identify = |r: &SshRoute| -> Option<(Identity, bool)> {
        let known_as = |id| Some((id, false));
        if let Some(k) = &r.learned {
            return known_as(Identity::Key(k.clone()));
        }
        let at = r.at.as_ref()?;
        if let Some(k) = keys_at.get(at) {
            return k.and_then(|k| known_as(Identity::Key(k.to_owned())));
        }
        // The address of a paired computer: its goattyd, if it's the same user's.
        let Identity::At { user, port, .. } = at else { return None };
        let key = r.machine.and_then(|i| machines.0[i].key.as_deref()).filter(|k| known.iter().any(|h| h.key == *k));
        if let Some(key) = key.filter(|_| *port == 22) {
            let (same_user, assumed) = match input.ids.users.get(key) {
                Some(theirs) => (user.as_ref() == Some(theirs), false),
                None if user == &input.me => (true, false),
                None => (r.machine.is_some_and(|m| only_user(m, user)), true),
            };
            if same_user {
                return Some((Identity::Key(key.to_owned()), assumed));
            }
        }
        known_as(at.clone())
    };

    let mut found: Vec<(Identity, Option<String>, Vec<Route>)> = known
        .iter()
        .map(|h| {
            let host = HostRef::Tailnet { dns: h.dns.clone(), name: h.name.clone() };
            let aliases = h.aliases.iter().map(|a| format!("tailnet:{a}")).collect();
            (Identity::Key(h.key.clone()), None, vec![Route { host, kind: Kind::Paired, aliases, assumed: false }])
        })
        .collect();
    for r in &routes {
        let Some((id, assumed)) = identify(r) else { continue };
        let route = Route { host: HostRef::Ssh(r.host.clone()), kind: r.addr.kind(), aliases: Vec::new(), assumed };
        match found.iter_mut().find(|(i, _, _)| *i == id) {
            Some((_, name, list)) => {
                *name = name.take().or_else(|| r.name.clone());
                list.push(route);
            }
            None => found.push((id, r.name.clone(), vec![route])),
        }
    }

    let mut book = Book::default();
    for (id, name, routes) in found.into_iter().filter(|(_, _, r)| r.len() > 1) {
        let at = book.computers.len();
        for r in &routes {
            book.by_id.extend(r.aliases.iter().map(|a| (a.clone(), at)));
        }
        let ids: Vec<String> = routes.iter().map(Route::id).collect();
        book.by_id.extend(ids.iter().map(|i| (i.clone(), at)));
        let picked = ids.iter().position(|i| ssh.first_routes.contains(i));
        let mut order: Vec<usize> = (0..routes.len()).collect();
        order.sort_by_key(|&i| (picked != Some(i), !prefers(ssh, routes[i].kind), routes[i].kind));
        book.computers.push(Arc::new(Computer {
            key: match id {
                Identity::Key(k) => Some(k),
                Identity::At { .. } => None,
            },
            label: name.unwrap_or_else(|| routes[0].host.label().to_owned()),
            routes,
            order,
            picked: picked.is_some(),
        }));
    }
    book
}

fn prefers(ssh: &SshSettings, kind: Kind) -> bool {
    kind == match ssh.prefer_route {
        RoutePreference::Paired => Kind::Paired,
        RoutePreference::SshLan => Kind::SshLan,
        RoutePreference::SshTailscale => Kind::SshTailscale,
    }
}

// ---- the book in use ----------------------------------------------------------

fn me() -> Option<String> {
    std::env::var(if cfg!(windows) { "USERNAME" } else { "USER" }).ok().filter(|u| !u.is_empty())
}

fn load_ids() -> HostIds {
    host_ids::state_file().map(|p| HostIds::load(&p)).unwrap_or_default()
}

/// Read the computers from goatty's files if nothing did yet: windows
/// reopen before the app has its settings. Reads a few small files.
pub fn load() {
    let mut state = STATE.lock();
    if state.book.is_some() {
        return;
    }
    let settings = goatty_config::client_file().map(|p| goatty_config::store::load::<ClientSettings>(&p).value).unwrap_or_default();
    let known = crate::tailnet::paths().map(|p| goatty_client::tailnet::known_hosts(&p)).unwrap_or_default();
    let ids = state.ids.get_or_insert_with(load_ids);
    let input = Input { ssh: &settings, config: &ssh_config::user_hosts(), known: &known, discovery: None, ids, me: me() };
    state.book = Some(Arc::new(build(&input)));
}

fn by_id(id: &str) -> Option<Arc<Computer>> {
    let state = STATE.lock();
    let book = state.book.as_ref()?;
    book.by_id.get(id).map(|&i| book.computers[i].clone())
}

/// The computer behind `host`, when it has other routes too.
pub fn computer(host: &HostRef) -> Option<Arc<Computer>> {
    match host {
        HostRef::Ssh(h) => by_id(&format!("ssh:{h}")),
        HostRef::Tailnet { dns, .. } => by_id(&format!("tailnet:{dns}")),
        HostRef::Local | HostRef::Wsl(_) => None,
    }
}

/// [`computer`] for an endpoint (a custom goattyd path is on its own).
pub fn of(endpoint: &Endpoint) -> Option<Arc<Computer>> {
    match endpoint {
        Endpoint::Ssh(_) | Endpoint::Tailnet(_) => by_id(&pool::key(endpoint)?),
        _ => None,
    }
}

/// Whether both lead to the same goattyd.
pub fn same_host(a: &Endpoint, b: &Endpoint) -> bool {
    a.same(b) || of(a).is_some_and(|c| c.route(b).is_some())
}

/// The route that names `host`'s computer: `host` itself without others.
pub fn canonical(host: HostRef) -> HostRef {
    match computer(&host) {
        Some(c) => c.lead().host.clone(),
        None => host,
    }
}

/// Whether `host` is listed under another route of its computer.
pub fn listed_elsewhere(host: &HostRef) -> bool {
    computer(host).is_some_and(|c| c.lead().host != *host)
}

/// What else the host shown as `name` is called: its other routes' names.
pub fn other_names(name: &str) -> Vec<String> {
    let state = STATE.lock();
    let Some(book) = &state.book else { return Vec::new() };
    let all = book.computers.iter().find(|c| c.routes.iter().any(|r| r.host.label() == name));
    all.into_iter().flat_map(|c| &c.routes).map(|r| r.host.label().to_owned()).filter(|n| n != name).collect()
}

/// What to connect to `endpoint` with: its computer's name and routes.
/// Reads the computers first if needed. A host whose account is only assumed
/// to be the paired goattyd's is connected to as asked, which tells.
pub fn plan(endpoint: Endpoint) -> (Endpoint, Vec<Endpoint>) {
    if matches!(endpoint, Endpoint::Ssh(_) | Endpoint::Tailnet(_)) {
        load();
    }
    match of(&endpoint) {
        Some(c) if !c.route(&endpoint).is_some_and(|r| r.assumed) => (c.lead().host.endpoint(), c.endpoints()),
        _ => (endpoint, Vec::new()),
    }
}

/// The route to `endpoint`'s computer that ran into `problem`: where goattyd
/// can be installed or restarted.
pub fn with_problem(endpoint: &Endpoint, problem: &RemoteProblem) -> Endpoint {
    let (RemoteProblem::NotInstalled { host, .. } | RemoteProblem::Incompatible { host, .. }) = problem;
    let route = of(endpoint).and_then(|c| c.routes.iter().find(|r| r.host == HostRef::Ssh(host.clone())).map(|r| r.host.endpoint()));
    route.unwrap_or_else(|| endpoint.clone())
}

/// Follow the settings, `~/.ssh/config` and what discovery finds.
pub fn init(cx: &mut App) {
    let mut last = None;
    cx.observe_global::<AppSettings>(move |cx| {
        // Settings change for many reasons (a color being dragged).
        let ssh = &cx.global::<AppSettings>().client.ssh;
        if last.as_ref() != Some(ssh) {
            last = Some(ssh.clone());
            rebuild(cx);
        }
    })
    .detach();
    cx.observe_global::<HostList>(rebuild).detach();
    cx.observe_global::<TailnetList>(rebuild).detach();
    cx.observe_global::<HostList>(recognize).detach();
    cx.observe_global::<TailnetList>(recognize).detach();
}

/// The SSH addresses no computer is known to have, and the paired computers
/// that are up, whose SSH servers could be the ones there.
fn to_compare(ssh: &ClientSettings, config: &[ConfigHost], known: &[KnownHost], discovery: &Discovery) -> Compared {
    let paired: Vec<&KnownHost> = known.iter().collect();
    let machines = Machines::new(&paired, Some(discovery));
    let addresses = hosts::entries(ssh, config)
        .into_iter()
        .filter(|e| !e.plain)
        .map(|e| Address::of(&e.host, config))
        .filter(|a| a.port == 22 && !a.proxied && machines.find(&a.host).is_none())
        .map(|a| a.host)
        .collect();
    // Without a TUN device, plain sockets don't reach tailnet addresses.
    let tun = discovery.tailscale.running().is_some_and(|s| s.tun);
    let up = discovery.devices.iter().filter(|f| !f.key_changed && known.iter().any(|h| h.key == f.device.key));
    let computers = up.filter_map(|f| {
        let d = &f.device;
        let tailnet = d.tailscale.as_ref().filter(|_| tun).and_then(|t| t.node.addr());
        let addr = tailnet.or_else(|| d.lan.as_ref().map(|l| l.addr.as_str()))?;
        Some((d.key.clone(), addr.to_owned()))
    });
    Compared { addresses, computers: computers.collect() }
}

/// Which goattyd's computer each address is, by the SSH host keys
/// `known_hosts` has for the address and the ones the computers show. `None`:
/// certainly none of those that showed any, or it could be several.
fn match_ssh_keys(
    addresses: &BTreeMap<String, Vec<String>>,
    computers: &BTreeMap<String, Vec<String>>,
) -> BTreeMap<String, Option<String>> {
    let one = |keys: &[String]| {
        let mut hit = computers.iter().filter(|(_, shown)| shown.iter().any(|k| keys.contains(k))).map(|(goattyd, _)| goattyd);
        hit.next().filter(|_| hit.next().is_none()).cloned()
    };
    addresses.iter().map(|(a, keys)| (a.clone(), one(keys))).collect()
}

/// Recognize paired computers behind SSH addresses nothing else ties to them
/// (a server's public address) by their SSH host keys, and remember them
/// (`HostIds::addresses`). Runs again only when there's something new to
/// compare: it asks the SSH servers of the user's paired computers.
fn recognize(cx: &mut App) {
    let Some(config) = cx.try_global::<HostList>().filter(|l| l.read).map(|l| l.discovered.clone()) else { return };
    let Some((known, Some(discovery))) = cx.try_global::<TailnetList>().map(|l| (l.known.clone(), l.discovery.clone())) else { return };
    let ssh = &cx.global::<AppSettings>().client;
    if !ssh.ssh.merge_routes {
        return;
    }
    let compare = to_compare(ssh, &config, &known, &discovery);
    if compare.addresses.is_empty() || compare.computers.is_empty() {
        return;
    }
    {
        let mut state = STATE.lock();
        if state.recognized.as_ref() == Some(&compare) {
            return;
        }
        state.recognized = Some(compare.clone());
    }
    cx.spawn(async move |cx| {
        let found = cx
            .background_executor()
            .spawn(async move {
                let addresses: BTreeMap<String, Vec<String>> =
                    compare.addresses.into_iter().map(|a| (a.clone(), ssh_keys::known(&a))).filter(|(_, keys)| !keys.is_empty()).collect();
                if addresses.is_empty() {
                    return false;
                }
                let at: Vec<&str> = compare.computers.values().map(String::as_str).collect();
                let mut shown = ssh_keys::scan(&at);
                let computers: BTreeMap<String, Vec<String>> =
                    compare.computers.iter().filter_map(|(key, addr)| Some((key.clone(), shown.remove(addr)?))).collect();
                let matches = match_ssh_keys(&addresses, &computers);
                log::debug!("ssh host keys: {} addresses, {} computers answered", addresses.len(), computers.len());
                update_ids(|ids| {
                    for (address, goattyd) in matches {
                        match goattyd {
                            Some(k) => drop(ids.addresses.insert(address, k)),
                            // Another computer has the address now. One that didn't answer may still have it.
                            None if ids.addresses.get(&address).is_some_and(|k| computers.contains_key(k)) => {
                                drop(ids.addresses.remove(&address))
                            }
                            None => {}
                        }
                    }
                })
            })
            .await;
        if found {
            cx.update(rebuild);
        }
    })
    .detach();
}

/// Change what was learned and save it; whether anything changed. Blocks.
fn update_ids(change: impl FnOnce(&mut HostIds)) -> bool {
    let _saving = SAVING.lock();
    let mut state = STATE.lock();
    let ids = state.ids.get_or_insert_with(load_ids);
    let before = ids.clone();
    change(ids);
    if *ids == before {
        return false;
    }
    let ids = ids.clone();
    drop(state);
    if let Some(path) = host_ids::state_file()
        && let Err(e) = ids.save(&path)
    {
        log::warn!("couldn't save {}: {e}", path.display());
    }
    true
}

/// Work out the computers again. Open connections get the routes theirs has
/// now, for the next time they connect.
pub fn rebuild(cx: &mut App) {
    // Before the first read, the config would seem to have no hosts.
    let Some(config) = cx.try_global::<HostList>().filter(|l| l.read).map(|l| l.discovered.clone()) else { return };
    let tailnet = cx.try_global::<TailnetList>().filter(|l| l.has_read());
    let (known, discovery) = match tailnet {
        Some(l) => (l.known.clone(), l.discovery.clone()),
        None => (Arc::new(crate::tailnet::known()), None),
    };
    let changed = {
        let mut state = STATE.lock();
        let ids = state.ids.get_or_insert_with(load_ids);
        let ssh = &cx.global::<AppSettings>().client;
        let book = build(&Input { ssh, config: &config, known: &known, discovery: discovery.as_deref(), ids, me: me() });
        let changed = state.book.as_deref() != Some(&book);
        state.book = Some(Arc::new(book));
        changed
    };
    if !changed {
        return;
    }
    for conn in pool::all() {
        // Keep what the connection learned about its routes (a Windows host,
        // the shared login).
        let old = conn.routes();
        let Some(c) = of(conn.endpoint()) else {
            // Its other routes turned out to lead elsewhere (another account).
            let now = conn.route();
            conn.set_routes(old.into_iter().filter(|r| r.same(conn.endpoint()) || r.same(&now)).collect());
            continue;
        };
        conn.set_routes(c.endpoints().into_iter().map(|e| old.iter().find(|o| o.same(&e)).cloned().unwrap_or(e)).collect());
    }
    // The lists that show hosts observe it.
    cx.default_global::<HostList>();
    cx.global_mut::<HostList>();
}

/// `conn` leads to the goattyd with the host key `key`.
pub fn learn(conn: &Connection, key: &str, cx: &mut App) {
    let config = cx.try_global::<HostList>().map(|l| (l.read, l.discovered.clone()));
    let route = conn.route();
    let ssh = match &route {
        Endpoint::Ssh(t) if t.remote_daemon.is_none() => Some(t.host.clone()),
        Endpoint::Tailnet(_) => None,
        _ => return,
    };
    let user = conn.host().user;
    let host = key.to_owned();
    cx.spawn(async move |cx| {
        let learned = cx
            .background_executor()
            .spawn(async move {
                let ssh = ssh.map(|name| {
                    let target = match config {
                        Some((true, c)) => Address::of(&name, &c).target(),
                        _ => Address::of(&name, &ssh_config::user_hosts()).target(),
                    };
                    (name, SshId { key: host.clone(), target })
                });
                update_ids(|ids| {
                    ids.ssh.extend(ssh);
                    if !user.is_empty() {
                        ids.users.insert(host, user);
                    }
                })
            })
            .await;
        if learned {
            cx.update(rebuild);
        }
    })
    .detach();
}

/// A host that leads to the goattyd with host key `key`: its computer's first
/// route, else the paired host or an SSH host it was learned for that still
/// means the same address. Not a host set to plain SSH. Reads a few small
/// files: call off the UI thread.
pub fn host_with_key(key: &str, ssh: &SshSettings) -> Option<HostRef> {
    load();
    let (known, config) = (crate::tailnet::known(), ssh_config::user_hosts());
    let mut state = STATE.lock();
    let computers = state.book.clone();
    let found = computers.iter().flat_map(|b| &b.computers).find(|c| c.key.as_deref() == Some(key));
    if let Some(c) = found {
        return Some(c.lead().host.clone());
    }
    leads_to_key(key, ssh, &config, &known, state.ids.get_or_insert_with(load_ids))
}

fn leads_to_key(key: &str, ssh: &SshSettings, config: &[ConfigHost], known: &[KnownHost], ids: &HostIds) -> Option<HostRef> {
    if let Some(h) = known.iter().find(|h| h.key == key) {
        return Some(HostRef::Tailnet { dns: h.dns.clone(), name: h.name.clone() });
    }
    let usable = |h: &&String| !ssh.plain(h) && ids.key(h, &Address::of(h, config).target()) == Some(key);
    ids.ssh.keys().find(usable).map(|h| HostRef::Ssh(h.clone()))
}

// ---- picking a route ----------------------------------------------------------

/// Try `route` first for `computer` from now on (`None`: automatic again),
/// and move an open connection to it.
pub fn pick(computer: &Computer, route: Option<&Route>, cx: &mut App) {
    let ids: Vec<String> = computer.routes.iter().map(Route::id).collect();
    let first = route.map(Route::id);
    AppSettings::update(cx, |s| {
        s.ssh.first_routes.retain(|r| !ids.contains(r));
        s.ssh.first_routes.extend(first);
    });
    let Some(route) = route.cloned() else { return };
    let endpoint = route.host.endpoint();
    for conn in pool::all().into_iter().filter(|c| computer.route(c.endpoint()).is_some()) {
        if !conn.is_connected() || !conn.route().same(&endpoint) {
            switch(conn, endpoint.clone(), computer.label.clone(), route.label(), cx, |_, _| {});
        }
    }
}

/// How long moving a connection to another route may take (ssh may ask for
/// a password).
const SWITCH_TIMEOUT: Duration = Duration::from_secs(45);

/// Move `conn` to `route`, telling the user how it went; its tabs stay.
/// `then` learns whether it worked.
pub fn switch(
    conn: Arc<Connection>,
    route: Endpoint,
    host: String,
    how: String,
    cx: &mut App,
    then: impl FnOnce(bool, &mut App) + 'static,
) {
    let key = format!("hosts.route.{host}");
    let id = toast::show(cx, Toast::loading(format!("Switching {host}…")).body(how.clone()).key(key.clone()));
    cx.spawn(async move |cx| {
        let c = conn.clone();
        let to = route.clone();
        let ok = cx.background_executor().spawn(async move { c.switch_route(&to, SWITCH_TIMEOUT) }).await;
        cx.update(|cx| {
            let toast = if ok {
                Toast::success(format!("Switched {host}")).body(how)
            } else {
                let now = conn.route();
                let now = match of(&now).as_ref().and_then(|c| c.route(&now)) {
                    Some(r) if conn.is_connected() => format!("Still connected: {}.", r.label()),
                    _ if conn.is_connected() => format!("Still connected to {}.", now.label()),
                    _ => "goatty keeps trying to connect.".into(),
                };
                Toast::warning(format!("Couldn't reach {host} that way")).body(format!("{how} didn't work. {now}"))
            };
            toast::update(cx, id, toast.key(key));
            then(ok, cx);
        });
    })
    .detach();
}

/// "Pick a host's connection…": every computer with more than one route.
pub fn ask_pick(window: &mut gpui::Window, cx: &mut App) {
    use crate::command_palette::{Ask, Field};
    let computers = STATE.lock().book.clone().map(|b| b.computers.clone()).unwrap_or_default();
    if computers.is_empty() {
        let body = "goatty found no computer it can reach in more than one way.";
        toast::show(cx, Toast::info("Nothing to choose").body(body).key("hosts.route"));
        return;
    }
    let mut choices: BTreeMap<String, (Arc<Computer>, Option<Route>)> = BTreeMap::new();
    let mut options = Vec::new();
    for c in computers {
        let automatic = format!("auto:{}", c.lead().id());
        options.push((automatic.clone(), format!("{}: Automatic", c.label), automatic_detail(&c)));
        choices.insert(automatic, (c.clone(), None));
        for r in &c.routes {
            options.push((r.id(), format!("{}: {}", c.label, r.label()), r.network().unwrap_or_default().to_owned()));
            choices.insert(r.id(), (c.clone(), Some(r.clone())));
        }
    }
    let ask = Ask::new("Pick a host's connection", vec![Field::choice("route", "Connection", options)], move |answers, _, cx| {
        if let Some((computer, route)) = choices.get(&answers["route"]) {
            pick(computer, route.as_ref(), cx);
        }
    });
    crate::command_palette::ask(window, cx, ask);
}

/// What "Automatic" does for `c`.
pub fn automatic_detail(c: &Computer) -> String {
    // With a route picked, `ordered` doesn't say what comes first without it.
    match c.ordered().next().filter(|_| !c.picked) {
        Some(r) => format!("First: {}. Then the others", r.label()),
        None => "First the preferred kind, then the others".into(),
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use goatty_config::SshHost;

    use super::*;

    fn known(name: &str, key: &str, lan: Option<&str>) -> KnownHost {
        KnownHost {
            dns: format!("{name}.tail1.ts.net"),
            name: name.into(),
            addr: "100.64.0.7".into(),
            addr6: String::new(),
            port: 7447,
            key: key.into(),
            paired_unix: 0,
            lan_addr: lan.map(Into::into),
            lan_port: lan.map(|_| 7447),
            encrypted: true,
            aliases: vec!["lan:abc".into()],
        }
    }

    fn settings(hosts: &[&str]) -> ClientSettings {
        let mut s = ClientSettings::default();
        s.ssh.hosts = hosts.iter().map(|h| SshHost { host: (*h).into(), ..Default::default() }).collect();
        s
    }

    fn config(alias: &str, hostname: &str, user: Option<&str>) -> ConfigHost {
        ConfigHost { alias: alias.into(), hostname: Some(hostname.into()), user: user.map(Into::into), ..Default::default() }
    }

    fn book(s: &ClientSettings, config: &[ConfigHost], known: &[KnownHost], ids: &HostIds) -> Book {
        build(&Input { ssh: s, config, known, discovery: None, ids, me: Some("me".into()) })
    }

    /// A computer the SSH hosts `hosts` lead to.
    pub(crate) fn computer_of(hosts: &[&str]) -> Arc<Computer> {
        let ids: Vec<(&str, &str, String)> = hosts.iter().map(|h| (*h, "k", Address::of(h, &[]).target())).collect();
        let ids: Vec<(&str, &str, &str)> = ids.iter().map(|(h, k, t)| (*h, *k, t.as_str())).collect();
        book(&settings(hosts), &[], &[], &learned(&ids)).computers[0].clone()
    }

    /// Each computer's routes as ids, in the order they are tried.
    fn orders(b: &Book) -> Vec<Vec<String>> {
        b.computers.iter().map(|c| c.ordered().map(Route::id).collect()).collect()
    }

    fn learned(entries: &[(&str, &str, &str)]) -> HostIds {
        let ssh = entries.iter().map(|(h, k, t)| ((*h).into(), SshId { key: (*k).into(), target: (*t).into() })).collect();
        HostIds { ssh, ..Default::default() }
    }

    #[test]
    fn one_computer_four_ways() {
        let s = settings(&["192.168.1.5", "100.64.0.7", "box", "elsewhere"]);
        let b = book(&s, &[], &[known("box", "k", Some("192.168.1.5"))], &HostIds::default());
        assert_eq!(orders(&b), [["tailnet:box.tail1.ts.net", "ssh:192.168.1.5", "ssh:box", "ssh:100.64.0.7"]]);
        assert_eq!(b.computers[0].label, "box");
        assert!(b.by_id.contains_key("tailnet:lan:abc") && !b.by_id.contains_key("ssh:elsewhere"));
    }

    #[test]
    fn preference_and_picked_route_come_first_without_renaming() {
        let mut s = settings(&["192.168.1.5", "box.tail1.ts.net"]);
        let hosts = [known("box", "k", Some("192.168.1.5"))];
        s.ssh.prefer_route = RoutePreference::SshLan;
        let b = book(&s, &[], &hosts, &HostIds::default());
        assert_eq!(orders(&b), [["ssh:192.168.1.5", "tailnet:box.tail1.ts.net", "ssh:box.tail1.ts.net"]]);
        s.ssh.first_routes = vec!["ssh:box.tail1.ts.net".into()];
        let b = book(&s, &[], &hosts, &HostIds::default());
        assert_eq!(orders(&b), [["ssh:box.tail1.ts.net", "ssh:192.168.1.5", "tailnet:box.tail1.ts.net"]]);
        assert!(b.computers[0].picked);
        assert_eq!(b.computers[0].lead().id(), "tailnet:box.tail1.ts.net");
        s.ssh.merge_routes = false;
        assert_eq!(book(&s, &[], &hosts, &HostIds::default()), Book::default());
    }

    #[test]
    fn another_user_is_another_host_until_its_key_says_otherwise() {
        let hosts = [known("box", "k", Some("192.168.1.5"))];
        let s = settings(&["root@192.168.1.5"]);
        assert!(orders(&book(&s, &[], &hosts, &HostIds::default())).is_empty());
        // The paired goattyd turned out to be root's.
        let mut ids = HostIds::default();
        ids.users.insert("k".into(), "root".into());
        assert_eq!(orders(&book(&s, &[], &hosts, &ids)).len(), 1);
        // And then `me` isn't.
        assert!(orders(&book(&settings(&["192.168.1.5"]), &[], &hosts, &ids)).is_empty());
        // Connected once: the key decides.
        let ids = learned(&[("root@192.168.1.5", "k", "root@192.168.1.5:22")]);
        assert_eq!(orders(&book(&s, &[], &hosts, &ids)).len(), 1);
        let ids = learned(&[("192.168.1.5", "other", "@192.168.1.5:22")]);
        assert!(orders(&book(&settings(&["192.168.1.5"]), &[], &hosts, &ids)).is_empty());
    }

    #[test]
    fn a_public_address_is_recognized_by_its_ssh_host_key() {
        let conf = [config("vps", "203.0.113.5", None), ConfigHost { port: Some(2222), ..config("inside", "203.0.113.5", None) }];
        let hosts = [known("box", "k", None)];
        let s = ClientSettings::default();
        assert!(orders(&book(&s, &conf, &hosts, &HostIds::default())).is_empty());
        let mut ids = HostIds::default();
        ids.addresses.insert("203.0.113.5".into(), "k".into());
        let b = book(&s, &conf, &hosts, &ids);
        assert_eq!(orders(&b), [["tailnet:box.tail1.ts.net", "ssh:vps"]]);
        // Another account there is another goattyd.
        ids.users.insert("k".into(), "other".into());
        assert!(orders(&book(&s, &conf, &hosts, &ids)).is_empty());
    }

    #[test]
    fn ssh_host_keys_match_one_computer() {
        let keys = |l: &[(&str, &[&str])]| -> BTreeMap<String, Vec<String>> {
            l.iter().map(|(n, k)| ((*n).into(), k.iter().map(|k| (*k).into()).collect())).collect()
        };
        let addresses = keys(&[("a", &["ed-a", "rsa-a"]), ("b", &["ed-b"]), ("cloned", &["ed-c"])]);
        let computers = keys(&[("k1", &["ed-a"]), ("k2", &["ed-c"]), ("k3", &["ed-c"])]);
        let m = match_ssh_keys(&addresses, &computers);
        assert_eq!((m["a"].as_deref(), m["b"].as_deref(), m["cloned"].as_deref()), (Some("k1"), None, None));
    }

    #[test]
    fn the_only_account_is_assumed_until_the_first_connection() {
        let hosts = [known("box", "k", None)];
        let one = settings(&["media@100.64.0.7"]);
        let b = book(&one, &[], &hosts, &HostIds::default());
        assert_eq!(orders(&b), [["tailnet:box.tail1.ts.net", "ssh:media@100.64.0.7"]]);
        assert!(b.computers[0].routes[1].assumed);
        // Two accounts: it could be either.
        let two = settings(&["media@100.64.0.7", "deploy@100.64.0.7"]);
        assert!(orders(&book(&two, &[], &hosts, &HostIds::default())).is_empty());
        let mut ids = HostIds::default();
        ids.users.insert("k".into(), "media".into());
        let b = book(&two, &[], &hosts, &ids);
        assert_eq!(orders(&b), [["tailnet:box.tail1.ts.net", "ssh:media@100.64.0.7"]]);
        assert!(!b.computers[0].routes[1].assumed);
        ids.users.insert("k".into(), "somebody".into());
        assert!(orders(&book(&one, &[], &hosts, &ids)).is_empty());
    }

    #[test]
    fn learned_keys_join_hosts_whose_addresses_dont() {
        let conf = [config("home", "192.168.1.5", Some("pi")), config("away", "pi.example.org", Some("pi"))];
        let s = ClientSettings::default();
        assert!(orders(&book(&s, &conf, &[], &HostIds::default())).is_empty());
        let ids = learned(&[("home", "k", "pi@192.168.1.5:22"), ("away", "k", "pi@pi.example.org:22")]);
        let b = book(&s, &conf, &[], &ids);
        assert_eq!(orders(&b), [["ssh:home", "ssh:away"]]);
        assert_eq!(b.computers[0].key.as_deref(), Some("k"));
        // The alias means another address now: what was learned is stale.
        let moved = [conf[0].clone(), config("away", "vps.example.org", Some("pi"))];
        assert!(orders(&book(&s, &moved, &[], &ids)).is_empty());
    }

    #[test]
    fn same_address_same_host_except_other_ports_proxies_and_plain_ssh() {
        let mut s = settings(&["me@10.0.0.9", "10.0.0.9"]);
        assert_eq!(orders(&book(&s, &[], &[], &HostIds::default())), [["ssh:me@10.0.0.9", "ssh:10.0.0.9"]]);
        s.ssh.edit("10.0.0.9", true, |h| h.plain = true);
        assert!(orders(&book(&s, &[], &[], &HostIds::default())).is_empty());
        let mut container = config("container", "10.0.0.9", None);
        container.port = Some(2222);
        let mut inside = config("inside", "10.0.0.9", None);
        inside.proxied = true;
        let conf = [config("nas", "10.0.0.9", None), container, inside];
        assert!(orders(&book(&ClientSettings::default(), &conf, &[], &HostIds::default())).is_empty());
    }

    #[test]
    fn a_key_leads_back_to_a_host() {
        let conf = [config("pi", "192.168.1.5", Some("pi"))];
        let ids = learned(&[("pi", "k", "pi@192.168.1.5:22"), ("old", "k2", "me@10.0.0.1:22")]);
        let mut s = ClientSettings::default().ssh;
        let at = |s: &SshSettings, key: &str, known: &[KnownHost]| leads_to_key(key, s, &conf, known, &ids);
        assert_eq!(at(&s, "k", &[]), Some(HostRef::Ssh("pi".into())));
        // Pairing needs no login.
        assert!(matches!(at(&s, "k", &[known("box", "k", None)]), Some(HostRef::Tailnet { .. })));
        // `old` means another address now.
        assert_eq!(at(&s, "k2", &[]), None);
        assert_eq!(at(&s, "unknown", &[]), None);
        s.edit("pi", true, |h| h.plain = true);
        assert_eq!(at(&s, "k", &[]), None);
    }

    #[test]
    fn addresses_as_ssh_takes_them() {
        let conf = [ConfigHost { port: Some(2200), ..config("box", "Box.Local.", Some("pi")) }];
        let a = |h: &str| Address::of(h, &conf).target();
        assert_eq!(a("box"), "pi@box.local:2200");
        assert_eq!(a("root@box"), "root@box.local:2200");
        assert_eq!(a("ssh://root@10.0.0.1:23"), "root@10.0.0.1:23");
        assert_eq!(a("me@fe80::1"), "me@fe80::1:22");
        let kind = |h: &str| Address::of(h, &conf).kind();
        assert_eq!(
            [kind("box"), kind("100.100.1.1"), kind("x.tail1.ts.net"), kind("example.org"), kind("8.8.8.8")],
            [Kind::SshLan, Kind::SshTailscale, Kind::SshTailscale, Kind::Ssh, Kind::Ssh]
        );
    }

    #[test]
    fn a_name_two_computers_share_joins_neither() {
        let mut other = known("box", "k2", None);
        other.dns = "box.tail2.ts.net".into();
        other.addr = "100.64.0.8".into();
        let b = book(&settings(&["box"]), &[], &[known("box", "k", None), other], &HostIds::default());
        assert!(orders(&b).is_empty());
    }
}
