//! The Network page (#15, #301): open your other computers over the user's
//! tailnet, without SSH.
//!
//! Built for someone who just wants two computers connected, so it has one
//! idea per part:
//! - **The intro card** says what this is for and how pairing works, in two
//!   steps: on the computer you want to open, *Show pairing code*; on the one
//!   you're using, *Add a computer* and paste it. Until Tailscale works, it
//!   is a setup checklist instead. When the window shows a remote SSH host,
//!   it offers to pair that host in one click.
//! - **The panels** for those two actions open right under it: the code to
//!   paste (or an SSH host to pair over SSH), and this host's one-time code
//!   with the 6-digit requests to accept.
//! - **Your computers** is one list. Pairing is one-way (the computer that
//!   pasted the code can open the other), so each row says in plain words
//!   which way it works: the hosts this computer paired with, the devices
//!   paired with this host (merged by their goatty key), and the computers
//!   discovery found. One Unpair removes both directions here.
//! - **Advanced** (folded) holds what most people never touch: the sharing
//!   switch (turned on by *Show pairing code*), the port and discovery.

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
use crate::ui::style::radius;
use crate::ui::style::{Ui, text};
use crate::ui::text_input::{TextInput, TextInputEvent};

/// Search labels of the rows inside Advanced: a search for one opens it.
const ADVANCED_ROWS: [&str; 4] =
    ["Let paired computers open this one", "Port", "Find computers on your Tailscale network", "Include tagged and shared devices"];

pub struct NetPage {
    pub status: Option<NetStatus>,
    pub error: Option<String>,
    pub loading: bool,
    /// A change (enable, pairing, revoke) is running.
    pub busy: bool,
    pub port: Entity<TextInput>,
    /// The pairing code (or a Tailscale host[:port]) to pair with.
    pub pair_input: Entity<TextInput>,
    /// An SSH host to pair over its SSH connection.
    pub ssh_input: Entity<TextInput>,
    /// The "Add a computer" panel is open.
    adding: bool,
    /// Its "over SSH" option is unfolded.
    server: bool,
    /// The Unpair button that was clicked once and now asks to confirm.
    unpair: Option<String>,
    /// Advanced is unfolded.
    advanced: bool,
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
        let pair_input = cx.new(|cx| TextInput::new("goatty-pair:…", "", cx).label("Pairing code"));
        let ssh_input = cx.new(|cx| TextInput::new("user@server, or a name from ~/.ssh/config", "", cx).label("SSH host"));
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
            adding: false,
            server: false,
            unpair: None,
            advanced: false,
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
    /// Its MagicDNS name, when this computer paired with it or found it.
    dns: Option<String>,
    /// This computer paired with it (and its key still matches): it can be opened from here.
    out: bool,
    /// Discovery's one line about it (path, offline, …).
    detail: Option<String>,
    /// Paired with this host: it can open this one.
    inbound: Option<Device>,
    /// What discovery found (to pair with it).
    found: Option<goatty_client::tailnet::Found>,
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

