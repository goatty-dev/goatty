//! The settings window's Hosts page (#115): the hosts the command palette
//! offers to connect to. Hosts added here and the choices for hosts from
//! `~/.ssh/config` are client settings (`ssh` in `settings.json`), saved
//! right away.

use goatty_config::{Color, HostColor, Issue, LocalEcho, OpenIn, SshHost, ssh_host_problem};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled, Subscription, div, prelude::*, px,
};

use super::SettingsWindow;
use super::kit::{self, card, divider, field, row, section};
use crate::hosts::{self, HostEntry, HostList};
use crate::settings::AppSettings;
use crate::ui::color_picker::{ColorPicker, ColorPickerEvent};
use crate::ui::controls::{ButtonKind, Tone, badge, banner, button_with, icon_button, segmented, toggle, tooltip};
use crate::ui::focus::{self, Ring, Scroller};
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, text};
use crate::ui::text_input::{TextInput, TextInputEvent};

pub struct HostsPage {
    host: Entity<TextInput>,
    name: Entity<TextInput>,
    /// Why the last Add didn't go through.
    error: Option<String>,
    /// Picks a custom color for the host in `editing` (#257).
    picker: Entity<ColorPicker>,
    /// The host whose color is being edited, under its row.
    editing: Option<String>,
    /// A custom color shown but not saved yet (the picker is being dragged).
    pending: Option<(String, Color)>,
    /// Inline direction prompt expanded under a host row when opting into sync (#382).
    pending_direction: Option<crate::shared_sync::DirectionChoice>,
    /// Host id currently being inspected for sync differences.
    checking_direction: Option<String>,
    /// Bumped by every inspection and by any choice that supersedes one
    /// (Keep separate, turning sync off): a completion whose token is stale
    /// neither shows its panel nor starts a sync.
    direction_seq: u64,
    _subs: Vec<Subscription>,
}

impl HostsPage {
    pub fn new(cx: &mut Context<'_, SettingsWindow>) -> Self {
        let host = cx.new(|cx| TextInput::new("user@host, or a name from ~/.ssh/config", "", cx).label("Host"));
        let name = cx.new(|cx| TextInput::new("Optional", "", cx).label("Name"));
        let mut subs = vec![cx.observe_global::<HostList>(|_, cx| cx.notify())];
        for input in [&host, &name] {
            subs.push(cx.subscribe(input, |view, _, ev: &TextInputEvent, cx| match ev {
                TextInputEvent::Changed(_) => {
                    if view.hosts.error.take().is_some() {
                        cx.notify();
                    }
                }
                TextInputEvent::Submitted(_) => view.add_host(cx),
            }));
        }
        let picker = cx.new(|cx| ColorPicker::new(Color(0), cx));
        subs.push(cx.subscribe(&picker, |view, _, ev: &ColorPickerEvent, cx| match *ev {
            ColorPickerEvent::Changed(c) => view.host_color_changed(c, cx),
            // The user settled on it: it becomes the host's own color, also
            // when it equals the one shown (an automatic or theme color).
            ColorPickerEvent::Committed(c) => {
                if let Some(host) = view.hosts.editing.clone() {
                    view.hosts.pending = None;
                    AppSettings::update(cx, |s| s.tabs.set_host_color(&host, Some(HostColor::Custom(c))));
                }
            }
        }));
        // Closing the window right after a change must not lose it.
        subs.push(cx.on_release(|view, cx| view.flush_host_color(cx)));
        Self {
            host,
            name,
            error: None,
            picker,
            editing: None,
            pending: None,
            pending_direction: None,
            checking_direction: None,
            direction_seq: 0,
            _subs: subs,
        }
    }
}

/// Check a host before adding it: `Err` says why not.
pub fn check_new_host(existing: &[HostEntry], host: &str) -> Result<(), String> {
    if let Some(why) = ssh_host_problem(host) {
        return Err(format!("Host: {why}."));
    }
    if existing.iter().any(|e| e.host == host) {
        return Err(format!("{host} is in the list already."));
    }
    Ok(())
}

impl SettingsWindow {
    fn add_host(&mut self, cx: &mut Context<'_, Self>) {
        let text = |e: &Entity<TextInput>, cx: &Context<'_, Self>| e.read(cx).text().trim().to_owned();
        let (host, name) = (text(&self.hosts.host, cx), text(&self.hosts.name, cx));
        if let Err(e) = check_new_host(&hosts::current(cx), &host) {
            self.hosts.error = Some(e);
            cx.notify();
            return;
        }
        let name = (!name.is_empty() && name != host).then_some(name);
        AppSettings::update(cx, |s| s.ssh.hosts.push(SshHost { host, name, ..Default::default() }));
        for input in [&self.hosts.host, &self.hosts.name] {
            input.update(cx, |i, cx| i.set_text("", cx));
        }
        self.hosts.error = None;
        cx.notify();
    }

    /// The color the tab group of `host` has now.
    fn host_rgb(host: &str, cx: &App) -> Color {
        crate::workspace::groups::host_rgb(host, cx.global::<AppSettings>())
    }

