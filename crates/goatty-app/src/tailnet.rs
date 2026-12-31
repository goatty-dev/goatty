//! Computers on the local network (LAN) and the user's tailnet that run
//! `goattyd` (#15): paired devices and auto-discovered devices, as host
//! switcher and palette entries, and pairing with a code or 6-digit match.
//!
//! Discovery runs in the background when the switcher, palette, or Network
//! page opens (`hosts::refresh`): LAN mDNS (`_goatty._tcp.local.`) and
//! Tailscale peer probes run in parallel and merge by public key. Nothing
//! polls in the background. Paired hosts connect through `Endpoint::Tailnet`
//! (over encrypted LAN TCP or Tailscale) like any other host.

use std::sync::Arc;

use goatty_client::tailnet::{self, DirectPairOutcome, Discovery, FoundDevice, Pairing};
use goatty_client::{Connection, Endpoint, RemoteProblem};
use goatty_config::{HostColor, TabSettings};
use goatty_net::Paths;
use goatty_net::discovery::DiscoveredDevice;
use goatty_net::gateway::{GatewayError, Refusal};
use goatty_net::pairing::{KnownHost, PairToken, looks_like_short_code, spaced};
use goatty_net::tailscale::Tailscale;
use gpui::{App, ClipboardItem, Global, Window};
use parking_lot::Mutex;

use crate::command_palette::input::Suggestion;
use crate::command_palette::{Ask, Command, Field};
use crate::hosts::{self, HostRef, OpenRequest};
use crate::session::AttachMode;
use crate::settings::AppSettings;
use crate::settings_window::{HostLink, HostLinkGlobal};
use crate::toast::{self, Toast};

/// goatty's tailnet/network files on this computer (device key, pinned hosts).
/// `None` without `$HOME`: never a shared temporary directory, where
/// another user could plant a key.
pub fn paths() -> Option<Paths> {
    goatty_shell::Dirs::from_env().map(|d| Paths::new(d.tailnet_dir()))
}

/// The hosts this computer paired with.
pub fn known() -> Vec<KnownHost> {
    paths().map(|p| tailnet::known_hosts(&p)).unwrap_or_default()
}

/// What the switcher knows about discovered & paired hosts across LAN and Tailscale.
#[derive(Default)]
pub struct TailnetList {
    pub known: Arc<Vec<KnownHost>>,
    /// `None` until discovery ran (or with both LAN and Tailscale discovery off).
    pub discovery: Option<Arc<Discovery>>,
    reading: bool,
    /// A refresh was asked for while one ran: run another when it ends
    /// (its results may predate a pairing or a forget).
    again: bool,
    /// When the last discovery finished: the palette opens often, and each
    /// discovery probes online peers / queries mDNS.
    finished: Option<std::time::Instant>,
}

impl TailnetList {
    /// A refresh finished: `known` is what the file says.
    pub fn has_read(&self) -> bool {
        self.finished.is_some() || self.discovery.is_some()
    }
}

/// Discovery runs at most this often unless explicitly forced.
const REDISCOVER_AFTER: std::time::Duration = std::time::Duration::from_secs(10);

impl Global for TailnetList {}

/// Re-read the paired hosts and discover again now (after pairing,
/// forgetting, or a change of the discovery settings).
pub fn refresh_now(cx: &mut App) {
    cx.default_global::<TailnetList>().finished = None;
    refresh(cx);
}

/// Re-read the paired hosts and, with `tailnet.discover` or
/// `tailnet.discover_lan`, discover peers on Tailscale and/or LAN in the
/// background (at most every few seconds); observers of [`TailnetList`] hear
/// about changes.
pub fn refresh(cx: &mut App) {
    let list = cx.default_global::<TailnetList>();
    if list.reading {
        list.again |= list.finished.is_none();
        return;
    }
    if list.finished.is_some_and(|t| t.elapsed() < REDISCOVER_AFTER) {
        return;
    }
    list.reading = true;
    let settings = cx.global::<AppSettings>().client.tailnet.clone();
    cx.spawn(async move |cx| {
        let (known, discovery) = cx
            .background_executor()
            .spawn(async move {
                let Some(paths) = paths() else { return (Vec::new(), None) };
                let known = tailnet::known_hosts(&paths);
                let any_discover = settings.discover || settings.discover_lan;
                let discovery = any_discover.then(|| {
                    tailnet::discover_all(
                        Some(&Tailscale::system()),
                        &paths,
                        goatty_net::DEFAULT_PORT,
                        settings.all_devices,
                        settings.discover,
                        settings.discover_lan,
                    )
                });
                (known, discovery)
            })
            .await;
        cx.update(|cx| {
            let l = cx.global::<TailnetList>();
            let same = *l.known == known && l.discovery.as_deref() == discovery.as_ref();
            let finished = Some(std::time::Instant::now());
            let again = cx.global::<TailnetList>().again;
            if same {
                let l = cx.global_mut::<TailnetList>();
                l.reading = false;
                l.again = false;
                l.finished = finished;
            } else {
                let (known, discovery) = (Arc::new(known), discovery.map(Arc::new));
                cx.set_global(TailnetList { known, discovery, reading: false, again: false, finished });
            }
            if again {
                refresh_now(cx);
            }
        });
    })
    .detach();
}

/// A network computer (LAN, Tailscale, or both) to offer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub dns: String,
    pub name: String,
    /// The name to show: the user's own for the computer, else `name`.
    pub label: String,
    pub paired: bool,
    /// One line: transport, path, offline, ready to pair, ….
    pub detail: String,
    /// Unified discovered device (LAN and/or Tailscale).
    pub device: Option<FoundDevice>,
    pub has_lan: bool,
    pub has_tailscale: bool,
}