    /// Send `reqs` to the host in order (stopping at the first that fails);
    /// show the status after them, or say what went wrong.
    fn net_do(&mut self, reqs: Vec<Request>, cx: &mut Context<'_, Self>) {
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
                        toast::show(cx, Toast::error("Tailscale").body(format!("{e:#}")).key("settings.net"));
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

    /// Open the pairing window, turning sharing on first if it's off.
    fn net_show_code(&mut self, cx: &mut Context<'_, Self>) {
        let mut reqs = Vec::new();
        if !self.net.status.as_ref().is_some_and(|s| s.available) {
            reqs.push(Request::Enable { port: None });
        }
        reqs.push(Request::OpenPairing { secs: None });
        self.net_do(reqs, cx);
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

    fn net_pair_input(&mut self, cx: &mut Context<'_, Self>) {
        let input = self.net.pair_input.read(cx).text().trim().to_string();
        if input.is_empty() {
            toast::show(cx, Toast::warning("Paste the pairing code from the other computer").key("settings.net.pair"));
            return;
        }
        self.net.pair_input.update(cx, |i, cx| i.set_text("", cx));
        self.net.adding = false;
        cx.notify();
        tailnet::pair_with_input(cx, &input);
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

    /// What this page is for, how pairing works, and its two actions; a setup
    /// checklist while Tailscale doesn't work. `s` is `None` while loading.
    fn intro(&self, ui: Ui, s: Option<&NetStatus>, label: &str, local: bool, cx: &Context<'_, Self>) -> gpui::Div {
        let ready = s.is_some_and(|s| s.tailscale.running().is_some());
        let heading = div().text_size(px(text::HEADING)).font_weight(FontWeight::SEMIBOLD).text_color(ui.text);
        let Some(s) = s else {
            return kit::card(ui)
                .p(px(20.))
                .gap(px(14.))
                .child(heading.child("Connect your computers"))
                .child(kit::hint(ui, format!("Checking Tailscale on {}…", if local { "this computer" } else { label })));
        };
        if !ready {
            return kit::card(ui)
                .p(px(20.))
                .gap(px(14.))
                .child(heading.child("Set up Tailscale first"))
                .child(self.setup_steps(ui, s, label, local, cx));
        }
        let open = s.pairing.is_some();
        let me = s.tailscale.running().map(|r| r.me.name.clone()).unwrap_or_default();
        let on = if local {
            format!("This computer is “{me}” on your Tailscale network.")
        } else {
            format!("{label} is “{me}” on its Tailscale network.")
        };
        kit::card(ui)
            .p(px(20.))
            .gap(px(14.))
            .child(
                div().flex().flex_col().gap(px(4.)).child(heading.child("Connect your computers")).child(
                    div()
                        .text_size(px(text::SMALL))
                        .text_color(ui.muted)
                        .child("Open terminal tabs on your other computers from anywhere: no SSH keys, no open ports."),
                ),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(step(ui, "1", with_bold(ui, "On the computer you want to open: ", "Show pairing code", ".")))
                    .child(step(ui, "2", with_bold(ui, "On the computer you're using: ", "Add a computer", ", then paste the code."))),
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
                    .child(if open {
                        button_with(
                            "net-pair-open",
                            None,
                            "Stop showing code",
                            ButtonKind::Normal,
                            ui,
                            self.act(cx, |v, cx| v.net_do(vec![Request::ClosePairing], cx)),
                        )
                    } else {
                        button_with(
                            "net-pair-open",
                            Some(Icon::KeyRound),
                            if local { "Show pairing code".to_string() } else { format!("Show pairing code for {label}") },
                            ButtonKind::Normal,
                            ui,
                            self.act(cx, |v, cx| {
                                v.net.adding = false;
                                v.net_show_code(cx);
                            }),
                        )
                    }),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .text_size(px(text::SMALL))
                    .text_color(ui.muted)
                    .child(Icon::CircleCheck.show(|i| i.size(px(13.)).text_color(ui.success)))
                    .child(SharedString::from(format!("Tailscale is on. {on}"))),
            )
    }

    /// The checklist shown instead of the pairing steps while Tailscale isn't
    /// usable: what to do depends on what's wrong.
    fn setup_steps(&self, ui: Ui, s: &NetStatus, label: &str, local: bool, cx: &Context<'_, Self>) -> gpui::Div {
        let here = if local { "this computer".to_string() } else { label.to_string() };
        let back = "Come back here and click Check again.";
        let (problem, steps, link): (String, Vec<String>, Option<(&str, &str)>) = match &s.tailscale {
            State::NotInstalled => (
                format!("Tailscale isn't installed on {here}."),
                vec![
                    "Install Tailscale on each computer you want to connect.".into(),
                    "Sign in to Tailscale with the same account on each of them.".into(),
                    back.into(),
                ],
                Some(("Get Tailscale", "https://tailscale.com/download")),
            ),
            State::NotConnected { backend } if backend == "NeedsMachineAuth" => (
                format!("Tailscale on {here} waits for your approval."),
                vec!["Approve this computer in your Tailscale admin page.".into(), back.into()],
                Some(("Open Tailscale admin", "https://login.tailscale.com/admin/machines")),
            ),
            State::NotConnected { backend } if backend == "Stopped" => {
                (format!("Tailscale is turned off on {here}."), vec!["Turn Tailscale on in the Tailscale app.".into(), back.into()], None)
            }
            State::NotConnected { .. } => (
                format!("Tailscale isn't signed in on {here}."),
                vec!["Open Tailscale and sign in, with the same account as on your other computers.".into(), back.into()],
                None,
            ),
            State::NotRunning { .. } => {
                (format!("Tailscale isn't running on {here}."), vec!["Start the Tailscale app.".into(), back.into()], None)
            }
            State::TooOld { version } => (
                format!("Tailscale {version} on {here} is too old for goatty."),
                vec!["Update Tailscale.".into(), back.into()],
                Some(("Update Tailscale", "https://tailscale.com/download")),
            ),
            State::Running(_) => (String::new(), Vec::new(), None),
        };
        let mut list = div().flex().flex_col().gap(px(8.));
        for (i, s) in steps.into_iter().enumerate() {
            list = list.child(step(ui, &(i + 1).to_string(), s));
        }
        // Installing is the next step only when it's missing or too old; otherwise checking again is.
        let check_kind = if link.is_some() { ButtonKind::Normal } else { ButtonKind::Primary };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(
                div()
                    .text_size(px(text::SMALL))
                    .text_color(ui.muted)
                    .child("goatty connects your computers through Tailscale, a free app that links your devices in a private network."),
            )
            .child(banner(ui, Tone::Warning, problem, Vec::new()))
            .child(list)
            .child(
                div()
                    .flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .when_some(link, |d, (text, url)| {
                        d.child(button_with("net-get-tailscale", Some(Icon::ExternalLink), text, ButtonKind::Primary, ui, move |_, cx| {
                            crate::links::open_external_url(url, cx)
                        }))
                    })
                    .child(button_with(
                        "net-check-again",
                        Some(Icon::Refresh),
                        "Check again",
                        check_kind,
                        ui,
                        self.act(cx, |v, cx| v.net_check_again(cx)),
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

    /// Pairing this computer with another, in the order it's done: get the
    /// code there (a server without a screen prints it with
    /// `goattyd net pair`), then paste it here. A server reached with SSH
    /// needs no code; that way is folded under the last row.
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
                    .desc("With a screen: Settings → Network → Show pairing code. A server: run this on it")
                    .below(copyable("net-copy-headless-cmd", "goattyd net pair".into(), "Copied command", ui, cx)),
            )
            .child(row(ui, "Paste the code here").step("2").desc("It starts with goatty-pair: and works once").below(code))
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

    /// The open pairing window: the code to paste on the other computer and
    /// the requests waiting for a yes.
    fn code_panel(&self, ui: Ui, s: &NetStatus, label: &str, local: bool, cx: &Context<'_, Self>) -> Option<kit::Section> {
        let w = s.pairing.as_ref()?;
        let title = if local { "Pairing code for this computer".to_string() } else { format!("Pairing code for {label}") };
        let mut sec = section(ui, title).action(button_with(
            "net-pair-stop",
            None,
            "Stop",
            ButtonKind::Normal,
            ui,
            self.act_window(cx, |v, window, cx| {
                focus::hand_over(&v.focus, focus::Handover::Control("net-pair-open".into()), window, cx);
                v.net_do(vec![Request::ClosePairing], cx);
            }),
        ));
        if let Some(tok) = &w.token {
            sec = sec.child(
                row(ui, "Paste this code on the other computer")
                    .icon(Icon::KeyRound)
                    .desc(format!("There: Settings → Network → Add a computer. It works once, for {} more.", mm_ss(w.secs_left)))
                    .below(copyable("net-copy-pair-token", tok.clone(), "Copied pairing code", ui, cx)),
            );
        }
        if let Some(p) = self.route_problem(ui, s, cx) {
            sec = sec.child(p);
        }
        if w.pending.is_empty() {
            let name = s.tailscale.running().map_or(label, |r| r.me.name.as_str());
            return Some(
                sec.child(
                    row(ui, "Waiting for the other computer…")
                        .icon(Icon::Loader)
                        .desc(format!("This updates by itself once the code is pasted there. (If they click Pair next to “{name}” instead, you confirm a 6-digit code here.)")),
                ),
            );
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

    /// Why other computers can't reach this host although sharing is on.
    fn route_problem(&self, ui: Ui, s: &NetStatus, cx: &Context<'_, Self>) -> Option<AnyElement> {
        if !s.available {
            return None;
        }
        let body = div().flex().flex_col().gap(px(10.)).px(px(16.)).py(px(12.));
        match &s.route {
            RouteStatus::Permission(p) => {
                // The advice comes from the host: it may run another OS than this window.
                let mut body = body.child(banner(
                    ui,
                    Tone::Warning,
                    "Other computers can't reach this one yet: Tailscale needs your permission",
                    vec![p.advice().to_string()],
                ));
                if !p.operator.is_empty() {
                    body = body
                        .child(copyable("net-copy-operator", p.operator.clone(), "Copied", ui, cx))
                        .child(kit::hint(ui, "Or add goatty's route yourself:"));
                }
                Some(body.child(copyable("net-copy-direct", p.direct.clone(), "Copied", ui, cx)).into_any_element())
            }
            RouteStatus::PortTaken { .. } | RouteStatus::Failed { .. } => Some(
                body.child(banner(ui, Tone::Danger, "Other computers can't reach this one", vec![s.route.describe(s.port)]))
                    .into_any_element(),
            ),
            RouteStatus::Off | RouteStatus::Active | RouteStatus::NoTailscale => None,
        }
    }

    // ---- Your computers -------------------------------------------------------------

    /// One entry per computer: the hosts this computer paired with and the
    /// ones discovery found, plus (`inbound`, when the page shows this
    /// computer) the devices paired with it, matched by their goatty key.
    fn peers(&self, inbound: &[Device], cx: &Context<'_, Self>) -> Vec<Peer> {
        let known = cx.try_global::<TailnetList>().map(|l| l.known.clone()).unwrap_or_default();
        let mut out: Vec<(Peer, Option<String>)> = tailnet::current(cx)
            .into_iter()
            .map(|e| {
                let key = known
                    .iter()
                    .find(|h| h.dns == e.dns)
                    .map(|h| h.key.clone())
                    .or_else(|| e.found.as_ref().map(|f| f.probe.greeting.key.clone()));
                let detail = e.paired.then(|| e.detail.clone());
                (Peer { name: e.name, dns: Some(e.dns), out: e.paired, detail, inbound: None, found: e.found }, key)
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

    /// The plain-words line under a computer.
    fn peer_desc(p: &Peer, here: &str, sharing: bool) -> String {
        // Discovery's path line without the "tailnet" it always starts with.
        let reach = p.detail.as_deref().map(|d| d.strip_prefix("tailnet · ").unwrap_or(d)).filter(|d| *d != "tailnet");
        let reach = reach.map(|r| match r {
            "direct" => "online".to_string(),
            "relayed" => "online (relayed)".to_string(),
            r if r.starts_with("relay ") => format!("online ({r})"),
            "not on your tailnet any more" => "not on your Tailscale network any more".to_string(),
            r => r.to_string(),
        });
        let what = match (p.out, &p.inbound) {
            (true, Some(_)) => "Paired both ways: you can open it, and it can open this computer".to_string(),
            (true, None) => "You can open it from here".to_string(),
            (false, Some(_)) if !sharing => format!("Can't open {here} while sharing is off (Advanced)"),
            (false, Some(_)) if p.found.is_some() => format!("It can open {here} · click Pair to open it from here too"),
            (false, Some(_)) => format!("It can open {here}, not the other way. To open it from here, use Add a computer."),
            (false, None) => match &p.found {
                Some(f) if f.key_changed => "Its goatty identity changed. Pair again only if you reinstalled it.".to_string(),
                Some(f) if f.probe.pairing => "Ready to pair: click Pair, then confirm the code on both screens".to_string(),
                _ => "Not paired yet. Click Show pairing code on it, then click Pair here.".to_string(),
            },
        };
        match reach {
            Some(r) if p.out => format!("{what} · {r}"),
            _ => what,
        }
    }

    /// Every computer, one row each, with what can be done with it.
    fn computers_section(&self, ui: Ui, s: Option<&NetStatus>, local: bool, cx: &Context<'_, Self>) -> kit::Section {
        let inbound: &[Device] = match s {
            Some(s) if local => &s.devices,
            _ => &[],
        };
        let sharing = s.is_some_and(|s| s.available);
        // This computer's Tailscale is only known when the page shows this computer.
        let ready = !local || s.is_none_or(|s| s.tailscale.running().is_some());
        let peers = self.peers(inbound, cx);
        let mut sec = section(ui, "Your computers");
        if ready && !peers.is_empty() {
            sec = sec.desc(if local {
                "Pairing works one way: the computer where you paste the code can open the other"
            } else {
                "The computers this computer is paired with"
            });
        }
        if ready {
            sec = sec.action(button_with("net-refresh-peers", Some(Icon::Refresh), "Refresh", ButtonKind::Normal, ui, |_, cx| {
                tailnet::refresh_now(cx);
            }));
        }
        if peers.is_empty() {
            return sec.child(row(ui, "No computers yet").icon(Icon::Monitor).desc(if ready {
                "Pair your first one with the two steps above. Computers on your Tailscale network that run goatty show up here too."
            } else {
                "Set up Tailscale above first."
            }));
        }
        // If this Settings window is viewing a remote SSH host, opening that
        // same host over Tailscale should replace its SSH tab(s) in-place.
        let ssh_self = (!local)
            .then(|| {
                let conn = self.link.as_ref()?.ssh_connection()?;
                let id = s?.tailscale.running()?.me.host_id().to_string();
                Some((conn, id))
            })
            .flatten();
        // Where keyboard focus goes when a row's Unpair removes it: the next row's, else the list's Refresh.
        let ids: Vec<String> = peers.iter().map(|p| format!("net-unpair-{}", p.dns.clone().unwrap_or_else(|| p.name.clone()))).collect();
        for (i, p) in peers.into_iter().enumerate() {
            let desc = Self::peer_desc(&p, "this computer", sharing);
            let mut controls = div().flex().items_center().gap(px(6.));
            // A paired host's tabs are grouped under its Tailscale name: its color is chosen here (#616).
            let colored = p.out && p.dns.is_some();
            if colored {
                controls = controls.child(self.host_color_button(ui, &p.name, &p.name, cx));
            }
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
                controls = controls.child(button_with(
                    SharedString::from(format!("net-pair-found-{}", f.node.dns)),
                    Some(Icon::Link),
                    if again { "Pair again" } else { "Pair" },
                    if f.probe.pairing { ButtonKind::Primary } else { ButtonKind::Normal },
                    ui,
                    move |_, cx| tailnet::pair(cx, f.clone()),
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
            let icon = if p.out || p.inbound.is_some() { Icon::Monitor } else { Icon::Globe };
            let editor =
                (colored && self.hosts.editing.as_deref() == Some(p.name.as_str())).then(|| self.host_color_editor(ui, &p.name, cx));
            sec = sec.child(row(ui, p.name).icon(icon).desc(desc).control(controls)).children(editor);
        }
        sec.footer(format!(
            "Computers you can open are also in the host switcher{}.",
            crate::ui::context_menu::shortcut_hint("connect_to_host", cx)
        ))
    }

    /// A labeled Unpair that asks once more before it acts ("Confirm unpair"),
    /// then hands keyboard focus to `after`, since its row goes away.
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

    /// When the window shows a remote host: the computers allowed to open it.
    fn remote_devices_section(&self, ui: Ui, s: &NetStatus, label: &str, cx: &Context<'_, Self>) -> kit::Section {
        let mut sec = section(ui, format!("Computers that can open {label}"));
        if s.devices.is_empty() {
            return sec.child(
                row(ui, "None yet")
                    .icon(Icon::Shield)
                    .desc(format!("Pair {label} above, or show its pairing code and paste it on another computer")),
            );
        }
        let ids: Vec<String> = s.devices.iter().map(|d| format!("net-revoke-{}", &d.key[..16.min(d.key.len())])).collect();
        for (i, d) in s.devices.iter().enumerate() {
            let key = d.key.clone();
            let after: gpui::ElementId = match ids.get(i + 1).or_else(|| i.checked_sub(1).and_then(|j| ids.get(j))) {
                Some(id) => SharedString::from(id.clone()).into(),
                None => "net-pair-open".into(),
            };
            sec = sec.child(row(ui, d.name.clone()).icon(Icon::Monitor).desc(format!("Paired {}", days_ago(d.paired_unix))).control(
                self.unpair_button(ui, ids[i].clone(), after, cx, move |v, cx| v.net_do(vec![Request::Revoke { key: key.clone() }], cx)),
            ));
        }
        sec
    }

    // ---- Advanced -----------------------------------------------------------------

    fn advanced_section(&self, ui: Ui, s: Option<&NetStatus>, label: &str, local: bool, cx: &Context<'_, Self>) -> kit::Section {
        let open = self.net.advanced || ADVANCED_ROWS.iter().any(|l| kit::is_focus_row(l));
        let mut sec = section(ui, "Advanced").child(
            row(ui, if open { "Hide advanced settings" } else { "Show advanced settings" })
                .desc("Sharing switch, port and discovery: most people never need these")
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
                (false, _, Some(_)) => "Off: paired computers can't connect. Showing a pairing code turns it on.".to_string(),
                (false, _, None) => "Needs Tailscale".to_string(),
            };
            sec = sec
                .child(row(ui, "Let paired computers open this one").desc(state).disabled(running.is_none() && !available || busy).control(
                    toggle(
                        "net-available",
                        available,
                        ui,
                        self.act(cx, move |v, cx| {
                            v.net_do(vec![if available { Request::Disable } else { Request::Enable { port: None } }], cx)
                        }),
                    ),
                ))
                .child(
                    row(ui, "Port")
                        .desc(format!("The Tailscale port other computers use to reach {here}. Default 7422; press Enter to apply."))
                        .disabled(!available || busy)
                        .control(div().w(px(110.)).min_w(px(80.)).child(self.net.port.clone())),
                );
        }
        let settings = cx.global::<AppSettings>().file.value.tailnet.clone();
        sec = sec
            .child(
                row(ui, "Find computers on your Tailscale network")
                    .desc("List your computers that run goatty, even before they're paired")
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
        sec.footer(format!(
            "{}From a terminal: goatty net pair CODE (add a computer), goattyd net pair (show a code), goatty net pair --ssh HOST",
            key.unwrap_or_default()
        ))
    }

    pub(super) fn network_page(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let mut page = div().flex().flex_col().gap(px(28.));
        let label = self.link.as_ref().map(|l| l.label()).unwrap_or_else(|| "this computer".into());
        let local = self.link.as_ref().is_none_or(|l| l.is_local());
        if let Some(e) = &self.net.error {
            let on = if local { "this computer".to_string() } else { label.clone() };
            page = page.child(banner(ui, Tone::Danger, format!("Couldn't check Tailscale on {on}"), vec![e.clone()]));
        }
        let s = self.net.status.as_ref().filter(|_| self.net.error.is_none());
        let ready = s.is_some_and(|s| s.tailscale.running().is_some());
        // A remote SSH host: pairing it in one click is what the user most likely came for.
        if let Some(quick) = s.filter(|_| !local).and_then(|s| self.ssh_quick_pair(ui, s, &label, cx)) {
            page = page.child(quick);
        }
        page = page.child(kit::focus_target(ui, "Connect your computers", self.intro(ui, s, &label, local, cx)));
        if ready && self.net.adding {
            page = page.child(self.add_panel(ui, cx));
        }
        if let Some(code) = s.and_then(|s| self.code_panel(ui, s, &label, local, cx)) {
            page = page.child(code);
        } else if let Some(problem) = s.and_then(|s| self.route_problem(ui, s, cx)) {
            page = page.child(problem);
        }
        if !local && let Some(s) = s {
            page = page.child(self.remote_devices_section(ui, s, &label, cx));
        }
        page = page.child(kit::focus_target(ui, "Your computers", div().child(self.computers_section(ui, s, local, cx))));
        page.child(self.advanced_section(ui, s, &label, local, cx)).into_any_element()
    }
}
