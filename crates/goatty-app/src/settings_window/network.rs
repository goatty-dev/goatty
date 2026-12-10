//! The Network page (#15, #301): goatty over the user's tailnet.
//!
//! Laid out by direction, so each part answers one question:
//! - **Tailscale**: is the Tailscale on the shown host ready? (goatty only
//!   uses the one the user installed.)
//! - **Your computers / Add a computer** (this computer as the client): the
//!   hosts it paired with and the ones discovery found, then the two ways to
//!   pair a new one: a one-time pairing code (`goatty-pair:…` from
//!   `goattyd net pair`) or Tailscale name, or an SSH host paired over SSH.
//! - **Share … / Devices allowed on …** (the active tab's `goattyd` as the
//!   host): availability over Tailscale Serve, the pairing window (one-time
//!   code, 6-digit confirmations) and the port, in the order they're used;
//!   then the paired devices.
//! - **Discovery**: which computers the list and the host switcher show.
//!
//! On this computer the client part comes first (connecting out is the common
//! case). When the window shows a remote host, managing that host comes first,
//! led by one-click pairing over its SSH connection.

use std::time::Duration;

use goatty_net::api::{NetStatus, Request, RouteStatus};
use goatty_net::identity::short;
use goatty_net::pairing::spaced;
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
use crate::ui::controls::{ButtonKind, Tone, badge, banner, button_with, icon_button, toggle};
use crate::ui::focus;
use crate::ui::icons::Icon;
use crate::ui::style::radius;
use crate::ui::style::{Ui, text};
use crate::ui::text_input::{TextInput, TextInputEvent};

pub struct NetPage {
    pub status: Option<NetStatus>,
    pub error: Option<String>,
    pub loading: bool,
    /// A change (enable, pairing, revoke) is running.
    pub busy: bool,
    pub port: Entity<TextInput>,
    /// Input for pairing with another computer by `goatty-pair:…` code or Tailscale host[:port].
    pub pair_input: Entity<TextInput>,
    /// Input for pairing an SSH host over its SSH connection.
    pub ssh_input: Entity<TextInput>,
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
        let port = cx.new(|cx| TextInput::new("7422", "", cx).label("Port"));
        let pair_input = cx.new(|cx| TextInput::new("goatty-pair:… or vps.tailnet.ts.net", "", cx).label("Pairing code or Tailscale name"));
        let ssh_input = cx.new(|cx| TextInput::new("user@server or an ~/.ssh/config alias", "", cx).label("SSH host"));
        let subs = vec![
            cx.subscribe(&port, |view, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    view.net_change_port(cx);
                }
            }),
            cx.subscribe(&pair_input, |view, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Submitted(_) = ev {
                    view.net_pair_input(cx);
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
            pair_input,
            ssh_input,
            poll: None,
            host_gen: 0,
            seq: 0,
            changed: 0,
            _subs: subs,
        }
    }

    /// Forget what was shown (another host).
    pub fn reset(&mut self) {
        self.status = None;
        self.error = None;
        self.poll = None;
        self.loading = false;
        self.busy = false;
        self.host_gen += 1;
    }

    /// A number for the next request.
    fn next(&mut self) -> u64 {
        self.seq += 1;
        self.seq
    }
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

