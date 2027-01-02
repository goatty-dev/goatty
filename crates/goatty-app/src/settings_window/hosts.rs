//! The settings window's Hosts page (#115): the hosts the command palette
//! offers to connect to. Hosts added here and the choices for hosts from
//! `~/.ssh/config` are client settings (`ssh` in `settings.json`), saved
//! right away. A computer that several hosts lead to has one row, with its
//! connections under it (`crate::routes`).

use std::sync::Arc;

use goatty_config::{Color, HostColor, Issue, LocalEcho, OpenIn, RoutePreference, SshHost, WslSettings, ssh_host_problem};
use gpui::{
    AnyElement, App, Context, Entity, FontWeight, IntoElement, ParentElement, SharedString, Styled, Subscription, div, prelude::*, px,
};

use super::kit::{self, card, divider, field, row, section};
use super::scope::Scope;
use super::{Page, SettingsWindow};
use crate::hosts::{self, HostEntry, HostList, HostRef};
use crate::routes::{self, Computer};
use crate::settings::AppSettings;
use crate::ui::color_picker::{ColorPicker, ColorPickerEvent};
use crate::ui::controls::{ButtonKind, Tone, banner, button_with, icon_button, segmented, toggle, tooltip};
use crate::ui::focus::{self, Ring, Scroller};
use crate::ui::icons::Icon;
use crate::ui::style::{self, radius};
use crate::ui::style::{Ui, text};
use crate::ui::text_input::{TextInput, TextInputEvent};
use crate::workspace::groups;

pub struct HostsPage {
    host: Entity<TextInput>,
    name: Entity<TextInput>,
    /// Why the last Add didn't go through.
    error: Option<String>,
    /// Picks a custom color for the host in `editing` (#257).
    picker: Entity<ColorPicker>,
    /// The host whose color is being edited, under its row.
    pub(super) editing: Option<String>,
    /// A custom color shown but not saved yet (the picker is being dragged).
    pending: Option<(String, Color)>,
    _subs: Vec<Subscription>,
}

