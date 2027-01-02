//! The dialog after pairing (docs/pairing.md): while the other device is
//! still reachable, choose how the host looks in every goatty and what the
//! two may do with each other. Opens by itself after pairing, for the host
//! that was paired with (or the device that was let in), and any time later
//! from a host's row in Settings or its tab group's menu.

use std::sync::Arc;

use anyhow::{Result, anyhow};
use goatty_client::Connection;
use goatty_client::remote::is_older_version;
use goatty_client::tailnet::{MAX_SHARED_CODES, open_both_ways};
use goatty_net::api::{NetStatus, Request};
use goatty_net::pairing::{Device, KnownHost};
use gpui::{AnyElement, Context, FocusHandle, IntoElement, MouseButton, ParentElement, SharedString, Styled, Window, div, prelude::*, px};

use super::SettingsWindow;
use super::kit::{self, row};
use crate::hosts::{HostRef, pool};
use crate::toast::{self, Toast};
use crate::ui::controls::{ButtonKind, Tone, button, button_with, toggle};
use crate::ui::dialog::{Dialog, Size, callout};
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, radius, text};
use crate::workspace::groups::LOCAL_LABEL;

/// Whom the dialog is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum About {
    Host(HostRef),
    /// A device that was let in by the host the window follows.
    Device {
        key: String,
        name: String,
    },
}

/// The switch or button that's being worked on.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Doing {
    Loading,
    BothWays,
    Share,
    Update,
}

/// What the host and this computer said.
#[derive(Clone, Default)]
struct Facts {
    conn: Option<Arc<Connection>>,
    there: Option<NetStatus>,
    here: Option<NetStatus>,
    /// The pairing with it on this computer.
    known: Option<KnownHost>,
    /// This computer's device key.
    me: Option<String>,
}

struct Open {
    about: About,
    /// It was paired just now.
    fresh: bool,
    facts: Facts,
    doing: Option<Doing>,
    error: Option<String>,
}

pub struct NextSteps {
    open: Option<Open>,
    /// Hosts to go through after this one (paired with one QR code).
    queue: Vec<HostRef>,
    pub(super) modal_focus: FocusHandle,
    opener: Option<FocusHandle>,
    pub(super) restore: Option<FocusHandle>,
    /// Numbers the requests: replies for a dialog that's gone are dropped.
    request: u64,
}

impl NextSteps {
    pub fn new(cx: &mut Context<'_, SettingsWindow>) -> Self {
        Self { open: None, queue: Vec::new(), modal_focus: cx.focus_handle(), opener: None, restore: None, request: 0 }
    }

    /// Close without giving focus back (another page shows).
    pub fn reset(&mut self) {
        self.open = None;
        self.queue.clear();
        self.request += 1;
    }
}

/// How the host shown in the dialog is called in the tab strip.
fn shown_name(host: &HostRef) -> &str {
    match host {
        HostRef::Local => LOCAL_LABEL,
        h => h.label(),
    }
}

/// Ask the host and this computer. Blocks.
fn ask(host: &HostRef) -> Result<Facts> {
    let conn = pool::open(host.endpoint())?;
    if *host == HostRef::Local {
        return Ok(Facts { conn: Some(conn), ..Default::default() });
    }
    let HostRef::Tailnet { dns, .. } = host else {
        return Ok(Facts { conn: Some(conn), ..Default::default() });
    };
    let there = conn.net_status(&Request::Status)?;
    let paths = crate::tailnet::paths().ok_or_else(|| anyhow!("no $HOME: goatty keeps this computer's device key there"))?;
    let known = goatty_client::tailnet::known_hosts(&paths).into_iter().find(|h| h.dns == *dns);
    let me = goatty_net::identity::Identity::load_or_create(&paths.key()).ok().map(|i| i.public());
    let here = pool::open(goatty_client::Endpoint::Local).and_then(|c| c.net_status(&Request::Status)).ok();
    Ok(Facts { conn: Some(conn), there: Some(there), here, known, me })
}