/// The paired hosts (enriched with live discovery), followed by the unpaired
/// discovered devices across LAN and Tailscale.
pub fn entries(known: &[KnownHost], discovery: Option<&Discovery>) -> Vec<Entry> {
    let status = discovery.and_then(|d| d.tailscale.running());
    let find_device = |h: &KnownHost| {
        discovery.and_then(|d| {
            d.devices
                .iter()
                .find(|fd| fd.device.key == h.key || fd.known_dns.as_deref() == Some(h.dns.as_str()) || fd.device.host_id() == h.dns)
        })
    };
    let mut out: Vec<Entry> = known
        .iter()
        .map(|h| {
            let fd = find_device(h);
            let peer = status.and_then(|s| s.peer(&h.dns));
            let has_lan = h.has_lan() || fd.is_some_and(|f| f.device.lan.is_some());
            let has_tailscale = h.has_tailnet() || fd.is_some_and(|f| f.device.tailscale.is_some());
            let detail = match (fd, peer) {
                (Some(f), _) if f.key_changed => "its goatty key changed: pair again".to_string(),
                (Some(f), _) => discovered_connected_detail(&f.device),
                (None, Some(p)) if !p.online => {
                    if h.has_lan() {
                        "LAN".into()
                    } else {
                        "offline".into()
                    }
                }
                (None, Some(_)) => {
                    if h.has_lan() {
                        "LAN".into()
                    } else {
                        "not available right now".into()
                    }
                }
                (None, None) if h.is_lan_only() => "LAN".into(),
                (None, None) if status.is_some() => {
                    if h.has_lan() {
                        "LAN".into()
                    } else {
                        "not on your tailnet any more".into()
                    }
                }
                (None, None) => {
                    if has_lan && has_tailscale {
                        "LAN · tailnet".into()
                    } else if has_lan {
                        "LAN".into()
                    } else {
                        "tailnet".into()
                    }
                }
            };
            // The name the user gave one of its SSH hosts, if any.
            let host = HostRef::Tailnet { dns: h.dns.clone(), name: h.name.clone() };
            let label = crate::routes::computer(&host).map(|c| c.label.clone());
            Entry {
                dns: h.dns.clone(),
                name: h.name.clone(),
                label: label.unwrap_or_else(|| h.name.clone()),
                paired: fd.is_none_or(|f| !f.key_changed),
                detail,
                device: fd.cloned(),
                has_lan,
                has_tailscale,
            }
        })
        .collect();
    if let Some(d) = discovery {
        for fd in d.devices.iter().filter(|fd| {
            let id = fd.device.host_id();
            !known.iter().any(|h| h.key == fd.device.key || h.dns == id)
        }) {
            let via = transport_label(&fd.device);
            let detail = if fd.device.pairing { format!("{via} · ready to pair") } else { format!("{via} · not paired") };
            out.push(Entry {
                dns: fd.device.host_id(),
                name: fd.device.name.clone(),
                label: fd.device.name.clone(),
                paired: false,
                detail,
                device: Some(fd.clone()),
                has_lan: fd.device.lan.is_some(),
                has_tailscale: fd.device.tailscale.is_some(),
            });
        }
    }
    out
}

fn transport_label(d: &DiscoveredDevice) -> &'static str {
    match (&d.lan, &d.tailscale) {
        (Some(_), Some(_)) => "LAN · tailnet",
        (Some(_), None) => "LAN",
        (None, Some(_)) => "on your tailnet",
        (None, None) => "network",
    }
}

fn discovered_connected_detail(d: &DiscoveredDevice) -> String {
    match (&d.lan, &d.tailscale) {
        (Some(_), Some(ts)) => format!("LAN · {}", path(&ts.node)),
        (Some(lan), None) => format!("LAN · {}", lan.addr),
        (None, Some(ts)) => path(&ts.node),
        (None, None) => "online".into(),
    }
}

/// `tailnet · direct` or `tailnet · relay fra`.
fn path(node: &goatty_net::tailscale::Node) -> String {
    if node.direct {
        "tailnet · direct".into()
    } else if node.relay.is_empty() {
        "tailnet · relayed".into()
    } else {
        format!("tailnet · relay {}", node.relay)
    }
}

/// [`entries`] from the app's last read.
pub fn current(cx: &App) -> Vec<Entry> {
    match cx.try_global::<TailnetList>() {
        Some(l) => entries(&l.known, l.discovery.as_deref()),
        None => entries(&known(), None),
    }
}

/// The name a paired host is shown with.
pub fn name_of(dns: &str) -> String {
    known().into_iter().find(|h| h.dns == dns).map_or_else(|| dns.split('.').next().unwrap_or(dns).to_string(), |h| h.name)
}

/// The palette's command for `e`: connect to a paired host (its id makes
/// it a host for the switcher's session list), or pair with a discovered one.
pub fn command(e: &Entry) -> Command {
    let mut c = if e.paired {
        let host = HostRef::Tailnet { dns: e.dns.clone(), name: e.name.clone() };
        let id = format!("tailnet.host:{}", e.dns);
        let category = if e.has_lan && !e.has_tailscale { "LAN" } else { "Tailnet" };
        let mut c = Command::handler(&id, category, &format!("Connect to {}", e.label), move |_, cx| {
            let place = cx.global::<AppSettings>().client.ssh.open_in;
            hosts::open(cx, OpenRequest { host: host.clone(), attach: hosts::default_attach(cx), conn: None, place });
        });
        let live = hosts::live_detail(&HostRef::Tailnet { dns: e.dns.clone(), name: e.name.clone() });
        let tag = if e.has_lan && !e.has_tailscale { "LAN" } else { "tailnet" };
        c.detail = Some(live.map_or_else(|| e.detail.clone(), |l| format!("{l} · {tag}")).into());
        c
    } else {
        let found = e.device.clone();
        let again = e.device.as_ref().is_some_and(|f| f.key_changed);
        let title = if again { format!("Pair with {} again", e.name) } else { format!("Pair with {}", e.name) };
        let mut c = Command::handler(&format!("tailnet.pair:{}", e.dns), "Discovered", &title, move |window, cx| {
            if let Some(f) = &found {
                ask_pair_device(window, cx, f.device.clone());
            }
        });
        c.detail = Some(e.detail.clone().into());
        c
    };
    let mut words = vec!["tailscale", "tailnet", "lan", "local", "discovered", "remote", "pair", e.dns.as_str()];
    if let Some(f) = &e.device {
        if !f.device.os.is_empty() {
            words.push(f.device.os.as_str());
        }
        if let Some(lan) = &f.device.lan {
            words.push(lan.addr.as_str());
        }
    }
    let computer = crate::routes::computer(&HostRef::Tailnet { dns: e.dns.clone(), name: e.name.clone() });
    words.push(&e.name);
    words.extend(computer.iter().flat_map(|c| &c.routes).map(|r| r.host.label()));
    c = c.keywords(&words);
    c.only_when_searched = true;
    c
}

