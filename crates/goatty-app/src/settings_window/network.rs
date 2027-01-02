//! The Network page (#15, #301): connect your computers and phone over your
//! local network (LAN) or Tailscale, without SSH.
//!
//! Built for someone who just wants two devices connected with zero SSH config:
//! - **The intro card** explains pairing in two steps: on the computer you
//!   want to open, *Show pairing code* (works right away on your local network
//!   with end-to-end encryption, and over Tailscale too when available); on
//!   the computer or phone you're using, click *Pair* next to the discovered
//!   device and enter the code (or *Add a computer* to paste a code).
//! - **Pair a phone** is one step: it shows the one-time code as a QR code,
//!   and goatty's app pairs as soon as it scanned it.
//! - **The panels** for those actions open right under it (the QR code above
//!   it, so all of it shows): the code to paste (or an SSH host to pair over
//!   SSH), the QR code for a phone, or this host's short code (`XXXX-XXXX`)
//!   and full `goatty-pair:…` code, with incoming 6-digit requests.
//! - **Your computers** is one list merging paired hosts, inbound paired
//!   devices, and auto-discovered devices from both LAN (mDNS) and Tailscale.
//!   Clicking *Pair* on a discovered device opens an inline short-code box
//!   with a 6-digit screen-match alternative.
//! - **Sharing** lets you toggle local-network discoverability directly, with
//!   optional Tailscale setup guidance when Tailscale isn't installed.
//! - **Advanced** (folded) holds Tailscale sharing, ports, and discovery
//!   switches.

use std::time::Duration;

use goatty_net::api::{NetStatus, Request, RouteStatus};
use goatty_net::identity::short;
use goatty_net::pairing::{Device, spaced};
use goatty_net::tailscale::State;
use gpui::{
    AnyElement, ClipboardItem, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled, Subscription, Task, div,
    prelude::*, px,
};

use super::kit::{self, row, section};
use super::{Page, SettingsWindow};
use crate::settings::AppSettings;
use crate::tailnet::{self, TailnetList};
use crate::toast::{self, Toast};
use crate::ui::controls::{ButtonKind, Tone, banner, button_with, icon_button, toggle};
use crate::ui::focus;
use crate::ui::icons::Icon;
use crate::ui::qr::Qr;
use crate::ui::style::radius;
use crate::ui::style::{Ui, text};
use crate::ui::text_input::{TextInput, TextInputEvent};

/// About how wide the QR code is: its small modules still scan from an arm's length.
pub(super) const QR_WIDTH: f32 = 264.;

/// Search labels of the rows inside Advanced: a search for one opens it.
const ADVANCED_ROWS: [&str; 6] = [
    "Let paired computers open this one over Tailscale",
    "LAN port",
    "Tailscale port",
    "Find computers on your local network (LAN)",
    "Find computers on your Tailscale network",
    "Include tagged and shared devices",
];

/// What the open pairing window is shown for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Pairs {
    /// Codes to type or paste.
    Computer,
    /// A QR code.
    Phone,
}

pub struct NetPage {
    pub status: Option<NetStatus>,
    pub error: Option<String>,
    pub loading: bool,
    /// A change (enable, pairing, revoke) is running.
    pub busy: bool,
    /// Tailscale port input.
    pub port: Entity<TextInput>,
    /// LAN port input.
    pub lan_port: Entity<TextInput>,
    /// The pairing code (or a host[:port]) to pair with in "Add a computer".
    pub pair_input: Entity<TextInput>,
    /// Short pairing code entered inline under a discovered device row.
    pub device_code: Entity<TextInput>,
    /// The discovered device (`host_id`) whose inline pairing box is open.
    pairing_device: Option<String>,
    /// An SSH host to pair over its SSH connection.
    pub ssh_input: Entity<TextInput>,
    /// The "Add a computer" panel is open.
    pub(super) adding: bool,
    /// Whom the pairing window is for.
    pairs: Pairs,
    /// The pairing window's code and the QR code drawn from it.
    qr: Option<(String, Qr)>,
    /// Its "over SSH" option is unfolded.
    server: bool,
    /// The Unpair button that was clicked once and now asks to confirm.
    unpair: Option<String>,
    /// Advanced is unfolded.
    advanced: bool,
    /// "Add a device to several computers", while it's open.
    pub(super) share: Option<super::next_steps::ShareMany>,
    /// The device that was just let in, to ask about once there's a window.
    pub(super) let_in: Option<Device>,
    /// Refreshes the status while the pairing window is open.
    poll: Option<Task<()>>,
    /// Bumped when the window follows another host: replies to requests
    /// sent to the previous one are dropped.
    host_gen: u64,
    /// Numbers the requests, so a status read before a change isn't shown
    /// after it.
    seq: u64,
    /// The number of the latest change (enable, pairing, revoke, …).
    changed: u64,
    _subs: Vec<Subscription>,
}

impl NetPage {
    pub fn new(cx: &mut Context<'_, SettingsWindow>) -> Self {
        let port = cx.new(|cx| TextInput::new("7422", "", cx).label("Tailscale port"));
        let lan_port = cx.new(|cx| TextInput::new("7422", "", cx).label("LAN port"));
        let pair_input = cx.new(|cx| TextInput::new("XXXX-XXXX, goatty-pair:…, or IP/host", "", cx).label("Pairing code"));
        let device_code = cx.new(|cx| TextInput::new("XXXX-XXXX", "", cx).label("Short pairing code"));
        let ssh_input = cx.new(|cx| TextInput::new("user@server, or a name from ~/.ssh/config", "", cx).label("SSH host"));
        let subs = vec![
            cx.subscribe(&port, |view, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    view.net_change_port(cx);
                }
            }),
            cx.subscribe(&lan_port, |view, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    view.net_change_lan_port(cx);
                }
            }),
            cx.subscribe(&pair_input, |view, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    view.net_pair_input(cx);
                }
            }),
            cx.subscribe(&device_code, |view, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    view.net_submit_device_code(cx);
                }
            }),
            cx.subscribe(&ssh_input, |view, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    view.net_pair_ssh(cx);
                }
            }),
        ];
        Self {
            status: None,
            error: None,
            loading: false,
            busy: false,
            port,
            lan_port,
            pair_input,
            device_code,
            pairing_device: None,
            ssh_input,
            adding: false,
            pairs: Pairs::Computer,
            qr: None,
            server: false,
            unpair: None,
            advanced: false,
            share: None,
            let_in: None,
            poll: None,
            host_gen: 0,
            seq: 0,
            changed: 0,
            _subs: subs,
        }
    }

    /// As if "Pair a phone" was clicked on the host that says `s`.
    #[cfg(all(test, feature = "ui-snapshots", target_os = "linux"))]
    pub(super) fn show_phone_code(&mut self, mut s: NetStatus) {
        let token = format!("{}{}", goatty_net::pairing::PAIR_TOKEN_PREFIX, "A".repeat(250));
        self.qr = Qr::new(&token).map(|qr| (token.clone(), qr));
        if let Some(w) = &mut s.pairing {
            w.token = Some(token);
        }
        self.pairs = Pairs::Phone;
        self.status = Some(s);
    }

    /// Forget what was shown (another host).
    pub fn reset(&mut self) {
        self.status = None;
        self.error = None;
        self.poll = None;
        self.loading = false;
        self.busy = false;
        self.pairing_device = None;
        self.qr = None;
        self.host_gen += 1;
    }

    fn next(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }
}

/// The device that was paired while `old`'s pairing window was open: new in
/// `new`, or paired again.
fn just_paired<'a>(old: &NetStatus, new: &'a NetStatus) -> Option<&'a Device> {
    old.pairing.as_ref()?;
    new.devices.iter().find(|d| !old.devices.iter().any(|o| o.key == d.key && o.paired_unix == d.paired_unix))
}