    /// Show or hide the color editor under `host`'s row.
    fn toggle_host_color(&mut self, host: &str, cx: &mut Context<'_, Self>) {
        self.flush_host_color(cx);
        if self.hosts.editing.as_deref() == Some(host) {
            self.hosts.editing = None;
        } else {
            self.edit_host_color(host, cx);
        }
        cx.notify();
    }

    /// Open the color editor under `host`'s row, at its current color.
    pub(super) fn edit_host_color(&mut self, host: &str, cx: &mut Context<'_, Self>) {
        self.flush_host_color(cx);
        let color = Self::host_rgb(host, cx);
        self.hosts.editing = Some(host.to_string());
        self.hosts.picker.update(cx, |p, cx| p.open(color, cx));
        cx.notify();
    }

    /// A palette color for `host`, or `None`: automatic again.
    fn set_host_color(&mut self, host: &str, color: Option<HostColor>, cx: &mut Context<'_, Self>) {
        self.hosts.pending = None;
        AppSettings::update(cx, |s| s.tabs.set_host_color(host, color));
        let shown = Self::host_rgb(host, cx);
        self.hosts.picker.update(cx, |p, cx| p.open(shown, cx));
        cx.notify();
    }

    /// The picker moved to `color`: show it live, and save it once it settles.
    fn host_color_changed(&mut self, color: Color, cx: &mut Context<'_, Self>) {
        let Some(host) = self.hosts.editing.clone() else { return };
        AppSettings::preview(cx, |s| s.tabs.set_host_color(&host, Some(HostColor::Custom(color))));
        self.hosts.pending = Some((host, color));
        cx.notify();
    }

    /// Write a live color change to settings.json.
    fn flush_host_color(&mut self, cx: &mut App) {
        if let Some((host, color)) = self.hosts.pending.take() {
            // Something else (the group's menu) chose a color since: that one stays.
            let shown = cx.global::<AppSettings>().client.tabs.host_color(&host);
            if shown == Some(HostColor::Custom(color)) {
                AppSettings::update(cx, |s| s.tabs.set_host_color(&host, Some(HostColor::Custom(color))));
            }
        }
    }