/// Prompt the user for the short pairing code shown on a discovered device
/// (or let them submit blank to confirm a 6-digit code on both screens).
pub fn ask_pair_device(window: &mut Window, cx: &mut App, device: DiscoveredDevice) {
    let name = device.name.clone();
    let mut field = Field::text("code", &format!("Pairing code from {name}"))
        .optional()
        .placeholder("XXXX-XXXX (or leave blank to confirm a 6-digit code)")
        .help(format!(
            "On {name}, open Settings → Network → Show pairing code (or run `goattyd net pair`). Enter the short code here, or leave blank to compare a 6-digit code on both screens."
        ));
    field.trim = true;
    let ask = Ask::new(format!("Pair with {name}"), vec![field], move |answers, _, cx| {
        let input = answers["code"].trim();
        if input.is_empty() {
            pair_device(cx, device.clone());
        } else if !PairToken::find_all(input).is_empty() {
            pair_tokens(cx, PairToken::find_all(input));
        } else {
            pair_device_short_code(cx, device.clone(), input.to_string());
        }
    });
    crate::command_palette::ask(window, cx, ask);
}

/// What the user has done so far in an interactive 6-digit pairing.
#[derive(Default)]
struct PairState {
    toast: Option<toast::ToastId>,
    confirmed_here: bool,
    cancelled: bool,
    host: Option<Result<(), String>>,
    pairing: Option<Pairing>,
}

/// Open a paired LAN or Tailscale host in a new tab or window (`ssh.open_in`).
pub fn connect(cx: &mut App, dns: &str, name: &str) {
    let place = cx.global::<AppSettings>().client.ssh.open_in;
    hosts::open(
        cx,
        OpenRequest {
            host: HostRef::Tailnet { dns: dns.to_string(), name: name.to_string() },
            attach: hosts::default_attach(cx),
            conn: None,
            place,
        },
    );
}

/// Move an SSH connection to its paired host (`dns`, `name`) and show it:
/// its tabs stay as they are (#614).
pub fn switch_from_ssh(cx: &mut App, conn: Arc<Connection>, dns: &str, name: &str) {
    let host = HostRef::Tailnet { dns: dns.to_string(), name: name.to_string() };
    let shown = conn.endpoint().label().to_string();
    crate::routes::switch(conn.clone(), host.endpoint(), shown, "Paired, without SSH".into(), cx, move |ok, cx| {
        if ok {
            let place = cx.global::<AppSettings>().client.ssh.open_in;
            hosts::open(cx, OpenRequest { host, attach: AttachMode::Join(None), conn: Some(conn), place });
        }
    });
}

/// Pair with a user-provided string: a one-time `goatty-pair:…` token, a
/// short pairing code (`XXXX-XXXX`, matched against a discovered device with
/// pairing open), or a host name / LAN IP / Tailscale IP (optional `:port`).
pub fn pair_with_input(cx: &mut App, input: &str) {
    let trimmed = input.trim();
    if trimmed.is_empty() {
        toast::show(cx, Toast::warning("Enter a pairing code, host name, or IP").key("tailnet.pair.input"));
        return;
    }
    let tokens = PairToken::find_all(trimmed);
    if !tokens.is_empty() {
        pair_tokens(cx, tokens);
    } else {
        let entries_now = current(cx);
        let matched_entry = entries_now.iter().find(|e| {
            e.name.eq_ignore_ascii_case(trimmed)
                || e.dns.eq_ignore_ascii_case(trimmed)
                || e.device.as_ref().and_then(|f| f.device.lan.as_ref()).is_some_and(|l| l.addr.eq_ignore_ascii_case(trimmed))
        });
        if let Some(entry) = matched_entry {
            if let Some(fd) = &entry.device {
                pair_device(cx, fd.device.clone());
            } else {
                pair_address(cx, trimmed.to_string());
            }
        } else if looks_like_short_code(trimmed) {
            let open: Vec<DiscoveredDevice> =
                entries_now.into_iter().filter_map(|e| e.device.filter(|f| !f.paired && f.device.pairing).map(|f| f.device)).collect();
            if open.len() == 1 {
                pair_device_short_code(cx, open[0].clone(), trimmed.to_string());
            } else if open.len() > 1 {
                toast::show(
                    cx,
                    Toast::warning("More than one device is ready to pair")
                        .body("Click Pair next to the specific device you want to pair with and enter the code there.")
                        .key("tailnet.pair.input"),
                );
            } else {
                toast::show(
                    cx,
                    Toast::warning("No discovered device has pairing open")
                        .body("Click Show pairing code on the other computer, refresh discovery, or paste the full `goatty-pair:…` code.")
                        .key("tailnet.pair.input"),
                );
            }
        } else {
            pair_address(cx, trimmed.to_string());
        }
    }
}