/// Open the pairing window through `net`, unless it is open: then its codes
/// stay valid. Turns sharing on when there's no way in yet; for a phone every
/// way: it may not have Tailscale, and it leaves the house. Blocks.
pub(super) fn open_pairing(net: impl Fn(&Request) -> anyhow::Result<NetStatus>, phone: bool) -> anyhow::Result<NetStatus> {
    // What the page last saw may be old: it isn't refreshed while another one shows.
    let s = net(&Request::Status)?;
    if s.pairing.is_some() {
        return Ok(s);
    }
    // Respect whichever transport(s) the user already opted into.
    // Only enable a transport automatically when neither is enabled yet.
    if !s.available && !s.lan_available {
        let tailscale = s.tailscale.running().is_some();
        if phone {
            let lan = net(&Request::EnableLan { port: None });
            // Tailscale may need root for it; the local network is enough then.
            let ts = tailscale && net(&Request::Enable { port: None }).is_ok();
            if !ts {
                lan?;
            }
        } else if tailscale {
            if let Err(e) = net(&Request::Enable { port: None }) {
                // Tailscale needs root permission or failed: try private LAN if available.
                if net(&Request::EnableLan { port: None }).is_err() {
                    return Err(e);
                }
            }
        } else {
            net(&Request::EnableLan { port: None })?;
        }
    }
    net(&Request::OpenPairing { secs: None })
}

/// How a device reaches a host: (over its local network, over Tailscale).
fn reach(s: &NetStatus) -> (bool, bool) {
    (s.lan_listening && !s.lan_addrs.is_empty(), s.route == RouteStatus::Active)
}

/// `4:05`.
fn mm_ss(secs: u64) -> String {
    format!("{}:{:02}", secs / 60, secs % 60)
}

/// `today`, `yesterday`, `3 days ago`.
fn days_ago(then_unix: u64) -> String {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    match now.saturating_sub(then_unix) / 86_400 {
        0 => "today".to_string(),
        1 => "yesterday".to_string(),
        n => format!("{n} days ago"),
    }
}

/// `Paired today · through Pixel 9`.
fn paired_when(d: &Device) -> String {
    let when = format!("Paired {}", days_ago(d.paired_unix));
    match &d.shared_by {
        Some(by) => format!("{when} · through {by}"),
        None => when,
    }
}

/// A monospace pill with a Copy button (for commands and pairing codes).
pub(super) fn copyable(
    id: impl Into<gpui::ElementId>,
    value: String,
    copied_msg: &'static str,
    ui: Ui,
    cx: &Context<'_, SettingsWindow>,
) -> gpui::Div {
    let shown = SharedString::from(value.clone());
    div()
        .flex()
        .items_center()
        .gap(px(8.))
        .child(
            div()
                .flex_1()
                .min_w_0()
                .px(px(10.))
                .py(px(6.))
                .rounded(px(radius::of(8.)))
                .bg(ui.field)
                .font_family(kit::mono(cx))
                .text_size(px(text::SMALL))
                .truncate()
                .child(shown),
        )
        .child(icon_button(id, Icon::Copy, "Copy", ui, move |_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
            toast::show(cx, Toast::success(copied_msg).key("settings.net.copy"));
        }))
}

/// A prominent monospace pill with a Copy button for the short pairing code.
fn copyable_short_code(id: impl Into<gpui::ElementId>, value: String, ui: Ui, cx: &Context<'_, SettingsWindow>) -> gpui::Div {
    let shown = SharedString::from(value.clone());
    div()
        .flex()
        .items_center()
        .gap(px(10.))
        .child(
            div()
                .px(px(14.))
                .py(px(8.))
                .rounded(px(radius::of(10.)))
                .bg(ui.accent_soft)
                .text_color(ui.accent_text)
                .font_family(kit::mono(cx))
                .text_size(px(text::TITLE))
                .font_weight(FontWeight::SEMIBOLD)
                .child(shown),
        )
        .child(icon_button(id, Icon::Copy, "Copy short code", ui, move |_, cx| {
            cx.write_to_clipboard(ClipboardItem::new_string(value.clone()));
            toast::show(cx, Toast::success("Copied short pairing code").key("settings.net.copy"));
        }))
}

/// A text field with a button on its right.
fn input_with_button(input: &Entity<TextInput>, button: impl IntoElement) -> gpui::Div {
    div().flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(input.clone())).child(button)
}

/// A numbered step of the "how pairing works" explanation.
fn step(ui: Ui, n: &str, body: impl IntoElement) -> gpui::Div {
    div()
        .flex()
        .items_start()
        .gap(px(10.))
        .child(
            div()
                .flex_shrink_0()
                .size(px(22.))
                .rounded(px(radius::pill()))
                .bg(ui.accent_soft)
                .text_color(ui.accent_text)
                .text_size(px(text::CAPTION))
                .font_weight(FontWeight::SEMIBOLD)
                .flex()
                .items_center()
                .justify_center()
                .child(SharedString::from(n.to_string())),
        )
        .child(div().flex_1().min_w_0().pt(px(2.)).text_size(px(text::BODY)).text_color(ui.text).child(body))
}

/// Text with one bold part, for the steps.
fn with_bold(ui: Ui, before: &str, bold: &str, after: &str) -> gpui::Div {
    div()
        .flex()
        .flex_wrap()
        .child(SharedString::from(before.to_string()))
        .child(div().font_weight(FontWeight::SEMIBOLD).text_color(ui.text).child(SharedString::from(bold.to_string())))
        .child(SharedString::from(after.to_string()))
}

/// One computer in the list: what this computer can do with it, and what it
/// can do here.
struct Peer {
    name: String,
    /// Stable host identifier (`box.ts.net` or `lan:<key-prefix>`).
    dns: Option<String>,
    /// This computer paired with it (and its key still matches): it can be opened from here.
    out: bool,
    /// Discovery's one line about it (LAN, tailnet path, offline, …).
    detail: Option<String>,
    /// Paired with this host: it can open this one.
    inbound: Option<Device>,
    /// Unified discovered device (LAN and/or Tailscale) to pair with.
    found: Option<goatty_client::tailnet::FoundDevice>,
}