/// Whether this computer may add devices to the host, and whether it can
/// change that itself; else why not.
fn sharing(facts: &Facts, name: &str) -> (bool, Result<(), String>) {
    let Some(there) = &facts.there else { return (false, Err(format!("Waiting for {name}…"))) };
    let Some(access) = &there.access else { return (false, Err(format!("Update goatty on {name} first"))) };
    let me = there.devices.iter().find(|d| Some(&d.key) == facts.me.as_ref());
    // Over SSH the host takes this for its own user.
    let as_user = access.device.is_none();
    let on = me.is_some_and(|d| d.share);
    if on || as_user || access.setup { (on, Ok(())) } else { (false, Err(format!("Allow it on {name}: Settings → Network"))) }
}

/// What to say about the versions, when they differ: the host's is older.
fn version_gap(theirs: &str, ours: &str) -> Option<bool> {
    if is_older_version(theirs, ours) {
        Some(true)
    } else if is_older_version(ours, theirs) {
        Some(false)
    } else {
        None
    }
}

impl SettingsWindow {
    pub(super) fn steps_open(&self) -> bool {
        self.steps.open.is_some()
    }

    /// Show the dialog for `hosts`, one after the other.
    pub(super) fn open_steps(&mut self, mut hosts: Vec<HostRef>, fresh: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        if hosts.is_empty() {
            return;
        }
        let first = hosts.remove(0);
        self.steps.queue = hosts;
        self.show_steps(About::Host(first), fresh, window, cx);
    }

    /// A device was let in by the host this window follows.
    pub(super) fn open_device_steps(&mut self, device: &Device, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.steps.queue.clear();
        self.show_steps(About::Device { key: device.key.clone(), name: device.name.clone() }, true, window, cx);
    }

    fn show_steps(&mut self, about: About, fresh: bool, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.steps.open.is_none() {
            self.steps.opener = window.focused(cx);
        }
        window.focus(&self.steps.modal_focus, cx);
        self.modal_scroll.reset();
        self.steps.open = Some(Open { about, fresh, facts: Facts::default(), doing: None, error: None });
        self.load_steps(cx);
        cx.notify();
    }

    fn load_steps(&mut self, cx: &mut Context<'_, Self>) {
        let Some(About::Host(host)) = self.steps.open.as_ref().map(|o| o.about.clone()) else { return };
        self.steps_do(Doing::Loading, move || ask(&host), cx);
    }

