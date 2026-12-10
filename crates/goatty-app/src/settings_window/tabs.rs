//! The Tabs & panes page: what comes back when goatty starts, how tabs and
//! panes behave, and what comes back after a reboot. How tabs look is on
//! Appearance.
//!
//! "After a reboot" (`restore` in host.json, #344) is a host section on a
//! page for this computer: its heading names the host it applies to
//! ([`SettingsWindow::host_chip`]), and its edits go into the host draft
//! and the apply bar like a host page's.

use goatty_config::{OnLaunch, PaneSettings, TabActivity};
use gpui::{AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, px};

use super::appearance::opts;
use super::kit::{self, row, section};
use super::{Page, SettingsWindow, client};
use crate::settings::AppSettings;
use crate::ui::controls::{Tone, banner, slider, toggle};
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, text};

impl SettingsWindow {
    pub(super) fn tabs_page(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let s = &cx.global::<AppSettings>().file.value;
        let dim = s.panes.dim_inactive;
        let startup = section(ui, "When goatty starts")
            .child(row(ui, "What opens").desc("Sessions keep running when you close a window").control(self.select(
                "on-launch",
                "When goatty starts",
                opts(&[
                    (OnLaunch::Reattach, "Restore every window", "Each window comes back with the workspaces it showed on every host"),
                    (
                        OnLaunch::ReattachLocal,
                        "Restore this computer's tabs",
                        "This computer's last workspace; other hosts' wait until you connect",
                    ),
                    (OnLaunch::New, "Start a new session", "A new window on the last workspace, with a fresh tab"),
                ]),
                &s.workspace.on_launch,
                cx,
                |v, _, cx| AppSettings::update(cx, |s| s.workspace.on_launch = v),
            )))
            .footer(
                "A workspace is a set of tabs a host keeps for every window that shows it; make more with \"New workspace\" in the \
                 command palette or the + menu. Reconnecting to other hosts may ask for SSH passwords. The --new, --attach and --ssh \
                 command-line flags still win.",
            );
        let tabs = section(ui, "Tabs")
            .child(row(ui, "Switch tabs with the mouse wheel").desc("Scroll over the tabs to go to the next or previous one").control(
                toggle(
                    "tabs-scroll-to-switch",
                    s.tabs.scroll_to_switch,
                    ui,
                    client(|s| s.tabs.scroll_to_switch = !s.tabs.scroll_to_switch),
                ),
            ))
            .child(row(ui, "Mark tabs that ring the bell").desc("A bell on a background tab whose program rang it").control(toggle(
                "tabs-mark-bell",
                s.tabs.mark_bell,
                ui,
                client(|s| s.tabs.mark_bell = !s.tabs.mark_bell),
            )))
            .child(row(ui, "Mark tabs with activity").desc("A dot on a background tab until you look at it").control(self.select(
                "tabs-mark-activity",
                "Mark tabs with activity",
                opts(&[
                    (TabActivity::Finished, "When a command finishes", "Red when it failed. Needs shell integration"),
                    (TabActivity::Output, "On any output", "Also finished commands; progress bars and clocks count too"),
                    (TabActivity::Off, "Never", "Only the bell, if that's on"),
                ]),
                &s.tabs.mark_activity,
                cx,
                |v, _, cx| AppSettings::update(cx, |s| s.tabs.mark_activity = v),
            )))
            .footer("Double-click a tab to rename it, middle-click to close it, right-click for more, drag to move it.");
        let max = PaneSettings::MAX_DIM;
        let (f_min, f_max) = (PaneSettings::MIN_FLOATING_SIZE, PaneSettings::MAX_FLOATING_SIZE);
        let (fw, fh) = (s.panes.floating_width, s.panes.floating_height);
        let panes = section(ui, "Panes")
            .child(
                row(ui, "Fade inactive panes").desc("How much the panes you're not typing in fade").control(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(slider("panes-dim", dim / max, ui, move |t, done, _, cx| {
                            let v = ((t * max * 20.0).round() / 20.0).clamp(0.0, max);
                            if done {
                                AppSettings::update(cx, |s| s.panes.dim_inactive = v);
                            } else if cx.global::<AppSettings>().file.value.panes.dim_inactive != v {
                                AppSettings::preview(cx, |s| s.panes.dim_inactive = v);
                            }
                        }))
                        .child(
                            div()
                                .w(px(40.))
                                .text_size(px(text::LABEL))
                                .font_weight(FontWeight::MEDIUM)
                                .child(SharedString::from(format!("{:.0} %", dim * 100.0))),
                        ),
                ),
            )
            .child(
                row(ui, "Floating pane width").desc("Or drag a floating pane's edges — your last size is remembered").control(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(slider("panes-floating-width", (fw - f_min) / (f_max - f_min), ui, move |t, done, _, cx| {
                            let v = ((f_min + t * (f_max - f_min)) * 100.0).round() / 100.0;
                            let v = v.clamp(f_min, f_max);
                            if done {
                                AppSettings::update(cx, |s| s.panes.floating_width = v);
                            } else if cx.global::<AppSettings>().file.value.panes.floating_width != v {
                                AppSettings::preview(cx, |s| s.panes.floating_width = v);
                            }
                        }))
                        .child(
                            div()
                                .w(px(40.))
                                .text_size(px(text::LABEL))
                                .font_weight(FontWeight::MEDIUM)
                                .child(SharedString::from(format!("{:.0} %", fw * 100.0))),
                        ),
                ),
            )
            .child(
                row(ui, "Floating pane height").desc("Height of new floating panes as a share of the window").control(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(12.))
                        .child(slider("panes-floating-height", (fh - f_min) / (f_max - f_min), ui, move |t, done, _, cx| {
                            let v = ((f_min + t * (f_max - f_min)) * 100.0).round() / 100.0;
                            let v = v.clamp(f_min, f_max);
                            if done {
                                AppSettings::update(cx, |s| s.panes.floating_height = v);
                            } else if cx.global::<AppSettings>().file.value.panes.floating_height != v {
                                AppSettings::preview(cx, |s| s.panes.floating_height = v);
                            }
                        }))
                        .child(
                            div()
                                .w(px(40.))
                                .text_size(px(text::LABEL))
                                .font_weight(FontWeight::MEDIUM)
                                .child(SharedString::from(format!("{:.0} %", fh * 100.0))),
                        ),
                ),
            )
            .child(
                row(ui, "Ask before closing a running program")
                    .desc("When a pane still runs something besides its shell: a build, an editor, ssh")
                    .control(toggle(
                        "panes-confirm-close",
                        s.panes.confirm_close,
                        ui,
                        client(|s| s.panes.confirm_close = !s.panes.confirm_close),
                    )),
            )
            .child(
                row(ui, "Split, float and move between panes")
                    .desc({
                        let k = |a| crate::ui::context_menu::shortcut_or(a, "unbound", cx);
                        format!(
                            "{} splits right, {} down, {} toggles floating panes, {} moves left",
                            k("split_right"),
                            k("split_down"),
                            k("toggle_floating_panes"),
                            k("focus_pane_left")
                        )
                    })
                    .icon(Icon::Keyboard)
                    .on_click("panes-shortcuts", self.listener_go(cx, Page::Keyboard)),
            );
        div().flex().flex_col().gap(px(28.)).child(startup).child(tabs).child(panes).child(self.restore_section(ui, cx)).into_any_element()
    }

    /// After a reboot: reopening tabs, resuming coding agents and their
    /// hooks. Host settings, on the active tab's host (or the scope, #313).
    fn restore_section(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let sec = section(ui, "After a reboot").host(self.host_chip(ui, cx));
        let Some(h) = self.host_value() else {
            return match &self.host_error {
                Some(e) => sec.child(div().p(px(12.)).child(banner(
                    ui,
                    Tone::Danger,
                    format!("Couldn't load the settings of {}", self.host_label()),
                    vec![e.clone()],
                ))),
                None => sec.child(kit::empty(ui, Icon::Loader, "Loading…", format!("Asking {} for its settings", self.host_label()))),
            }
            .into_any_element();
        };
        let r = &h.restore;
        let back = r.sessions;
        sec.child(
            row(ui, "Reopen tabs").desc("When a reboot or crash ended the shells, each tab comes back in its folder").control(toggle(
                "restore-sessions",
                back,
                ui,
                self.host(cx, |h| h.restore.sessions = !h.restore.sessions),
            )),
        )
        .child(
            row(ui, "Resume coding agents")
                .desc(if back {
                    "Claude Code, Codex, OpenCode, Copilot and Antigravity continue their conversation"
                } else {
                    "Only when tabs reopen"
                })
                .disabled(!back)
                .control(toggle("restore-agents", r.agents && back, ui, self.host(cx, |h| h.restore.agents = !h.restore.agents))),
        )
        .child(
            row(ui, "Programs to start again")
                .desc(if back {
                    "With the arguments they had. Anything else isn't started again. Enter saves"
                } else {
                    "Only when tabs reopen"
                })
                .disabled(!back)
                .below(self.restore_programs.clone()),
        )
        .children(self.agent_hook_rows(ui, back && r.agents, cx))
        .footer("A restart of goattyd keeps the shells and what runs in them; this is for when they ended.")
        .into_any_element()
    }
}

/// The "Programs to start again" field: names split at commas and spaces.
pub(super) fn parse_programs(text: &str) -> Vec<String> {
    text.split(|c: char| c == ',' || c.is_whitespace()).filter(|p| !p.is_empty()).map(String::from).collect()
}