impl SettingsWindow {
    pub fn load_net(&mut self, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else {
            self.net.error = Some("This window isn't connected to a goatty host.".into());
            return;
        };
        if self.net.loading {
            return;
        }
        self.net.loading = true;
        let (host_gen, seq) = (self.net.host_gen, self.net.next());
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { link.net(&Request::Status) }).await;
            let _ = this.update(cx, |view, cx| {
                if view.net.host_gen != host_gen {
                    return;
                }
                view.net.loading = false;
                if seq < view.net.changed {
                    return;
                }
                view.net_show(result, cx);
            });
        })
        .detach();
    }

    fn net_show(&mut self, result: anyhow::Result<NetStatus>, cx: &mut Context<'_, Self>) {
        match result {
            Ok(s) => {
                if self.net.status.as_ref().is_none_or(|old| old.port != s.port) {
                    let port = s.port.to_string();
                    self.net.port.update(cx, |i, cx| i.set_text(&port, cx));
                }
                if self.net.status.as_ref().is_none_or(|old| old.lan_port != s.lan_port) {
                    let lp = s.lan_port.to_string();
                    self.net.lan_port.update(cx, |i, cx| i.set_text(&lp, cx));
                }
                if let Some(d) = self.net.status.as_ref().and_then(|old| just_paired(old, &s)) {
                    let here = self.link.as_ref().filter(|l| !l.is_local()).map_or_else(|| "this computer".into(), |l| l.label());
                    toast::show(
                        cx,
                        Toast::success(format!("Paired with {}", d.name))
                            .body(format!("It can open {here} now"))
                            .key("settings.net.paired"),
                    );
                    // Not while a goattyd from before v22 answers: it has nothing to choose.
                    if s.access.is_some() {
                        self.net.let_in = Some(d.clone());
                    }
                }
                let token = s.pairing.as_ref().and_then(|w| w.token.as_deref());
                if self.net.qr.as_ref().map(|(t, _)| t.as_str()) != token {
                    self.net.qr = token.and_then(|t| Some((t.to_string(), Qr::new(t)?)));
                }
                self.net.status = Some(s);
                self.net.error = None;
            }
            Err(e) => self.net.error = Some(format!("{e:#}")),
        }
        self.net_poll(cx);
        cx.notify();
    }

    /// Send `reqs` to the host in order (stopping at the first that fails);
    /// show the status after them, or say what went wrong.
    pub(super) fn net_do(&mut self, reqs: Vec<Request>, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        if self.net.busy || reqs.is_empty() {
            return;
        }
        self.net.busy = true;
        let (host_gen, seq) = (self.net.host_gen, self.net.next());
        self.net.changed = seq;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let mut last = None;
                    for req in &reqs {
                        last = Some(link.net(req)?);
                    }
                    last.ok_or_else(|| anyhow::anyhow!("nothing to do"))
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                if view.net.host_gen != host_gen {
                    return;
                }
                view.net.busy = false;
                match result {
                    Ok(s) => view.net_show(Ok(s), cx),
                    Err(e) => {
                        toast::show(cx, Toast::error("Network").body(format!("{e:#}")).key("settings.net"));
                        view.load_net(cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Ask the host and discovery again (after changing network or Tailscale).
    fn net_check_again(&mut self, cx: &mut Context<'_, Self>) {
        self.load_net(cx);
        tailnet::refresh_now(cx);
    }

    /// Open the pairing window, enabling LAN sharing automatically if neither
    /// LAN nor Tailscale is enabled yet (and trying Tailscale if running). For
    /// a phone, both are: it may not have Tailscale, and it leaves the house.
    pub(super) fn net_show_code(&mut self, pairs: Pairs, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        self.net.pairs = pairs;
        self.net.adding = false;
        self.close_share_many(cx);
        if pairs == Pairs::Phone {
            self.scroll.reset();
        }
        cx.notify();
        if self.net.busy {
            return;
        }
        self.net.busy = true;
        let (host_gen, seq) = (self.net.host_gen, self.net.next());
        self.net.changed = seq;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { open_pairing(|r| link.net(r), pairs == Pairs::Phone) }).await;
            let _ = this.update(cx, |view, cx| {
                if view.net.host_gen != host_gen {
                    return;
                }
                view.net.busy = false;
                match result {
                    Ok(s) => view.net_show(Ok(s), cx),
                    Err(e) => {
                        toast::show(cx, Toast::error("Network").body(format!("{e:#}")).key("settings.net"));
                        view.load_net(cx);
                    }
                }
            });
        })
        .detach();
    }

    fn net_change_port(&mut self, cx: &mut Context<'_, Self>) {
        let text = self.net.port.read(cx).text().trim().to_string();
        match text.parse::<u16>() {
            Ok(port) if port > 0 => {
                if self.net.status.as_ref().is_some_and(|s| s.port == port) {
                    return;
                }
                self.net_do(vec![Request::Enable { port: Some(port) }], cx);
            }
            _ => {
                toast::show(cx, Toast::error("That isn't a port").body("A number from 1 to 65535.").key("settings.net"));
            }
        }
    }

    fn net_change_lan_port(&mut self, cx: &mut Context<'_, Self>) {
        let text = self.net.lan_port.read(cx).text().trim().to_string();
        match text.parse::<u16>() {
            Ok(port) if port > 0 => {
                if self.net.status.as_ref().is_some_and(|s| s.lan_port == port) {
                    return;
                }
                self.net_do(vec![Request::EnableLan { port: Some(port) }], cx);
            }
            _ => {
                toast::show(cx, Toast::error("That isn't a port").body("A number from 1 to 65535.").key("settings.net"));
            }
        }
    }

    fn net_pair_input(&mut self, cx: &mut Context<'_, Self>) {
        let input = self.net.pair_input.read(cx).text().trim().to_string();
        if input.is_empty() {
            toast::show(cx, Toast::warning("Enter a pairing code, host name, or IP").key("settings.net.pair"));
            return;
        }
        self.net.pair_input.update(cx, |i, cx| i.set_text("", cx));
        self.net.adding = false;
        cx.notify();
        tailnet::pair_with_input(cx, &input);
    }

    fn net_submit_device_code(&mut self, cx: &mut Context<'_, Self>) {
        let Some(host_id) = self.net.pairing_device.clone() else { return };
        let code = self.net.device_code.read(cx).text().trim().to_string();
        let found = tailnet::current(cx).into_iter().find(|e| e.dns == host_id).and_then(|e| e.device);
        let Some(fd) = found else {
            self.net.pairing_device = None;
            cx.notify();
            return;
        };
        if code.is_empty() {
            toast::show(
                cx,
                Toast::warning("Enter the short code shown on that computer, or click Match 6-digit code").key("settings.net.pair"),
            );
            return;
        }
        self.net.device_code.update(cx, |i, cx| i.set_text("", cx));
        self.net.pairing_device = None;
        cx.notify();
        let tokens = goatty_net::pairing::PairToken::find_all(&code);
        if !tokens.is_empty() {
            tailnet::pair_tokens(cx, tokens);
        } else {
            tailnet::pair_device_short_code(cx, fd.device, code);
        }
    }

    fn net_pair_ssh(&mut self, cx: &mut Context<'_, Self>) {
        let host = self.net.ssh_input.read(cx).text().trim().to_string();
        if host.is_empty() {
            toast::show(cx, Toast::warning("Type an SSH host, like user@server").key("settings.net.pair"));
            return;
        }
        self.net.ssh_input.update(cx, |i, cx| i.set_text("", cx));
        self.net.adding = false;
        cx.notify();
        tailnet::pair_ssh_host(cx, host);
    }

    /// While the pairing window is open and this page shows, refresh every
    /// second (requests come in, the time runs down).
    fn net_poll(&mut self, cx: &mut Context<'_, Self>) {
        let open = self.net.status.as_ref().is_some_and(|s| s.pairing.is_some());
        if !open || self.page != Page::Network {
            self.net.poll = None;
            return;
        }
        if self.net.poll.is_some() {
            return;
        }
        self.net.poll = Some(cx.spawn(async move |this, cx| {
            loop {
                cx.background_executor().timer(Duration::from_secs(1)).await;
                let go_on = this.update(cx, |view, cx| {
                    let open = view.page == Page::Network && view.net.status.as_ref().is_some_and(|s| s.pairing.is_some());
                    if open && !view.net.busy {
                        view.load_net(cx);
                    }
                    open
                });
                if !go_on.unwrap_or(false) {
                    break;
                }
            }
            let _ = this.update(cx, |view, _| view.net.poll = None);
        }));
    }

    // ---- The intro card ---------------------------------------------------------------

    /// What this page is for, how pairing works, and its two actions. Always
    /// usable over the local network (LAN), even when Tailscale isn't installed.
    fn intro(&self, ui: Ui, s: Option<&NetStatus>, label: &str, local: bool, cx: &Context<'_, Self>) -> gpui::Div {
        let heading = div().text_size(px(text::HEADING)).font_weight(FontWeight::SEMIBOLD).text_color(ui.text);
        let Some(s) = s else {
            return kit::card(ui)
                .p(px(20.))
                .gap(px(14.))
                .child(heading.child("Connect your computers"))
                .child(kit::hint(ui, format!("Checking network status on {}…", if local { "this computer" } else { label })));
        };
        let open = s.pairing.is_some();
        let mut status_parts = Vec::new();
        if s.lan_listening {
            let ip = s.lan_addrs.first().map(|a| format!(" ({a})")).unwrap_or_default();
            status_parts.push(format!("Discoverable on local network{ip}"));
        } else {
            status_parts.push("Local network sharing is off".to_string());
        }
        if let Some(ts) = s.tailscale.running() {
            status_parts.push(format!("Tailscale is on (“{}”)", ts.me.name));
        }
        let any_on = s.lan_listening || s.tailscale.running().is_some();
        let stop = |id: &'static str| {
            let close = self.act(cx, |v, cx| v.net_do(vec![Request::ClosePairing], cx));
            button_with(id, None, "Stop showing code", ButtonKind::Normal, ui, close)
        };
        let phone = if open && self.net.pairs == Pairs::Phone {
            stop("net-pair-phone")
        } else {
            button_with(
                "net-pair-phone",
                Some(Icon::Smartphone),
                "Pair a phone",
                ButtonKind::Normal,
                ui,
                self.act(cx, |v, cx| v.net_show_code(Pairs::Phone, cx)),
            )
        };
        kit::card(ui)
            .p(px(20.))
            .gap(px(14.))
            .child(
                div().flex().flex_col().gap(px(4.)).child(heading.child("Connect your computers")).child(
                    div()
                        .text_size(px(text::SMALL))
                        .text_color(ui.muted)
                        .child("Automatically find your other computers and connect from your laptop or phone — no SSH config needed."),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(step(ui, "1", with_bold(ui, "On the computer you want to open: ", "Show pairing code", ".")))
                    .child(step(ui, "2", with_bold(ui, "On the computer you're using: click ", "Pair", " on it below and enter the code.")))
                    .child(kit::hint(ui, "A phone needs no typing: click Pair a phone, then scan the code with the goatty app.")),
            )
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(button_with(
                        "net-add",
                        Some(Icon::Plus),
                        "Add a computer",
                        if self.net.adding || open { ButtonKind::Normal } else { ButtonKind::Primary },
                        ui,
                        self.act(cx, |v, cx| {
                            v.net.adding = !v.net.adding;
                            cx.notify();
                        }),
                    ))
                    .child(kit::focus_target(ui, "Pair a phone", div().child(phone)))
                    .child(if open && self.net.pairs == Pairs::Computer {
                        stop("net-pair-open")
                    } else {
                        button_with(
                            "net-pair-open",
                            Some(Icon::KeyRound),
                            if local { "Show pairing code".to_string() } else { format!("Show pairing code for {label}") },
                            ButtonKind::Normal,
                            ui,
                            self.act(cx, |v, cx| v.net_show_code(Pairs::Computer, cx)),
                        )
                    })
                    .child(kit::focus_target(
                        ui,
                        "Add a device to several computers",
                        div().child(button_with(
                            "net-share-many",
                            Some(Icon::QrCode),
                            "Add a device to several",
                            ButtonKind::Normal,
                            ui,
                            self.act(cx, |v, cx| v.open_share_many(cx)),
                        )),
                    )),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(text::SMALL))
                    .text_color(ui.muted)
                    .child(
                        if any_on { Icon::CircleCheck } else { Icon::Info }
                            .show(|i| i.size(px(13.)).text_color(if any_on { ui.success } else { ui.muted })),
                    )
                    .child(SharedString::from(status_parts.join(" · "))),
            )
    }

    /// Optional non-blocking Tailscale guidance shown when Tailscale isn't
    /// installed or signed in (LAN still works right away!).
    fn tailscale_hint(&self, ui: Ui, s: &NetStatus, label: &str, local: bool, cx: &Context<'_, Self>) -> Option<kit::Section> {
        if s.tailscale.running().is_some() {
            return None;
        }
        let here = if local { "this computer".to_string() } else { label.to_string() };
        let (title, desc, link): (String, String, Option<(&str, &str)>) = match &s.tailscale {
            State::NotInstalled => (
                "Connect away from home with Tailscale".into(),
                "Local network discovery works right away on Wi-Fi or Ethernet. Install Tailscale on your devices to reach them from anywhere.".into(),
                Some(("Get Tailscale", "https://tailscale.com/download")),
            ),
            State::NotConnected { backend } if backend == "NeedsMachineAuth" => (
                format!("Tailscale on {here} waits for approval"),
                "Approve this computer in your Tailscale admin page, then click Check again.".into(),
                Some(("Open Tailscale admin", "https://login.tailscale.com/admin/machines")),
            ),
            State::NotConnected { backend } if backend == "Stopped" => (
                format!("Tailscale is turned off on {here}"),
                "Turn Tailscale on in the Tailscale app to reach computers outside your local network.".into(),
                None,
            ),
            State::NotConnected { .. } => (
                format!("Tailscale isn't signed in on {here}"),
                "Sign in to the Tailscale app with the same account on each device to connect from anywhere.".into(),
                None,
            ),
            State::NotRunning { .. } => (
                format!("Tailscale isn't running on {here}"),
                "Start the Tailscale app if you also want to connect outside your local network.".into(),
                None,
            ),
            State::TooOld { version } => (
                format!("Tailscale {version} on {here} is too old"),
                "Update Tailscale to reach computers outside your local network.".into(),
                Some(("Update Tailscale", "https://tailscale.com/download")),
            ),
            State::Running(_) => return None,
        };
        let mut controls = div().flex().items_center().gap(px(6.));
        if let Some((text, url)) = link {
            controls =
                controls.child(button_with("net-get-tailscale", Some(Icon::ExternalLink), text, ButtonKind::Normal, ui, move |_, cx| {
                    crate::links::open_external_url(url, cx)
                }));
        }
        controls = controls.child(button_with(
            "net-check-again",
            Some(Icon::Refresh),
            "Check again",
            ButtonKind::Normal,
            ui,
            self.act(cx, |v, cx| v.net_check_again(cx)),
        ));
        Some(section(ui, "Away from home (optional)").child(row(ui, title).icon(Icon::Globe).desc(desc).control(controls)))
    }

    /// Prominent Sharing section for making this computer discoverable on LAN.
    fn sharing_section(&self, ui: Ui, s: &NetStatus, label: &str, local: bool, cx: &Context<'_, Self>) -> kit::Section {
        let here = if local { "this computer".to_string() } else { label.to_string() };
        let lan_on = s.lan_available;
        let busy = self.net.busy;
        let lan_desc = if s.lan_listening {
            let ips = if s.lan_addrs.is_empty() { String::new() } else { format!(" ({})", s.lan_addrs.join(", ")) };
            format!(
                "Other goatty devices and phones on your Wi-Fi or LAN can discover {here} on port {}{ips}. All traffic is end-to-end encrypted.",
                s.lan_port
            )
        } else if let Some(err) = &s.lan_error {
            err.clone()
        } else {
            format!("Off: turn on so your laptop or phone on the same Wi-Fi/LAN can automatically see {here} and pair with a code.")
        };
        section(ui, "Sharing").child(
            row(ui, "Discoverable on local network (LAN)").icon(Icon::Globe).desc(lan_desc).disabled(busy).control(toggle(
                "net-lan-available",
                lan_on,
                ui,
                self.act(cx, move |v, cx| v.net_do(vec![if lan_on { Request::DisableLan } else { Request::EnableLan { port: None } }], cx)),
            )),
        )
    }

    /// When the window shows a remote SSH host: pair it over Tailscale in one
    /// click, or open it over Tailscale once paired.
    fn ssh_quick_pair(&self, ui: Ui, s: &NetStatus, label: &str, cx: &Context<'_, Self>) -> Option<kit::Section> {
        let conn = self.link.as_ref()?.ssh_connection()?;
        let running = s.tailscale.running()?;
        let known = cx.try_global::<TailnetList>().map(|l| l.known.clone()).unwrap_or_default();
        let id = running.me.host_id().to_string();
        let sec = section(ui, format!("Open {label} without SSH"));
        if let Some(h) = known.iter().find(|h| h.dns == id && h.key == s.key).cloned() {
            return Some(
                sec.child(
                    row(ui, format!("{} is paired with this computer", h.name))
                        .icon(Icon::CircleCheck)
                        .desc("Open it over Tailscale: it works even where SSH can't reach it")
                        .control(button_with(
                            "net-ssh-connect-tailnet",
                            Some(Icon::Terminal),
                            "Open",
                            ButtonKind::Primary,
                            ui,
                            move |_, cx| tailnet::switch_from_ssh(cx, conn.clone(), &h.dns, &h.name),
                        )),
                ),
            );
        }
        Some(
            sec.child(
                row(ui, format!("Pair {label} with this computer"))
                    .icon(Icon::Link)
                    .desc("One click, over this SSH connection. Next time, open it over Tailscale from anywhere.")
                    .disabled(self.net.busy)
                    .control(button_with("net-ssh-pair-now", Some(Icon::Link), "Pair", ButtonKind::Primary, ui, move |_, cx| {
                        tailnet::pair_ssh_connection(conn.clone(), cx)
                    })),
            ),
        )
    }

    // ---- The two action panels ----------------------------------------------------

    fn add_panel(&self, ui: Ui, cx: &Context<'_, Self>) -> kit::Section {
        let code = input_with_button(
            &self.net.pair_input,
            button_with("net-pair-submit", Some(Icon::Link), "Pair", ButtonKind::Primary, ui, self.act(cx, |v, cx| v.net_pair_input(cx))),
        );
        let mut sec = section(ui, "Add a computer")
            .action(button_with(
                "net-add-cancel",
                None,
                "Cancel",
                ButtonKind::Normal,
                ui,
                self.act_window(cx, |v, window, cx| {
                    focus::hand_over(&v.focus, focus::Handover::Control("net-add".into()), window, cx);
                    v.net.adding = false;
                    cx.notify();
                }),
            ))
            .child(
                row(ui, "Get a pairing code from the other computer")
                    .step("1")
                    .desc("With a screen: Settings → Network → Show pairing code. Headless server: run this on it")
                    .below(copyable("net-copy-headless-cmd", "goattyd net pair".into(), "Copied command", ui, cx)),
            )
            .child(
                row(ui, "Enter the code or address here")
                    .step("2")
                    .desc("A short code (XXXX-XXXX), a goatty-pair:… code, or a LAN/Tailscale IP or hostname")
                    .below(code),
            )
            .child(row(ui, "Reach it with SSH instead?").icon(Icon::Server).desc("No code needed: goatty sets it up over SSH").on_click(
                "net-add-server",
                cx.listener(|v, _, _, cx| {
                    v.net.server = !v.net.server;
                    cx.notify();
                }),
            ));
        if self.net.server {
            let ssh = input_with_button(
                &self.net.ssh_input,
                button_with(
                    "net-pair-ssh-submit",
                    Some(Icon::Link),
                    "Pair over SSH",
                    ButtonKind::Normal,
                    ui,
                    self.act(cx, |v, cx| v.net_pair_ssh(cx)),
                ),
            );
            sec = sec.child(row(ui, "SSH host").desc("The host you'd pass to ssh").below(ssh));
        }
        sec
    }

    /// The QR code and what to do with it, for [`Self::code_panel`].
    fn phone_rows(&self, mut sec: kit::Section, ui: Ui, s: &NetStatus, here: &str, cx: &Context<'_, Self>) -> kit::Section {
        let Some(w) = s.pairing.as_ref() else { return sec };
        let (lan, tailscale) = reach(s);
        let reached = match (lan, tailscale) {
            (true, true) => format!("Works on the same Wi-Fi as {here}, and from anywhere with Tailscale on the phone."),
            (true, false) => format!("The phone has to be on the same Wi-Fi or network as {here}."),
            (false, _) => "The phone needs Tailscale, signed in to the same account.".to_string(),
        };
        let Some((_, qr)) = &self.net.qr else {
            let why = s.lan_error.clone().unwrap_or_else(|| format!("{here} isn't connected to a network a phone could reach it on."));
            return sec.child(div().p(px(16.)).child(banner(ui, Tone::Warning, "There's no code to scan yet", vec![why])));
        };
        let steps = div()
            .flex()
            .flex_col()
            .flex_1()
            .min_w(px(240.))
            .gap(px(12.))
            .child(step(ui, "1", with_bold(ui, "Open ", "goatty", " on your phone.")))
            .child(step(ui, "2", with_bold(ui, "Tap ", "Scan a code", " (under Add a host).")))
            .child(step(ui, "3", "Point the camera at this code. That's all."))
            .child(kit::hint(ui, reached))
            // Said where one looks while scanning: without it, a phone that
            // has no Tailscale can't use the code at all.
            .when(!lan, |d| {
                d.child(kit::hint(ui, "No Tailscale on it? Allow the local network, and the code works in the same Wi-Fi too.")).child(
                    div().flex().child(button_with(
                        "net-phone-lan",
                        Some(Icon::Globe),
                        "Allow local network",
                        ButtonKind::Normal,
                        ui,
                        self.act(cx, |v, cx| v.net_do(vec![Request::EnableLan { port: None }], cx)),
                    )),
                )
            })
            .child(kit::hint(ui, format!("The code works once, for {} more.", mm_ss(w.secs_left))));
        sec = sec.child(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(24.))
                .p(px(20.))
                .child(qr.show("net-phone-qr", "QR code to scan with goatty on your phone", QR_WIDTH))
                .child(steps),
        );
        if let Some(sc) = w.short_code.as_ref().filter(|_| lan) {
            sec = sec.child(
                row(ui, "Can't scan it?")
                    .icon(Icon::KeyRound)
                    .desc(format!("In the app, tap Add a host, pick {here} from the list and type this code"))
                    .below(copyable_short_code("net-copy-short-code", sc.clone(), ui, cx)),
            );
        }
        sec
    }

    /// The open pairing window. For a phone the QR code; for a computer the
    /// short code (for discovered devices) and the full `goatty-pair:…` token.
    /// Then waiting 6-digit requests.
    fn code_panel(&self, ui: Ui, s: &NetStatus, label: &str, local: bool, cx: &Context<'_, Self>) -> Option<kit::Section> {
        let w = s.pairing.as_ref()?;
        let here = if local { "this computer" } else { label };
        let phone = self.net.pairs == Pairs::Phone;
        let title = if phone { format!("Pair a phone with {here}") } else { format!("Pairing code for {here}") };
        let opener = if phone { "net-pair-phone" } else { "net-pair-open" };
        let mut sec = section(ui, title).action(button_with(
            "net-pair-stop",
            None,
            "Stop",
            ButtonKind::Normal,
            ui,
            self.act_window(cx, |v, window, cx| {
                focus::hand_over(&v.focus, focus::Handover::Control(opener.into()), window, cx);
                v.net_do(vec![Request::ClosePairing], cx);
            }),
        ));
        if phone {
            sec = self.phone_rows(sec, ui, s, here, cx);
        }
        if let Some(sc) = w.short_code.as_ref().filter(|_| !phone) {
            sec = sec.child(
                row(ui, "Short code for discovered devices & phone")
                    .icon(Icon::KeyRound)
                    .desc(format!(
                        "Pick this device on your other computer or phone and type this code. Works once, for {} more.",
                        mm_ss(w.secs_left)
                    ))
                    .below(copyable_short_code("net-copy-short-code", sc.clone(), ui, cx)),
            );
        }
        if let Some(tok) = w.token.as_ref().filter(|_| !phone) {
            sec = sec.child(
                row(ui, "Full pairing code (for manual entry)")
                    .icon(Icon::Copy)
                    .desc("Paste into Settings → Network → Add a computer if the device isn't on the same discovery network")
                    .below(copyable("net-copy-pair-token", tok.clone(), "Copied pairing code", ui, cx)),
            );
        }
        if let Some(p) = self.route_problem(ui, s, cx) {
            sec = sec.child(p);
        }
        for p in &w.withdrawn {
            sec = sec.child(
                row(ui, format!("{} cancelled the pairing", p.name))
                    .icon(Icon::CircleX)
                    .desc("It isn't paired. To try again, start on that device and compare the new code."),
            );
        }
        if w.pending.is_empty() && phone {
            return Some(sec);
        }
        if w.pending.is_empty() {
            let name = s.tailscale.running().map_or(label, |r| r.me.name.as_str());
            return Some(sec.child(row(ui, "Waiting for the other device…").icon(Icon::Loader).desc(format!(
                "This updates by itself once the code is entered there. (Or click Match 6-digit code next to “{name}” to confirm here.)"
            ))));
        }
        for p in &w.pending {
            let (yes, no) = (p.id, p.id);
            sec = sec.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(14.))
                    .px(px(16.))
                    .py(px(12.))
                    .bg(ui.accent_soft)
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w(px(200.))
                            .child(
                                div()
                                    .text_size(px(text::BODY))
                                    .font_weight(FontWeight::MEDIUM)
                                    .truncate()
                                    .child(SharedString::from(format!("{} wants to pair", p.name))),
                            )
                            .child(
                                div()
                                    .text_size(px(text::SMALL))
                                    .text_color(ui.muted)
                                    .child(SharedString::from("Accept only if its screen shows the same code")),
                            ),
                    )
                    .child(
                        div()
                            .font_family(kit::mono(cx))
                            .text_size(px(text::TITLE))
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(SharedString::from(spaced(&p.code))),
                    )
                    .child(
                        div()
                            .flex()
                            .gap(px(6.))
                            .child(button_with(
                                ("net-confirm", p.id as usize),
                                Some(Icon::Check),
                                "Accept",
                                ButtonKind::Primary,
                                ui,
                                self.act(cx, move |v, cx| v.net_do(vec![Request::Decide { id: yes, accept: true }], cx)),
                            ))
                            .child(button_with(
                                ("net-reject", p.id as usize),
                                None,
                                "Decline",
                                ButtonKind::Normal,
                                ui,
                                self.act(cx, move |v, cx| v.net_do(vec![Request::Decide { id: no, accept: false }], cx)),
                            )),
                    ),
            );
        }
        Some(sec)
    }

    /// Why Tailscale peers can't reach this host although Tailscale sharing is on.
    fn route_problem(&self, ui: Ui, s: &NetStatus, cx: &Context<'_, Self>) -> Option<AnyElement> {
        if !s.available {
            return None;
        }
        let body = div().flex().flex_col().gap(px(10.)).px(px(16.)).py(px(12.));
        match &s.route {
            RouteStatus::Permission(p) => {
                let body = body.child(banner(
                    ui,
                    Tone::Warning,
                    "Tailscale peers can't reach this one yet: Tailscale needs your permission",
                    vec![p.advice().to_string()],
                ));
                Some(body.child(copyable("net-copy-direct", p.direct.clone(), "Copied", ui, cx)).into_any_element())
            }
            RouteStatus::PortTaken { .. } | RouteStatus::Failed { .. } => Some(
                body.child(banner(ui, Tone::Danger, "Tailscale peers can't reach this one", vec![s.route.describe(s.port)]))
                    .into_any_element(),
            ),
            RouteStatus::Off | RouteStatus::Active | RouteStatus::NoTailscale => None,
        }
    }

    // ---- Your computers & discovered devices ----------------------------------------

    fn peers(&self, inbound: &[Device], cx: &Context<'_, Self>) -> Vec<Peer> {
        let known = cx.try_global::<TailnetList>().map(|l| l.known.clone()).unwrap_or_default();
        let mut out: Vec<(Peer, Option<String>)> = tailnet::current(cx)
            .into_iter()
            .map(|e| {
                let key = known
                    .iter()
                    .find(|h| h.dns == e.dns)
                    .map(|h| h.key.clone())
                    .or_else(|| e.device.as_ref().map(|f| f.device.key.clone()));
                let detail = Some(e.detail.clone());
                (Peer { name: e.name, dns: Some(e.dns), out: e.paired, detail, inbound: None, found: e.device }, key)
            })
            .collect();
        for d in inbound {
            match out.iter_mut().find(|(_, k)| k.as_deref() == Some(d.key.as_str())) {
                Some((p, _)) => p.inbound = Some(d.clone()),
                None => out.push((
                    Peer { name: d.name.clone(), dns: None, out: false, detail: None, inbound: Some(d.clone()), found: None },
                    Some(d.key.clone()),
                )),
            }
        }
        out.into_iter().map(|(p, _)| p).collect()
    }

    fn peer_desc(p: &Peer, here: &str, sharing: bool) -> String {
        let reach = p.detail.as_deref().map(|d| d.strip_prefix("tailnet · ").unwrap_or(d)).filter(|d| *d != "tailnet");
        let reach = reach.map(|r| match r {
            "direct" => "Tailscale · online".to_string(),
            "relayed" => "Tailscale · online (relayed)".to_string(),
            r if r.starts_with("relay ") => format!("Tailscale · online ({r})"),
            "not on your tailnet any more" => "not on your Tailscale network any more".to_string(),
            r => r.to_string(),
        });
        let what = match (p.out, &p.inbound) {
            (true, Some(_)) => "Paired both ways: you can open it, and it can open this computer".to_string(),
            (true, None) => "You can open it from here".to_string(),
            (false, Some(_)) if !sharing => format!("Can't open {here} while sharing is off"),
            (false, Some(_)) if p.found.is_some() => format!("It can open {here} · click Pair to open it from here too"),
            (false, Some(_)) => format!("It can open {here}, not the other way. To open it from here, use Add a computer."),
            (false, None) => match &p.found {
                Some(f) if f.key_changed => "Its goatty identity changed. Pair again only if you reinstalled it.".to_string(),
                Some(f) if f.device.pairing => {
                    let via = device_via(&f.device);
                    format!("Discovered ({via}) · ready to pair: click Pair and enter its code")
                }
                Some(f) => {
                    let via = device_via(&f.device);
                    format!("Discovered ({via}) · not paired yet. Click Show pairing code on it, then click Pair here.")
                }
                None => "Not paired yet.".to_string(),
            },
        };
        match reach {
            Some(r) if p.out => format!("{what} · {r}"),
            _ => what,
        }
    }

    /// Every paired and discovered computer, one row each.
    fn computers_section(&self, ui: Ui, s: Option<&NetStatus>, local: bool, cx: &Context<'_, Self>) -> kit::Section {
        let inbound: &[Device] = match s {
            Some(s) if local => &s.devices,
            _ => &[],
        };
        let sharing = s.is_some_and(|s| s.available || s.lan_available);
        let peers = self.peers(inbound, cx);
        let mut sec = section(ui, "Your computers");
        if !peers.is_empty() {
            sec = sec.desc(if local {
                "Paired computers and devices automatically discovered on your local network (LAN) and Tailscale"
            } else {
                "The computers this computer is paired with and devices discovered on its network"
            });
        }
        sec = sec.action(button_with("net-refresh-peers", Some(Icon::Refresh), "Refresh", ButtonKind::Normal, ui, |_, cx| {
            tailnet::refresh_now(cx);
        }));
        if peers.is_empty() {
            return sec.child(row(ui, "No computers found yet").icon(Icon::Monitor).desc(
                "Computers running goattyd on your local network (LAN) or Tailscale show up here automatically once sharing is on. Click Show pairing code on the other computer, then Refresh.",
            ));
        }
        let ssh_self = (!local)
            .then(|| {
                let conn = self.link.as_ref()?.ssh_connection()?;
                let id = s?.tailscale.running()?.me.host_id().to_string();
                Some((conn, id))
            })
            .flatten();
        let ids: Vec<String> = peers.iter().map(|p| format!("net-unpair-{}", p.dns.clone().unwrap_or_else(|| p.name.clone()))).collect();
        for (i, p) in peers.into_iter().enumerate() {
            let desc = Self::peer_desc(&p, "this computer", sharing);
            let mut controls = div().flex().items_center().gap(px(6.));
            let colored = p.out && p.dns.is_some();
            if colored {
                controls = controls.child(self.host_color_button(ui, &p.name, &p.name, cx));
            }
            if p.out
                && let Some(dns) = p.dns.clone()
            {
                let host = crate::hosts::HostRef::Tailnet { dns: dns.clone(), name: p.name.clone() };
                controls = controls.child(icon_button(
                    SharedString::from(format!("net-steps-{dns}")),
                    Icon::Sliders,
                    "Look and access",
                    ui,
                    self.act_window(cx, move |v, window, cx| v.open_steps(vec![host.clone()], false, window, cx)),
                ));
            }
            let host_id_for_pair = p.dns.clone().unwrap_or_default();
            let pairing_open_here = self.net.pairing_device.as_deref() == Some(host_id_for_pair.as_str()) && !host_id_for_pair.is_empty();
            if p.out
                && let Some(dns) = p.dns.clone()
            {
                let name = p.name.clone();
                let replace = ssh_self.as_ref().filter(|(_, id)| *id == dns).map(|(c, _)| c.clone());
                controls = controls.child(button_with(
                    SharedString::from(format!("net-connect-{dns}")),
                    Some(Icon::Terminal),
                    "Open",
                    ButtonKind::Normal,
                    ui,
                    move |_, cx| match &replace {
                        Some(conn) => tailnet::switch_from_ssh(cx, conn.clone(), &dns, &name),
                        None => tailnet::connect(cx, &dns, &name),
                    },
                ));
            } else if let Some(f) = p.found.clone() {
                let again = f.key_changed;
                let id = host_id_for_pair.clone();
                controls = controls.child(button_with(
                    SharedString::from(format!("net-pair-found-{id}")),
                    Some(Icon::Link),
                    if pairing_open_here {
                        "Cancel"
                    } else if again {
                        "Pair again"
                    } else {
                        "Pair"
                    },
                    if f.device.pairing && !pairing_open_here { ButtonKind::Primary } else { ButtonKind::Normal },
                    ui,
                    self.act(cx, move |v, cx| {
                        if v.net.pairing_device.as_deref() == Some(id.as_str()) {
                            v.net.pairing_device = None;
                        } else {
                            v.net.device_code.update(cx, |i, cx| i.set_text("", cx));
                            v.net.pairing_device = Some(id.clone());
                        }
                        cx.notify();
                    }),
                ));
            }
            if p.out || p.inbound.is_some() {
                let after: gpui::ElementId = match ids.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| ids.get(j))) {
                    Some(id) => SharedString::from(id.clone()).into(),
                    None => "net-refresh-peers".into(),
                };
                let forget = p.out.then(|| p.dns.clone()).flatten();
                let revoke = p.inbound.as_ref().map(|d| d.key.clone());
                let name = p.name.clone();
                controls = controls.child(self.unpair_button(ui, ids[i].clone(), after, cx, move |v, cx| {
                    if let Some(dns) = &forget {
                        tailnet::forget(cx, dns);
                    }
                    if let Some(key) = &revoke {
                        v.net_do(vec![Request::Revoke { key: key.clone() }], cx);
                        if forget.is_none() {
                            toast::show(
                                cx,
                                Toast::success(format!("Unpaired {name}")).body(format!("{name} can't open this computer any more.")),
                            );
                        }
                    }
                }));
            }
            let icon = if p.out || p.inbound.is_some() { crate::host_look::icon(&p.name, Icon::Monitor) } else { Icon::Globe };
            let editor =
                (colored && self.hosts.editing.as_deref() == Some(p.name.as_str())).then(|| self.host_color_editor(ui, &p.name, cx));
            let pair_inline = (pairing_open_here && !p.out).then(|| {
                let f = p.found.clone();
                let dev_for_sas = f.as_ref().map(|x| x.device.clone());
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .px(px(16.))
                    .pb(px(14.))
                    .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(format!(
                        "Enter the short code shown on {} (Settings → Network → Show pairing code, or `goattyd net pair`):",
                        p.name
                    ))))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .child(div().w(px(180.)).min_w(px(130.)).child(self.net.device_code.clone()))
                            .child(button_with(
                                SharedString::from(format!("net-pair-code-submit-{host_id_for_pair}")),
                                Some(Icon::Check),
                                "Pair with code",
                                ButtonKind::Primary,
                                ui,
                                self.act(cx, |v, cx| v.net_submit_device_code(cx)),
                            ))
                            .when_some(dev_for_sas, |d, dev| {
                                d.child(button_with(
                                    SharedString::from(format!("net-pair-sas-{host_id_for_pair}")),
                                    Some(Icon::KeyRound),
                                    "Match 6-digit code",
                                    ButtonKind::Normal,
                                    ui,
                                    self.act(cx, move |v, cx| {
                                        v.net.pairing_device = None;
                                        cx.notify();
                                        tailnet::pair_device(cx, dev.clone());
                                    }),
                                ))
                            }),
                    )
            });
            let share = p.inbound.as_ref().filter(|_| local).map(|d| (d.key.clone(), d.share));
            sec = sec.child(row(ui, p.name).icon(icon).desc(desc).control(controls)).children(editor).children(pair_inline);
            if let Some((key, share)) = share {
                sec = sec.child(self.share_row(ui, &format!("net-share-{}", &key[..16.min(key.len())]), &key, share, "this computer", cx));
            }
        }
        sec.footer(format!(
            "Paired and discovered devices also appear in the host switcher{}.",
            crate::ui::context_menu::shortcut_hint("connect_to_host", cx)
        ))
    }

    fn unpair_button(
        &self,
        ui: Ui,
        id: String,
        after: gpui::ElementId,
        cx: &Context<'_, Self>,
        f: impl Fn(&mut Self, &mut Context<'_, Self>) + 'static,
    ) -> impl IntoElement {
        let confirming = self.net.unpair.as_deref() == Some(id.as_str());
        let el_id = SharedString::from(id.clone());
        button_with(
            el_id,
            None,
            if confirming { "Confirm unpair" } else { "Unpair" },
            if confirming { ButtonKind::Danger } else { ButtonKind::Ghost },
            ui,
            self.act_window(cx, move |v, window, cx| {
                if v.net.unpair.as_deref() != Some(id.as_str()) {
                    v.net.unpair = Some(id.clone());
                    cx.notify();
                    return;
                }
                v.net.unpair = None;
                focus::hand_over(&v.focus, focus::Handover::Control(after.clone()), window, cx);
                f(v, cx);
            }),
        )
    }

    fn remote_devices_section(&self, ui: Ui, s: &NetStatus, label: &str, cx: &Context<'_, Self>) -> kit::Section {
        let mut sec = section(ui, format!("Computers that can open {label}"));
        if s.devices.is_empty() {
            return sec.child(
                row(ui, "None yet")
                    .icon(Icon::Shield)
                    .desc(format!("Pair {label} above, or show its pairing code and enter it on another computer or phone")),
            );
        }
        let ids: Vec<String> = s.devices.iter().map(|d| format!("net-revoke-{}", &d.key[..16.min(d.key.len())])).collect();
        for (i, d) in s.devices.iter().enumerate() {
            let key = d.key.clone();
            let after: gpui::ElementId = match ids.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| ids.get(j))) {
                Some(id) => SharedString::from(id.clone()).into(),
                None => "net-pair-open".into(),
            };
            sec = sec.child(row(ui, d.name.clone()).icon(Icon::Monitor).desc(paired_when(d)).control(self.unpair_button(
                ui,
                ids[i].clone(),
                after,
                cx,
                move |v, cx| v.net_do(vec![Request::Revoke { key: key.clone() }], cx),
            )));
            let id = format!("net-share-{}", &d.key[..16.min(d.key.len())]);
            sec = sec.child(self.share_row(ui, &id, &d.key, d.share, label, cx));
        }
        sec
    }

    // ---- Advanced -----------------------------------------------------------------

    fn advanced_section(&self, ui: Ui, s: Option<&NetStatus>, label: &str, local: bool, cx: &Context<'_, Self>) -> kit::Section {
        let open = self.net.advanced || ADVANCED_ROWS.iter().any(|l| kit::is_focus_row(l));
        let mut sec = section(ui, "Advanced").child(
            row(ui, if open { "Hide advanced settings" } else { "Show advanced settings" })
                .desc("Tailscale Serve, ports, and autodiscovery filters: most people never need these")
                .on_click(
                    "net-advanced",
                    cx.listener(|v, _, _, cx| {
                        v.net.advanced = !v.net.advanced;
                        cx.notify();
                    }),
                ),
        );
        if !open {
            return sec;
        }
        let here = if local { "this one".to_string() } else { label.to_string() };
        if let Some(s) = s {
            let running = s.tailscale.running();
            let busy = self.net.busy;
            let available = s.available;
            let state = match (available, &s.route, running) {
                (true, RouteStatus::Active, Some(r)) => format!("On: reachable at {}, port {}", r.me.host_id(), s.port),
                (true, _, _) => "On".to_string(),
                (false, _, Some(_)) => "Off: paired computers can't connect over Tailscale Serve.".to_string(),
                (false, _, None) => "Needs Tailscale".to_string(),
            };
            sec = sec
                .child(
                    row(ui, "Let paired computers open this one over Tailscale")
                        .desc(state)
                        .disabled(running.is_none() && !available || busy)
                        .control(toggle(
                            "net-available",
                            available,
                            ui,
                            self.act(cx, move |v, cx| {
                                v.net_do(vec![if available { Request::Disable } else { Request::Enable { port: None } }], cx)
                            }),
                        )),
                )
                .child(
                    row(ui, "LAN port")
                        .desc(format!("The encrypted LAN TCP port for {here}. Default 7422; press Enter to apply."))
                        .disabled(!s.lan_available || busy)
                        .control(div().w(px(110.)).min_w(px(80.)).child(self.net.lan_port.clone())),
                )
                .child(
                    row(ui, "Tailscale port")
                        .desc(format!("The Tailscale Serve port for {here}. Default 7422; press Enter to apply."))
                        .disabled(!available || busy)
                        .control(div().w(px(110.)).min_w(px(80.)).child(self.net.port.clone())),
                );
        }
        let settings = cx.global::<AppSettings>().file.value.tailnet.clone();
        sec = sec
            .child(
                row(ui, "Find computers on your local network (LAN)")
                    .desc("Automatically discover goattyd hosts on the same Wi-Fi or Ethernet via mDNS")
                    .control(toggle("net-discover-lan", settings.discover_lan, ui, |_, cx| {
                        AppSettings::update(cx, |s| s.tailnet.discover_lan = !s.tailnet.discover_lan);
                        tailnet::refresh_now(cx);
                    })),
            )
            .child(
                row(ui, "Find computers on your Tailscale network")
                    .desc("List your Tailscale computers that run goattyd, even before they're paired")
                    .control(toggle("net-discover", settings.discover, ui, |_, cx| {
                        AppSettings::update(cx, |s| s.tailnet.discover = !s.tailnet.discover);
                        tailnet::refresh_now(cx);
                    })),
            )
            .child(
                row(ui, "Include tagged and shared devices")
                    .desc(if settings.discover {
                        "Also servers with Tailscale tags and devices other people share with you"
                    } else {
                        "Needs “Find computers on your Tailscale network”"
                    })
                    .disabled(!settings.discover)
                    .control(toggle("net-all-devices", settings.all_devices, ui, |_, cx| {
                        AppSettings::update(cx, |s| s.tailnet.all_devices = !s.tailnet.all_devices);
                        tailnet::refresh_now(cx);
                    })),
            );
        let key = s.map(|s| {
            format!("{} goatty key: {} · ", if local { "This computer's".to_string() } else { format!("{label}'s") }, short(&s.key))
        });
        sec.footer(format!("{}From a terminal: goatty net list, goatty net pair CODE, goattyd net pair [--lan]", key.unwrap_or_default()))
    }

    pub(super) fn network_page(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let mut page = div().flex().flex_col().gap(px(28.));
        let label = self.link.as_ref().map(|l| l.label()).unwrap_or_else(|| "this computer".into());
        let local = self.link.as_ref().is_none_or(|l| l.is_local());
        if let Some(e) = &self.net.error {
            let on = if local { "this computer".to_string() } else { label.clone() };
            page = page.child(banner(ui, Tone::Danger, format!("Couldn't check network status on {on}"), vec![e.clone()]));
        }
        let s = self.net.status.as_ref().filter(|_| self.net.error.is_none());
        if let Some(quick) = s.filter(|_| !local).and_then(|s| self.ssh_quick_pair(ui, s, &label, cx)) {
            page = page.child(quick);
        }
        // The QR code comes first, whole at any window size: it's all there is to do.
        let code = s.and_then(|s| self.code_panel(ui, s, &label, local, cx));
        let (first, code) = if self.net.pairs == Pairs::Phone { (code, None) } else { (None, code) };
        let shown = first.is_some() || code.is_some();
        page = page.children(first);
        page = page.child(kit::focus_target(ui, "Connect your computers", self.intro(ui, s, &label, local, cx)));
        if self.net.adding {
            page = page.child(self.add_panel(ui, cx));
        }
        page = page.children(code).children(self.share_panel(ui, cx));
        if let Some(problem) = s.filter(|_| !shown).and_then(|s| self.route_problem(ui, s, cx)) {
            page = page.child(problem);
        }
        if !local && let Some(s) = s {
            page = page.child(self.remote_devices_section(ui, s, &label, cx));
        }
        page = page.child(kit::focus_target(ui, "Your computers", div().child(self.computers_section(ui, s, local, cx))));
        if let Some(s) = s {
            page = page.child(self.sharing_section(ui, s, &label, local, cx));
            if let Some(hint) = self.tailscale_hint(ui, s, &label, local, cx) {
                page = page.child(hint);
            }
        }
        page.child(self.advanced_section(ui, s, &label, local, cx)).into_any_element()
    }
}