    /// Run `f` off the UI thread and show the facts it returns, or why it failed.
    fn steps_do(&mut self, doing: Doing, f: impl FnOnce() -> Result<Facts> + Send + 'static, cx: &mut Context<'_, Self>) {
        let Some(open) = self.steps.open.as_mut().filter(|o| o.doing.is_none()) else { return };
        open.doing = Some(doing);
        open.error = None;
        self.steps.request += 1;
        let request = self.steps.request;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { f() }).await;
            let _ = this.update(cx, |v, cx| {
                if v.steps.request != request {
                    return;
                }
                let Some(open) = v.steps.open.as_mut() else { return };
                open.doing = None;
                match result {
                    Ok(facts) => open.facts = facts,
                    Err(e) => open.error = Some(format!("{e:#}")),
                }
                // The page behind it shows devices and what they may do.
                if matches!(doing, Doing::BothWays | Doing::Share) {
                    v.load_net(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn close_steps(&mut self, cx: &mut Context<'_, Self>) {
        if self.steps.open.is_none() {
            return;
        }
        self.steps.reset();
        self.steps.restore = Some(self.steps.opener.take().unwrap_or_else(|| self.focus.clone()));
        cx.notify();
    }

    /// Done with this host: on to the next one that was paired, or close.
    fn finish_steps(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.steps.queue.is_empty() {
            self.close_steps(cx);
            return;
        }
        let next = self.steps.queue.remove(0);
        self.steps.request += 1;
        self.show_steps(About::Host(next), true, window, cx);
    }

    /// Let the host open this computer too, or not any more.
    fn set_both_ways(&mut self, on: bool, cx: &mut Context<'_, Self>) {
        let Some(Open { about: About::Host(host), facts, .. }) = &self.steps.open else { return };
        let (host, conn, known) = (host.clone(), facts.conn.clone(), facts.known.clone());
        self.steps_do(
            Doing::BothWays,
            move || {
                let (Some(conn), Some(known)) = (conn, known) else { return ask(&host) };
                let local = pool::open(goatty_client::Endpoint::Local)?;
                if on {
                    open_both_ways(&known, |r| local.net_status(r), |r| conn.net_status(r))?;
                } else {
                    local.net_status(&Request::Revoke { key: known.key })?;
                }
                ask(&host)
            },
            cx,
        );
    }

    /// Let this computer add devices to the host, or not any more.
    fn set_sharing(&mut self, share: bool, cx: &mut Context<'_, Self>) {
        let Some(Open { about: About::Host(host), facts, .. }) = &self.steps.open else { return };
        let (host, conn, me) = (host.clone(), facts.conn.clone(), facts.me.clone());
        self.steps_do(
            Doing::Share,
            move || {
                if let (Some(conn), Some(key)) = (conn, me) {
                    conn.net_status(&Request::SetAccess { key, share })?;
                }
                ask(&host)
            },
            cx,
        );
    }

    fn update_host(&mut self, cx: &mut Context<'_, Self>) {
        let Some(Open { about: About::Host(host), facts, .. }) = &self.steps.open else { return };
        let (host, Some(conn)) = (host.clone(), facts.conn.clone()) else { return };
        self.steps_do(
            Doing::Update,
            move || {
                crate::connect::update_host(conn)?;
                ask(&host)
            },
            cx,
        );
    }

    /// The rows about the versions of goatty on both sides, when they differ.
    fn version_row(&self, ui: Ui, open: &Open, name: &str, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let (theirs, ours) = (open.facts.conn.as_ref()?.host().daemon_version, env!("CARGO_PKG_VERSION"));
        let older = version_gap(&theirs, ours)?;
        let busy = open.doing.is_some();
        let r = if older {
            let updating = open.doing == Some(Doing::Update);
            row(ui, format!("Update goatty on {name}"))
                .icon(Icon::Download)
                .desc(format!("It has {theirs}, this computer {ours}. Its sessions keep running."))
                .disabled(busy)
                .control(button_with(
                    "steps-update",
                    updating.then_some(Icon::Loader),
                    if updating { "Updating…" } else { "Update" },
                    ButtonKind::Normal,
                    ui,
                    self.act(cx, |v, cx| v.update_host(cx)),
                ))
        } else {
            row(ui, "Update goatty on this computer")
                .icon(Icon::Download)
                .desc(format!("It has {ours}, {name} already {theirs}"))
                .control(button("steps-update-here", "Look for updates", ButtonKind::Normal, ui, |_, cx| crate::update::check_now(cx)))
        };
        Some(r.into_any_element())
    }

    fn access_rows(&self, ui: Ui, open: &Open, name: &str, cx: &Context<'_, Self>) -> Vec<AnyElement> {
        let f = &open.facts;
        let loading = f.there.is_none();
        let busy = open.doing.is_some();
        // "Working…" where the user clicked, the plain description elsewhere.
        let desc = |doing: Doing, text: String| if open.doing == Some(doing) { "Working on it…".to_string() } else { text };
        let both = f.known.as_ref().zip(f.here.as_ref()).is_some_and(|(k, h)| h.devices.iter().any(|d| d.key == k.key));
        let old = f.there.as_ref().is_some_and(|s| s.access.is_none());
        let both_desc = if old {
            format!("Update goatty on {name} first")
        } else if !loading && f.here.is_none() {
            "goattyd isn't running on this computer".to_string()
        } else {
            format!("Pair in both directions: {name} gets a shell here, like you have there")
        };
        let both_off = busy || loading || f.here.is_none() || f.known.is_none() || (old && !both);
        let (share, can) = sharing(f, name);
        let share_desc = match &can {
            Ok(()) => format!("Show {name}'s pairing code on this computer, to add a phone or another computer"),
            Err(why) => why.clone(),
        };
        let share_off = busy || can.is_err();
        vec![
            row(ui, format!("Let {name} open this computer too"))
                .icon(Icon::ArrowLeftRight)
                .desc(desc(Doing::BothWays, both_desc))
                .disabled(both_off)
                .control(toggle("steps-both-ways", both, ui, self.act(cx, move |v, cx| v.set_both_ways(!both, cx))))
                .into_any_element(),
            row(ui, "Add other devices to it from here")
                .icon(Icon::QrCode)
                .desc(desc(Doing::Share, share_desc))
                .disabled(share_off)
                .control(toggle("steps-share", share, ui, self.act(cx, move |v, cx| v.set_sharing(!share, cx))))
                .into_any_element(),
        ]
    }

    /// Icon and color of the host shown as `name`.
    fn look_rows(&self, ui: Ui, name: &str, cx: &Context<'_, Self>) -> gpui::Div {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .child(super::hosts::icon_choices(ui, "steps", name))
            .child(self.color_choices(ui, "steps", name, cx))
    }

    pub(super) fn steps_modal(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let open = self.steps.open.as_ref()?;
        let heading = |t: String| div().text_size(px(text::SMALL)).font_weight(gpui::FontWeight::SEMIBOLD).child(SharedString::from(t));
        let well = |rows: Vec<AnyElement>| {
            let mut well = div().flex().flex_col().rounded(px(radius::of(radius::CARD))).bg(ui.inset);
            for (i, r) in rows.into_iter().enumerate() {
                if i > 0 {
                    well = well.child(kit::divider(ui));
                }
                well = well.child(r);
            }
            well
        };
        let mut body = div().flex().flex_col().gap(px(18.));
        if let Some(e) = &open.error {
            let title = match open.facts.conn {
                Some(_) => "That didn't work",
                None => "It can't be reached right now",
            };
            body = body.child(callout(ui, Tone::Warning, Icon::TriangleAlert, title, Some(e.clone().into()), true));
        }
        let (icon, title, description, mut actions) = match &open.about {
            About::Host(host) => {
                let (name, local) = (shown_name(host).to_owned(), *host == HostRef::Local);
                let who = if local { "this computer".to_string() } else { name.clone() };
                body = body.child(self.look_rows(ui, &name, cx));
                let mut rows = Vec::new();
                if matches!(host, HostRef::Tailnet { .. }) {
                    rows = self.access_rows(ui, open, &name, cx);
                }
                if !local {
                    rows.extend(self.version_row(ui, open, &name, cx));
                }
                if !rows.is_empty() {
                    body = body.child(well(rows));
                }
                let title = if open.fresh { format!("Paired with {who}") } else { format!("Set up {who}") };
                let description = if open.fresh {
                    "Next steps, while it's reachable. All of it can wait: this is under Settings → Network."
                } else {
                    "Its icon and color show in every goatty that knows it."
                };
                let icon = if local { crate::host_look::local_icon() } else { crate::host_look::icon(&name, Icon::Server) };
                let mut actions = Vec::new();
                if open.error.is_some() {
                    actions.push(
                        button("steps-retry", "Try again", ButtonKind::Normal, ui, self.act(cx, |v, cx| v.load_steps(cx)))
                            .into_any_element(),
                    );
                }
                if open.fresh
                    && self.steps.queue.is_empty()
                    && let HostRef::Tailnet { dns, name } = host.clone()
                {
                    let go = self.act(cx, move |v, cx| {
                        v.close_steps(cx);
                        crate::tailnet::connect(cx, &dns, &name);
                    });
                    actions.push(button("steps-connect", "Open a tab there", ButtonKind::Normal, ui, go).into_any_element());
                }
                (icon, title, description.to_string(), actions)
            }
            About::Device { key, name } => {
                let label = self.link.as_ref().filter(|l| !l.is_local()).map(|l| l.label());
                let here = label.clone().unwrap_or_else(|| "this computer".into());
                let share = self.net.status.as_ref().is_some_and(|s| s.devices.iter().any(|d| d.key == *key && d.share));
                let shown = label.unwrap_or_else(|| LOCAL_LABEL.into());
                body = body
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(10.))
                            .child(heading(format!("How {here} looks there and everywhere")))
                            .child(self.look_rows(ui, &shown, cx)),
                    )
                    .child(well(vec![self.share_row(ui, "steps-device-share", key, share, &here, cx).into_any_element()]));
                (Icon::CircleCheck, format!("Paired with {name}"), format!("It can open {here} now, until you unpair it."), Vec::new())
            }
        };
        let last = self.steps.queue.first().map_or_else(|| "Done".to_string(), |h| format!("Next: {}", shown_name(h)));
        actions.push(
            button("steps-done", last, ButtonKind::Primary, ui, self.act_window(cx, |v, w, cx| v.finish_steps(w, cx))).into_any_element(),
        );
        let dialog = Dialog::new("steps-modal", title).icon(icon).description(description).size(Size::Large).body(body).actions(actions);
        Some(
            kit::modal_dialog(ui, "steps-modal", dialog)
                .track_focus(&self.steps.modal_focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| v.close_steps(cx)))
                .into_any_element(),
        )
    }

    /// The switch for whether the device with `key` may add others to `here`.
    pub(super) fn share_row(&self, ui: Ui, id: &str, key: &str, share: bool, here: &str, cx: &Context<'_, Self>) -> kit::Row {
        let key = key.to_owned();
        let known = self.net.status.as_ref().is_some_and(|s| s.access.is_some());
        row(ui, "Let it add other devices")
            .icon(Icon::QrCode)
            .desc(if known {
                format!("It can show {here}'s pairing code to phones and computers")
            } else {
                format!("Restart goattyd on {here} to use its new version first")
            })
            .disabled(self.net.busy || !known)
            .control(toggle(
                SharedString::from(id.to_owned()),
                share,
                ui,
                self.act(cx, move |v, cx| v.net_do(vec![Request::SetAccess { key: key.clone(), share: !share }], cx)),
            ))
    }
}

/// A host in "Add a device to several computers".
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ShareHost {
    pub host: HostRef,
    pub state: ShareState,
    pub on: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ShareState {
    Asking,
    Ready,
    /// Reachable, but this computer may not add devices to it.
    NotAllowed,
    Unreachable(String),
}

/// The hosts whose codes one QR code can hold, and the codes shown.
#[derive(Default)]
pub struct ShareMany {
    pub hosts: Vec<ShareHost>,
    /// Every chosen host's code, one per line, and as a QR code.
    pub codes: Option<(String, crate::ui::qr::Qr)>,
    /// The hosts the shown codes are from.
    from: Vec<HostRef>,
    pub busy: bool,
    pub seq: u64,
}

/// Turn on the ones that are ready, as many as fit.
fn preselect(hosts: &mut [ShareHost]) {
    let mut left = MAX_SHARED_CODES;
    for h in hosts {
        h.on = h.state == ShareState::Ready && left > 0;
        left -= usize::from(h.on);
    }
}

fn share_state(host: &HostRef) -> ShareState {
    let status = pool::open(host.endpoint()).and_then(|c| c.net_status(&Request::Status));
    match status {
        Ok(s) if s.may_share() => ShareState::Ready,
        Ok(_) => ShareState::NotAllowed,
        Err(e) => ShareState::Unreachable(format!("{e:#}")),
    }
}

/// Open pairing on `host` and get its code. Blocks.
fn code_of(host: &HostRef) -> Result<String> {
    let conn = pool::open(host.endpoint())?;
    if *host == HostRef::Local {
        let s = super::network::open_pairing(|r| conn.net_status(r), true)?;
        return s
            .pairing
            .and_then(|w| w.token)
            .ok_or_else(|| anyhow!("this computer isn't connected to a network others could reach it on"));
    }
    goatty_client::tailnet::code_for_another(&conn)
}

/// Run `f` for every host at once.
fn each<T: Send>(hosts: &[HostRef], f: impl Fn(&HostRef) -> T + Sync) -> Vec<T> {
    std::thread::scope(|s| {
        let running: Vec<_> = hosts.iter().map(|h| s.spawn(|| f(h))).collect();
        running.into_iter().filter_map(|t| t.join().ok()).collect()
    })
}

impl SettingsWindow {
    /// Show the panel, and ask every paired host whether it's there and lets
    /// this computer add devices.
    pub(super) fn open_share_many(&mut self, cx: &mut Context<'_, Self>) {
        let paired = crate::tailnet::current(cx).into_iter().filter(|e| e.paired);
        let hosts: Vec<HostRef> =
            std::iter::once(HostRef::Local).chain(paired.map(|e| HostRef::Tailnet { dns: e.dns, name: e.name })).collect();
        let seq = self.net.share.as_ref().map_or(0, |s| s.seq) + 1;
        let listed = hosts.iter().map(|h| ShareHost { host: h.clone(), state: ShareState::Asking, on: false }).collect();
        self.net.share = Some(ShareMany { hosts: listed, seq, ..Default::default() });
        self.net.adding = false;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let states = cx.background_executor().spawn(async move { each(&hosts, share_state) }).await;
            let _ = this.update(cx, |v, cx| {
                let Some(s) = v.net.share.as_mut().filter(|s| s.seq == seq && s.hosts.len() == states.len()) else { return };
                for (h, state) in s.hosts.iter_mut().zip(states) {
                    h.state = state;
                }
                preselect(&mut s.hosts);
                cx.notify();
            });
        })
        .detach();
    }

