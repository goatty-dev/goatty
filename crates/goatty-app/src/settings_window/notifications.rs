//! The Notifications page (#205): when goatty tells you about what happens
//! in panes (coding agents waiting or done, programs' own notifications),
//! in the window and on the desktop, and about plugin updates.

use goatty_config::NotifyWhen;
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, div, px};

use super::appearance::opts;
use super::kit::{row, section};
use super::search::{self, Hit};
use super::{Page, SettingsWindow, client};
use crate::settings::AppSettings;
use crate::ui::controls::toggle;
use crate::ui::icons::Icon;
use crate::ui::style::Ui;

impl SettingsWindow {
    pub(super) fn notifications_page(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let s = &cx.global::<AppSettings>().file.value;
        let n = &s.notifications;
        let when = || {
            opts(&[
                (NotifyWhen::Background, "When you're not looking", "The pane is in another tab, or goatty isn't focused"),
                (NotifyWhen::Unfocused, "When goatty isn't focused", "Only while you're in another app"),
                (NotifyWhen::Always, "Always", "Also for the pane you're looking at"),
                (NotifyWhen::Never, "Never", "Tabs still show it"),
            ])
        };
        let off = n.in_app == NotifyWhen::Never && n.system == NotifyWhen::Never;
        let in_app =
            section(ui, "In goatty").child(
                row(ui, "Notifications in goatty").desc("A message in the window's corner, with a button to go there").control(
                    self.select("notify-in-app", "Notifications in goatty", when(), &n.in_app, cx, |v, _, cx| {
                        AppSettings::update(cx, |s| s.notifications.in_app = v)
                    }),
                ),
            );
        let desktop = section(ui, "On the desktop").child(
            row(ui, "Desktop notifications").desc("Your system's notifications; clicking one shows the pane").control(self.select(
                "notify-system",
                "Desktop notifications",
                when(),
                &n.system,
                cx,
                |v, _, cx| AppSettings::update(cx, |s| s.notifications.system = v),
            )),
        );
        let events = section(ui, "Events")
            .desc("What goatty tells you about")
            .child(
                row(ui, "A coding agent waits for you")
                    .desc(if off { "Notifications are off" } else { "It asks for permission, an answer or a sign-in" })
                    .disabled(off)
                    .control(toggle(
                        "notify-agent-waiting",
                        n.agent_waiting,
                        ui,
                        client(|s| s.notifications.agent_waiting = !s.notifications.agent_waiting),
                    )),
            )
            .child(
                row(ui, "A coding agent finishes")
                    .desc(if off { "Notifications are off" } else { "Its task is done, or it failed" })
                    .disabled(off)
                    .control(toggle(
                        "notify-agent-done",
                        n.agent_done,
                        ui,
                        client(|s| s.notifications.agent_done = !s.notifications.agent_done),
                    )),
            )
            .child(
                row(ui, "A program asks to notify you")
                    .desc(if off { "Notifications are off" } else { "Programs that send notifications (OSC 9, OSC 777)" })
                    .disabled(off)
                    .control(toggle("notify-programs", n.programs, ui, client(|s| s.notifications.programs = !s.notifications.programs))),
            )
            .footer(
                "Agents that report their state show it on their tab: a spinner while they work, a badge while they wait for you. \
                 Claude Code, Codex, OpenCode and Antigravity do it on their own.",
            );
        let releases = search::INDEX.iter().find(|e| e.page == Page::About && e.label == "New releases");
        let updates = section(ui, "Updates")
            .child(
                row(ui, "Tell me about plugin updates")
                    .desc("Checks the active tab's host every few hours; nothing installs without a click")
                    .control(toggle("plugins-notify-updates", s.plugins.notify_updates, ui, |_, cx| {
                        AppSettings::update(cx, |s| s.plugins.notify_updates = !s.plugins.notify_updates);
                    })),
            )
            .when_some_child(releases, |e| {
                row(ui, "New releases of goatty")
                    .icon(Icon::Info)
                    .desc("Whether goatty looks for them, on the About page")
                    .on_click("notify-releases", cx.listener(move |v, _, _, cx| v.open_hit(&Hit::Setting(e), cx)))
                    .into_any_element()
            });
        div().flex().flex_col().gap(px(28.)).child(in_app).child(desktop).child(events).child(updates).into_any_element()
    }
}