fn device_via(d: &goatty_net::discovery::DiscoveredDevice) -> String {
    match (&d.lan, &d.tailscale) {
        (Some(lan), Some(_)) => format!("LAN {} · Tailscale", lan.addr),
        (Some(lan), None) => format!("LAN {}", lan.addr),
        (None, Some(_)) => "Tailscale".into(),
        (None, None) => "network".into(),
    }
}

#[cfg(test)]
pub(super) mod tests {
    use goatty_net::gateway::PairingWindow;

    use super::*;

    pub(in crate::settings_window) fn device(key: &str, paired_unix: u64) -> Device {
        Device { paired_unix, ..Device::new(key, &format!("phone {key}")) }
    }

    pub(in crate::settings_window) fn status(open: bool, devices: Vec<Device>) -> NetStatus {
        NetStatus {
            tailscale: State::NotInstalled,
            available: false,
            port: 7422,
            route: RouteStatus::Off,
            listening: false,
            pairing: open.then(|| PairingWindow { secs_left: 300, pending: vec![], withdrawn: vec![], token: None, short_code: None }),
            devices,
            key: String::new(),
            lan_available: true,
            lan_port: 7422,
            lan_listening: true,
            lan_addrs: vec!["192.168.1.20".into()],
            lan_error: None,
            access: None,
        }
    }

    #[test]
    fn says_who_was_paired_through_the_open_window() {
        let old = status(true, vec![device("a", 1)]);
        let name = |new: &NetStatus| just_paired(&old, new).map(|d| d.key.clone());
        assert_eq!(name(&status(false, vec![device("a", 1), device("b", 2)])), Some("b".into()));
        assert_eq!(name(&status(false, vec![device("a", 2)])), Some("a".into()), "paired again");
        assert_eq!(name(&status(false, vec![device("a", 1)])), None, "the time ran out");
        assert_eq!(name(&status(false, vec![])), None, "unpaired");
        // A device that came while no code was shown isn't news.
        assert_eq!(just_paired(&status(false, vec![]), &old), None);
    }

    #[test]
    fn reach_counts_only_ways_that_work() {
        let mut s = status(true, vec![]);
        assert_eq!(reach(&s), (true, false));
        s.lan_addrs.clear();
        s.available = true;
        assert_eq!(reach(&s), (false, false), "wanted, but the route isn't there");
        s.route = RouteStatus::Active;
        assert_eq!(reach(&s), (false, true));
    }
}