    /// The round button that shows a host's color and opens its editor.
    fn host_color_button(&self, ui: Ui, e: &HostEntry, cx: &Context<'_, Self>) -> AnyElement {
        let host = e.host.clone();
        let open = self.hosts.editing.as_deref() == Some(e.host.as_str());
        let color = crate::workspace::groups::host_color(&e.host, cx.global::<AppSettings>());
        let id: gpui::ElementId = SharedString::from(format!("host-color-{}", hash(&e.host))).into();
        let el = div()
            .id(id.clone())
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("Color of {}'s tabs", e.label)))
            .flex_shrink_0()
            .size(px(22.))
            .rounded_full()
            .border_2()
            .border_color(if open { ui.accent } else { ui.divider })
            .bg(color)
            .cursor_pointer()
            .tooltip(tooltip(format!("Color of {}'s tabs", e.label)))
            .on_click(cx.listener(move |v, _, _, cx| v.toggle_host_color(&host, cx)));
        focus::tab(el, &id, ui, Ring::Outer, Scroller::Page).into_any_element()
    }

    /// Under a host's row while its color is edited: the theme's colors, back
    /// to automatic, and the picker for any other color.
    fn host_color_editor(&self, ui: Ui, host: &str, cx: &Context<'_, Self>) -> AnyElement {
        let app = cx.global::<AppSettings>();
        let chosen = app.client.tabs.host_color(host);
        let key = hash(host);
        let swatch = |i: usize, name: &'static str, ansi: u8| {
            let (h, on) = (host.to_string(), chosen == Some(HostColor::Ansi(ansi)));
            let id: gpui::ElementId = SharedString::from(format!("host-swatch-{key}-{i}")).into();
            let el = div()
                .id(id.clone())
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!("Use {name}")))
                .size(px(26.))
                .rounded_full()
                .border_2()
                .border_color(if on { ui.accent } else { ui.divider })
                .bg(gpui::rgb(app.colors.ansi[usize::from(ansi) % 16].0))
                .cursor_pointer()
                .tooltip(tooltip(name))
                .on_click(cx.listener(move |v, _, _, cx| v.set_host_color(&h, Some(HostColor::Ansi(ansi)), cx)));
            focus::tab(el, &id, ui, Ring::Outer, Scroller::Page)
        };
        let automatic = {
            let h = host.to_string();
            button_with(
                ("host-color-auto", key),
                None,
                "Automatic",
                if chosen.is_none() { ButtonKind::Primary } else { ButtonKind::Normal },
                ui,
                self.act(cx, move |v, cx| v.set_host_color(&h, None, cx)),
            )
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(16.))
            .pb(px(14.))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .flex_wrap()
                    .children(HostColor::PALETTE.iter().enumerate().map(|(i, &(name, ansi))| swatch(i, name, ansi)))
                    .child(automatic),
            )
            .child(self.hosts.picker.clone())
            .into_any_element()
    }

    fn host_row(&self, ui: Ui, e: &HostEntry, cx: &Context<'_, Self>) -> AnyElement {
        let (host, discovered, plain) = (e.host.clone(), e.discovered, e.plain);
        let gid = SharedString::from(format!("host-row-{}", hash(&e.host)));
        let mut detail: Vec<String> = Vec::new();
        if e.label != e.host {
            detail.push(e.host.clone());
        }
        detail.extend(e.detail.clone());
        if plain {
            detail.push("plain SSH".into());
        }
        let plain_toggle = {
            let host = host.clone();
            div()
                .id(("host-plain-wrap", hash(&e.host)))
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child("Plain SSH"))
                .child(
                    toggle(("host-plain", hash(&e.host)), plain, ui, move |_, cx| {
                        AppSettings::update(cx, |s| s.ssh.edit(&host, !discovered, |h| h.plain = !plain));
                    })
                    .aria_label(SharedString::from(format!("Plain SSH for {}", e.label))),
                )
                .tooltip(tooltip("Run ssh in a local session instead of goattyd on the host: nothing gets installed there"))
        };
        let connect = {
            let host = host.clone();
            button_with(("host-connect", hash(&e.host)), Some(Icon::Terminal), "Connect", ButtonKind::Normal, ui, move |_, cx| {
                hosts::connect(cx, &host)
            })
        };
        let color_button = self.host_color_button(ui, e, cx);
        let row = div()
            .id(gid.clone())
            .group(gid.clone())
            .flex()
            .items_center()
            .gap(px(14.))
            .min_h(px(60.))
            .px(px(16.))
            .py(px(10.))
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(36.))
                    .rounded(px(10.))
                    .bg(ui.field)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::Server.svg().size(px(17.)).text_color(ui.muted)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .text_size(px(text::BODY))
                            .font_weight(FontWeight::MEDIUM)
                            .truncate()
                            .child(SharedString::from(e.label.clone())),
                    )
                    .when(!detail.is_empty(), |d| {
                        d.child(
                            div().text_size(px(text::SMALL)).text_color(ui.muted).truncate().child(SharedString::from(detail.join(" · "))),
                        )
                    }),
            )
            .child(color_button)
            .child(plain_toggle)
            .child(connect)
            .when(!discovered, |d| {
                d.child(icon_button(
                    ("host-remove", hash(&e.host)),
                    Icon::Trash,
                    "Remove from the list",
                    ui,
                    self.act(cx, move |v, cx| {
                        if v.hosts.editing.as_deref() == Some(host.as_str()) {
                            v.hosts.editing = None;
                        }
                        v.hosts.pending = v.hosts.pending.take().filter(|(h, _)| *h != host);
                        AppSettings::update(cx, |s| {
                            s.ssh.hosts.retain(|h| h.host != host);
                            s.tabs.set_host_color(&host, None);
                        });
                    }),
                ))
            });
        let editor = (self.hosts.editing.as_deref() == Some(e.host.as_str())).then(|| self.host_color_editor(ui, &e.host, cx));
        div().flex().flex_col().child(row).children(editor).into_any_element()
    }

    /// Start opting `host` into sync: inspects whether both sides differ and
    /// either syncs right away or expands an inline direction choice (#382).
    fn request_sync_host(&mut self, host: String, cx: &mut Context<'_, Self>) {
        self.hosts.direction_seq += 1;
        let seq = self.hosts.direction_seq;
        self.hosts.checking_direction = Some(host.clone());
        self.hosts.pending_direction = None;
        cx.notify();
        let this = cx.entity().downgrade();
        // `inspect_direction_for_host` only decides and never calls back inline, so
        // this update can't nest inside the `act` that started it.
        crate::shared_sync::inspect_direction_for_host(host.clone(), cx, move |res, cx| {
            let current = this
                .update(cx, |v, cx| {
                    if v.hosts.direction_seq != seq {
                        return false;
                    }
                    v.hosts.checking_direction = None;
                    v.hosts.pending_direction = match &res {
                        Ok(crate::shared_sync::DirectionChoice::Immediate) | Err(_) => None,
                        Ok(choice) => Some(choice.clone()),
                    };
                    cx.notify();
                    true
                })
                .unwrap_or(false);
            if !current {
                return;
            }
            match res {
                Ok(crate::shared_sync::DirectionChoice::Immediate) => crate::shared_sync::sync_host_now(host, cx),
                Ok(_) => {}
                Err(e) => {
                    crate::toast::show(cx, crate::toast::Toast::error("Couldn't compare host settings").body(format!("{e:#}")));
                }
            }
        });
    }

    /// Drop any inspection in flight and its panel: the user chose something else.
    fn cancel_direction(&mut self) {
        self.hosts.direction_seq += 1;
        self.hosts.checking_direction = None;
        self.hosts.pending_direction = None;
    }

    /// Flat conflict resolution rows inside `Shared shell config` (#382).
    fn conflict_rows(&self, ui: Ui, state: &crate::shared_sync::Shared, now: u64, cx: &Context<'_, Self>) -> Vec<AnyElement> {
        use goatty_config::shared::Key;

        let conflicts = state.conflicts();
        if conflicts.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();

        // Collect distinct devices across conflicts for bulk "Keep all from X" buttons.
        let mut devices: Vec<(String, String)> = Vec::new();
        for c in &conflicts {
            for e in &c.entries {
                if !devices.iter().any(|(d, _)| d == &e.device) {
                    devices.push((e.device.clone(), state.label(&e.device)));
                }
            }
        }
        let bulk = (conflicts.len() >= 2 && devices.len() >= 2).then(|| {
            div().flex().flex_wrap().gap(px(8.)).children(devices.iter().map(|(dev_id, dev_name)| {
                let d = dev_id.clone();
                button_with(
                    ("conflict-keep-all", hash(dev_id)),
                    None,
                    format!("Keep all from {dev_name}"),
                    ButtonKind::Normal,
                    ui,
                    self.act_window(cx, move |v, window, cx| {
                        focus::hand_over(&v.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
                        crate::shared_sync::resolve_all_conflicts_for(d.clone(), cx);
                    }),
                )
            }))
        });
        let header_title = if conflicts.len() == 1 {
            "1 setting conflict to resolve".to_string()
        } else {
            format!("{} setting conflicts to resolve", conflicts.len())
        };
        let mut header = row(ui, header_title)
            .icon(Icon::TriangleAlert)
            .desc("Concurrent changes on different devices. Each host keeps its current value until you choose.");
        if let Some(b) = bulk {
            header = header.below(b);
        }
        out.push(header.into_any_element());

        for c in conflicts {
            let key_label = crate::shared_sync::conflict_key_label(&c.key);
            let sides: Vec<String> = c
                .entries
                .iter()
                .map(|e| {
                    let val = format_conflict_value(e);
                    let dev = state.label(&e.device);
                    let secs = now.saturating_sub(e.hlc.ms / 1000);
                    format!("{val} ({dev}, {})", ago(secs))
                })
                .collect();

            let mut buttons = div().flex().flex_wrap().gap(px(8.));
            for (idx, entry) in c.entries.iter().enumerate() {
                let val = format_conflict_value(entry);
                let c_clone = c.clone();
                let e_clone = entry.clone();
                let kind = if idx == 0 { ButtonKind::Primary } else { ButtonKind::Normal };
                buttons = buttons.child(button_with(
                    ("conflict-keep", hash(&format!("{}:{}", c.key, entry.device))),
                    None,
                    format!("Keep {val}"),
                    kind,
                    ui,
                    self.act_window(cx, move |v, window, cx| {
                        focus::hand_over(&v.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
                        crate::shared_sync::resolve_conflict(c_clone.clone(), e_clone.clone(), None, cx);
                    }),
                ));
            }

            // For a 2-way `set/<path>` conflict, offer "<val_a> shared, <val_b> only on <host_b>".
            if matches!(Key::parse(&c.key), Some(Key::Setting(_))) && c.entries.len() == 2 {
                let (shared_e, override_e) = if state.me.as_deref() == Some(c.entries[1].device.as_str()) {
                    (&c.entries[1], &c.entries[0])
                } else {
                    (&c.entries[0], &c.entries[1])
                };
                let shared_val = format_conflict_value(shared_e);
                let ov_val = format_conflict_value(override_e);
                let ov_dev = state.label(&override_e.device);
                let c_clone = c.clone();
                let keep_e = shared_e.clone();
                let ov_pair = (override_e.device.clone(), override_e.clone());
                buttons = buttons.child(button_with(
                    ("conflict-split", hash(&c.key)),
                    None,
                    format!("{shared_val} shared, {ov_val} only on {ov_dev}"),
                    ButtonKind::Normal,
                    ui,
                    self.act_window(cx, move |v, window, cx| {
                        focus::hand_over(&v.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
                        crate::shared_sync::resolve_conflict(c_clone.clone(), keep_e.clone(), Some(ov_pair.clone()), cx);
                    }),
                ));
            }

            out.push(row(ui, key_label).desc(sides.join("  vs  ")).below(buttons).into_any_element());
        }
        out
    }

    /// Inline direction choice expanded under a host row when enabling sync (#382).
    fn direction_panel(&self, ui: Ui, host_id: &str, cx: &Context<'_, Self>) -> Option<AnyElement> {
        use crate::shared_sync::DirectionChoice;

        let choice = self.hosts.pending_direction.as_ref()?;
        let panel = match choice {
            DirectionChoice::Immediate => return None,
            DirectionChoice::AdoptShared { host_id: hid, label, signers, local_summary } if hid == host_id => {
                let (h1, h2) = (hid.clone(), hid.clone());
                let intro = if signers.is_empty() || signers == label {
                    format!("Your local changes here: {local_summary}.")
                } else {
                    format!("{label} follows a shared config (from {signers}). Your local changes here: {local_summary}.")
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(intro)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(button_with(
                                ("dir-adopt-replace", hash(hid)),
                                None,
                                "Replace local",
                                ButtonKind::Primary,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.hosts.pending_direction = None;
                                    crate::shared_sync::adopt_shared(h1.clone(), false, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-adopt-keep", hash(hid)),
                                None,
                                "Keep local as overrides",
                                ButtonKind::Normal,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.hosts.pending_direction = None;
                                    crate::shared_sync::adopt_shared(h2.clone(), true, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-cancel", hash(hid)),
                                None,
                                "Cancel",
                                ButtonKind::Ghost,
                                ui,
                                self.act(cx, |v, cx| {
                                    v.hosts.pending_direction = None;
                                    cx.notify();
                                }),
                            )),
                    )
            }
            DirectionChoice::JoinRemote { host_id: hid, label, remote_summary } if hid == host_id => {
                let (h1, h2) = (hid.clone(), hid.clone());
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_size(px(text::SMALL))
                            .text_color(ui.muted)
                            .child(SharedString::from(format!("{label} has its own changes: {remote_summary}."))),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(button_with(
                                ("dir-join-keep", hash(hid)),
                                None,
                                format!("Keep {label}'s differences"),
                                ButtonKind::Primary,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.hosts.pending_direction = None;
                                    crate::shared_sync::join_by_id(h1.clone(), true, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-join-replace", hash(hid)),
                                None,
                                format!("Replace {label}"),
                                ButtonKind::Normal,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.hosts.pending_direction = None;
                                    crate::shared_sync::join_by_id(h2.clone(), false, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-cancel", hash(hid)),
                                None,
                                "Cancel",
                                ButtonKind::Ghost,
                                ui,
                                self.act(cx, |v, cx| {
                                    v.hosts.pending_direction = None;
                                    cx.notify();
                                }),
                            )),
                    )
            }
            DirectionChoice::FirstSync { host_id: hid, label, local_summary, remote_summary } if hid == host_id => {
                let (h1, h2) = (hid.clone(), hid.clone());
                let (desc, primary_remote) = match local_summary {
                    Some(local_s) => {
                        (format!("This computer ({local_s}) and {label} ({remote_summary}) both have custom settings."), false)
                    }
                    None => (format!("{label} has custom settings: {remote_summary}."), true),
                };
                let (first_label, second_label, first_remote) = if primary_remote {
                    (format!("Use {label}'s config here"), "Use This computer's".to_string(), true)
                } else {
                    ("Use This computer's".to_string(), format!("Use {label}'s"), false)
                };
                div()
                    .flex()
                    .flex_col()
                    .gap(px(8.))
                    .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(desc)))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .gap(px(8.))
                            .child(button_with(
                                ("dir-first-1", hash(hid)),
                                None,
                                first_label,
                                ButtonKind::Primary,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.hosts.pending_direction = None;
                                    crate::shared_sync::start_sync_between(h1.clone(), first_remote, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-first-2", hash(hid)),
                                None,
                                second_label,
                                ButtonKind::Normal,
                                ui,
                                self.act(cx, move |v, cx| {
                                    v.hosts.pending_direction = None;
                                    crate::shared_sync::start_sync_between(h2.clone(), !first_remote, cx);
                                }),
                            ))
                            .child(button_with(
                                ("dir-cancel", hash(hid)),
                                None,
                                "Cancel",
                                ButtonKind::Ghost,
                                ui,
                                self.act(cx, |v, cx| {
                                    v.hosts.pending_direction = None;
                                    cx.notify();
                                }),
                            )),
                    )
            }
            _ => return None,
        };
        Some(panel.into_any_element())
    }

    /// The shared shell config (#313, #382): conflict resolution, every host
    /// goatty met or the shared config names with honest standing badges and
    /// inline opt-in choices, devices waiting to be trusted, and changes made
    /// on a host without a GUI.
    fn shared_section(&self, ui: Ui, cx: &Context<'_, Self>) -> kit::Section {
        use crate::shared_sync::{self, Standing};
        let mut sec =
            section(ui, "Shared shell config").desc("Opt-in shell config synced across hosts you choose, with per-host overrides").action(
                button_with("shared-sync-now", Some(Icon::Refresh), "Sync now", ButtonKind::Normal, ui, |_, cx| shared_sync::sync_now(cx)),
            );
        let Some(state) = shared_sync::state(cx) else {
            return sec
                .child(kit::empty(ui, Icon::Refresh, "Not synced yet", "Connect to a host or turn sync on to share your shell config."))
                .footer(SHARED_FOOTER);
        };
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);

        // Flat conflict resolution list at the top when concurrent edits exist (#382).
        for el in self.conflict_rows(ui, state, now, cx) {
            sec = sec.child(el);
        }

        for id in state.listed() {
            let known = state.hosts.get(&id);
            let standing = state.standing(&id);
            let member = state.member(&id) == Some(true);
            let avail = state.remote_shared_available(&id);
            let checking = self.hosts.checking_direction.as_deref() == Some(id.as_str());
            let mut detail = Vec::new();
            if let Some(a) = &avail {
                let signers = a.signer_names();
                if signers.is_empty() || signers == a.label {
                    detail.push("has a shared shell config".into());
                } else {
                    detail.push(format!("follows a shared config from {signers}"));
                }
            } else {
                detail.push(standing.label().to_lowercase());
            }
            if let Some(t) = known.and_then(|k| k.synced_unix)
                && member
            {
                detail.push(format!("last sync {}", ago(now.saturating_sub(t))));
            }
            if member && let Some(st) = known.and_then(|k| k.status.as_ref()) {
                let pending = state.doc.newer_than(&st.have).len();
                if pending > 0 {
                    detail.push(format!("{pending} change(s) waiting"));
                }
                if !st.needs_review.is_empty() {
                    let ids: Vec<&str> = st.needs_review.iter().map(|r| r.id.as_str()).collect();
                    detail.push(format!("needs review: {}", ids.join(", ")));
                }
                if let Some(problem) =
                    st.last_apply.as_ref().filter(|a| !a.ok).and_then(|a| crate::shared_sync::apply_problems(&a.lines).into_iter().next())
                {
                    detail.push(format!("last apply failed: {problem}"));
                }
            }
            if let Some(e) = known.and_then(|k| k.error.as_ref()) {
                detail.push(format!("couldn't sync: {e}"));
            }
            if state.is_local_member() {
                let overrides = state.doc.overrides(&id, &state.trust).len();
                if overrides > 0 {
                    detail.push(format!("{overrides} override(s)"));
                }
            }
            let label = state.label(&id);
            let local = if state.is_local_member() { state.doc.local_changes(&id, &state.trust) } else { Vec::new() };
            let tone = match standing {
                Standing::Synced => Tone::Success,
                Standing::Available | Standing::Waiting => Tone::Warning,
                Standing::Separate | Standing::NotSynced | Standing::Offline => Tone::Neutral,
            };
            let host = id.clone();
            let offline_join = !member && known.and_then(|k| k.link.as_ref()).is_none() && state.me.as_deref() != Some(id.as_str());
            if offline_join {
                detail.push("connect to it to sync".into());
            }
            if checking {
                detail.push("checking differences…".into());
            }

            let control = if standing == Standing::Available
                && let Some(a) = &avail
            {
                let use_host = id.clone();
                let decline_host = id.clone();
                let decline_signers = a.signer_ids();
                // This computer already syncs: the host's config is another group's, so the
                // choice is to merge the two groups (conflicts surface below), never to push
                // this computer's config over it.
                let merge = state.is_local_member();
                let use_label = if merge { "Trust & merge" } else { "Use config" };
                let use_action = self.act(cx, move |v, cx| {
                    if merge {
                        v.cancel_direction();
                        shared_sync::merge_foreign_by_id(use_host.clone(), cx);
                    } else {
                        v.request_sync_host(use_host.clone(), cx);
                    }
                });
                div()
                    .flex()
                    .items_center()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(badge(standing.label(), tone, ui))
                    .child(button_with(("shared-use-avail", hash(&id)), None, use_label, ButtonKind::Primary, ui, use_action))
                    .child(button_with(
                        ("shared-decline-avail", hash(&id)),
                        None,
                        "Keep separate",
                        ButtonKind::Normal,
                        ui,
                        self.act_window(cx, move |v, window, cx| {
                            focus::hand_over(&v.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
                            v.cancel_direction();
                            shared_sync::decline_remote(decline_host.clone(), decline_signers.clone(), cx);
                        }),
                    ))
            } else {
                let host_toggle = host.clone();
                div().flex().items_center().gap(px(10.)).child(badge(standing.label(), tone, ui)).child(
                    toggle(
                        ("shared-member", hash(&id)),
                        member,
                        ui,
                        self.act(cx, move |v, cx| {
                            if member {
                                v.cancel_direction();
                                shared_sync::set_member(host_toggle.clone(), false, cx);
                            } else {
                                v.request_sync_host(host_toggle.clone(), cx);
                            }
                        }),
                    )
                    .aria_label(SharedString::from(format!("{label} follows the shared config"))),
                )
            };

            let mut r = row(ui, label.clone())
                .disabled(offline_join || checking)
                .icon(if state.me.as_deref() == Some(id.as_str()) { Icon::Monitor } else { Icon::Server })
                .desc(detail.join(" · "))
                .control(control);

            if let Some(panel) = self.direction_panel(ui, &id, cx) {
                r = r.below(panel);
            } else if !local.is_empty() {
                let paths: Vec<String> = local.iter().map(|p| goatty_config::shared::display_path(p)).collect();
                let (h1, h2) = (id.clone(), id.clone());
                r = r.below(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .child(
                            div()
                                .text_size(px(text::SMALL))
                                .text_color(ui.muted)
                                .child(SharedString::from(format!("Changed on {label} itself: {}", paths.join(", ")))),
                        )
                        .child(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(button_with(("shared-share", hash(&id)), None, "Share", ButtonKind::Normal, ui, move |_, cx| {
                                    shared_sync::adopt_local_changes(h1.clone(), true, cx)
                                }))
                                .child(button_with(
                                    ("shared-keep", hash(&id)),
                                    None,
                                    format!("Keep on {label} only"),
                                    ButtonKind::Normal,
                                    ui,
                                    move |_, cx| shared_sync::adopt_local_changes(h2.clone(), false, cx),
                                )),
                        ),
                );
            }
            sec = sec.child(r);
        }
        // Devices whose changes wait to be trusted (only when this computer already follows a shared config).
        if state.is_local_member() {
            let me = state.me.clone().unwrap_or_default();
            let untrusted = state.hosts.get(&me).and_then(|k| k.status.as_ref()).map(|s| s.untrusted.clone()).unwrap_or_default();
            for u in untrusted {
                let name = u.name.clone().unwrap_or_else(|| goatty_config::shared::short_id(&u.device).to_owned());
                let (d1, d2) = (u.device.clone(), u.device.clone());
                let ignored = state.ignored.contains(&u.device);
                sec = sec.child(
                    row(ui, format!("Changes from {name}"))
                        .icon(Icon::TriangleAlert)
                        .desc(format!(
                            "{} change(s) signed by {} ({}) don't apply until you trust it{}",
                            u.entries,
                            name,
                            goatty_config::shared::short_id(&u.device),
                            if ignored { " · ignored: goatty doesn't ask about it" } else { "" }
                        ))
                        .control(
                            div()
                                .flex()
                                .gap(px(8.))
                                .child(button_with(
                                    ("shared-trust", hash(&u.device)),
                                    None,
                                    "Trust",
                                    ButtonKind::Primary,
                                    ui,
                                    self.act_window(cx, move |v, window, cx| {
                                        focus::hand_over(&v.focus, focus::Handover::Control("shared-sync-now".into()), window, cx);
                                        shared_sync::trust_device(d1.clone(), true, cx)
                                    }),
                                ))
                                .children((!ignored).then(|| {
                                    let trust_id = ("shared-trust", hash(&u.device));
                                    button_with(
                                        ("shared-ignore", hash(&u.device)),
                                        None,
                                        "Ignore",
                                        ButtonKind::Normal,
                                        ui,
                                        self.act_window(cx, move |v, window, cx| {
                                            focus::hand_over(&v.focus, focus::Handover::Control(trust_id.into()), window, cx);
                                            shared_sync::ignore_device(d2.clone(), cx)
                                        }),
                                    )
                                })),
                        ),
                );
            }
        }
        sec.footer(SHARED_FOOTER)
    }

    fn host_list(&self, ui: Ui, entries: &[&HostEntry], cx: &Context<'_, Self>) -> gpui::Div {
        let mut c = card(ui);
        for (i, e) in entries.iter().enumerate() {
            if i > 0 {
                c = c.child(divider(ui));
            }
            c = c.child(self.host_row(ui, e, cx));
        }
        c
    }

    /// The banner for [`skipped_hosts`], with a button that saves the list
    /// as it's used, which drops those entries from `settings.json`.
    fn skipped_hosts_banner(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<gpui::Div> {
        let lines = skipped_hosts(&cx.global::<AppSettings>().issues());
        let title = match lines.len() {
            0 => return None,
            1 => "An entry in settings.json was skipped".to_string(),
            n => format!("{n} entries in settings.json were skipped"),
        };
        let remove = button_with(
            "hosts-drop-skipped",
            Some(Icon::Trash),
            "Remove from the file",
            ButtonKind::Normal,
            ui,
            self.act_window(cx, |v, window, cx| {
                // The banner is going: focus waits on the Add button.
                focus::hand_over(&v.focus, focus::Handover::Control("host-add".into()), window, cx);
                // The loaded list already lacks them: saving it writes them out.
                AppSettings::update(cx, |_| {});
            }),
        )
        .aria_label(SharedString::from("Remove the skipped hosts from settings.json"));
        Some(banner(ui, Tone::Warning, title, lines).items_center().child(remove))
    }

    pub(super) fn hosts_page(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let settings = &cx.global::<AppSettings>().file.value.ssh;
        let (discover, open_in, local_echo) = (settings.discover, settings.open_in, settings.local_echo);
        let entries = hosts::current(cx);
        let (added, found): (Vec<&HostEntry>, Vec<&HostEntry>) = entries.iter().partition(|e| !e.discovered);

        let connecting = section(ui, "Connecting")
            .child(row(ui, "Open hosts in").desc("Shift+Enter in the session list opens it the other way").control(segmented(
                "ssh-open-in",
                &[(OpenIn::Window, "New window"), (OpenIn::Tab, "New tab")],
                &open_in,
                ui,
                |v, _, cx| AppSettings::update(cx, |s| s.ssh.open_in = v),
            )))
            .child(
                row(ui, "Show typing before the host echoes it")
                    .desc("Underlined until the host confirms it; Auto: above 30 ms round trip")
                    .control(segmented(
                        "ssh-local-echo",
                        &[(LocalEcho::Auto, "Auto"), (LocalEcho::Always, "Always"), (LocalEcho::Never, "Never")],
                        &local_echo,
                        ui,
                        |v, _, cx| AppSettings::update(cx, |s| s.ssh.local_echo = v),
                    )),
            )
            .footer(
                "Ctrl+Shift+H lists your hosts and their sessions. goatty runs its session daemon on a host so shells survive \
                 disconnects; it asks before copying it there (to ~/.local/share/goatty, no sudo).",
            );

        // Search's "Shared shell config" lands here.
        let setup = kit::focus_target(ui, "Shared shell config", div().child(self.shared_section(ui, cx)));

        let form = card(ui)
            .p(px(16.))
            .gap(px(12.))
            .child(
                div()
                    .flex()
                    .items_end()
                    .gap(px(10.))
                    .child(field(ui, "Host", self.hosts.host.clone()).flex_1())
                    .child(field(ui, "Name to show", self.hosts.name.clone()).w(px(180.)))
                    .child(
                        button_with("host-add", Some(Icon::Plus), "Add", ButtonKind::Primary, ui, self.act(cx, |v, cx| v.add_host(cx)))
                            .h(px(36.)),
                    ),
            )
            .children(self.hosts.error.clone().map(|e| banner(ui, Tone::Danger, e, Vec::new())));
        // "Show" on a problem with `ssh.hosts` lands on the banner (or the
        // form, once it's gone).
        let mut yours = section(ui, "Your hosts").plain();
        yours = match self.skipped_hosts_banner(ui, cx) {
            Some(b) => yours.child(kit::focus_target(ui, "Your hosts", b)).child(form),
            None => yours.child(kit::focus_target(ui, "Your hosts", form)),
        };
        if !added.is_empty() {
            yours = yours.child(self.host_list(ui, &added, cx));
        }

        let mut config = section(ui, "From ~/.ssh/config").child(
            row(ui, "List these hosts too").desc("Every Host entry without wildcards, with the files it includes").control(toggle(
                "ssh-discover",
                discover,
                ui,
                |_, cx| AppSettings::update(cx, |s| s.ssh.discover = !s.ssh.discover),
            )),
        );
        if discover {
            config = if found.is_empty() {
                config.child(kit::empty(ui, Icon::Server, "No hosts found", "~/.ssh/config has no Host entries without wildcards."))
            } else {
                config.children(found.iter().map(|e| self.host_row(ui, e, cx)))
            };
        }
        div().flex().flex_col().gap(px(28.)).child(connecting).child(setup).child(yours).child(config).into_any_element()
    }
}

const SHARED_FOOTER: &str = "Hosts that follow get your prompt, aliases, plugins and their settings, and apply changes \
     themselves; set a value for one host only from the scope picker on the Shell pages. Changes are signed by the goatty \
     computer that made them, and a host only accepts them from devices you trust, so a server can't change this computer's \
     shell.";

/// Short display text for one side of a causal conflict (#382).
fn format_conflict_value(entry: &goatty_config::shared::Entry) -> String {
    match entry.value() {
        None => "default".into(),
        Some(serde_json::Value::Bool(b)) => if *b { "on" } else { "off" }.into(),
        Some(serde_json::Value::Number(n)) => n.to_string(),
        Some(serde_json::Value::String(s)) => truncate_label(s, 28),
        Some(serde_json::Value::Object(m)) => {
            if let Some(cmd) = m.get("command").and_then(serde_json::Value::as_str) {
                truncate_label(cmd, 28)
            } else if let Some(ver) = m.get("version").and_then(serde_json::Value::as_str) {
                ver.to_owned()
            } else {
                truncate_label(&serde_json::Value::Object(m.clone()).to_string(), 28)
            }
        }
        Some(v) => truncate_label(&v.to_string(), 28),
    }
}

fn truncate_label(s: &str, max_chars: usize) -> String {
    if s.chars().count() <= max_chars {
        s.to_owned()
    } else {
        let mut out: String = s.chars().take(max_chars.saturating_sub(1)).collect();
        out.push('…');
        out
    }
}

/// "5 min ago".
fn ago(secs: u64) -> String {
    match secs {
        0..60 => "just now".into(),
        60..3600 => format!("{} min ago", secs / 60),
        3600..86400 => format!("{} h ago", secs / 3600),
        _ => format!("{} days ago", secs / 86400),
    }
}

/// Problems with `ssh.hosts` entries, which loading dropped (a host ssh
/// can't take, one listed twice): the list has no row for them, so they
/// show over it (#149).
fn skipped_hosts(issues: &[Issue]) -> Vec<String> {
    issues.iter().filter(|i| i.concerns("ssh.hosts")).map(|i| i.message.clone()).collect()
}

/// A stable element id for a host.
fn hash(s: &str) -> usize {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    s.hash(&mut h);
    h.finish() as usize
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn new_hosts_are_checked() {
        let existing = [HostEntry { host: "box".into(), label: "box".into(), detail: None, plain: false, discovered: true }];
        assert!(check_new_host(&existing, "pi@10.0.0.5").is_ok());
        assert!(check_new_host(&existing, "box").unwrap_err().contains("already"));
        assert!(check_new_host(&existing, "").is_err());
        assert!(check_new_host(&existing, "a b").is_err());
    }

    #[test]
    fn skipped_hosts_come_from_ssh_hosts_problems() {
        let issues = [
            Issue::new("ssh.hosts.1", "box is listed twice; the first entry counts"),
            Issue::new("ssh.hosts_extra", "not about the list"),
            Issue::new("font.size", "400 is outside 6–48; using 48"),
        ];
        assert_eq!(skipped_hosts(&issues), ["box is listed twice; the first entry counts"]);
        assert!(skipped_hosts(&issues[2..]).is_empty());
    }

    #[test]
    fn conflict_values_format_concisely() {
        let s = goatty_config::shared::KeySigner::from_seed([1; 32]);
        let hlc = goatty_config::shared::Hlc { ms: 1, n: 0 };
        let k = goatty_config::shared::Key::Setting("history.size".into());
        assert_eq!(format_conflict_value(&goatty_config::shared::Entry::new(&k, Some(5000.into()), hlc, &s)), "5000");
        assert_eq!(format_conflict_value(&goatty_config::shared::Entry::new(&k, None, hlc, &s)), "default");
        assert_eq!(format_conflict_value(&goatty_config::shared::Entry::new(&k, Some(true.into()), hlc, &s)), "on");
        let alias = goatty_config::shared::Entry::new(&k, Some(serde_json::json!({"command": "git status"})), hlc, &s);
        assert_eq!(format_conflict_value(&alias), "git status");
    }
}
