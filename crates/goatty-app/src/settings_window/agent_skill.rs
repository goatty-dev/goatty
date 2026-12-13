//! goatty's coding-agent skill (`goatty_shell::agent_skills`) on the Plugins
//! page: a card under the installed plugins says what it's for (an agent
//! writes plugins, scripts, aliases and snippets for you, and they sync to
//! your other hosts) and opens a dialog with one row per coding agent on
//! the host, each with an Install, Update or Remove button. The files are
//! the agents' own skills folders on that machine; only these buttons write
//! them, and a `goatty/SKILL.md` goatty didn't write is never replaced.

use goatty_shell::agent_skills::{Action, Entry, HostStatus, State, Target};
use gpui::{
    AnyElement, Context, Div, FocusHandle, FontWeight, IntoElement, MouseButton, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px,
};

use super::SettingsWindow;
use super::kit::{self, card, modal};
use crate::toast::{self, Toast};
use crate::ui::controls::{ButtonKind, Tone, badge, button};
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, radius, text};

/// The card's title (also its search entry and the dialog's title).
pub const LABEL: &str = "Coding agent skill";

pub struct SkillState {
    pub status: Option<HostStatus>,
    loading: bool,
    /// The agent being changed right now.
    busy: Option<Target>,
    /// Asking the host failed.
    error: Option<String>,
    /// Installing or removing failed (shown in the dialog).
    action_error: Option<String>,
    /// The dialog is open.
    pub dialog: bool,
    pub(super) modal_focus: FocusHandle,
    /// Where focus goes back to when the dialog closes.
    opener: Option<FocusHandle>,
    pub(super) restore: Option<FocusHandle>,
    /// Numbers requests: a reply for another host (or an older request) is dropped.
    request: u64,
}

impl SkillState {
    pub fn new(cx: &mut Context<'_, SettingsWindow>) -> Self {
        Self {
            status: None,
            loading: false,
            busy: None,
            error: None,
            action_error: None,
            dialog: false,
            modal_focus: cx.focus_handle(),
            opener: None,
            restore: None,
            request: 0,
        }
    }

    /// Forget what the host said (another host).
    pub fn reset(&mut self) {
        self.status = None;
        self.error = None;
        self.action_error = None;
        self.loading = false;
        self.busy = None;
        self.dialog = false;
        self.request += 1;
    }

    /// The agents the skill is installed for.
    fn installed(&self) -> usize {
        self.status.as_ref().map_or(0, |s| s.entries.iter().filter(|e| matches!(e.state, State::On | State::Outdated)).count())
    }
}

/// The agents worth a row: the ones set up on the host, the ones that have
/// the skill, and the shared `.agents` folder many agents read.
fn shown(s: &HostStatus) -> Vec<&Entry> {
    s.entries.iter().filter(|e| e.detected || e.target == Target::Agents || e.state != State::Off).collect()
}

impl SettingsWindow {
    /// Ask the host where the skill is installed.
    pub fn load_agent_skill(&mut self, cx: &mut Context<'_, Self>) {
        self.agent_skill_request(Action::Status, None, cx);
    }