/// Pair with a discovered device in one step using its short pairing code
/// (`XXXX-XXXX`).
pub fn pair_device_short_code(cx: &mut App, device: DiscoveredDevice, code: String) {
    let name = device.name.clone();
    let key = format!("tailnet.pair.{}", device.host_id());
    let via = if device.lan.is_some() { "over your local network" } else { "over Tailscale" };
    let id = toast::show(
        cx,
        Toast::loading(format!("Pairing with {name}…")).body(format!("Verifying your code {via}")).key(key.clone()).sticky(),
    );
    cx.spawn(async move |cx| {
        let dev = device.clone();
        let code_clone = code.clone();
        let result = cx
            .background_executor()
            .spawn(async move {
                let paths = paths().ok_or_else(|| anyhow::anyhow!("no $HOME: goatty keeps this computer's device key there"))?;
                tailnet::pair_with_short_code(Some(&Tailscale::system()), &paths, &dev, &code_clone, &tailnet::my_name())
            })
            .await;
        cx.update(|cx| match result {
            Ok(h) => {
                next_steps(cx, &[&h]);
                let (dns, host_name) = (h.dns.clone(), h.name.clone());
                let t = Toast::success(format!("Paired with {}", h.name))
                    .body(format!("It's in the host switcher{} now.", crate::ui::context_menu::shortcut_hint("connect_to_host", cx)))
                    .key(key)
                    .action("Connect", move |_, cx| connect(cx, &dns, &host_name));
                toast::update(cx, id, t);
                refresh_now(cx);
            }
            Err(e) => {
                let refusal = GatewayError::refusal(&e);
                let body = match refusal {
                    Some(Refusal::PairingClosed) => {
                        format!("Pairing isn't open on {name}. Click Show pairing code (or run `goattyd net pair`) there first.")
                    }
                    Some(Refusal::Rejected) => format!("That code didn't match {name}. Check the code and try again."),
                    _ => format!("{e:#}"),
                };
                let retry_dev = device.clone();
                let retry_code = code.clone();
                let t = if matches!(refusal, Some(Refusal::Rejected)) {
                    Toast::error(format!("Couldn't pair with {name}"))
                        .body(body)
                        .key(key)
                        .action("Enter code again", move |window, cx| ask_pair_device(window, cx, retry_dev.clone()))
                } else {
                    Toast::error(format!("Couldn't pair with {name}"))
                        .body(body)
                        .key(key)
                        .action("Try again", move |_, cx| pair_device_short_code(cx, retry_dev.clone(), retry_code.clone()))
                };
                toast::update(cx, id, t);
            }
        });
    })
    .detach();
}

/// Ask how the hosts just paired with look and what they may do, once the
/// caller is through (it may be inside an update of the settings window).
fn next_steps(cx: &mut App, hosts: &[&KnownHost]) {
    let hosts: Vec<HostRef> = hosts.iter().map(|h| HostRef::Tailnet { dns: h.dns.clone(), name: h.name.clone() }).collect();
    cx.defer(move |cx| crate::settings_window::open_next_steps(cx, hosts, true));
}

/// Command Palette: "Network: Icon and access of this host…", for the active tab's.
pub fn ask_look(cx: &mut App) {
    let host = match cx.try_global::<HostLinkGlobal>().and_then(|g| g.0.clone()) {
        Some(HostLink::Daemon(conn)) => HostRef::of(conn.endpoint()).unwrap_or(HostRef::Local),
        _ => HostRef::Local,
    };
    crate::settings_window::open_next_steps(cx, vec![host], false);
}

/// Pair with every host whose code is in `tokens` (one QR code can hold
/// several, docs/pairing.md).
pub fn pair_tokens(cx: &mut App, mut tokens: Vec<String>) {
    if tokens.len() < 2 {
        if let Some(token) = tokens.pop() {
            pair_token(cx, token);
        }
        return;
    }
    let key = "tailnet.pair.many";
    let n = tokens.len();
    let id = toast::show(cx, Toast::loading(format!("Pairing with {n} computers…")).body("Using their one-time codes").key(key).sticky());
    cx.spawn(async move |cx| {
        let results = cx
            .background_executor()
            .spawn(async move {
                let Some(paths) = paths() else { return vec![Err("no $HOME: goatty keeps this computer's device key there".to_string())] };
                let ts = Tailscale::system();
                let pair = |t: &String| {
                    let name = PairToken::decode(t).map_or_else(|_| "?".to_owned(), |p| p.display_name().to_owned());
                    tailnet::pair_with_token(&ts, &paths, t, &tailnet::my_name()).map_err(|e| format!("{name}: {e:#}"))
                };
                tokens.iter().map(pair).collect()
            })
            .await;
        cx.update(|cx| {
            let (paired, failed): (Vec<_>, Vec<_>) = results.into_iter().partition(Result::is_ok);
            let paired: Vec<KnownHost> = paired.into_iter().flatten().collect();
            let failed: Vec<String> = failed.into_iter().filter_map(Result::err).collect();
            let names = paired.iter().map(|h| h.name.as_str()).collect::<Vec<_>>().join(", ");
            let t = match (paired.is_empty(), failed.is_empty()) {
                (false, true) => Toast::success(format!("Paired with {names}")),
                (false, false) => Toast::warning(format!("Paired with {names}, but not with all")).body(failed.join("\n")),
                (true, _) => Toast::error("Couldn't pair").body(failed.join("\n")),
            };
            toast::update(cx, id, t.key(key));
            if !paired.is_empty() {
                next_steps(cx, &paired.iter().collect::<Vec<_>>());
                refresh_now(cx);
            }
        });
    })
    .detach();
}