impl HostsPage {
    pub fn new(cx: &mut Context<'_, SettingsWindow>) -> Self {
        let host = cx.new(|cx| TextInput::new("user@host, or a name from ~/.ssh/config", "", cx).label("Host"));
        let name = cx.new(|cx| TextInput::new("Optional", "", cx).label("Name"));
        let mut subs =
            vec![cx.observe_global::<HostList>(|_, cx| cx.notify()), cx.observe_global::<crate::wsl::WslList>(|_, cx| cx.notify())];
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
                    crate::host_look::choose_color(&host, Some(HostColor::Custom(c)), cx);
                }
            }
        }));
        // Closing the window right after a change must not lose it.
        subs.push(cx.on_release(|view, cx| view.flush_host_color(cx)));
        Self { host, name, error: None, picker, editing: None, pending: None, _subs: subs }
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
        crate::host_look::choose_color(host, color, cx);
        let shown = Self::host_rgb(host, cx);
        self.hosts.picker.update(cx, |p, cx| p.open(shown, cx));
        cx.notify();
    }

    /// The picker moved to `color`: show it live, and save it once it settles.
    fn host_color_changed(&mut self, color: Color, cx: &mut Context<'_, Self>) {
        let Some(host) = self.hosts.editing.clone() else { return };
        crate::host_look::preview_color(&host, HostColor::Custom(color), cx);
        self.hosts.pending = Some((host, color));
        cx.notify();
    }

    /// Keep a live color change.
    fn flush_host_color(&mut self, cx: &mut App) {
        if let Some((host, color)) = self.hosts.pending.take() {
            // Something else (the group's menu) chose a color since: that one stays.
            if crate::host_look::previewed(&host) == Some(HostColor::Custom(color)) {
                crate::host_look::choose_color(&host, Some(HostColor::Custom(color)), cx);
            }
        }
    }

    /// The round button that shows the color of `host`'s tab group (as the
    /// group names it) and opens its editor; `label` is how the page shows it.
    pub(super) fn host_color_button(&self, ui: Ui, host: &str, label: &str, cx: &Context<'_, Self>) -> AnyElement {
        let open = self.hosts.editing.as_deref() == Some(host);
        let color = crate::workspace::groups::host_color(host, cx.global::<AppSettings>());
        let id: gpui::ElementId = SharedString::from(format!("host-color-{}", hash(host))).into();
        let host = host.to_string();
        let el = div()
            .id(id.clone())
            .role(gpui::Role::Button)
            .aria_label(SharedString::from(format!("Icon and color of {label}")))
            .aria_expanded(open)
            .flex_shrink_0()
            .size(px(22.))
            .rounded(px(radius::pill()))
            .bg(color)
            .cursor_pointer()
            .hover(|s| s.opacity(0.85))
            .tooltip(tooltip(format!("Icon and color of {label}")))
            .on_click(cx.listener(move |v, _, _, cx| v.toggle_host_color(&host, cx)));
        focus::tab(el, &id, ui, Ring::Outer, Scroller::Page).into_any_element()
    }

    /// The theme's colors for `host`, and back to automatic. `at` tells the
    /// controls of several places apart.
    pub(super) fn color_choices(&self, ui: Ui, at: &str, host: &str, cx: &Context<'_, Self>) -> gpui::Div {
        let app = cx.global::<AppSettings>();
        let chosen = groups::chosen_color(host, app);
        let key = format!("{at}-{}", hash(host));
        let swatch = |i: usize, name: &'static str, ansi: u8| {
            let (h, on) = (host.to_string(), chosen == Some(HostColor::Ansi(ansi)));
            let fill = app.colors.ansi[usize::from(ansi) % 16];
            let id: gpui::ElementId = SharedString::from(format!("host-swatch-{key}-{i}")).into();
            let el = div()
                .id(id.clone())
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!("Use {name}")))
                .aria_selected(on)
                .size(px(26.))
                .rounded(px(radius::pill()))
                .flex()
                .items_center()
                .justify_center()
                .bg(gpui::rgb(fill.0))
                .cursor_pointer()
                .hover(|s| s.opacity(0.85))
                // The chosen one carries a check, not a ring (#627).
                .when(on, |d| d.child(Icon::Check.svg().size(px(14.)).text_color(gpui::rgb(style::on_color(fill).0))))
                .tooltip(tooltip(name))
                .on_click(cx.listener(move |v, _, _, cx| v.set_host_color(&h, Some(HostColor::Ansi(ansi)), cx)));
            focus::tab(el, &id, ui, Ring::Outer, Scroller::Page)
        };
        let automatic = {
            let h = host.to_string();
            button_with(
                SharedString::from(format!("host-color-auto-{key}")),
                None,
                "Automatic",
                if chosen.is_none() { ButtonKind::Primary } else { ButtonKind::Normal },
                ui,
                self.act(cx, move |v, cx| v.set_host_color(&h, None, cx)),
            )
        };
        div()
            .flex()
            .items_center()
            .gap(px(8.))
            .flex_wrap()
            .children(HostColor::PALETTE.iter().enumerate().map(|(i, &(name, ansi))| swatch(i, name, ansi)))
            .child(automatic)
    }

    /// Under a host's row while its look is edited: the icons, the theme's
    /// colors, back to automatic, and the picker for any other color.
    pub(super) fn host_color_editor(&self, ui: Ui, host: &str, cx: &Context<'_, Self>) -> AnyElement {
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .px(px(16.))
            .pb(px(14.))
            .child(icon_choices(ui, "row", host))
            .child(self.color_choices(ui, "row", host, cx))
            .child(self.hosts.picker.clone())
            .into_any_element()
    }

    /// The row of a computer that several hosts lead to: which connection it
    /// uses, and the connections themselves under it.
    fn computer_row(&self, ui: Ui, c: &Arc<Computer>, entries: &[HostEntry], cx: &Context<'_, Self>) -> AnyElement {
        let lead = c.lead().host.clone();
        let name = lead.label().to_owned();
        let id = hash(&c.lead().id());
        let detail = hosts::live_detail(&lead).unwrap_or_else(|| format!("{} connections", c.routes.len()));
        let mut options = vec![kit::opt(None, "Automatic").desc(routes::automatic_detail(c))];
        options.extend(c.routes.iter().map(|r| {
            let o = kit::opt(Some(r.id()), r.label());
            match r.network() {
                Some(n) => o.desc(n),
                None => o,
            }
        }));
        let picked = c.routes.iter().find(|r| c.is_picked(r)).map(routes::Route::id);
        let computer = c.clone();
        let choice = self.select(
            &format!("host-route-{id}"),
            &format!("Connection to {}", c.label),
            options,
            &picked,
            cx,
            move |id: Option<String>, _, cx| {
                let route = computer.routes.iter().find(|r| Some(r.id()) == id);
                routes::pick(&computer, route, cx);
            },
        );
        let connect = button_with(("host-connect", id), Some(Icon::Terminal), "Connect", ButtonKind::Normal, ui, move |_, cx| {
            let place = cx.global::<AppSettings>().client.ssh.open_in;
            hosts::open(cx, hosts::OpenRequest { host: lead.clone(), attach: hosts::default_attach(cx), conn: None, place });
        })
        .aria_label(SharedString::from(format!("Connect to {}", c.label)));
        let row = div()
            .flex()
            .items_center()
            .gap(px(14.))
            .min_h(px(60.))
            .px(px(16.))
            .py(px(10.))
            .child(row_icon(ui, crate::host_look::icon(&name, Icon::Server)))
            .child(row_text(ui, c.label.clone(), detail))
            .child(self.host_color_button(ui, &name, &c.label, cx))
            .child(choice)
            .child(connect);
        let editor = (self.hosts.editing.as_deref() == Some(name.as_str())).then(|| self.host_color_editor(ui, &name, cx));
        let mut list = div().flex().flex_col().pl(px(66.)).pr(px(16.)).pb(px(10.));
        for r in &c.routes {
            let entry = match &r.host {
                HostRef::Ssh(h) => entries.iter().find(|e| e.host == *h),
                _ => None,
            };
            let mut detail: Vec<String> = Vec::new();
            detail.extend(entry.and_then(|e| e.detail.clone()));
            detail.extend(r.network().map(str::to_owned));
            if entry.is_some_and(|e| e.discovered) {
                detail.push("~/.ssh/config".into());
            }
            if entry.is_none() {
                detail.push("unpair it in Network".into());
            }
            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(14.))
                    .min_h(px(36.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(text::SMALL)).truncate().child(SharedString::from(r.label())))
                            .child(
                                div()
                                    .text_size(px(text::SMALL))
                                    .text_color(ui.muted)
                                    .truncate()
                                    .child(SharedString::from(detail.join(" · "))),
                            ),
                    )
                    .children(entry.map(|e| self.plain_toggle(ui, e)))
                    .children(entry.filter(|e| !e.discovered).map(|e| self.remove_button(ui, e, cx))),
            );
        }
        div().flex().flex_col().child(row).children(editor).child(list).into_any_element()
    }

    /// Whether `e` is reached with plain SSH.
    fn plain_toggle(&self, ui: Ui, e: &HostEntry) -> AnyElement {
        let (host, discovered, plain) = (e.host.clone(), e.discovered, e.plain);
        div()
            .id(("host-plain-wrap", hash(&e.host)))
            .flex()
            .flex_shrink_0()
            .items_center()
            .gap(px(8.))
            .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child("Plain SSH"))
            .child(
                toggle(("host-plain", hash(&e.host)), plain, ui, move |_, cx| {
                    AppSettings::update(cx, |s| s.ssh.edit(&host, !discovered, |h| h.plain = !plain));
                })
                .aria_label(SharedString::from(format!("Plain SSH for {}", e.host))),
            )
            .tooltip(tooltip("Run ssh in a local session instead of goattyd on the host: nothing gets installed there"))
            .into_any_element()
    }

    /// Takes `e` off the list of added hosts.
    fn remove_button(&self, ui: Ui, e: &HostEntry, cx: &Context<'_, Self>) -> AnyElement {
        let host = e.host.clone();
        icon_button(
            ("host-remove", hash(&e.host)),
            Icon::Trash,
            "Remove from the list",
            ui,
            self.act(cx, move |v, cx| {
                if v.hosts.editing.as_deref() == Some(host.as_str()) {
                    v.hosts.editing = None;
                }
                v.hosts.pending = v.hosts.pending.take().filter(|(h, _)| *h != host);
                let route = format!("ssh:{host}");
                AppSettings::update(cx, |s| {
                    s.ssh.hosts.retain(|h| h.host != host);
                    s.ssh.first_routes.retain(|r| *r != route);
                    s.tabs.set_host_color(&host, None);
                });
            }),
        )
        .into_any_element()
    }

    fn host_row(&self, ui: Ui, e: &HostEntry, cx: &Context<'_, Self>) -> AnyElement {
        let gid = SharedString::from(format!("host-row-{}", hash(&e.host)));
        let mut detail: Vec<String> = Vec::new();
        if e.label != e.host {
            detail.push(e.host.clone());
        }
        detail.extend(e.detail.clone());
        if e.plain {
            detail.push("plain SSH".into());
        }
        let connect = {
            let host = e.host.clone();
            button_with(("host-connect", hash(&e.host)), Some(Icon::Terminal), "Connect", ButtonKind::Normal, ui, move |_, cx| {
                hosts::connect(cx, &host)
            })
        };
        let row = div()
            .id(gid.clone())
            .group(gid.clone())
            .flex()
            .items_center()
            .gap(px(14.))
            .min_h(px(60.))
            .px(px(16.))
            .py(px(10.))
            .child(row_icon(ui, crate::host_look::icon(&e.host, Icon::Server)))
            .child(row_text(ui, e.label.clone(), detail.join(" · ")))
            .child(self.host_color_button(ui, &e.host, &e.label, cx))
            .child(self.plain_toggle(ui, e))
            .child(connect)
            .children((!e.discovered).then(|| self.remove_button(ui, e, cx)));
        let editor = (self.hosts.editing.as_deref() == Some(e.host.as_str())).then(|| self.host_color_editor(ui, &e.host, cx));
        div().flex().flex_col().child(row).children(editor).into_any_element()
    }

    /// A WSL distribution of this computer: a host of its own, with its own
    /// goattyd and shell settings (#452). Configure picks it in "Applies
    /// to" when it syncs; otherwise its settings are changed from a tab there.
    fn wsl_row(&self, ui: Ui, d: &goatty_client::wsl::Distro, cx: &Context<'_, Self>) -> AnyElement {
        // Tab groups are named (and colored) by the distribution.
        let entry = HostEntry { host: d.name.clone(), label: d.name.clone(), detail: None, plain: false, discovered: true };
        let gid = SharedString::from(format!("wsl-row-{}", hash(&d.name)));
        let mut detail = vec![if d.version == 1 { "WSL 1".to_string() } else { "WSL 2".to_string() }];
        if d.default {
            detail.insert(0, "default".into());
        }
        if let Some(live) = hosts::live_detail(&hosts::HostRef::Wsl(d.name.clone())) {
            detail.push(live);
        }
        let configure = self.wsl_scope(&d.name, cx).map(|id| {
            button_with(
                ("wsl-configure", hash(&d.name)),
                Some(Icon::Sliders),
                "Configure",
                ButtonKind::Normal,
                ui,
                self.act(cx, move |v, cx| {
                    v.set_scope(Scope::Host(id.clone()), cx);
                    if v.scope.as_ref() == Some(&Scope::Host(id.clone())) {
                        v.go(Page::Shell, cx);
                    }
                }),
            )
            .aria_label(SharedString::from(format!("Configure the shell in {}", d.name)))
        });
        let open = {
            let name = d.name.clone();
            button_with(("wsl-open", hash(&d.name)), Some(Icon::Terminal), "Open", ButtonKind::Normal, ui, move |_, cx| {
                crate::wsl::connect(cx, &name)
            })
            .aria_label(SharedString::from(format!("Open a tab in {}", d.name)))
        };
        let row = div()
            .id(gid.clone())
            .flex()
            .items_center()
            .gap(px(14.))
            .min_h(px(60.))
            .px(px(16.))
            .py(px(10.))
            .child(row_icon(ui, Icon::Linux))
            .child(row_text(ui, d.name.clone(), detail.join(" · ")))
            .child(self.host_color_button(ui, &entry.host, &entry.label, cx))
            .children(configure)
            .child(open);
        let editor = (self.hosts.editing.as_deref() == Some(d.name.as_str())).then(|| self.host_color_editor(ui, &d.name, cx));
        div().flex().flex_col().child(row).children(editor).into_any_element()
    }

    fn listed_row(&self, ui: Ui, listed: &Listed<'_>, entries: &[HostEntry], cx: &Context<'_, Self>) -> AnyElement {
        match listed {
            Listed::Host(e) => self.host_row(ui, e, cx),
            Listed::Computer(c) => self.computer_row(ui, c, entries, cx),
        }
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
        let (merge, prefer) = (settings.merge_routes, settings.prefer_route);
        let entries = hosts::current(cx);
        let (added, found) = listed(&entries, |e| routes::computer(&HostRef::Ssh(e.host.clone())).filter(|_| !e.plain));
        let weak = cx.entity().downgrade();

        let prefer_options = vec![
            kit::opt(RoutePreference::Paired, "Paired connection").desc("No SSH login; follows the computer between networks"),
            kit::opt(RoutePreference::SshLan, "SSH on the local network").desc("Hosts with a local address"),
            kit::opt(RoutePreference::SshTailscale, "SSH over Tailscale").desc("Hosts with a Tailscale name or address"),
        ];
        let connecting =
            section(ui, "Connecting")
                .child(row(ui, "Show each computer once").desc("Hosts that lead to the same computer become its connections").control(
                    toggle("ssh-merge-routes", merge, ui, |_, cx| AppSettings::update(cx, |s| s.ssh.merge_routes = !s.ssh.merge_routes)),
                ))
                .child(
                    row(ui, "Try first")
                        .desc(if merge {
                            "The other connections follow when it fails; a host's own choice counts before this"
                        } else {
                            "Only when each computer shows once"
                        })
                        .disabled(!merge)
                        .control(self.select("ssh-prefer-route", "Try first", prefer_options, &prefer, cx, move |v, _, cx| {
                            AppSettings::update(cx, |s| s.ssh.prefer_route = v);
                            let _ = weak.update(cx, |_, cx| cx.notify());
                        })),
                )
                .child(row(ui, "Open hosts in").desc("Shift+Enter in the session list opens it the other way").control(segmented(
                    "ssh-open-in",
                    &[(OpenIn::Window, "New window"), (OpenIn::Tab, "New tab")],
                    &open_in,
                    ui,
                    |v, _, cx| AppSettings::update(cx, |s| s.ssh.open_in = v),
                )))
                .child(
                    row(ui, "Show typing before the host echoes it")
                        .desc("Underlined on slow connections until the host confirms it; Auto: above 30 ms round trip")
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
            let mut list = card(ui);
            for (i, l) in added.iter().enumerate() {
                if i > 0 {
                    list = list.child(divider(ui));
                }
                list = list.child(self.listed_row(ui, l, &entries, cx));
            }
            yours = yours.child(list);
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
            config = if !entries.iter().any(|e| e.discovered) {
                config.child(kit::empty(ui, Icon::Server, "No hosts found", "~/.ssh/config has no Host entries without wildcards."))
            } else {
                config.children(found.iter().map(|l| self.listed_row(ui, l, &entries, cx)))
            };
        }
        let distros = crate::wsl::current(cx);
        let wsl = (!distros.is_empty()).then(|| {
            let mut list = card(ui);
            for (i, d) in distros.iter().enumerate() {
                if i > 0 {
                    list = list.child(divider(ui));
                }
                list = list.child(self.wsl_row(ui, d, cx));
            }
            section(ui, "WSL distributions").child(list).footer(
                "Each distribution is a host with its own goattyd and shell settings. Once it syncs, pick it in \"Applies to\" \
                 (or Configure) to change them; otherwise change them from a tab there.",
            )
        });
        let idle = (!distros.is_empty()).then(|| self.wsl_idle_section(ui, cx));
        div().flex().flex_col().gap(px(28.)).child(yours).children(wsl).children(idle).child(config).child(connecting).into_any_element()
    }

    /// When an empty goattyd lets its distribution stop (#568): a host
    /// setting (`wsl` in host.json, shared like the shell settings and
    /// ignored outside WSL), so it follows "Applies to" like any host
    /// section. Editable when that reaches a distribution.
    fn wsl_idle_section(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let editable = self.host_value().is_some() && self.scope_reaches_wsl(cx);
        let sec = section(ui, "Idle distributions").host(self.host_chip(ui, cx));
        let w = self.host_value().map(|h| h.wsl.clone()).unwrap_or_default();
        let release = w.release_when_idle;
        let this = cx.entity().downgrade();
        let minutes = |m: u32| match m {
            1 => "1 minute".to_string(),
            60 => "1 hour".to_string(),
            m => format!("{m} minutes"),
        };
        let mut choices: Vec<u32> = WslSettings::IDLE_CHOICES.to_vec();
        if !choices.contains(&w.idle_minutes) {
            choices.push(w.idle_minutes);
            choices.sort_unstable();
        }
        let options = choices.into_iter().map(|m| kit::opt(m, minutes(m))).collect();
        let why = if self.link_follows(cx) {
            "Pick a distribution or All synced hosts in Applies to"
        } else {
            "Open a tab in a distribution to change this"
        };
        sec.child(
            row(ui, "Let WSL stop an idle distribution")
                .desc(if editable {
                    "Once goattyd there has no tabs and no window connected; the next connect starts it again"
                } else {
                    why
                })
                .disabled(!editable)
                .control(toggle("wsl-release-idle", release, ui, self.host(cx, |h| h.wsl.release_when_idle = !h.wsl.release_when_idle))),
        )
        .child(
            row(ui, "Wait before stopping")
                .desc(if !editable {
                    why
                } else if release {
                    "So closing the last tab and opening a new one doesn't restart WSL"
                } else {
                    "Only when WSL may stop an idle distribution"
                })
                .disabled(!editable || !release)
                .control(self.select("wsl-idle-minutes", "Wait before stopping", options, &w.idle_minutes, cx, move |m: u32, _, cx| {
                    let _ = this.update(cx, |v, cx| v.edit_host(cx, |h| h.wsl.idle_minutes = m));
                })),
        )
        .footer(
            "goatty keeps a distribution running while its goattyd does. A tab keeps it running whatever runs in it, even an \
             idle shell: only an empty goattyd ends, and nothing is closed.",
        )
        .into_any_element()
    }
}