    fn agent_skill_request(&mut self, action: Action, target: Option<Target>, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        let s = &mut self.agent_skill;
        if s.busy.is_some() || (action == Action::Status && s.loading) {
            return;
        }
        if action == Action::Status {
            s.loading = true;
        } else {
            s.busy = target;
            s.action_error = None;
        }
        s.request += 1;
        let request = s.request;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let label = link.label();
            let result = cx.background_executor().spawn(async move { link.agent_skills(action, target) }).await;
            let _ = this.update(cx, |v, cx| {
                let s = &mut v.agent_skill;
                if s.request != request {
                    return;
                }
                s.loading = false;
                s.busy = None;
                match result {
                    Ok(status) => {
                        if let Some(t) = target {
                            let file = status.entries.iter().find(|e| e.target == t).map(|e| e.file.clone()).unwrap_or_default();
                            let toast = match action {
                                Action::Install => Toast::success(format!("{} has goatty's skill", t.name()))
                                    .body(format!("Installed {file} on {label}. It's read when {} starts next.", t.name())),
                                _ => {
                                    Toast::success(format!("Removed goatty's skill from {}", t.name())).body(format!("{file} on {label}."))
                                }
                            };
                            toast::show(cx, toast.key("shell.agent-skill"));
                        }
                        s.status = Some(status);
                        s.error = None;
                    }
                    Err(err) => {
                        let msg = format!("{err:#}");
                        // A goattyd from before the skill dialog doesn't know the request.
                        let msg = if msg.contains("unknown variant") {
                            format!("goattyd on {label} is too old for this; update it, or run goattyd agent-skill install there")
                        } else {
                            msg
                        };
                        if target.is_some() {
                            s.action_error = Some(msg);
                            // The file may have changed under us: show what it has.
                            v.load_agent_skill(cx);
                        } else {
                            s.error = Some(msg);
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    pub(super) fn agent_skill_modal_open(&self) -> bool {
        self.agent_skill.dialog
    }

    fn open_agent_skill_dialog(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.agent_skill.opener = window.focused(cx);
        self.agent_skill.action_error = None;
        window.focus(&self.agent_skill.modal_focus, cx);
        self.agent_skill.dialog = true;
        // What the files have now: they may have changed since the page loaded.
        self.load_agent_skill(cx);
        cx.notify();
    }

    pub(super) fn close_agent_skill_dialog(&mut self, cx: &mut Context<'_, Self>) {
        if !self.agent_skill.dialog {
            return;
        }
        self.agent_skill.dialog = false;
        self.agent_skill.action_error = None;
        self.agent_skill.restore = Some(self.agent_skill.opener.take().unwrap_or_else(|| self.focus.clone()));
        cx.notify();
    }

    /// The card on the Plugins page, under the installed plugins.
    pub(super) fn agent_skill_card(&self, ui: Ui, cx: &Context<'_, Self>) -> Div {
        let n = self.agent_skill.installed();
        let this = cx.entity().downgrade();
        let open = button(
            "agent-skill-open",
            if n > 0 { "Manage" } else { "Set up" },
            if n > 0 { ButtonKind::Normal } else { ButtonKind::Primary },
            ui,
            move |window, cx| {
                let _ = this.update(cx, |v, cx| v.open_agent_skill_dialog(window, cx));
            },
        );
        card(ui)
            .p(px(16.))
            .flex_row()
            .items_center()
            .gap(px(14.))
            .child(
                div()
                    .flex_shrink_0()
                    .size(px(40.))
                    .rounded(px(radius::of(12.)))
                    .bg(ui.accent_soft)
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(Icon::Bot.svg().size(px(20.)).text_color(ui.accent_text)),
            )
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(3.))
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(div().text_size(px(text::BODY)).font_weight(FontWeight::SEMIBOLD).child("Let your coding agent write your tools"))
                            .when(n > 0, |d| {
                                d.child(badge(if n == 1 { "On for 1 agent".to_string() } else { format!("On for {n} agents") }, Tone::Success, ui))
                            }),
                    )
                    .child(
                        div().text_size(px(text::SMALL)).text_color(ui.muted).child(
                            "Install goatty's skill and Claude Code, Codex, Cursor and others can create any plugin, script, alias or snippet you ask for. What they make syncs to your other hosts.",
                        ),
                    ),
            )
            .child(open)
    }

    /// The dialog: one row per coding agent on the host, where to install the skill.
    pub(super) fn agent_skill_modal(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        if !self.agent_skill.dialog {
            return None;
        }
        let k = &self.agent_skill;
        let host = self.host_label();
        let mut rows = div().flex().flex_col().gap(px(2.));
        match (&k.status, &k.error) {
            (Some(s), _) => {
                for e in shown(s) {
                    rows = rows.child(self.agent_skill_row(ui, e, cx));
                }
            }
            (None, Some(err)) => {
                rows = rows.child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(err.clone())));
            }
            (None, None) => {
                rows = rows.child(div().text_size(px(text::SMALL)).text_color(ui.muted).child("Looking for coding agents…"));
            }
        }
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(div().text_size(px(text::BODY)).text_color(ui.text).child(SharedString::from(format!(
                "Pick where to install it on {host}. Your coding agent then knows how to create plugins, scripts, aliases, snippets and shortcuts for goatty, and run dev servers in visible panes. Plugins it makes can sync to your other hosts."
            ))))
            .child(div().rounded(px(radius::of(radius::CONTROL))).bg(ui.inset).p(px(6.)).child(rows))
            .when_some(k.action_error.clone(), |d, err| {
                d.child(crate::ui::controls::banner(ui, Tone::Danger, "Couldn't change the skill", err.lines().map(str::to_owned).collect()))
            });
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(kit::hint(ui, "Other folder: goattyd agent-skill install --dir <folder>").mr(px(8.)))
            .child(button("agent-skill-done", "Done", ButtonKind::Primary, ui, self.act(cx, |v, cx| v.close_agent_skill_dialog(cx))));
        Some(
            modal(ui, "agent-skill-modal", LABEL, body, footer)
                .track_focus(&self.agent_skill.modal_focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| v.close_agent_skill_dialog(cx)))
                .into_any_element(),
        )
    }

    fn agent_skill_row(&self, ui: Ui, e: &Entry, cx: &Context<'_, Self>) -> AnyElement {
        let busy = self.agent_skill.busy == Some(e.target);
        let any_busy = self.agent_skill.busy.is_some();
        let (state_badge, desc): (Option<Div>, String) = match e.state {
            State::Off => (None, if e.detected { e.file.clone() } else { format!("Not found on this host · {}", e.file) }),
            State::On => (Some(badge("Installed", Tone::Success, ui)), e.file.clone()),
            State::Outdated => (Some(badge("Outdated", Tone::Warning, ui)), format!("An older goatty wrote {}", e.file)),
            State::Custom => (Some(badge("Your own file", Tone::Neutral, ui)), format!("{} isn't goatty's; it stays as it is", e.file)),
        };
        let desc = match &e.note {
            Some(n) if e.state == State::Off => format!("{desc} · {n}"),
            _ => desc,
        };
        let (label, kind, action) = match e.state {
            State::Off => ("Install", ButtonKind::Normal, Action::Install),
            State::Outdated => ("Update", ButtonKind::Normal, Action::Install),
            State::On => ("Remove", ButtonKind::Ghost, Action::Remove),
            State::Custom => ("Install", ButtonKind::Normal, Action::Install),
        };
        let blocked = e.state == State::Custom;
        let target = e.target;
        let this = cx.entity().downgrade();
        let id = format!("agent-skill-{}", e.id);
        let control = button(SharedString::from(id), if busy { "Working…" } else { label }, kind, ui, move |_, cx| {
            if !blocked && !any_busy {
                let _ = this.update(cx, |v, cx| v.agent_skill_request(action, Some(target), cx));
            }
        })
        .when(blocked || (any_busy && !busy), |b| b.opacity(0.5));
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(10.))
            .py(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(8.))
                            .child(
                                div().text_size(px(text::LABEL)).font_weight(FontWeight::MEDIUM).child(SharedString::from(e.name.clone())),
                            )
                            .children(state_badge),
                    )
                    .child(div().text_size(px(text::SMALL)).text_color(ui.muted).truncate().child(SharedString::from(desc))),
            )
            .child(control)
            .into_any_element()
    }
}