    /// Hide the panel; codes that were shown stop working.
    pub(super) fn close_share_many(&mut self, cx: &mut Context<'_, Self>) {
        let Some(s) = self.net.share.take() else { return };
        cx.notify();
        if s.from.is_empty() {
            return;
        }
        cx.background_executor()
            .spawn(async move {
                each(&s.from, |h| {
                    if let Some(c) = pool::live(&h.endpoint()) {
                        let _ = c.net_status(&Request::ClosePairing);
                    }
                });
            })
            .detach();
    }

    fn show_share_codes(&mut self, cx: &mut Context<'_, Self>) {
        let Some(s) = self.net.share.as_mut().filter(|s| !s.busy) else { return };
        let hosts: Vec<HostRef> = s.hosts.iter().filter(|h| h.on).map(|h| h.host.clone()).collect();
        if hosts.is_empty() {
            return;
        }
        s.busy = true;
        let seq = s.seq;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let (codes, hosts) = cx.background_executor().spawn(async move { (each(&hosts, code_of), hosts) }).await;
            let _ = this.update(cx, |v, cx| {
                let Some(s) = v.net.share.as_mut().filter(|s| s.seq == seq) else { return };
                s.busy = false;
                let (mut lines, mut failed) = (Vec::new(), Vec::new());
                for (host, code) in hosts.into_iter().zip(codes) {
                    match code {
                        Ok(c) => {
                            lines.push(c);
                            s.from.push(host);
                        }
                        Err(e) => failed.push(format!("{}: {e:#}", shown_name(&host))),
                    }
                }
                let all = lines.join("\n");
                s.codes = crate::ui::qr::Qr::new(&all).filter(|_| !all.is_empty()).map(|qr| (all, qr));
                if !failed.is_empty() {
                    let t = Toast::warning("Not every computer gave a code").body(failed.join("\n"));
                    toast::show(cx, t.key("settings.net.share"));
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// "Add a device to several computers": pick them, then one QR code holds
    /// a code from each.
    pub(super) fn share_panel(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<kit::Section> {
        let s = self.net.share.as_ref()?;
        let mut sec = kit::section(ui, "Add a device to several computers").action(button(
            "net-share-close",
            if s.codes.is_some() { "Stop" } else { "Cancel" },
            ButtonKind::Normal,
            ui,
            self.act_window(cx, |v, window, cx| {
                let back = crate::ui::focus::Handover::Control("net-share-many".into());
                crate::ui::focus::hand_over(&v.focus, back, window, cx);
                v.close_share_many(cx);
            }),
        ));
        if let Some((codes, qr)) = &s.codes {
            let names: Vec<&str> = s.from.iter().map(|h| if *h == HostRef::Local { "this computer" } else { h.label() }).collect();
            return Some(sec.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .gap(px(24.))
                    .p(px(20.))
                    .child(qr.show("net-share-qr", "QR code with a pairing code of every chosen computer", super::network::QR_WIDTH + 60.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w(px(220.))
                            .gap(px(12.))
                            .child(
                                div()
                                    .text_size(px(text::BODY))
                                    .child(SharedString::from(format!("Pairs the new device with {}.", names.join(", ")))),
                            )
                            .child(kit::hint(ui, "On a phone, open goatty, tap Add a host and scan it. On a computer, paste the codes in Add a computer."))
                            .child(kit::hint(ui, "Each code works once, for the next few minutes. Only show it to a device you trust: it gets a shell on all of them."))
                            .child(super::network::copyable("net-share-copy", codes.clone(), "Copied the pairing codes", ui, cx)),
                    ),
            ));
        }
        let chosen = s.hosts.iter().filter(|h| h.on).count();
        for (i, h) in s.hosts.iter().enumerate() {
            let local = h.host == HostRef::Local;
            let name = if local { "This computer".to_string() } else { h.host.label().to_owned() };
            let icon = if local { crate::host_look::local_icon() } else { crate::host_look::icon(h.host.label(), Icon::Server) };
            let desc = match &h.state {
                ShareState::Asking => "Checking whether it's reachable…".to_string(),
                ShareState::Ready if !h.on && chosen >= MAX_SHARED_CODES => format!("One code holds {MAX_SHARED_CODES} computers at most"),
                ShareState::Ready => "Reachable now".to_string(),
                ShareState::NotAllowed => format!("This computer may not add devices to it. Allow it on {name}, under Settings → Network"),
                ShareState::Unreachable(_) => "Not reachable right now".to_string(),
            };
            let on = h.on;
            let off = h.state != ShareState::Ready || s.busy || (!on && chosen >= MAX_SHARED_CODES);
            sec = sec.child(row(ui, name).icon(icon).desc(desc).disabled(off).control(toggle(
                ("net-share-host", i),
                on,
                ui,
                self.act(cx, move |v, cx| {
                    if let Some(h) = v.net.share.as_mut().and_then(|s| s.hosts.get_mut(i)) {
                        h.on = !on;
                    }
                    cx.notify();
                }),
            )));
        }
        let label = match chosen {
            0 => "Show code".to_string(),
            1 => "Show code for 1 computer".to_string(),
            n => format!("Show one code for {n} computers"),
        };
        let asking = s.hosts.iter().any(|h| h.state == ShareState::Asking);
        Some(
            sec.child(
                row(ui, "Pair the new device with all of them at once")
                    .desc("One QR code to scan, instead of one on every computer")
                    .disabled(chosen == 0 || s.busy)
                    .control(button_with(
                        "net-share-show",
                        Some(if s.busy || asking { Icon::Loader } else { Icon::QrCode }),
                        label,
                        ButtonKind::Primary,
                        ui,
                        self.act(cx, |v, cx| v.show_share_codes(cx)),
                    )),
            ),
        )
    }
}

#[cfg(test)]
mod tests {
    use goatty_net::api::Access;

    use super::*;
    use crate::settings_window::network::tests::{device, status};

    #[test]
    fn sharing_is_offered_only_when_the_host_lets_it() {
        let facts = |access: Option<Access>, share: bool| {
            let mut there = status(false, vec![Device { share, ..device("me", 1) }]);
            there.access = access;
            Facts { there: Some(there), me: Some("me".into()), ..Default::default() }
        };
        let access = |share, setup| Some(Access { device: Some("me".into()), share, setup });
        assert_eq!(sharing(&facts(access(false, true), false), "pi"), (false, Ok(())), "right after pairing");
        assert_eq!(sharing(&facts(access(true, false), true), "pi"), (true, Ok(())));
        assert!(sharing(&facts(access(false, false), false), "pi").1.unwrap_err().contains("Allow it on pi"));
        assert!(sharing(&facts(None, false), "pi").1.unwrap_err().contains("Update"));
        // Over SSH, as its user.
        assert_eq!(sharing(&facts(Some(Access { device: None, share: true, setup: false }), false), "pi"), (false, Ok(())));
        assert!(sharing(&Facts::default(), "pi").1.is_err());
    }

    #[test]
    fn says_which_side_to_update() {
        assert_eq!(version_gap("0.4.0", "0.4.8"), Some(true));
        assert_eq!(version_gap("0.5.0", "0.4.8"), Some(false));
        assert_eq!(version_gap("0.4.8", "0.4.8"), None);
    }

    #[test]
    fn only_ready_hosts_are_chosen_and_no_more_than_fit() {
        let host = |state| ShareHost { host: HostRef::Local, state, on: false };
        let mut hosts = vec![host(ShareState::NotAllowed), host(ShareState::Unreachable("x".into()))];
        hosts.extend((0..MAX_SHARED_CODES + 2).map(|_| host(ShareState::Ready)));
        preselect(&mut hosts);
        assert_eq!(hosts.iter().filter(|h| h.on).count(), MAX_SHARED_CODES);
        assert!(!hosts[0].on && !hosts[1].on && hosts[2].on);
    }
}

/// Headless screenshots of the dialog and the panel, written to
/// `target/ui-gallery/`: `cargo test -p goatty-app --features ui-snapshots
/// pairing_gallery -- --ignored` (with a sandboxed `HOME`).
#[cfg(all(test, feature = "ui-snapshots", target_os = "linux"))]
mod snapshots {
    use std::path::PathBuf;

    use gpui::{HeadlessAppContext, size};

    use super::*;
    use crate::settings::AppSettings;
    use crate::settings_window::Page;
    use crate::settings_window::network::tests::{device, status};

    #[test]
    #[ignore = "renders PNGs; run with --features ui-snapshots -- --ignored"]
    fn pairing_gallery() {
        let text = Arc::new(gpui_wgpu::CosmicTextSystem::new("Inter"));
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(crate::ui::icons::Assets), gpui_platform::current_headless_renderer);
        cx.update(|cx| {
            AppSettings::init(cx, Some((None, Default::default())), Default::default());
            crate::update::init(cx);
        });
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-gallery");
        std::fs::create_dir_all(&out).unwrap();
        let pi = HostRef::Tailnet { dns: "pi.ts.net".into(), name: "pi".into() };
        for (width, shot) in [(1000., "dialog"), (1000., "device"), (760., "panel"), (760., "phone")] {
            let w = cx.open_window(size(px(width), px(820.)), |window, cx| cx.new(|cx| SettingsWindow::new(window, cx))).unwrap();
            cx.update(|cx| {
                w.update(cx, |v, _, _| {
                    v.page = Page::Network;
                    let mut s = status(false, vec![device("me", 1)]);
                    s.access = Some(goatty_net::api::Access { device: Some("me".into()), share: false, setup: true });
                    if shot == "phone" {
                        // Only Tailscale leads here: the local network is offered.
                        v.net.show_phone_code(goatty_net::api::NetStatus {
                            lan_available: false,
                            lan_listening: false,
                            route: goatty_net::api::RouteStatus::Active,
                            ..status(true, vec![])
                        });
                        return;
                    }
                    v.net.status = Some(s.clone());
                    let facts = Facts { there: Some(s.clone()), here: Some(s), me: Some("me".into()), ..Default::default() };
                    let about = match shot {
                        "dialog" => About::Host(pi.clone()),
                        "device" => About::Device { key: "me".into(), name: "Pixel 9".into() },
                        _ => {
                            let host = |host, state, on| ShareHost { host, state, on };
                            let ssh = |n: &str| HostRef::Ssh(n.into());
                            let hosts = vec![
                                host(HostRef::Local, ShareState::Ready, true),
                                host(pi.clone(), ShareState::Ready, true),
                                host(ssh("nas"), ShareState::NotAllowed, false),
                                host(ssh("old-laptop"), ShareState::Unreachable("x".into()), false),
                            ];
                            v.net.share = Some(ShareMany { hosts, ..Default::default() });
                            return;
                        }
                    };
                    v.steps.open = Some(Open { about, fresh: true, facts, doing: None, error: None });
                })
            })
            .unwrap();
            cx.update_window(w.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
            // The dialog springs in.
            for _ in 0..12 {
                cx.advance_clock(std::time::Duration::from_millis(60));
                cx.run_until_parked();
                cx.update_window(w.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
            }
            cx.capture_screenshot(w.into()).unwrap().save(out.join(format!("pairing-{shot}.png"))).unwrap();
        }
    }
}