/// Pair in one step using a one-time `goatty-pair:…` code printed by a host
/// (supports v1 Tailscale and v2 LAN / dual tokens).
pub fn pair_token(cx: &mut App, token_str: String) {
    let parsed = match PairToken::decode(&token_str) {
        Ok(t) => t,
        Err(e) => {
            toast::show(cx, Toast::error("Invalid pairing code").body(format!("{e:#}")).key("tailnet.pair.token"));
            return;
        }
    };
    let name = parsed.display_name().to_string();
    let key = format!("tailnet.pair.{}", parsed.host_id());
    let via = if parsed.has_lan() && !parsed.has_tailnet() {
        "Connecting over your local network with your one-time code"
    } else {
        "Connecting with your one-time code"
    };
    let id = toast::show(cx, Toast::loading(format!("Pairing with {name}…")).body(via).key(key.clone()).sticky());
    cx.spawn(async move |cx| {
        let token_clone = token_str.clone();
        let result = cx
            .background_executor()
            .spawn(async move {
                let paths = paths().ok_or_else(|| anyhow::anyhow!("no $HOME: goatty keeps this computer's device key there"))?;
                tailnet::pair_with_token(&Tailscale::system(), &paths, &token_clone, &tailnet::my_name())
            })
            .await;
        cx.update(|cx| match result {
            Ok(h) => {
                next_steps(cx, &[&h]);
                let (dns, host_name) = (h.dns.clone(), h.name.clone());
                let t = Toast::success(format!("Paired with {}", h.name))
                    .body(format!("It's in the host switcher{} now.", crate::ui::context_menu::shortcut_hint("connect_to_host", cx)))
                    .key(key)
                    .action("Connect", move |_, cx| connect(cx, &dns, &host_name));
                toast::update(cx, id, t);
                refresh_now(cx);
            }
            Err(e) => {
                let body = match GatewayError::refusal(&e) {
                    Some(Refusal::PairingClosed) => {
                        format!("The pairing code expired or was already used. Run `goattyd net pair` on {name} for a fresh code.")
                    }
                    _ => format!("{e:#}"),
                };
                let retry = token_str.clone();
                let t = Toast::error(format!("Couldn't pair with {name}"))
                    .body(body)
                    .key(key)
                    .action("Try again", move |_, cx| pair_token(cx, retry.clone()));
                toast::update(cx, id, t);
            }
        });
    })
    .detach();
}

/// Pair with a hostname or IP (LAN or Tailscale, optional `:port`) using the
/// interactive 6-digit code handshake.
pub fn pair_address(cx: &mut App, target: String) {
    let key = format!("tailnet.pair.{target}");
    let state = Arc::new(Mutex::new(PairState::default()));
    stage(cx, None, &state, Toast::loading(format!("Pairing with {target}…")).body("Asking it for a code").key(key.clone()).sticky());
    cx.spawn(async move |cx| {
        let target_clone = target.clone();
        let started = cx
            .background_executor()
            .spawn(async move {
                let paths = paths().ok_or_else(|| anyhow::anyhow!("no $HOME: goatty keeps this computer's device key there"))?;
                Pairing::start_target(&Tailscale::system(), &paths, &target_clone, &tailnet::my_name())
            })
            .await;
        let pairing = match started {
            Ok(p) => p,
            Err(e) => {
                let t = match GatewayError::refusal(&e) {
                    Some(Refusal::PairingClosed) => Toast::warning(format!("{target} isn't ready to pair")).body(format!(
                        "On {target}, run `goattyd net pair` (or open Settings → Network → Show pairing code there), then try again."
                    )),
                    _ => Toast::error(format!("Couldn't pair with {target}")).body(format!("{e:#}")),
                };
                let retry = target.clone();
                cx.update(|cx| {
                    let t = t.key(key.clone()).action("Try again", move |_, cx| pair_address(cx, retry.clone()));
                    stage(cx, None, &state, t);
                });
                return;
            }
        };
        let host_name = if pairing.host_name.is_empty() { target.clone() } else { pairing.host_name.clone() };
        let retry_target = target.clone();
        run_interactive_pairing(cx, pairing, host_name, key, state, Arc::new(move |cx| pair_address(cx, retry_target.clone()))).await;
    })
    .detach();
}

/// Pair with a discovered device (LAN and/or Tailscale) using the interactive
/// 6-digit code handshake on both screens.
pub fn pair_device(cx: &mut App, device: DiscoveredDevice) {
    let name = device.name.clone();
    let key = format!("tailnet.pair.{}", device.host_id());
    let state = Arc::new(Mutex::new(PairState::default()));
    stage(cx, None, &state, Toast::loading(format!("Pairing with {name}…")).body("Asking it for a code").key(key.clone()).sticky());
    cx.spawn(async move |cx| {
        let dev = device.clone();
        let started = cx
            .background_executor()
            .spawn(async move {
                let paths = paths().ok_or_else(|| anyhow::anyhow!("no $HOME: goatty keeps this computer's device key there"))?;
                let ts = Tailscale::system();
                let ts_state = ts.detect();
                Pairing::start_device(Some(&ts), &paths, ts_state.running(), &dev, &tailnet::my_name())
            })
            .await;
        let pairing = match started {
            Ok(p) => p,
            Err(e) => {
                let t = match GatewayError::refusal(&e) {
                    Some(Refusal::PairingClosed) => Toast::warning(format!("{name} isn't ready to pair")).body(format!(
                        "On {name}, run `goattyd net pair` (or open Settings → Network → Show pairing code there), then try again."
                    )),
                    _ => Toast::error(format!("Couldn't pair with {name}")).body(format!("{e:#}")),
                };
                let retry_dev = device.clone();
                cx.update(|cx| {
                    let t = t.key(key.clone()).action("Try again", move |_, cx| pair_device(cx, retry_dev.clone()));
                    stage(cx, None, &state, t);
                });
                return;
            }
        };
        let retry_dev = device.clone();
        run_interactive_pairing(cx, pairing, name, key, state, Arc::new(move |cx| pair_device(cx, retry_dev.clone()))).await;
    })
    .detach();
}

/// Command Palette: "Network: Pair with a host or code…".
pub fn ask_pair_host(window: &mut Window, cx: &mut App) {
    refresh(cx);
    let suggestions: Vec<Suggestion> = current(cx)
        .into_iter()
        .filter(|e| !e.paired)
        .map(|e| Suggestion { value: e.dns.clone(), label: e.name.clone(), detail: Some(format!("{} · {}", e.dns, e.detail)) })
        .collect();
    let mut field = Field::text("target", "Pairing code, host name, or IP")
        .placeholder("XXXX-XXXX, goatty-pair:…, or 192.168.1.42 / host.ts.net")
        .help("Paste a code from Settings → Network → Show pairing code (or `goattyd net pair`), or pick a discovered device");
    field.trim = true;
    field.suggestions = suggestions;
    let ask = Ask::new("Pair with a device", vec![field], |answers, _, cx| pair_with_input(cx, &answers["target"]));
    crate::command_palette::ask(window, cx, ask);
}

