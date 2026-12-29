//! The Troubleshooting page (#40): a summary on top, problems in the
//! settings files (`problems.rs`), and what the connected host's shell
//! really loads. goatty starts a managed shell the way a session would and asks
//! it (`goatty_shell::setup::Status`, the same report as `goattyd shell
//! status`): each feature and where it came from, the startup time, what
//! the startup printed to stderr, the user's own startup files. Missing
//! tools can be installed from here.

use std::time::Instant;

use goatty_shell::setup::{FeatureState, Status, ToolLocation, helper_use, size};
use gpui::{AnyElement, ClipboardItem, Context, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px};

use super::kit::{self, card, row, section};
use super::{Page, SettingsWindow};
use crate::shell_setup::{self, Progress, Step};
use crate::ui::controls::{ButtonKind, Tone, badge, banner, button, button_with};
use crate::ui::focus;
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, radius, text};

#[derive(Default)]
pub struct DiagPage {
    pub status: Option<Status>,
    pub loading: bool,
    pub error: Option<String>,
    /// An install started here.
    pub progress: Option<Progress>,
}

impl SettingsWindow {
    /// Ask the host's shell again (starts a shell there).
    pub fn load_diagnostics(&mut self, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else {
            self.diag.error = Some("This window isn't connected to a goatty host.".into());
            return;
        };
        if self.diag.loading {
            return;
        }
        self.diag.loading = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { link.shell_status() }).await;
            let _ = this.update(cx, |view, cx| {
                view.diag.loading = false;
                match result {
                    Ok(s) => {
                        view.diag.status = Some(s);
                        view.diag.error = None;
                    }
                    Err(e) => view.diag.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Install `ids` (built-in tools), showing progress here, then check again.
    pub fn diag_install(&mut self, ids: Vec<String>, cx: &mut Context<'_, Self>) {
        let (Some(link), Some(status)) = (self.link.clone(), self.diag.status.as_ref()) else { return };
        if self.diag.progress.as_ref().is_some_and(|p| !p.finished) {
            return;
        }
        let progress = Progress::new(status.tools.iter().filter(|t| ids.contains(&t.id)));
        self.diag.progress = Some(progress.clone());
        cx.notify();
        let this = cx.entity().downgrade();
        cx.spawn(async move |_, cx| {
            let report = {
                let this = this.clone();
                move |p: &Progress, cx: &mut gpui::App| {
                    let _ = this.update(cx, |v, cx| {
                        v.diag.progress = Some(p.clone());
                        cx.notify();
                    });
                }
            };
            shell_setup::install(link, progress, cx, report).await;
            let _ = this.update(cx, |v, cx| v.load_diagnostics(cx));
        })
        .detach();
    }

    pub(super) fn troubleshooting(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let mut page = div().flex().flex_col().gap(px(28.));
        let recheck = button_with(
            "diag-recheck",
            Some(Icon::Refresh),
            if self.diag.loading { "Checking…" } else { "Check again" },
            ButtonKind::Ghost,
            ui,
            self.act(cx, |v, cx| v.load_diagnostics(cx)),
        );
        // Search's "Problems in the settings" lands here.
        let problems = kit::focus_target(ui, "Problems in the settings", div().child(self.problems_section(ui, cx)));
        let Some(s) = &self.diag.status else {
            // The settings files' problems don't wait for the shell.
            page = match &self.diag.error {
                Some(e) => {
                    page.child(banner(ui, Tone::Danger, "Couldn't check the shell", vec![e.clone()])).child(div().flex().child(recheck))
                }
                None => page.child(card(ui).child(kit::empty(
                    ui,
                    Icon::Loader,
                    "Starting a shell to check it…",
                    "goatty starts your shell the way a new tab does and asks what it loaded.",
                ))),
            };
            return page.child(problems).children(self.overrides_section(ui, None, cx)).into_any_element();
        };
        if let Some(e) = &self.diag.error {
            page = page.child(banner(ui, Tone::Danger, "Couldn't check the shell again", vec![e.clone()]));
        }
        page = page.child(self.diag_summary(ui, s, cx));
        if let Some(p) = &self.diag.progress {
            page = page.child(progress_card(ui, p));
        }
        page = page.child(problems);
        page = page.child(self.diag_shell(ui, s, recheck, cx));
        if let Some(st) = &s.startup {
            page = page.child(self.diag_features(ui, s, st, cx));
            if !st.stderr.is_empty() {
                page = page.child(
                    section(ui, "Startup errors")
                        .desc("What the shell printed while starting: usually a line in one of your startup files")
                        .action(self.copy_button(ui, "diag-copy-errors", "Copy", st.stderr.clone(), cx))
                        .child(mono_block(ui, &st.stderr, cx)),
                );
            }
        }
        page.children(self.overrides_section(ui, Some(s), cx)).into_any_element()
    }

    /// `GOATTY_*` variables and `goatty -o` replacing settings: this
    /// computer's (for this run) and goattyd's on the host.
    fn overrides_section(&self, ui: Ui, s: Option<&Status>, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let app = cx.global::<crate::settings::AppSettings>();
        let mut client: Vec<String> = app.env_overrides.iter().map(|v| v.to_string()).collect();
        client.extend(app.run_options.keys().map(|k| format!("--option {k}")));
        let host = s.map_or(&[][..], |s| s.env_overrides.as_slice());
        if client.is_empty() && host.is_empty() {
            return None;
        }
        let mut sec = section(ui, "Overrides").desc("Environment variables and options that replace settings");
        if !client.is_empty() {
            sec = sec.child(row(ui, "Overridden for this run").icon(Icon::Info).desc(client.join(", ")));
        }
        if !host.is_empty() {
            sec = sec.child(row(ui, "Overridden by goattyd's environment").icon(Icon::Info).desc(host.join(", ")));
        }
        Some(sec.into_any_element())
    }

    /// One banner saying how things are, with the fix when there is one.
    fn diag_summary(&self, ui: Ui, s: &Status, cx: &Context<'_, Self>) -> AnyElement {
        let host = if self.link.as_ref().is_some_and(|l| l.is_local()) { "this computer".to_string() } else { self.host_label() };
        if let Some(r) = s.requirement.as_ref().filter(|r| r.required) {
            let mut lines = vec![r.why.clone()];
            lines.extend(r.command.as_ref().map(|c| format!("Install it with: {c}")));
            return banner(ui, Tone::Warning, r.title.clone(), lines).into_any_element();
        }
        if let Some(why) = &s.unmanaged {
            return banner(ui, Tone::Neutral, format!("{} starts as is", s.program), vec![why.clone()]).into_any_element();
        }
        let Some(st) = &s.startup else {
            return banner(
                ui,
                Tone::Danger,
                "The shell didn't finish starting",
                vec![s.startup_error.clone().unwrap_or_default(), "Below: what goattyd finds on its own PATH.".into()],
            )
            .into_any_element();
        };
        let offer: Vec<_> = s.offer().collect();
        let updates: Vec<_> = s.updates().collect();
        let mut todo: Vec<_> = offer.clone();
        for u in &updates {
            if !todo.iter().any(|t| t.id == u.id) {
                todo.push(*u);
            }
        }
        let missing = st.features.iter().filter(|f| f.state == FeatureState::Missing && f.is_tool()).count();
        let outdated = st.features.iter().filter(|f| s.tool(&f.id).is_some_and(|t| t.outdated().is_some())).count();
        let installing = self.diag.progress.as_ref().is_some_and(|p| !p.finished);
        let settings = self.problem_count(cx);
        let shell = usize::from(!st.stderr.is_empty()) + missing + outdated;
        let (tone, title) = if settings > 0 && shell > 0 {
            (Tone::Warning, format!("{} problems", settings + shell))
        } else if settings > 0 {
            (
                Tone::Warning,
                if settings == 1 { "1 setting couldn't be used".to_string() } else { format!("{settings} settings couldn't be used") },
            )
        } else if !st.stderr.is_empty() {
            (Tone::Warning, "The shell printed errors while starting".to_string())
        } else if missing > 0 {
            (Tone::Warning, if missing == 1 { "1 tool isn't installed".to_string() } else { format!("{missing} tools aren't installed") })
        } else if outdated > 0 {
            (
                Tone::Warning,
                if outdated == 1 { "1 managed tool is outdated".to_string() } else { format!("{outdated} managed tools are outdated") },
            )
        } else {
            (Tone::Success, "Everything works".to_string())
        };
        let line = format!("Started in {} ms on {host}, measured just now.", st.ms);
        let mut b = div().flex().flex_col().gap(px(10.)).child(banner(ui, tone, title, vec![line]));
        if !todo.is_empty() && !installing {
            let ids: Vec<String> = todo.iter().map(|t| t.id.clone()).collect();
            let bytes: u64 = todo.iter().map(|t| t.download).sum();
            let names: Vec<&str> = todo.iter().map(|t| t.name.as_str()).collect();
            let verb = match (!offer.is_empty(), !updates.is_empty()) {
                (true, true) => "Install & update",
                (false, true) => "Update",
                _ => "Install",
            };
            b = b.child(
                div().flex().items_center().gap(px(10.)).px(px(4.)).child(
                    button_with(
                        "diag-install-all",
                        Some(Icon::Download),
                        format!("{verb} {} ({})", shell_setup::names(&names), size(bytes)),
                        ButtonKind::Primary,
                        ui,
                        self.act_window(cx, move |v, window, cx| {
                            focus::hand_over(&v.focus, focus::Handover::Control("diag-recheck".into()), window, cx);
                            v.diag_install(ids.clone(), cx);
                        }),
                    )
                    .when(installing, |d| d.opacity(0.5)),
                ),
            );
        }
        b.into_any_element()
    }

    fn diag_shell(&self, ui: Ui, s: &Status, recheck: gpui::Stateful<gpui::Div>, cx: &Context<'_, Self>) -> AnyElement {
        let value =
            |t: String| div().max_w(px(360.)).truncate().text_size(px(text::LABEL)).text_color(ui.muted).child(SharedString::from(t));
        let mut sec = section(ui, "Shell")
            .action(div().flex().gap(px(4.)).child(self.copy_button(ui, "diag-copy", "Copy report", report(s), cx)).child(recheck))
            .child(row(ui, "Program").control(value(s.program.clone())));
        if s.managed {
            sec = sec.child(
                row(ui, "Configuration")
                    .desc(s.config_dir.clone())
                    .control(value(s.generation.map_or("Not built yet".into(), |g| format!("Generation {g}")))),
            );
            if let Some(st) = &s.startup {
                sec = sec.child(
                    row(ui, "Startup time").desc("A login shell, from start to the first prompt").control(value(format!("{} ms", st.ms))),
                );
            }
            for f in &s.user_files {
                let (label, tone) = match (f.exists, f.sourced) {
                    (false, _) => ("No file", Tone::Neutral),
                    (true, true) => ("Sourced", Tone::Success),
                    (true, false) => ("Not sourced", Tone::Neutral),
                };
                sec = sec.child(row(ui, f.path.clone()).desc("Your own startup file").control(badge(label, tone, ui)));
            }
            let (label, tone) = if s.additions_exist { ("Sourced", Tone::Success) } else { ("Not created", Tone::Neutral) };
            sec = sec.child(
                row(ui, s.additions.clone()).desc("Your additions to goatty's shell: aliases, functions").control(badge(label, tone, ui)),
            );
            sec = sec.child(row(ui, "Shell settings").icon(Icon::Shell).on_click("diag-to-shell", self.listener_go(cx, Page::Shell)));
        }
        sec.into_any_element()
    }

    fn diag_features(&self, ui: Ui, s: &Status, st: &goatty_shell::setup::Startup, cx: &Context<'_, Self>) -> AnyElement {
        let windows = self.host_is_windows();
        let installing = self.diag.progress.as_ref().is_some_and(|p| !p.finished);
        let rows = st.features.iter().map(|f| {
            let r = row(ui, f.name.clone());
            match &f.state {
                FeatureState::Loaded { detail, managed: Some(v) } => match s.tool(&f.id) {
                    Some(t) if t.updatable() => {
                        let id = t.id.clone();
                        r.desc(format!("goatty's copy {v} (outdated; {} is {}) · {detail}", t.version, size(t.download))).control(
                            button("diag-update-".to_string() + &t.id, "Update", ButtonKind::Normal, ui, {
                                self.act_window(cx, move |v, window, cx| {
                                    focus::hand_over(&v.focus, focus::Handover::Control("diag-recheck".into()), window, cx);
                                    v.diag_install(vec![id.clone()], cx);
                                })
                            })
                            .when(installing, |d| d.opacity(0.5)),
                        )
                    }
                    Some(t) if t.outdated().is_some() => r
                        .desc(format!(
                            "goatty's copy {v} (pinned {}: {}) · {detail}",
                            t.version,
                            t.unavailable.as_deref().unwrap_or("not available")
                        ))
                        .control(badge("Outdated", Tone::Warning, ui)),
                    _ => r.desc(format!("goatty's copy {v} · {detail}")).control(badge("Loaded", Tone::Success, ui)),
                },
                FeatureState::Loaded { detail, .. } if f.is_helper() => {
                    r.desc(format!("Optional: {} · {detail}", helper_use(&f.id))).control(badge("Found", Tone::Success, ui))
                }
                FeatureState::Loaded { detail, managed: None } => r.desc(detail.clone()).control(badge("Loaded", Tone::Success, ui)),
                FeatureState::Off if f.is_rc_skipped() => r
                    .desc(if windows {
                        "Your profile loads it; goatty's shell skips it and uses its own"
                    } else {
                        "Your .zshrc loads it; goatty's shell skips it and uses its own"
                    })
                    .control(badge("Skipped", Tone::Neutral, ui)),
                FeatureState::Off => r.desc("Turned off in the settings").control(badge("Off", Tone::Neutral, ui)),
                FeatureState::Missing if f.is_import() => r
                    .desc(if windows {
                        "Nothing imported from your PowerShell profile: Environment says why"
                    } else {
                        "Nothing imported from your .zshrc or .bashrc: Environment says why"
                    })
                    .control(badge("Nothing yet", Tone::Neutral, ui)),
                FeatureState::Missing if f.is_helper() => r
                    .desc(if windows {
                        format!("Optional: {}. Install the {} plugin, or install it with your package manager", helper_use(&f.id), f.name)
                    } else {
                        format!("Optional: {}. Install the {} plugin, or your distribution's package", helper_use(&f.id), f.name)
                    })
                    .control(badge("Not installed", Tone::Neutral, ui)),
                FeatureState::Missing => match s.tool(&f.id) {
                    Some(t) if t.installable() => {
                        let id = t.id.clone();
                        r.desc(format!("Not installed · {} {} is {}", t.name, t.version, size(t.download))).control(
                            button("diag-install-".to_string() + &t.id, "Install", ButtonKind::Normal, ui, {
                                self.act_window(cx, move |v, window, cx| {
                                    focus::hand_over(&v.focus, focus::Handover::Control("diag-recheck".into()), window, cx);
                                    v.diag_install(vec![id.clone()], cx);
                                })
                            })
                            .when(installing, |d| d.opacity(0.5)),
                        )
                    }
                    Some(t) => {
                        r.desc(t.unavailable.clone().unwrap_or_else(|| "Not installed".into())).control(badge("Missing", Tone::Warning, ui))
                    }
                    None => match f.id.strip_prefix("plugin:") {
                        Some(pid) => {
                            let pid = pid.to_owned();
                            r.desc("Its command isn't installed; open the plugin to install or check it")
                                .control(badge("Missing", Tone::Warning, ui))
                                .on_click(
                                    SharedString::from(format!("diag-plugin-{pid}")),
                                    cx.listener(move |v, _, _, cx| {
                                        v.go(Page::Plugins, cx);
                                        v.plugins.tab = super::plugins::Tab::Installed;
                                        v.plugins.detail = Some(pid.clone());
                                        cx.notify();
                                    }),
                                )
                        }
                        None => r.desc("Its command isn't installed").control(badge("Missing", Tone::Warning, ui)),
                    },
                },
            }
        });
        section(ui, "Features")
            .desc("What the shell loaded, and where from")
            .children(rows)
            .footer(if windows {
                r"goatty prefers a copy installed on the system; its own copies live in %LOCALAPPDATA%\goatty."
            } else {
                "goatty prefers a copy installed on the system; its own copies live in ~/.local/share/goatty."
            })
            .into_any_element()
    }

    pub(super) fn copy_button(
        &self,
        ui: Ui,
        id: &'static str,
        label: &'static str,
        text: String,
        cx: &Context<'_, Self>,
    ) -> impl IntoElement {
        let copied = self.copied.as_ref().is_some_and(|(p, at)| p.as_ref() == id && at.elapsed().as_millis() < 1500);
        button_with(
            id,
            Some(if copied { Icon::Check } else { Icon::Copy }),
            if copied { "Copied" } else { label },
            ButtonKind::Ghost,
            ui,
            self.act(cx, move |v, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                v.copied = Some((id.into(), Instant::now()));
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                    let _ = this.update(cx, |_, cx| cx.notify());
                })
                .detach();
                cx.notify();
            }),
        )
    }
}