/// A monospace pill with a Copy button (for commands and one-time pairing codes).
fn copyable(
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

/// A text field with a button on its right (under a row).
fn input_with_button(input: &Entity<TextInput>, button: impl IntoElement) -> gpui::Div {
    div().flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(input.clone())).child(button)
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
                    return; // asked of the host the window showed before
                }
                view.net.loading = false;
                if seq < view.net.changed {
                    // Read before a change that answered (or will answer) with a newer status.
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
                self.net.status = Some(s);
                self.net.error = None;
            }
            Err(e) => self.net.error = Some(format!("{e:#}")),
        }
        self.net_poll(cx);
        cx.notify();
    }

    /// Send `req` to the host; show the status after it, or say what went wrong.
    fn net_do(&mut self, req: Request, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        if self.net.busy {
            return;
        }
        self.net.busy = true;
        let (host_gen, seq) = (self.net.host_gen, self.net.next());
        self.net.changed = seq;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { link.net(&req) }).await;
            let _ = this.update(cx, |view, cx| {
                if view.net.host_gen != host_gen {
                    return;
                }
                view.net.busy = false;
                match result {
                    Ok(s) => view.net_show(Ok(s), cx),
                    Err(e) => {
                        toast::show(cx, Toast::error("Tailnet").body(format!("{e:#}")).key("settings.net"));
                        // What went wrong shows on the page too (the route's state).
                        view.load_net(cx);
                    }
                }
            });
        })
        .detach();
    }

    /// Ask the host and the tailnet again (after fixing Tailscale outside goatty).
    fn net_check_again(&mut self, cx: &mut Context<'_, Self>) {
        self.load_net(cx);
        tailnet::refresh_now(cx);
    }

    fn net_change_port(&mut self, cx: &mut Context<'_, Self>) {
        let text = self.net.port.read(cx).text().trim().to_string();
        match text.parse::<u16>() {
            Ok(port) if port > 0 => {
                if self.net.status.as_ref().is_some_and(|s| s.port == port) {
                    return;
                }
                self.net_do(Request::Enable { port: Some(port) }, cx);
            }
            _ => {
                toast::show(cx, Toast::error("That isn't a port").body("A number from 1 to 65535.").key("settings.net"));
            }
        }
    }

    fn net_pair_input(&mut self, cx: &mut Context<'_, Self>) {
        let input = self.net.pair_input.read(cx).text().trim().to_string();
        if input.is_empty() {
            toast::show(cx, Toast::warning("Paste a pairing code or type a Tailscale name").key("settings.net.pair"));
            return;
        }
        self.net.pair_input.update(cx, |i, cx| i.set_text("", cx));
        tailnet::pair_with_input(cx, &input);
    }

    fn net_pair_ssh(&mut self, cx: &mut Context<'_, Self>) {
        let host = self.net.ssh_input.read(cx).text().trim().to_string();
        if host.is_empty() {
            toast::show(cx, Toast::warning("Type an SSH host, like user@server").key("settings.net.pair"));
            return;
        }
        self.net.ssh_input.update(cx, |i, cx| i.set_text("", cx));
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

    // ---- 1. Tailscale -------------------------------------------------------------

    fn tailscale_section(&self, ui: Ui, s: &NetStatus, label: &str, local: bool, cx: &Context<'_, Self>) -> kit::Section {
        let ready = matches!(s.tailscale, State::Running(_));
        let (icon, tone, badge_label, title, desc) = match &s.tailscale {
            State::Running(r) => (
                Icon::CircleCheck,
                Tone::Success,
                "Ready",
                "Tailscale is connected".to_string(),
                format!("On your tailnet as {} · Tailscale {}{}", r.me.name, r.version, if r.tun { "" } else { " · userspace networking" }),
            ),
            State::NotInstalled => (
                Icon::Info,
                Tone::Neutral,
                "Not installed",
                "Tailscale isn't installed".to_string(),
                "goatty connects your computers through Tailscale. Install it and sign in, then check again.".to_string(),
            ),
            State::NotConnected { backend } => {
                let next = match backend.as_str() {
                    "NeedsLogin" | "NoState" => "Sign in to Tailscale, then check again.",
                    "Stopped" => "Start Tailscale, then check again.",
                    "NeedsMachineAuth" => "Approve this device in the Tailscale admin console, then check again.",
                    _ => "Connect Tailscale, then check again.",
                };
                (Icon::TriangleAlert, Tone::Warning, "Not ready", s.tailscale.describe(), next.to_string())
            }
            State::NotRunning { .. } => {
                (Icon::TriangleAlert, Tone::Warning, "Not ready", s.tailscale.describe(), "Start Tailscale, then check again.".to_string())
            }
            State::TooOld { .. } => {
                (Icon::TriangleAlert, Tone::Warning, "Too old", s.tailscale.describe(), "Update Tailscale, then check again.".to_string())
            }
        };
        let mut sec = section(ui, "Tailscale").child(row(ui, title).icon(icon).desc(desc).control(badge(badge_label, tone, ui)));
        if !local {
            sec = sec.desc(format!("Showing Tailscale on {label}, the host this window shows"));
        }
        if !ready {
            sec = sec
                .action(button_with(
                    "net-check-again",
                    Some(Icon::Refresh),
                    "Check again",
                    ButtonKind::Normal,
                    ui,
                    self.act(cx, |v, cx| v.net_check_again(cx)),
                ))
                .footer("goatty uses the Tailscale you already have: no extra sign-in, and SSH keeps working.");
        }
        if matches!(s.tailscale, State::NotInstalled) {
            sec = sec.child(
                row(ui, "Get Tailscale")
                    .icon(Icon::ExternalLink)
                    .desc("tailscale.com · goatty never installs it or signs in for you")
                    .on_click("net-get-tailscale", |_, _, cx| crate::links::open_external_url("https://tailscale.com/download", cx)),
            );
        }
        sec
    }

    // ---- 2. Connecting to other computers (this computer is the client) -----------

    /// The hosts this computer paired with, then the ones discovery found.
    /// `ready`: this computer's Tailscale can reach them (unknown, so assumed,
    /// when the window shows another host).
    fn computers_section(&self, ui: Ui, local: bool, ready: bool, cx: &Context<'_, Self>) -> kit::Section {
        let discover = cx.global::<AppSettings>().file.value.tailnet.discover;
        let mut sec = section(ui, "Your computers").desc(if local {
            "Open sessions on them without SSH"
        } else {
            "The computers this computer paired with, not the host this window shows"
        });
        if ready {
            sec = sec.action(button_with("net-refresh-peers", Some(Icon::Refresh), "Refresh", ButtonKind::Normal, ui, |_, cx| {
                tailnet::refresh_now(cx);
            }));
        }
        let entries = tailnet::current(cx);
        if entries.is_empty() {
            let (title, desc) = if !ready {
                ("Tailscale isn't connected", "Connect Tailscale above to see and reach your other computers.")
            } else if discover {
                ("No computers yet", "Your other computers that run goatty show up here. Or add one below.")
            } else {
                ("No computers yet", "Add one below, or turn on “Find computers on your tailnet” under Discovery.")
            };
            return sec.child(row(ui, title).icon(Icon::Server).desc(desc));
        }
        let dns_order: Vec<String> = entries.iter().filter(|e| e.paired).map(|e| e.dns.clone()).collect();
        for e in entries {
            if e.paired {
                let (dns_c, name_c, dns_f) = (e.dns.clone(), e.name.clone(), e.dns.clone());
                // Keyboard focus goes to the next paired host's Forget (or the one before) once this row is gone.
                let pos = dns_order.iter().position(|d| *d == e.dns).unwrap_or(0);
                let next = dns_order.get(pos + 1).or_else(|| pos.checked_sub(1).and_then(|p| dns_order.get(p)));
                let after: gpui::ElementId = match next {
                    Some(d) => SharedString::from(format!("net-forget-{d}")).into(),
                    None => "net-pair-submit".into(),
                };
                let controls = div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(button_with(
                        SharedString::from(format!("net-connect-{}", e.dns)),
                        Some(Icon::Terminal),
                        "Connect",
                        ButtonKind::Normal,
                        ui,
                        move |_, cx| tailnet::connect(cx, &dns_c, &name_c),
                    ))
                    .child(icon_button(
                        SharedString::from(format!("net-forget-{}", e.dns)),
                        Icon::Trash,
                        format!("Forget {}", e.name),
                        ui,
                        self.act_window(cx, move |v, window, cx| {
                            focus::hand_over(&v.focus, focus::Handover::Control(after.clone()), window, cx);
                            tailnet::forget(cx, &dns_f);
                        }),
                    ));
                let detail = e.detail.strip_prefix("tailnet · ").unwrap_or(&e.detail);
                let desc = if detail == "tailnet" { e.dns.clone() } else { format!("{} · {detail}", e.dns) };
                sec = sec.child(row(ui, e.name).icon(Icon::Server).desc(desc).control(controls));
            } else if let Some(found) = e.found {
                let ready = found.probe.pairing;
                let label = if found.key_changed { "Pair again" } else { "Pair" };
                let kind = if ready { ButtonKind::Primary } else { ButtonKind::Normal };
                let f = found.clone();
                let desc = if found.key_changed {
                    format!("{} · its goatty key changed: pair again only if you expected that", e.dns)
                } else if ready {
                    format!("{} · ready to pair", e.dns)
                } else {
                    format!("{} · start pairing there, then click Pair", e.dns)
                };
                sec = sec.child(row(ui, e.name).icon(Icon::Globe).desc(desc).control(button_with(
                    SharedString::from(format!("net-pair-found-{}", e.dns)),
                    Some(Icon::Link),
                    label,
                    kind,
                    ui,
                    move |_, cx| tailnet::pair(cx, f.clone()),
                )));
            }
        }
        sec.footer(format!(
            "Also in the host switcher{}. From a terminal: goatty --tailnet HOST",
            crate::ui::context_menu::shortcut_hint("connect_to_host", cx)
        ))
    }

    /// The ways to pair this computer with another one.
    fn add_computer_section(&self, ui: Ui, ready: bool, cx: &Context<'_, Self>) -> kit::Section {
        let sec = section(ui, "Add a computer").desc("It needs goatty and Tailscale, on the same tailnet as this one");
        if !ready {
            return sec
                .child(
                    row(ui, "Pair with a code or Tailscale name")
                        .icon(Icon::KeyRound)
                        .desc("Needs Tailscale connected here")
                        .disabled(true),
                )
                .child(row(ui, "Pair a server over SSH").icon(Icon::Terminal).desc("Needs Tailscale connected here").disabled(true));
        }
        let code_form = div()
            .flex()
            .flex_col()
            .gap(px(8.))
            .child(input_with_button(
                &self.net.pair_input,
                button_with(
                    "net-pair-submit",
                    Some(Icon::Link),
                    "Pair",
                    ButtonKind::Normal,
                    ui,
                    self.act(cx, |v, cx| v.net_pair_input(cx)),
                ),
            ))
            .child(kit::hint(
                ui,
                "Need a code? Run this on the server, or on another computer open Settings → Network → Pair a new device:",
            ))
            .child(copyable("net-copy-headless-cmd", "goattyd net pair".into(), "Copied command", ui, cx));
        let ssh_form = input_with_button(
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
        sec.child(
            row(ui, "Pair with a code or Tailscale name")
                .icon(Icon::KeyRound)
                .desc("Paste a goatty-pair:… code, or type a Tailscale name or IP")
                .below(code_form),
        )
        .child(
            row(ui, "Pair a server over SSH")
                .icon(Icon::Terminal)
                .desc("No code needed: turns on Tailscale access there over SSH and pairs it in one step")
                .below(ssh_form),
        )
        .footer("From a terminal: goatty net pair CODE|HOST, or goatty net pair --ssh HOST")
    }

    /// Which computers discovery lists (client settings).
    fn discovery_section(&self, ui: Ui, cx: &Context<'_, Self>) -> kit::Section {
        let settings = cx.global::<AppSettings>().file.value.tailnet.clone();
        section(ui, "Discovery")
            .child(
                row(ui, "Find computers on your tailnet")
                    .desc("List your other computers that run goatty here and in the host switcher")
                    .control(toggle("net-discover", settings.discover, ui, |_, cx| {
                        AppSettings::update(cx, |s| s.tailnet.discover = !s.tailnet.discover);
                        tailnet::refresh_now(cx);
                    })),
            )
            .child(
                row(ui, "Include tagged and shared computers")
                    .desc(if settings.discover {
                        "Also tagged servers (like tag:server) and computers other people share with you"
                    } else {
                        "Needs “Find computers on your tailnet”"
                    })
                    .disabled(!settings.discover)
                    .control(toggle("net-all-devices", settings.all_devices, ui, |_, cx| {
                        AppSettings::update(cx, |s| s.tailnet.all_devices = !s.tailnet.all_devices);
                        tailnet::refresh_now(cx);
                    })),
            )
    }

    /// When the window shows a remote SSH host: pair it over Tailscale in one
    /// click, or connect over Tailscale once paired.
    fn ssh_quick_pair_section(&self, ui: Ui, s: &NetStatus, label: &str, cx: &Context<'_, Self>) -> Option<kit::Section> {
        let conn = self.link.as_ref()?.ssh_connection()?;
        let running = s.tailscale.running();
        let known = cx.try_global::<TailnetList>().map(|l| l.known.clone()).unwrap_or_default();
        let paired_host = running
            .and_then(|r| {
                let id = r.me.host_id();
                known.iter().find(|h| h.dns == id && h.key == s.key)
            })
            .cloned();
        let sec = section(ui, format!("Reach {label} without SSH"))
            .desc("Pair it once over this SSH connection; then it connects over Tailscale, also away from your network");
        if let Some(h) = paired_host {
            let (dns, name) = (h.dns.clone(), h.name.clone());
            return Some(
                sec.child(
                    row(ui, format!("{} is paired with this computer", h.name))
                        .icon(Icon::CircleCheck)
                        .desc(format!("{} · port {}", h.dns, h.port))
                        .control(button_with(
                            "net-ssh-connect-tailnet",
                            Some(Icon::Terminal),
                            "Connect over Tailscale",
                            ButtonKind::Primary,
                            ui,
                            move |_, cx| tailnet::connect(cx, &dns, &name),
                        )),
                ),
            );
        }
        let can_pair = running.is_some() && !self.net.busy;
        let desc = if running.is_some() {
            format!("Turns on Tailscale access on {label} and pairs this computer in one step")
        } else {
            format!("Needs Tailscale connected on {label}")
        };
        Some(sec.child(row(ui, format!("Pair {label} with this computer")).icon(Icon::Globe).desc(desc).disabled(!can_pair).control(
            button_with(
                "net-ssh-pair-now",
                Some(Icon::Link),
                "Pair",
                if can_pair { ButtonKind::Primary } else { ButtonKind::Normal },
                ui,
                move |_, cx| tailnet::pair_ssh_connection(conn.clone(), cx),
            ),
        )))
    }

    // ---- 3. Sharing the shown host (its goattyd is the host) ----------------------

    /// Why the route isn't working, inside the Share card.
    fn route_problem(&self, ui: Ui, s: &NetStatus, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let body = div().flex().flex_col().gap(px(10.)).px(px(16.)).py(px(12.));
        match &s.route {
            RouteStatus::Permission(p) => {
                // The advice comes from the host: it may run another OS than this window.
                let mut body =
                    body.child(banner(ui, Tone::Warning, "Tailscale doesn't let goatty turn this on yet", vec![p.advice().to_string()]));
                if !p.operator.is_empty() {
                    body = body
                        .child(copyable("net-copy-operator", p.operator.clone(), "Copied", ui, cx))
                        .child(kit::hint(ui, "Or add the route yourself:"));
                }
                Some(body.child(copyable("net-copy-direct", p.direct.clone(), "Copied", ui, cx)).into_any_element())
            }
            RouteStatus::PortTaken { .. } | RouteStatus::Failed { .. } => {
                Some(body.child(banner(ui, Tone::Danger, s.route.describe(s.port), Vec::new())).into_any_element())
            }
            RouteStatus::Off | RouteStatus::Active | RouteStatus::NoTailscale => None,
        }
    }

    /// Availability, pairing a new device, and the port: everything needed
    /// to let another device in, in the order it's done.
    fn share_section(&self, ui: Ui, s: &NetStatus, label: &str, local: bool, cx: &Context<'_, Self>) -> kit::Section {
        let running = s.tailscale.running();
        let busy = self.net.busy;
        let available = s.available;
        let open = s.pairing.as_ref().map(|w| w.secs_left);
        let (heading, here) =
            if local { ("Share this computer".to_string(), "here".to_string()) } else { (format!("Share {label}"), format!("on {label}")) };
        let state = match (available, &s.route, running) {
            (true, RouteStatus::Active, Some(r)) => format!("On · reachable at {}:{}", r.me.host_id(), s.port),
            (true, RouteStatus::Active, None) => format!("On · port {}", s.port),
            (true, RouteStatus::NoTailscale, _) => "On · waiting for Tailscale".into(),
            (true, _, _) => "On, but not reachable yet: see below".into(),
            (false, _, Some(_)) => format!("Let your other devices open sessions {here}. Only devices you pair can connect."),
            (false, _, None) => format!("Needs Tailscale connected {here}"),
        };
        let mut sec = section(ui, heading).child(
            row(ui, "Allow connections over Tailscale")
                .icon(Icon::Globe)
                .desc(state)
                .disabled(running.is_none() && !available || busy)
                .control(toggle(
                    "net-available",
                    available,
                    ui,
                    self.act(cx, move |v, cx| v.net_do(if available { Request::Disable } else { Request::Enable { port: None } }, cx)),
                )),
        );
        if let Some(p) = self.route_problem(ui, s, cx) {
            sec = sec.child(p);
        }
        let can_open = available && !busy;
        sec = sec.child(
            row(ui, "Pair a new device")
                .icon(Icon::Plus)
                .desc(match open {
                    Some(left) => format!("Open for {} more · enter the code below on the other device", mm_ss(left)),
                    None if available => "Opens for 5 minutes with a one-time code to enter on the other device".into(),
                    None => "Turn on “Allow connections over Tailscale” first".into(),
                })
                .disabled(busy || (open.is_none() && !available))
                .control(match open {
                    Some(_) => button_with(
                        "net-pair-stop",
                        None,
                        "Stop",
                        ButtonKind::Normal,
                        ui,
                        self.act(cx, |v, cx| v.net_do(Request::ClosePairing, cx)),
                    ),
                    None => button_with(
                        "net-pair-open",
                        Some(Icon::KeyRound),
                        "Start pairing",
                        if can_open { ButtonKind::Primary } else { ButtonKind::Normal },
                        ui,
                        self.act(cx, |v, cx| v.net_do(Request::OpenPairing { secs: None }, cx)),
                    ),
                }),
        );
        sec = sec.children(self.pairing_rows(ui, s, label, cx));
        sec.child(
            row(ui, "Port")
                .desc(if available {
                    "Default 7422. Change it only if another app uses it, then press Enter."
                } else {
                    "Turn on “Allow connections over Tailscale” first"
                })
                .disabled(!available || busy)
                .control(div().w(px(110.)).min_w(px(80.)).child(self.net.port.clone())),
        )
        .footer("goatty adds a single Tailscale Serve route for this port and never touches your other routes.")
    }

    /// The pairing window's code and the devices asking to pair.
    fn pairing_rows(&self, ui: Ui, s: &NetStatus, label: &str, cx: &Context<'_, Self>) -> Vec<AnyElement> {
        let Some(w) = &s.pairing else { return Vec::new() };
        let mut out = Vec::new();
        if let Some(tok) = &w.token {
            out.push(
                row(ui, "One-time pairing code")
                    .icon(Icon::KeyRound)
                    .desc("On the other device: Settings → Network → Add a computer, or goatty net pair CODE")
                    .below(copyable("net-copy-pair-token", tok.clone(), "Copied pairing code", ui, cx))
                    .into_any_element(),
            );
        }
        if w.pending.is_empty() {
            // The name the other device sees this host by.
            let name = s.tailscale.running().map_or(label, |r| r.me.name.as_str());
            out.push(
                row(ui, "Waiting for the other device")
                    .icon(Icon::Loader)
                    .desc(format!(
                        "Paste the code there, or pick {name} in its host switcher{}",
                        crate::ui::context_menu::shortcut_hint("connect_to_host", cx)
                    ))
                    .into_any_element(),
            );
            return out;
        }
        out.extend(w.pending.iter().map(|p| {
            let (yes, no) = (p.id, p.id);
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
                                .child(SharedString::from(format!("{} wants to connect", p.name))),
                        )
                        .child(
                            div().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(format!(
                                "Accept only if its screen shows the same code · key {}",
                                short(&p.key)
                            ))),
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
                            self.act(cx, move |v, cx| v.net_do(Request::Decide { id: yes, accept: true }, cx)),
                        ))
                        .child(button_with(
                            ("net-reject", p.id as usize),
                            None,
                            "Decline",
                            ButtonKind::Normal,
                            ui,
                            self.act(cx, move |v, cx| v.net_do(Request::Decide { id: no, accept: false }, cx)),
                        )),
                )
                .into_any_element()
        }));
        out
    }

    /// The devices allowed to connect (already paired).
    fn devices_section(&self, ui: Ui, s: &NetStatus, label: &str, local: bool, cx: &Context<'_, Self>) -> kit::Section {
        let heading = if local { "Devices allowed on this computer".to_string() } else { format!("Devices allowed on {label}") };
        let mut sec = section(ui, heading);
        if s.devices.is_empty() {
            return sec.child(row(ui, "No devices paired yet").icon(Icon::Shield).desc(if s.available {
                "Start pairing above to let another device connect"
            } else {
                "Turn on sharing above, then pair a device to let it connect"
            }));
        }
        let ids: Vec<String> = s.devices.iter().map(|d| format!("net-revoke-{}", &d.key[..16.min(d.key.len())])).collect();
        for (i, d) in s.devices.iter().enumerate() {
            let key = d.key.clone();
            // Keyboard focus goes to the next device's Remove (or the one before) once this row is gone.
            let after: gpui::ElementId = match ids.get(i + 1).or_else(|| i.checked_sub(1).and_then(|p| ids.get(p))) {
                Some(id) => SharedString::from(id.clone()).into(),
                None => "net-pair-open".into(),
            };
            sec = sec.child(
                row(ui, d.name.clone())
                    .icon(Icon::ShieldCheck)
                    .desc(format!("Paired {} · key {}", days_ago(d.paired_unix), short(&d.key)))
                    .control(icon_button(
                        SharedString::from(ids[i].clone()),
                        Icon::Trash,
                        format!("Remove {}", d.name),
                        ui,
                        self.act_window(cx, move |v, window, cx| {
                            focus::hand_over(&v.focus, focus::Handover::Control(after.clone()), window, cx);
                            v.net_do(Request::Revoke { key: key.clone() }, cx);
                        }),
                    )),
            );
        }
        let whose = if local { "This computer's".to_string() } else { format!("{label}'s") };
        sec.footer(format!("{whose} key: {} · A removed device can pair again", short(&s.key)))
    }

    /// The host part of the page, in order.
    fn host_sections(&self, ui: Ui, s: &NetStatus, label: &str, local: bool, cx: &Context<'_, Self>) -> Vec<AnyElement> {
        vec![
            self.share_section(ui, s, label, local, cx).into_any_element(),
            kit::focus_target(ui, "Devices allowed on this computer", div().child(self.devices_section(ui, s, label, local, cx)))
                .into_any_element(),
        ]
    }

    pub(super) fn network_page(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let mut page = div().flex().flex_col().gap(px(28.));
        let label = self.link.as_ref().map(|l| l.label()).unwrap_or_else(|| "this computer".into());
        let local = self.link.as_ref().is_none_or(|l| l.is_local());
        let on = if local { "this computer".to_string() } else { label.clone() };
        // Section order: what the user came for first. Connecting out is the common
        // case on this computer; on a remote host, managing that host is.
        let computers = |ready: bool| kit::focus_target(ui, "Your computers", div().child(self.computers_section(ui, local, ready, cx)));
        let add = |ready: bool| self.add_computer_section(ui, ready, cx);
        match (&self.net.status, &self.net.error) {
            (_, Some(e)) => {
                page = page
                    .child(banner(ui, Tone::Danger, format!("Couldn't check Tailscale on {on}"), vec![e.clone()]))
                    .child(computers(true))
                    .child(add(true))
                    .child(self.discovery_section(ui, cx));
            }
            (None, None) => {
                page = page
                    .child(kit::empty(ui, Icon::Loader, "Checking Tailscale…", format!("Asking {on}.")))
                    .child(computers(true))
                    .child(add(true))
                    .child(self.discovery_section(ui, cx));
            }
            (Some(s), None) => {
                // This computer's Tailscale is only known when the page shows this computer.
                let ready = !local || s.tailscale.running().is_some();
                page = page.child(kit::focus_target(ui, "Tailscale", div().child(self.tailscale_section(ui, s, &label, local, cx))));
                if local {
                    page = page.child(computers(ready)).child(add(ready)).children(self.host_sections(ui, s, &label, local, cx));
                } else {
                    if let Some(quick) = self.ssh_quick_pair_section(ui, s, &label, cx) {
                        page = page.child(quick);
                    }
                    page = page.children(self.host_sections(ui, s, &label, local, cx)).child(computers(ready)).child(add(ready));
                }
                page = page.child(self.discovery_section(ui, cx));
            }
        }
        page.into_any_element()
    }
}