/// Command Palette: "Tailnet: Pair this SSH host over Tailscale".
pub fn pair_current_ssh_host(window: &mut Window, cx: &mut App) {
    let link = cx.try_global::<HostLinkGlobal>().and_then(|g| g.0.clone());
    match link {
        Some(HostLink::Daemon(conn)) if matches!(conn.route(), Endpoint::Ssh(_)) => pair_ssh_connection(conn, cx),
        Some(HostLink::Daemon(conn)) if matches!(conn.route(), Endpoint::Tailnet(_)) => {
            toast::show(cx, Toast::info(format!("Already connected to {} directly", conn.endpoint().label())).key("tailnet.pair.ssh"));
        }
        _ => ask_pair_ssh(window, cx),
    }
}

/// Command Palette: "Tailnet: Pair an SSH host over Tailscale…".
pub fn ask_pair_ssh(window: &mut Window, cx: &mut App) {
    let known: Vec<(String, String)> = hosts::current(cx).into_iter().map(|e| (e.host, e.label)).collect();
    let field = Field::host("host", "SSH host", known)
        .placeholder("user@example.com, or an alias from ~/.ssh/config")
        .help("Connects over SSH, enables Tailscale Serve there, and pairs this computer in one step");
    let ask = Ask::new("Pair an SSH host over Tailscale", vec![field], |answers, _, cx| {
        pair_ssh_host(cx, answers["host"].clone());
    });
    crate::command_palette::ask(window, cx, ask);
}

/// Connect to `ssh_host` over SSH (reusing an open pooled connection if one
/// exists) and pair it over Tailscale in one step.
pub fn pair_ssh_host(cx: &mut App, ssh_host: String) {
    let endpoint = HostRef::Ssh(ssh_host.clone()).endpoint();
    if let Some(conn) = hosts::pool::live(&endpoint) {
        pair_ssh_connection(conn, cx);
        return;
    }
    let key = format!("tailnet.pair.ssh.{ssh_host}");
    let id = toast::show(
        cx,
        Toast::loading(format!("Connecting to {ssh_host} over SSH…"))
            .body("Enabling Tailscale access and exchanging device keys")
            .key(key.clone())
            .sticky(),
    );
    cx.spawn(async move |cx| {
        let ep = endpoint.clone();
        // Over SSH itself: this also repairs a pairing that stopped working.
        let opened = cx.background_executor().spawn(async move { hosts::pool::open_exact(ep) }).await;
        match opened {
            Ok(conn) => cx.update(|cx| pair_ssh_connection_in(conn, Some(id), cx)),
            Err(e) => {
                let needs_install = matches!(
                    e.downcast_ref::<RemoteProblem>(),
                    Some(RemoteProblem::NotInstalled { .. } | RemoteProblem::Incompatible { .. })
                );
                cx.update(|cx| {
                    let h = ssh_host.clone();
                    let t = if needs_install {
                        Toast::warning(format!("{ssh_host} needs goattyd first"))
                            .body("Open an SSH tab to install or update goattyd there, then pair over Tailscale.")
                            .key(key)
                            .action("Connect over SSH", move |_, cx| hosts::connect(cx, &h))
                    } else {
                        let retry = ssh_host.clone();
                        Toast::error(format!("Couldn't connect to {ssh_host} over SSH"))
                            .body(format!("{e:#}"))
                            .key(key)
                            .action("Try again", move |_, cx| pair_ssh_host(cx, retry.clone()))
                    };
                    toast::update(cx, id, t);
                });
            }
        }
    })
    .detach();
}

/// A host paired over SSH keeps the color its tabs had (#616).
fn inherit_host_color(cx: &mut App, ssh_host: &str, tailnet_name: &str) {
    if let Some(color) = inherited_host_color(&cx.global::<AppSettings>().client.tabs, ssh_host, tailnet_name) {
        AppSettings::update(cx, |s| s.tabs.set_host_color(tailnet_name, Some(color)));
    }
}

fn inherited_host_color(tabs: &TabSettings, ssh_host: &str, tailnet_name: &str) -> Option<HostColor> {
    if ssh_host == tailnet_name || tabs.host_color(tailnet_name).is_some() {
        return None;
    }
    let color = tabs.host_color(ssh_host).unwrap_or_else(|| HostColor::automatic(ssh_host));
    (color != HostColor::automatic(tailnet_name)).then_some(color)
}

/// Enable Tailscale Serve on the remote host behind `conn`, authorize this
/// computer's device key there, and pin the host locally — all in one step.
pub fn pair_ssh_connection(conn: Arc<Connection>, cx: &mut App) {
    pair_ssh_connection_in(conn, None, cx);
}