/// Each tool being installed, with its state.
pub fn progress_card(ui: Ui, p: &Progress) -> impl IntoElement {
    let title = if p.finished {
        if p.failures().is_empty() {
            "Installed. Your shells reload with the new tools at their next prompt."
        } else {
            "Some installs failed"
        }
    } else {
        "Installing…"
    };
    let rows = p.tools.iter().map(|(id, name, step)| {
        let (icon, desc) = match step {
            Step::Waiting => (Icon::Download.svg().size(px(18.)).text_color(ui.faint).into_any_element(), "Waiting".to_string()),
            Step::Running => (
                crate::ui::controls::spinner(SharedString::from(format!("progress-spin-{id}")), 18., ui.accent_text).into_any_element(),
                "Downloading and checking…".to_string(),
            ),
            Step::Done => (Icon::CircleCheck.svg().size(px(18.)).text_color(ui.success).into_any_element(), "Installed".to_string()),
            Step::Failed(e) => (Icon::CircleX.svg().size(px(18.)).text_color(ui.danger).into_any_element(), e.clone()),
        };
        div().id(SharedString::from(format!("progress-{id}"))).flex().items_center().gap(px(12.)).px(px(16.)).py(px(10.)).child(icon).child(
            div()
                .flex()
                .flex_col()
                .min_w_0()
                .child(div().text_size(px(text::BODY)).child(SharedString::from(name.clone())))
                .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(desc))),
        )
    });
    section(ui, title).children(rows)
}