/// A row of the page's lists.
#[derive(Debug, PartialEq)]
enum Listed<'a> {
    Host(&'a HostEntry),
    Computer(Arc<Computer>),
}

/// The rows of "Your hosts" and "From ~/.ssh/config". Each computer once:
/// under "Your hosts" when any of its hosts was added there.
fn listed(entries: &[HostEntry], computer: impl Fn(&HostEntry) -> Option<Arc<Computer>>) -> (Vec<Listed<'_>>, Vec<Listed<'_>>) {
    let (mut added, mut found) = (Vec::new(), Vec::new());
    // The added hosts come first in `entries`, so they decide.
    for e in entries {
        let row = match computer(e) {
            Some(c) => Listed::Computer(c),
            None => Listed::Host(e),
        };
        if added.contains(&row) || found.contains(&row) {
            continue;
        }
        if e.discovered { &mut found } else { &mut added }.push(row);
    }
    (added, found)
}

/// The icons a host can have, the chosen one filled in. Clicking that one
/// again goes back to the usual icon. `at` tells the controls of several
/// places apart.
pub(super) fn icon_choices(ui: Ui, at: &str, host: &str) -> gpui::Div {
    let chosen = crate::host_look::chosen_icon(host);
    let key = hash(host);
    let choice = |name: &'static str, label: &'static str| {
        let on = chosen == Some(name);
        let host = host.to_owned();
        let id: gpui::ElementId = SharedString::from(format!("host-icon-{at}-{key}-{name}")).into();
        let el = div()
            .id(id.clone())
            .role(gpui::Role::Button)
            .aria_label(label)
            .aria_selected(on)
            .size(px(34.))
            .rounded(px(radius::of(radius::CONTROL)))
            .flex()
            .items_center()
            .justify_center()
            .bg(if on { ui.accent_soft } else { ui.control })
            .cursor_pointer()
            .hover(|s| s.opacity(0.85))
            .child(Icon::by_name(name).unwrap_or(Icon::Server).svg().size(px(17.)).text_color(if on { ui.accent_text } else { ui.text }))
            .tooltip(tooltip(label))
            .on_click(move |_, _, cx| crate::host_look::choose_icon(&host, (!on).then_some(name), cx));
        focus::tab(el, &id, ui, Ring::Outer, Scroller::Page)
    };
    div().flex().flex_wrap().gap(px(6.)).children(goatty_net::look::ICONS.iter().map(|(name, label)| choice(name, label)))
}