fn pair_ssh_connection_in(conn: Arc<Connection>, existing_toast: Option<toast::ToastId>, cx: &mut App) {
    let label = conn.endpoint().label().to_string();
    let key = format!("tailnet.pair.ssh.{label}");
    let loading = Toast::loading(format!("Pairing {label} over Tailscale…"))
        .body("Enabling Tailscale access and exchanging device keys")
        .key(key.clone())
        .sticky();
    let id = match existing_toast {
        Some(id) => {
            toast::update(cx, id, loading);
            id
        }
        None => toast::show(cx, loading),
    };
    cx.spawn(async move |cx| {
        let c = conn.clone();
        let result = cx
            .background_executor()
            .spawn(async move {
                let paths = paths().ok_or_else(|| anyhow::anyhow!("no $HOME: goatty keeps this computer's device key there"))?;
                tailnet::pair_via_remote(
                    |req| {
                        let reply = c.net(serde_json::to_string(req)?)?;
                        serde_json::from_str::<goatty_net::api::Reply>(&reply)?.into_result()
                    },
                    &Tailscale::system(),
                    &paths,
                    &tailnet::my_name(),
                )
            })
            .await;
        cx.update(|cx| match result {
            Ok(DirectPairOutcome::Paired { host, reachability }) => {
                let (dns, name) = (host.dns.clone(), host.name.clone());
                next_steps(cx, &[&host]);
                let switch_conn = conn.clone();
                inherit_host_color(cx, &label, &name);
                let body = match reachability {
                    Ok(via) => format!(
                        "Reachable over Tailscale ({via}). You can connect without SSH from the host switcher{}.",
                        crate::ui::context_menu::shortcut_hint("connect_to_host", cx)
                    ),
                    Err(note) => note,
                };
                let t = Toast::success(format!("Paired {} over Tailscale", host.name))
                    .body(body)
                    .key(key)
                    .action("Connect over Tailnet", move |_, cx| switch_from_ssh(cx, switch_conn.clone(), &dns, &name));
                toast::update(cx, id, t);
                refresh_now(cx);
            }
            Ok(DirectPairOutcome::NeedsPermission { host_name, permission }) => {
                let cmd = permission.direct.clone();
                let retry_conn = conn.clone();
                let t = Toast::warning(format!("Tailscale on {host_name} needs permission"))
                    .body(format!("On {host_name}, {}, then try again.", permission.summary()))
                    .key(key)
                    .sticky()
                    .action("Copy command", move |_, cx| {
                        cx.write_to_clipboard(ClipboardItem::new_string(cmd.clone()));
                        toast::show(cx, Toast::success("Copied command").key("tailnet.pair.copy"));
                    })
                    .action("Try again", move |_, cx| pair_ssh_connection(retry_conn.clone(), cx));
                toast::update(cx, id, t);
            }
            Err(e) => {
                let retry_conn = conn.clone();
                let t = Toast::error(format!("Couldn't pair {label} over Tailscale"))
                    .body(format!("{e:#}"))
                    .key(key)
                    .action("Try again", move |_, cx| pair_ssh_connection(retry_conn.clone(), cx));
                toast::update(cx, id, t);
            }
        });
    })
    .detach();
}

async fn run_interactive_pairing(
    cx: &mut gpui::AsyncApp,
    mut pairing: Pairing,
    name: String,
    key: String,
    state: Arc<Mutex<PairState>>,
    retry: Arc<dyn Fn(&mut App) + Send + Sync>,
) {
    let code = spaced(&pairing.code);
    let cancel = pairing.canceller();
    let cancel: Arc<dyn Fn() + Send + Sync> = Arc::new(cancel);
    cx.update(|cx| ask_code(cx, &name, &code, &key, &state, &cancel, &retry));
    let (pairing, answer) = cx
        .background_executor()
        .spawn(async move {
            let r = pairing.wait().map_err(|e| format!("{e:#}"));
            (pairing, r)
        })
        .await;
    {
        let mut s = state.lock();
        s.host = Some(answer);
        s.pairing = Some(pairing);
    }
    cx.update(|cx| finish(cx, None, &name, &key, &state, &retry));
}

fn stage(cx: &mut App, window: Option<&gpui::Window>, state: &Arc<Mutex<PairState>>, t: Toast) {
    let id = state.lock().toast;
    let id = match (window, id) {
        (Some(w), _) => toast::show_in(w, cx, t),
        (None, Some(id)) => {
            toast::update(cx, id, t);
            id
        }
        (None, None) => toast::show(cx, t),
    };
    state.lock().toast = Some(id);
}

fn ask_code(
    cx: &mut App,
    name: &str,
    code: &str,
    key: &str,
    state: &Arc<Mutex<PairState>>,
    cancel: &Arc<dyn Fn() + Send + Sync>,
    retry: &Arc<dyn Fn(&mut App) + Send + Sync>,
) {
    let (s1, s2, c2) = (state.clone(), state.clone(), cancel.clone());
    let (n, k, r) = (name.to_string(), key.to_string(), retry.clone());
    let t = Toast::info(format!("Does {name} show {code}?"))
        .body(format!("Confirm the code on {name} too. Only confirm here if both screens show the same code."))
        .key(key.to_string())
        .sticky()
        .action("Codes match", move |window, cx| {
            s1.lock().confirmed_here = true;
            finish(cx, Some(window), &n, &k, &s1, &r);
        })
        .action("Cancel", move |_, _| {
            s2.lock().cancelled = true;
            c2();
        });
    stage(cx, None, state, t);
}

fn finish(
    cx: &mut App,
    window: Option<&gpui::Window>,
    name: &str,
    key: &str,
    state: &Arc<Mutex<PairState>>,
    retry: &Arc<dyn Fn(&mut App) + Send + Sync>,
) {
    let mut s = state.lock();
    if s.cancelled {
        return;
    }
    match (&s.host, s.confirmed_here) {
        (Some(Err(e)), _) => {
            let rejected = e.contains("wasn't confirmed");
            let t = if rejected {
                Toast::warning(format!("{name} didn't confirm the pairing"))
                    .body("It was rejected there, or its pairing window closed.".to_string())
            } else {
                Toast::error(format!("Pairing with {name} failed")).body(e.clone())
            };
            let retry = retry.clone();
            s.cancelled = true;
            drop(s);
            stage(cx, window, state, t.key(key.to_string()).action("Try again", move |_, cx| retry(cx)));
        }
        (None, true) => {
            drop(s);
            let t =
                Toast::loading(format!("Waiting for {name}…")).body(format!("Confirm the code on {name}.")).key(key.to_string()).sticky();
            stage(cx, window, state, t);
        }
        (Some(Ok(())), true) => {
            let pinned = s.pairing.as_ref().map(|p| p.pin());
            s.cancelled = true;
            drop(s);
            match pinned {
                Some(Ok(h)) => {
                    next_steps(cx, &[&h]);
                    let (dns, host_name) = (h.dns.clone(), h.name.clone());
                    let t = Toast::success(format!("Paired with {name}"))
                        .body(format!("It's in the host switcher{} now.", crate::ui::context_menu::shortcut_hint("connect_to_host", cx)))
                        .key(key.to_string())
                        .action("Connect", move |_, cx| connect(cx, &dns, &host_name));
                    stage(cx, window, state, t);
                    refresh_now(cx);
                }
                Some(Err(e)) => {
                    let t = Toast::error(format!("Couldn't save the pairing with {name}")).body(format!("{e:#}")).key(key.to_string());
                    stage(cx, window, state, t);
                }
                None => {}
            }
        }
        (Some(Ok(())), false) | (None, false) => {}
    }
}