fn mono_block(ui: Ui, t: &str, cx: &gpui::App) -> impl IntoElement {
    div()
        .m(px(12.))
        .p(px(12.))
        .rounded(px(radius::of(radius::CONTROL)))
        .bg(ui.field)
        .font_family(kit::mono(cx))
        .text_size(px(text::SMALL))
        .text_color(ui.text)
        .children(t.lines().take(60).map(|l| div().child(SharedString::from(l.to_owned()))))
}

/// The status as text, for a bug report.
fn report(s: &Status) -> String {
    let mut out = vec![format!("program: {}", s.program)];
    out.extend(s.requirement.as_ref().map(|r| format!("needs: {}", r.title)));
    match &s.unmanaged {
        Some(why) => out.push(format!("config: {why}")),
        None => out.push(format!("config: {} (generation {})", s.config_dir, s.generation.map_or("none".into(), |g| g.to_string()))),
    }
    out.extend(s.settings_issues.iter().map(|i| format!("settings: {i}")));
    if !s.env_overrides.is_empty() {
        out.push(format!("overridden by: {}", s.env_overrides.join(", ")));
    }
    out.extend(s.user_files.iter().map(|f| {
        format!(
            "{}: {}",
            f.path,
            if !f.exists {
                "not there"
            } else if f.sourced {
                "sourced"
            } else {
                "not sourced"
            }
        )
    }));
    match &s.startup {
        Some(st) => {
            out.push(format!("startup: {} ms", st.ms));
            for f in &st.features {
                out.push(match &f.state {
                    FeatureState::Loaded { detail, managed: Some(v) } => match s.tool(&f.id).filter(|t| t.outdated().is_some()) {
                        Some(t) => format!("  {} ok (managed {v}, pinned {}) {detail}", f.id, t.version),
                        None => format!("  {} ok (managed {v}) {detail}", f.id),
                    },
                    FeatureState::Loaded { detail, managed: None } => format!("  {} ok {detail}", f.id),
                    FeatureState::Off => format!("  {} off", f.id),
                    FeatureState::Missing if f.is_helper() => format!("  {} missing (optional)", f.id),
                    FeatureState::Missing => format!("  {} missing", f.id),
                });
            }
            if !st.stderr.is_empty() {
                out.push(format!("stderr:\n{}", st.stderr));
            }
        }
        None => {
            out.push(format!("startup failed: {}", s.startup_error.as_deref().unwrap_or("?")));
            for t in &s.tools {
                out.push(match &t.location {
                    ToolLocation::System { path } => format!("  {} {path}", t.id),
                    ToolLocation::Managed { version } if *version != t.version => {
                        format!("  {} managed {version} (pinned {})", t.id, t.version)
                    }
                    ToolLocation::Managed { version } => format!("  {} managed {version}", t.id),
                    ToolLocation::Missing => match &t.too_old {
                        Some(why) => format!("  {} not usable: {why}", t.id),
                        None => format!("  {} not found", t.id),
                    },
                });
            }
        }
    }
    out.join("\n")
}