fn row_icon(ui: Ui, icon: Icon) -> gpui::Div {
    div()
        .flex_shrink_0()
        .size(px(36.))
        .rounded(px(radius::of(10.)))
        .bg(ui.field)
        .flex()
        .items_center()
        .justify_center()
        .child(icon.svg().size(px(17.)).text_color(ui.muted))
}

/// A host's name over one muted line (left out when empty).
fn row_text(ui: Ui, label: String, detail: String) -> gpui::Div {
    div()
        .flex()
        .flex_col()
        .gap(px(2.))
        .flex_1()
        .min_w_0()
        .child(div().text_size(px(text::BODY)).font_weight(FontWeight::MEDIUM).truncate().child(SharedString::from(label)))
        .when(!detail.is_empty(), |d| {
            d.child(div().text_size(px(text::SMALL)).text_color(ui.muted).truncate().child(SharedString::from(detail)))
        })
}

/// Problems with `ssh.hosts` entries, which loading dropped (a host ssh
/// can't take, one listed twice): the list has no row for them, so they
/// show over it (#149).
fn skipped_hosts(issues: &[Issue]) -> Vec<String> {
    issues.iter().filter(|i| i.concerns("ssh.hosts")).map(|i| i.message.clone()).collect()
}

/// A stable element id for a host.
pub(super) fn hash(s: &str) -> usize {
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
    fn a_computer_has_one_row_where_its_first_host_is() {
        let entry = |host: &str, discovered| HostEntry { host: host.into(), label: host.into(), detail: None, plain: false, discovered };
        let entries = [entry("10.0.0.5", false), entry("pi", false), entry("box", true), entry("nas", true)];
        let computer = routes::tests::computer_of(&["10.0.0.5", "box"]);
        let (added, found) =
            listed(&entries, |e| computer.route(&HostRef::Ssh(e.host.clone()).endpoint()).is_some().then(|| computer.clone()));
        assert_eq!(added, [Listed::Computer(computer.clone()), Listed::Host(&entries[1])]);
        assert_eq!(found, [Listed::Host(&entries[3])]);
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
}