/// Forget a paired host on this computer.
pub fn forget(cx: &mut App, dns: &str) {
    let name = name_of(dns);
    let forgot = paths().ok_or_else(|| anyhow::anyhow!("no $HOME")).and_then(|p| tailnet::forget(&p, dns));
    match forgot {
        Ok(_) => {
            toast::show(
                cx,
                Toast::success(format!("Unpaired {name}"))
                    .body(format!("This computer can't open {name} any more. Pair again to undo it.")),
            );
            refresh_now(cx);
        }
        Err(e) => {
            toast::show(cx, Toast::error(format!("Couldn't forget {name}")).body(format!("{e:#}")));
        }
    }
}

#[cfg(test)]
mod tests {
    use goatty_net::discovery::{LanEndpoint, TailscaleEndpoint};
    use goatty_net::tailscale::{Node, State, Status};

    use super::*;

    #[test]
    fn paired_over_ssh_keeps_the_ssh_hosts_color() {
        let mut tabs = TabSettings::default();
        tabs.set_host_color("prod", Some(HostColor::Ansi(1)));
        assert_eq!(inherited_host_color(&tabs, "prod", "prod-vm"), Some(HostColor::Ansi(1)));
        let auto = HostColor::automatic("dev");
        let names: Vec<String> = (0..100).map(|i| format!("host{i}")).collect();
        let other = names.iter().find(|n| HostColor::automatic(n) != auto).unwrap();
        assert_eq!(inherited_host_color(&tabs, "dev", other), Some(auto));
        let same = names.iter().find(|n| HostColor::automatic(n) == auto).unwrap();
        assert_eq!(inherited_host_color(&tabs, "dev", same), None);
        tabs.set_host_color("prod-vm", Some(HostColor::Ansi(2)));
        assert_eq!(inherited_host_color(&tabs, "prod", "prod-vm"), None);
        assert_eq!(inherited_host_color(&tabs, "prod", "prod"), None);
    }

    fn node(name: &str, online: bool, direct: bool) -> Node {
        Node {
            name: name.into(),
            dns: format!("{name}.ts.net"),
            addrs: vec!["100.64.0.9".into()],
            os: "linux".into(),
            user_id: 1,
            user: None,
            online,
            tagged: false,
            direct,
            relay: "fra".into(),
        }
    }

    fn found_ts(n: Node, key: &str, paired: bool, key_changed: bool) -> FoundDevice {
        let dns = n.dns.clone();
        let name = n.name.clone();
        FoundDevice {
            device: DiscoveredDevice {
                key: key.into(),
                name,
                os: "linux".into(),
                goatty: "0.4.6".into(),
                pairing: false,
                lan: None,
                tailscale: Some(TailscaleEndpoint { node: n, port: 7422 }),
            },
            paired,
            key_changed,
            known_dns: (paired || key_changed).then_some(dns),
        }
    }

    fn known(name: &str, key: &str) -> KnownHost {
        KnownHost {
            dns: format!("{name}.ts.net"),
            name: name.into(),
            addr: String::new(),
            addr6: String::new(),
            port: 7422,
            key: key.into(),
            paired_unix: 0,
            lan_addr: None,
            lan_port: None,
            encrypted: false,
            aliases: Vec::new(),
        }
    }

    #[test]
    fn paired_hosts_come_first_with_their_state_and_lan_devices() {
        let me = node("me", true, true);
        let status = Status {
            version: "1.104.0".into(),
            tun: true,
            me,
            peers: vec![node("desk", true, true), node("nas", false, false), node("new", true, false)],
        };
        let lan_dev = FoundDevice {
            device: DiscoveredDevice {
                key: "cc".repeat(32),
                name: "pi".into(),
                os: "linux".into(),
                goatty: "0.4.6".into(),
                pairing: true,
                lan: Some(LanEndpoint { addr: "192.168.1.50".into(), port: 7422 }),
                tailscale: None,
            },
            paired: false,
            key_changed: false,
            known_dns: None,
        };
        let d = Discovery {
            tailscale: State::Running(status),
            found: Vec::new(),
            devices: vec![
                found_ts(node("desk", true, true), "k_desk", true, false),
                found_ts(node("new", true, false), "n", false, false),
                found_ts(node("box", true, true), "other", false, true),
                lan_dev,
            ],
            owner_known: true,
        };
        let e = entries(&[known("desk", "k_desk"), known("nas", "k_nas"), known("gone", "k_gone"), known("box", "k_box")], Some(&d));
        let summary: Vec<_> = e.iter().map(|e| (e.name.as_str(), e.paired, e.detail.as_str())).collect();
        assert_eq!(
            summary,
            [
                ("desk", true, "tailnet · direct"),
                ("nas", true, "offline"),
                ("gone", true, "not on your tailnet any more"),
                ("box", false, "its goatty key changed: pair again"),
                ("new", false, "on your tailnet · not paired"),
                ("pi", false, "LAN · ready to pair"),
            ]
        );
        assert_eq!(command(&e[0]).id.as_ref(), "tailnet.host:desk.ts.net");
        assert_eq!(command(&e[4]).id.as_ref(), "tailnet.pair:new.ts.net");
        assert_eq!(command(&e[3]).title.as_ref(), "Pair with box again");
        assert_eq!(command(&e[5]).category.as_ref(), "Discovered");
        assert_eq!(command(&e[5]).title.as_ref(), "Pair with pi");
        // Without discovery the paired hosts are still listed.
        let e = entries(&[known("desk", "k_desk")], None);
        assert_eq!((e[0].paired, e[0].detail.as_str()), (true, "tailnet"));
    }
}
