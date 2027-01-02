//! First-run onboarding and setup, embedded inside [`crate::workspace::Workspace`].
//!
//! Four cohesive steps in causal order:
//! 1. **Welcome**: fast orientation while `goattyd` and host probing warm up in the background.
//! 2. **Shell**: OS-aware managed shell tools (with optional disclosure) and dotfile import;
//!    clicking "Install & continue" runs downloads in the background and advances immediately.
//! 3. **Look & Feel**: unified live terminal preview above Theme, Prompt, Tab style,
//!    and Text size, plus a non-blocking footer install status pill.
//! 4. **Ready**: personalized summary, whether other devices may reach this computer over the
//!    local network (off unless switched on here), and the shortcuts worth knowing on day one.
//!
//! Re-openable anytime via Command Palette → "Welcome and setup" without disturbing open tabs.

use std::collections::{BTreeSet, HashSet};
use std::path::Path;
use std::time::Duration;

use goatty_config::prompt::Preset;
use goatty_config::{HostSettings, PromptSettings, TabStyle, ThemeEntry, store};
use goatty_net::api::{NetStatus, Request as NetRequest};
use goatty_shell::requirement::Requirement;
use goatty_shell::setup::{self, Status, Tool, ToolLocation};
use gpui::{
    AnyElement, App, ClipboardItem, Context, ElementId, EntityId, EventEmitter, FocusHandle, Focusable, FontWeight, Global, IntoElement,
    KeyBinding, KeyDownEvent, ParentElement, Render, Role, SharedString, Styled, Subscription, Window, actions, canvas, div, prelude::*,
    px,
};

use crate::settings::AppSettings;
use crate::settings_window::kit::{self, choice_card as choice, row as settings_row, section as settings_section};
use crate::settings_window::{self, HostLink, HostLinkGlobal, Page, ThemeTarget};
use crate::shell_setup::{self, InstallTask, Progress};
use crate::toast::{self, Toast};
use crate::ui::brand;
use crate::ui::controls::{
    ButtonKind, Tone, badge, banner, button, button_with, keycaps, pretty_keys, segmented, spinner, stepper, toggle,
};
use crate::ui::focus::{self, Ring, Scroller};
use crate::ui::icons::Icon;
use crate::ui::previews;
use crate::ui::smooth_scroll::{SmoothScroll, SmoothScrollExt};
use crate::ui::style::{Ui, radius, text};

const CONTEXT: &str = "Welcome";
pub const TITLE: &str = "Welcome to goatty";

actions!(welcome, [CloseWelcome, FocusNext, FocusPrev]);

pub fn bindings() -> Vec<KeyBinding> {
    use crate::ui::platform_key as k;
    vec![
        KeyBinding::new("escape", CloseWelcome, Some(CONTEXT)),
        KeyBinding::new(k("ctrl-w", "cmd-w"), CloseWelcome, Some(CONTEXT)),
        // Every control is a tab stop (`ui::focus`); Enter and Space press it.
        KeyBinding::new("tab", FocusNext, Some(CONTEXT)),
        KeyBinding::new("shift-tab", FocusPrev, Some(CONTEXT)),
    ]
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WelcomeEvent {
    Done,
    OpenSettings(Option<Page>),
    /// Show the code a phone scans (Settings → Network).
    PairPhone,
}

/// Active embedded `Welcome` entity ids, checked by `shell_setup::offer`
/// without borrowing any `Workspace` entity.
#[derive(Default)]
struct ActiveWelcomes(HashSet<EntityId>);

impl Global for ActiveWelcomes {}

/// Onboarding is currently open inside a window.
pub fn is_open(cx: &App) -> bool {
    cx.try_global::<ActiveWelcomes>().is_some_and(|w| !w.0.is_empty())
}

/// Should this launch open first-run onboarding? Does not write the marker yet:
/// the owning [`Workspace`] writes [`mark_shown`] when onboarding finishes, is
/// skipped, or its window closes, so explicit CLI overrides defer onboarding to
/// the next plain launch.
pub fn should_show_first_run(allow_auto: bool) -> bool {
    let marker = goatty_config::welcome_marker();
    let client = goatty_config::client_file();
    let show = should_show_first_run_with(allow_auto, marker.as_deref(), client.as_deref());
    if allow_auto && !show && marker.as_deref().is_some_and(|m| !m.exists()) && client.as_deref().is_some_and(Path::exists) {
        mark_shown();
    }
    show
}

fn should_show_first_run_with(allow_auto: bool, marker: Option<&Path>, client_file: Option<&Path>) -> bool {
    if !allow_auto {
        return false;
    }
    let Some(marker) = marker else { return false };
    if marker.exists() {
        return false;
    }
    client_file.is_none_or(|f| !f.exists())
}

/// Record that first-run onboarding was shown (or dismissed).
pub fn mark_shown() {
    let Some(marker) = goatty_config::welcome_marker() else { return };
    if marker.exists() {
        return;
    }
    if let Err(e) = marker.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| std::fs::write(&marker, "")) {
        log::warn!("couldn't write {}: {e}", marker.display());
    }
}

/// Open onboarding inside the active workspace window (from Command Palette).
pub fn open(window: &mut Window, cx: &mut App) {
    if let Some(Some(ws)) = window.root::<crate::workspace::Workspace>() {
        ws.update(cx, |ws, cx| ws.open_welcome(false, window, cx));
        return;
    }
    if let Some(handle) = cx.try_global::<crate::hosts::LastWorkspace>().map(|w| w.0) {
        let _ = handle.update(cx, |root, window, cx| {
            if let Ok(ws) = root.downcast::<crate::workspace::Workspace>() {
                ws.update(cx, |ws, cx| ws.open_welcome(false, window, cx));
                window.activate_window();
            }
        });
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
enum Step {
    Welcome,
    Shell,
    LookAndFeel,
    Ready,
}

impl Step {
    const ALL: [Step; 4] = [Step::Welcome, Step::Shell, Step::LookAndFeel, Step::Ready];

    fn label(self) -> &'static str {
        match self {
            Step::Welcome => "Welcome",
            Step::Shell => "Shell",
            Step::LookAndFeel => "Look & Feel",
            Step::Ready => "Ready",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum StarshipState {
    Available { installing: bool },
    Skipped { tool: Option<Tool> },
    Unavailable(String),
}

pub struct Welcome {
    id: EntityId,
    focus: FocusHandle,
    /// The page's scroll area: a control reached with Tab scrolls into view.
    scroll: SmoothScroll,
    /// No dropdowns here, but the focus pool wants one.
    menu_scroll: SmoothScroll,
    step: Step,
    /// The host whose shell Step 2 & Step 3 configure.
    link: Option<HostLink>,
    status: Option<Status>,
    loading: bool,
    error: Option<String>,
    /// Tools selected to install or update (ids); starts as missing defaults + updates.
    chosen: BTreeSet<String>,
    /// Whether the per-tool toggles disclosure on Step 2 is expanded.
    customize_tools: bool,
    progress: Option<Progress>,
    install_task: Option<InstallTask>,
    /// The host's settings, for the prompt and dotfile import.
    host: Option<HostSettings>,
    /// Saving the host settings this view changes (prompt, import),
    /// one save at a time; `save_again`: changed meanwhile, save once more.
    saving: bool,
    save_again: bool,
    /// The values the host has (loaded, or saved last), to revert when a save fails.
    committed: Option<(PromptSettings, bool)>,
    prompt_error: Option<String>,
    /// What importing the user's shell setup would bring (`None`: not asked yet).
    import: Option<goatty_shell::import::Status>,
    /// The host runs the user's shell to see what it sets up.
    import_checking: bool,
    import_error: Option<String>,
    /// Visual feedback after copying the command that installs the shell.
    cmd_copied: bool,
    /// Which theme slot is being edited when `theme.follow_system` is enabled.
    theme_target: ThemeTarget,
    /// How other devices reach the host (`None`: not asked yet, or its
    /// goattyd can't tell).
    net: Option<NetStatus>,
    net_busy: bool,
    net_error: Option<String>,
    closed: bool,
    _subs: Vec<Subscription>,
}

impl EventEmitter<WelcomeEvent> for Welcome {}

impl Focusable for Welcome {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

impl Welcome {
    pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let id = cx.entity_id();
        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        focus::autofocus("welcome-next".into());
        cx.default_global::<ActiveWelcomes>().0.insert(id);

        let app = cx.global::<AppSettings>();
        let theme_target = if app.file.value.theme.follow_system {
            if app.system_dark { ThemeTarget::Dark } else { ThemeTarget::Light }
        } else {
            ThemeTarget::Fixed
        };

        let link = cx.try_global::<HostLinkGlobal>().and_then(|g| g.0.clone());
        let subs = vec![
            cx.observe_global::<AppSettings>(|_, cx| cx.notify()),
            // Start prefetching host shell status & settings as soon as the host connects,
            // even while the user is still reading Step 1.
            cx.observe_global::<HostLinkGlobal>(|this, cx| {
                if this.link.is_none() {
                    this.link = cx.try_global::<HostLinkGlobal>().and_then(|g| g.0.clone());
                    if this.link.is_some() && this.status.is_none() && !this.loading {
                        this.load(cx);
                    }
                    cx.notify();
                }
            }),
            cx.on_release(|this: &mut Self, cx| {
                this.on_close(cx);
            }),
        ];
        let mut this = Self {
            id,
            focus,
            scroll: SmoothScroll::new(),
            menu_scroll: SmoothScroll::new(),
            step: Step::Welcome,
            link,
            status: None,
            loading: false,
            error: None,
            chosen: BTreeSet::new(),
            customize_tools: false,
            progress: None,
            install_task: None,
            host: None,
            saving: false,
            save_again: false,
            committed: None,
            prompt_error: None,
            import: None,
            import_checking: false,
            import_error: None,
            cmd_copied: false,
            theme_target,
            net: None,
            net_busy: false,
            net_error: None,
            closed: false,
            _subs: subs,
        };
        if this.link.is_some() {
            this.load(cx);
        }
        this
    }

    /// Clean up global registration and hand off any running background install
    /// to the workspace progress toast.
    pub fn on_close(&mut self, cx: &mut App) {
        if self.closed {
            return;
        }
        self.closed = true;
        if cx.has_global::<ActiveWelcomes>() {
            cx.global_mut::<ActiveWelcomes>().0.remove(&self.id);
        }
        if let Some(task) = self.install_task.take() {
            task.handoff_to_toast(cx);
        }
    }

    fn close(&mut self, _: &CloseWelcome, _window: &mut Window, cx: &mut Context<'_, Self>) {
        cx.emit(WelcomeEvent::Done);
    }

    fn focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<'_, Self>) {
        window.focus_next(cx);
    }

    fn focus_prev(&mut self, _: &FocusPrev, window: &mut Window, cx: &mut Context<'_, Self>) {
        window.focus_prev(cx);
    }

    fn on_key_down(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.focus.is_focused(window) && ev.keystroke.key == "enter" && !ev.keystroke.modifiers.modified() {
            cx.stop_propagation();
            self.primary_action(window, cx);
        }
    }

    fn primary_action(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) {
        match self.step {
            Step::Welcome => self.go(Step::Shell, window, cx),
            Step::Shell => {
                let selected = self.selected_tools();
                if !selected.is_empty() && !self.installing() && self.status.as_ref().is_some_and(|s| s.managed) {
                    self.start_install(selected, cx);
                }
                self.go(Step::LookAndFeel, window, cx);
            }
            Step::LookAndFeel => self.go(Step::Ready, window, cx),
            Step::Ready => cx.emit(WelcomeEvent::Done),
        }
    }

    fn go(&mut self, step: Step, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.step == step {
            return;
        }
        self.step = step;
        self.scroll.reset();
        if step == Step::Shell && self.status.is_none() && !self.loading && self.link.is_some() {
            self.load(cx);
        }
        if step == Step::Ready {
            self.ask_net(NetRequest::Status, cx);
        }
        match step {
            Step::Welcome | Step::Ready => {
                focus::hand_over(&self.focus, focus::Handover::Control("welcome-next".into()), window, cx);
            }
            Step::Shell | Step::LookAndFeel => {
                window.focus(&self.focus, cx);
            }
        }
        cx.notify();
    }

    /// Ask the host how other devices reach it, or change that.
    fn ask_net(&mut self, request: NetRequest, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        if self.net_busy {
            return;
        }
        self.net_busy = true;
        self.net_error = None;
        cx.notify();
        let asked = matches!(request, NetRequest::Status);
        cx.spawn(async move |this, cx| {
            let result = cx.background_executor().spawn(async move { link.net(&request) }).await;
            let _ = this.update(cx, |v, cx| {
                v.net_busy = false;
                match result {
                    Ok(s) => v.net = Some(s),
                    // An older goattyd, or `--local`: there's nothing to offer.
                    Err(e) if asked => log::info!("no network settings in the welcome view: {e:#}"),
                    Err(e) => v.net_error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Probe the host's shell setup, tools, and settings.
    fn load(&mut self, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        self.loading = true;
        self.error = None;
        // Onboarding handles setup for this host: suppress the duplicate install toast.
        shell_setup::mark_asked(&link, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let status = link.shell_status()?;
                    if status.should_offer() && !status.offered {
                        // Keep the in-shell missing-tools hint quiet while onboarding asks.
                        if let Err(e) = link.shell(setup::Request::Offered) {
                            log::warn!("couldn't tell the host the setup was offered: {e:#}");
                        }
                    }
                    let host = link.get().ok().map(|s| store::parse::<HostSettings>(&s.json).value);
                    anyhow::Ok((status, host))
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.loading = false;
                match result {
                    Ok((status, host)) => {
                        let was_required = v.status.as_ref().and_then(|s| requirement(s, v.is_windows())).is_some_and(|r| r.required);
                        if was_required && requirement(&status, status.is_windows).is_none_or(|r| !r.required) {
                            toast::show(
                                cx,
                                Toast::success(format!("Found {}", status.program))
                                    .body("New tabs start goatty's shell. Tabs open now keep the shell they started with.")
                                    .key("welcome.requirement"),
                            );
                        }
                        v.chosen = status.offer().chain(status.updates()).map(|t| t.id.clone()).collect();
                        let managed = status.managed;
                        v.status = Some(status);
                        v.committed = host.as_ref().map(|h| (h.prompt.clone(), h.shell.import.enabled));
                        v.host = host;
                        if managed {
                            v.load_import(cx);
                        }
                    }
                    Err(e) => v.error = Some(format!("{e:#}")),
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ask what the user's own startup files set up; if nothing was harvested yet,
    /// run their login shell once off the UI thread.
    fn load_import(&mut self, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        self.import_checking = true;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let first = link.clone();
            let status = cx.background_executor().spawn(async move { first.import_status(false) }).await;
            let check = matches!(&status, Ok(s) if s.harvest.is_none() && s.source.is_some() && s.files.iter().any(|f| f.exists));
            let _ = this.update(cx, |v, cx| {
                v.import = status.ok();
                v.import_checking = check;
                cx.notify();
            });
            if check {
                let status = cx.background_executor().spawn(async move { link.import_status(true) }).await;
                let _ = this.update(cx, |v, cx| {
                    if let Ok(mut s) = status {
                        // Keep a toggle choice made while the harvest ran.
                        if let Some(old) = &v.import {
                            s.enabled = old.enabled;
                        }
                        v.import = Some(s);
                    }
                    v.import_checking = false;
                    cx.notify();
                });
            }
        })
        .detach();
    }

    fn set_import(&mut self, on: bool, cx: &mut Context<'_, Self>) {
        let Some(s) = self.import.as_mut() else { return };
        s.enabled = on;
        self.save(cx);
    }

    fn set_prompt(&mut self, preset: Preset, cx: &mut Context<'_, Self>) {
        let colors = self.preview_colors(cx);
        let Some(host) = self.host.as_mut() else { return };
        if preset.matches(&host.prompt) {
            return;
        }
        host.prompt = preset.apply(&host.prompt, Some(&colors));
        self.save(cx);
    }

    /// Save the picked prompt (once one is picked) and `shell.import.enabled`
    /// to the host in one serialized read-modify-write so quick edits to
    /// either don't clobber each other.
    fn save(&mut self, cx: &mut Context<'_, Self>) {
        if self.saving {
            self.save_again = true;
            return;
        }
        let Some(link) = self.link.clone() else { return };
        // Only a prompt picked here replaces the host's.
        let prompt = self.host.as_ref().map(|h| h.prompt.clone()).filter(|p| self.committed.as_ref().is_none_or(|(c, _)| c != p));
        let import = self.import.as_ref().map(|s| s.enabled);
        self.saving = true;
        self.prompt_error = None;
        self.import_error = None;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let result = cx
                .background_executor()
                .spawn(async move {
                    let loaded = store::parse::<HostSettings>(&link.get()?.json);
                    let mut value = loaded.value;
                    if let Some(prompt) = prompt {
                        value.prompt = prompt;
                    }
                    if let Some(on) = import {
                        value.shell.import.enabled = on;
                    }
                    let committed = (value.prompt.clone(), value.shell.import.enabled);
                    let applied = link.set(store::to_json(&value, &loaded.unknown), true)?;
                    let reload = if applied.applied && !applied.diff.is_empty() { link.reload_shells().err() } else { None };
                    anyhow::Ok((committed, reload))
                })
                .await;
            let _ = this.update(cx, |v, cx| {
                v.saving = false;
                match result {
                    Ok((committed, reload)) => {
                        v.committed = Some(committed);
                        if let Some(e) = reload {
                            let e = format!("Saved, but running shells didn't reload: {e:#}");
                            v.prompt_error = Some(e.clone());
                            v.import_error = Some(e);
                        }
                    }
                    Err(e) => {
                        let e = format!("{e:#}");
                        v.prompt_error = Some(e.clone());
                        v.import_error = Some(e);
                        if let Some((prompt, on)) = v.committed.clone() {
                            if let Some(h) = v.host.as_mut() {
                                h.prompt = prompt;
                            }
                            if let Some(s) = v.import.as_mut() {
                                s.enabled = on;
                            }
                        }
                    }
                }
                if std::mem::take(&mut v.save_again) {
                    v.save(cx);
                }
                cx.notify();
            });
        })
        .detach();
    }

    fn selected_tools(&self) -> Vec<Tool> {
        let Some(status) = &self.status else { return Vec::new() };
        status.tools.iter().filter(|t| self.chosen.contains(&t.id) && (t.installable() || t.updatable())).cloned().collect()
    }

    fn failed_tools(&self) -> Vec<Tool> {
        let (Some(status), Some(progress)) = (&self.status, &self.progress) else { return Vec::new() };
        status
            .tools
            .iter()
            .filter(|t| progress.tools.iter().any(|(id, _, s)| id == &t.id && matches!(s, shell_setup::Step::Failed(_))))
            .cloned()
            .collect()
    }

    fn start_install(&mut self, tools: Vec<Tool>, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else { return };
        if tools.is_empty() {
            return;
        }
        if let Some(existing) = &self.install_task
            && existing.enqueue(tools.clone(), cx)
        {
            self.progress = Some(existing.progress());
            cx.notify();
            return;
        }
        let weak = cx.entity().downgrade();
        let task = InstallTask::start_managed(link, tools, cx, move |p, cx| {
            let _ = weak.update(cx, |v, cx| {
                v.apply_install_progress(p);
                cx.notify();
            });
        });
        self.progress = Some(task.progress());
        self.install_task = Some(task);
        cx.notify();
    }

    fn retry_failed(&mut self, cx: &mut Context<'_, Self>) {
        let tools = self.failed_tools();
        self.start_install(tools, cx);
    }

    fn apply_install_progress(&mut self, p: &Progress) {
        self.progress = Some(p.clone());
        for (id, _, step) in &p.tools {
            if *step == shell_setup::Step::Done {
                self.chosen.remove(id);
                if let Some(status) = &mut self.status
                    && let Some(tool) = status.tools.iter_mut().find(|t| t.id == *id)
                {
                    tool.location = ToolLocation::Managed { version: tool.version.clone() };
                    tool.download = 0;
                }
            }
        }
    }

    fn installing(&self) -> bool {
        self.progress.as_ref().is_some_and(|p| !p.finished)
    }

    fn is_windows(&self) -> bool {
        if let Some(s) = &self.status {
            return s.is_windows || self.link.as_ref().is_some_and(HostLink::is_windows);
        }
        self.link.as_ref().map_or(cfg!(windows), HostLink::is_windows)
    }

    fn shell_name(&self) -> &'static str {
        if let Some(s) = &self.status
            && !s.managed_shell.is_empty()
        {
            return if s.managed_shell == "powershell" { "PowerShell" } else { "zsh" };
        }
        crate::shell_path::managed_shell_name(self.is_windows())
    }

    fn data_dir(&self) -> String {
        if let Some(s) = &self.status
            && !s.data_dir.is_empty()
        {
            return s.data_dir.clone();
        }
        default_data_dir(self.is_windows())
    }

    fn act(
        &self,
        cx: &Context<'_, Self>,
        f: impl Fn(&mut Self, &mut Context<'_, Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let _ = this.update(cx, |v, cx| f(v, cx));
        }
    }

    fn act_window(
        &self,
        cx: &Context<'_, Self>,
        f: impl Fn(&mut Self, &mut Window, &mut Context<'_, Self>) + 'static,
    ) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |window, cx| {
            let _ = this.update(cx, |v, cx| f(v, window, cx));
        }
    }

    // ---- Rendering ------------------------------------------------------------

    fn header(&self, ui: Ui, vw: f32, cx: &Context<'_, Self>) -> impl IntoElement {
        let colors = &cx.global::<AppSettings>().colors;
        if self.step == Step::Welcome {
            // Keep the hero uncluttered on Step 1: subtle progress dots centered at the top.
            return div()
                .flex()
                .items_center()
                .justify_center()
                .px(px(28.))
                .pt(px(20.))
                .pb(px(8.))
                .child(div().flex().items_center().gap(px(8.)).children(Step::ALL.into_iter().map(|s| {
                    let active = s == self.step;
                    div().h(px(6.)).w(px(if active { 22. } else { 6. })).rounded(px(radius::pill())).bg(if active {
                        ui.accent
                    } else {
                        ui.divider
                    })
                })))
                .into_any_element();
        }
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .px(px(28.))
            .pt(px(18.))
            .pb(px(12.))
            .child(brand::logo(32., colors))
            .child(div().flex_1())
            .child(self.steps_indicator(ui, vw, cx))
            .into_any_element()
    }

    fn steps_indicator(&self, ui: Ui, vw: f32, cx: &Context<'_, Self>) -> impl IntoElement {
        let compact = vw < 640.;
        div().flex().items_center().gap(px(6.)).children(Step::ALL.into_iter().enumerate().map(|(i, s)| {
            let (current, past) = (s == self.step, s < self.step);
            let show_label = current || !compact;
            let dot =
                div()
                    .size(px(22.))
                    .rounded(px(radius::pill()))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(text::CAPTION))
                    .font_weight(FontWeight::SEMIBOLD)
                    .when(current, |d| d.bg(ui.accent).text_color(ui.on_accent))
                    .when(past, |d| d.bg(ui.accent_soft))
                    .when(!current && !past, |d| d.bg(ui.field).text_color(ui.muted))
                    .map(|d| {
                        if past {
                            d.child(Icon::Check.svg().size(px(12.)).text_color(ui.accent_text))
                        } else {
                            d.child((i + 1).to_string())
                        }
                    });
            let pill = div().flex().items_center().gap(px(7.)).child(dot).when(show_label, |d| {
                d.child(
                    div()
                        .text_size(px(text::LABEL))
                        .font_weight(if current { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(if current { ui.text } else { ui.muted })
                        .child(s.label()),
                )
            });
            let step_item = if past {
                let id: ElementId = SharedString::from(format!("welcome-step-{}", s.label())).into();
                let btn = div()
                    .id(id.clone())
                    .role(Role::Button)
                    .aria_label(SharedString::from(format!("Go back to {}", s.label())))
                    .px(px(6.))
                    .py(px(3.))
                    .rounded(px(radius::pill()))
                    .cursor_pointer()
                    .hover(|st| st.bg(ui.field))
                    .child(pill)
                    .on_click(cx.listener(move |v, _, window, cx| v.go(s, window, cx)));
                focus::tab(btn, &id, ui, Ring::Outer, Scroller::Page).into_any_element()
            } else {
                pill.px(px(4.)).into_any_element()
            };
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .when(i > 0, |d| {
                    d.child(div().w(px(if compact { 14. } else { 22. })).h(px(2.)).rounded(px(radius::pill())).bg(if current || past {
                        ui.accent_soft
                    } else {
                        ui.divider
                    }))
                })
                .child(step_item)
        }))
    }

    fn title(ui: Ui, title: impl Into<SharedString>, subtitle: impl Into<SharedString>) -> impl IntoElement {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(text::TITLE)).font_weight(FontWeight::SEMIBOLD).child(title.into()))
            .child(div().text_size(px(text::BODY)).text_color(ui.muted).child(subtitle.into()))
    }

    // ---- Step 1: Welcome ------------------------------------------------------

    fn step_welcome(&self, ui: Ui, vw: f32, cx: &Context<'_, Self>) -> impl IntoElement {
        let colors = &cx.global::<AppSettings>().colors;
        let shell_desc = if self.is_windows() {
            "Autosuggestions, syntax colors, smart prompt, and fuzzy history without editing your profile."
        } else {
            "Autosuggestions, syntax colors, smart prompt, and fuzzy history without editing dotfiles."
        };
        let highlights = [
            (Icon::Shell, "Ready-to-use shell", shell_desc),
            (
                Icon::AppWindow,
                "Sessions that survive",
                "Close the window anytime; your tabs, splits, and running commands come right back.",
            ),
            (Icon::Globe, "Local and remote, same feel", "Connect over SSH or your tailnet with the same persistent tabs and shell setup."),
        ];
        let cards = highlights.into_iter().map(|(icon, heading, desc)| {
            div()
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(18.))
                .rounded(px(radius::of(radius::CARD)))
                .bg(ui.card)
                .border_1()
                .border_color(ui.divider)
                .child(
                    div()
                        .size(px(36.))
                        .rounded(px(radius::of(radius::CONTROL)))
                        .bg(ui.accent_soft)
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon.svg().size(px(18.)).text_color(ui.accent_text)),
                )
                .child(div().text_size(px(text::HEADING)).font_weight(FontWeight::SEMIBOLD).text_color(ui.text).child(heading))
                .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(desc))
        });
        let grid = if vw >= 640. {
            div().grid().grid_cols(3).gap(px(12.)).children(cards)
        } else {
            div().flex().flex_col().gap(px(12.)).children(cards)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(28.))
            .pt(px(8.))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .items_center()
                    .text_center()
                    .gap(px(12.))
                    .child(brand::logo(60., colors))
                    .child(div().text_size(px(text::TITLE)).font_weight(FontWeight::SEMIBOLD).child("Welcome to goatty"))
                    .child(
                        div()
                            .max_w(px(480.))
                            .text_size(px(text::BODY))
                            .text_color(ui.muted)
                            .child("A fast terminal with a ready-to-go shell and sessions that stick around."),
                    ),
            )
            .child(grid)
            .children(self.early_requirement(ui, cx))
    }

    /// Step 1: the shell goatty's features need is missing, said as soon as
    /// the host has answered, so it's the first thing the user fixes.
    fn early_requirement(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<impl IntoElement> {
        let r = requirement(self.status.as_ref()?, self.is_windows())?;
        if !r.required {
            return None;
        }
        let banner = banner(
            ui,
            Tone::Warning,
            r.title.clone(),
            vec!["goatty's plugins, suggestions, highlighting and prompt run on zsh. The next step shows how to install it.".into()],
        );
        Some(div().flex().flex_col().gap(px(10.)).child(banner).child(div().flex().child(button_with(
            "welcome-early-requirement",
            Some(Icon::ChevronRight),
            "Show me how",
            ButtonKind::Normal,
            ui,
            self.act_window(cx, |v, window, cx| v.go(Step::Shell, window, cx)),
        ))))
    }

    // ---- Step 2: Shell --------------------------------------------------------

    fn step_shell(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let windows = self.is_windows();
        let shell_name = self.shell_name();
        let host_suffix = match &self.link {
            Some(l) if !l.is_local() => format!(" on {}", l.label()),
            _ => String::new(),
        };
        let (title, subtitle) = shell_header(shell_name, &host_suffix, windows);
        let mut page = div().flex().flex_col().gap(px(22.)).child(Self::title(ui, title, subtitle));

        if self.link.is_none() {
            return page.child(loading_card("welcome-wait-host", ui, "Waiting for the local host to connect…"));
        }
        let Some(status) = &self.status else {
            return match &self.error {
                Some(e) => page.child(banner(ui, Tone::Danger, "Couldn't check the shell", vec![e.clone()])).child(div().flex().child(
                    button_with(
                        "welcome-retry",
                        Some(Icon::Refresh),
                        "Try again",
                        ButtonKind::Normal,
                        ui,
                        self.act(cx, |v, cx| v.load(cx)),
                    ),
                )),
                None => page.child(loading_card("welcome-check-shell", ui, "Checking what's installed…")),
            };
        };

        let req = requirement(status, windows);
        if let Some(r) = req.as_ref().filter(|r| r.required) {
            return page
                .child(self.requirement_card(ui, r, cx))
                .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(
                    "You can also go on without it: tabs, splits, themes, and shortcuts work with any shell, and this step comes back in Settings → Troubleshooting.",
                ));
        }
        if let Some(why) = &status.unmanaged {
            return page.child(banner(
                ui,
                Tone::Neutral,
                format!("{} starts as is", status.program),
                vec![why.clone(), "Everything else in goatty—tabs, splits, themes, and shortcuts—still works out of the box.".to_string()],
            ));
        }

        if let Some(r) = &req {
            page = page.child(self.requirement_card(ui, r, cx));
        }

        page = page.child(self.tools_section(ui, status, windows, cx));

        if let Some(sec) = self.import_section(ui, windows, cx) {
            page = page.child(sec);
        }

        if let Some(sec) = self.wsl_note(ui, windows, cx) {
            page = page.child(sec);
        }

        page
    }

    /// Windows: goatty's shell also runs in WSL distributions, and there it
    /// runs on zsh. Said only when this computer has distributions (read
    /// from the registry, so nothing starts WSL), and never checked: that
    /// would start each distribution.
    fn wsl_note(&self, ui: Ui, windows: bool, cx: &Context<'_, Self>) -> Option<impl IntoElement> {
        if !windows || !self.link.as_ref().is_some_and(HostLink::is_local) {
            return None;
        }
        let distros = crate::wsl::current(cx);
        let first = distros.first()?;
        let names = shell_setup::names(&distros.iter().map(|d| d.name.as_str()).collect::<Vec<_>>());
        Some(
            settings_section(ui, "WSL").child(
                settings_row(ui, format!("goatty supports WSL too ({names})"))
                    .icon(Icon::Shell)
                    .desc(format!(
                        "Open a distribution from the new-tab menu to get the same tabs and managed shell inside it. There it runs on zsh, so install zsh in each distribution you use (in {}: sudo apt install zsh, or your distribution's package manager).",
                        first.name
                    )),
            ),
        )
    }

    /// The shell goatty's features need, with the command that installs it
    /// and a re-check.
    fn requirement_card(&self, ui: Ui, r: &Requirement, cx: &Context<'_, Self>) -> impl IntoElement {
        let mut col = div().flex().flex_col().gap(px(10.)).child(banner(
            ui,
            if r.required { Tone::Warning } else { Tone::Accent },
            r.title.clone(),
            vec![r.why.clone()],
        ));
        if let Some(cmd) = &r.command {
            col = col.child(self.command_row(ui, cmd, cx));
        }
        col.child(div().flex().child(button_with(
            "welcome-requirement-recheck",
            Some(Icon::Refresh),
            if self.loading { "Checking…" } else { "Check again" },
            ButtonKind::Normal,
            ui,
            self.act(cx, |v, cx| {
                if !v.loading {
                    v.load(cx);
                }
            }),
        )))
    }

    /// `cmd` in a field, with a button that copies it.
    fn command_row(&self, ui: Ui, cmd: &str, cx: &Context<'_, Self>) -> impl IntoElement {
        let copied = self.cmd_copied;
        let mono = crate_mono(cx);
        let text = cmd.to_owned();
        div()
            .flex()
            .items_center()
            .justify_between()
            .gap(px(8.))
            .px(px(12.))
            .py(px(8.))
            .rounded(px(radius::of(radius::CONTROL)))
            .bg(ui.field)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(mono)
                    .text_size(px(text::LABEL))
                    .text_color(ui.text)
                    .child(SharedString::from(text.clone())),
            )
            .child(button_with(
                "welcome-requirement-copy",
                Some(if copied { Icon::Check } else { Icon::Copy }),
                if copied { "Copied" } else { "Copy" },
                ButtonKind::Ghost,
                ui,
                self.act(cx, move |v, cx| {
                    cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
                    v.cmd_copied = true;
                    cx.notify();
                    cx.spawn(async move |this, cx| {
                        cx.background_executor().timer(Duration::from_millis(1500)).await;
                        let _ = this.update(cx, |v, cx| {
                            v.cmd_copied = false;
                            cx.notify();
                        });
                    })
                    .detach();
                }),
            ))
    }

    fn tools_section(&self, ui: Ui, status: &Status, windows: bool, cx: &Context<'_, Self>) -> AnyElement {
        if let Some(p) = &self.progress
            && (!p.finished || !p.failures().is_empty())
        {
            let mut col = div().flex().flex_col().gap(px(10.)).child(settings_window::progress_card(ui, p));
            if p.finished && !p.failures().is_empty() {
                col = col.child(div().flex().child(button_with(
                    "welcome-retry-failed",
                    Some(Icon::Refresh),
                    "Retry failed",
                    ButtonKind::Normal,
                    ui,
                    self.act(cx, |v, cx| v.retry_failed(cx)),
                )));
            }
            return col.into_any_element();
        }

        let actionable: Vec<&Tool> = status.tools.iter().filter(|t| t.installable() || t.updatable()).collect();
        if actionable.is_empty() {
            return banner(
                ui,
                Tone::Success,
                "All recommended shell tools are ready",
                vec!["Smart prompt, suggestions, syntax highlighting, and fuzzy search are already available on this host.".into()],
            )
            .into_any_element();
        }

        let selected: Vec<&Tool> = actionable.iter().copied().filter(|t| self.chosen.contains(&t.id)).collect();
        let bytes: u64 = selected.iter().map(|t| t.download).sum();
        let selected_names: Vec<&str> = selected.iter().map(|t| tool_short_name(t)).collect();
        let summary_title = if selected.is_empty() {
            "No tools selected".to_string()
        } else {
            let n = selected.len();
            let noun = if n == 1 { "tool" } else { "tools" };
            format!("{n} recommended {noun} · {}", setup::size(bytes))
        };
        let summary_desc = if selected.is_empty() {
            "Expand Customize tools below to pick individual tools, or continue without them.".to_string()
        } else {
            format!("Includes {}.", shell_setup::names(&selected_names))
        };

        let mut sec = settings_section(ui, "Shell tools")
            .desc("Everything is optional—goatty works out of the box without installing anything")
            .child(settings_row(ui, summary_title).icon(Icon::Package).desc(summary_desc))
            .child(self.customize_tools_row(ui, status, cx));

        if self.customize_tools {
            let busy = self.installing();
            let mut tools: Vec<_> = status.tools.iter().collect();
            tools.sort_by_key(|t| !t.default_install);
            for t in tools {
                sec = sec.child(self.tool_row(ui, t, busy, cx));
            }
        }

        sec.footer(tools_reassurance_footer(&self.data_dir(), windows)).into_any_element()
    }

    fn customize_tools_row(&self, ui: Ui, status: &Status, cx: &Context<'_, Self>) -> impl IntoElement {
        let open = self.customize_tools;
        let total = status.tools.len();
        let id: ElementId = "welcome-customize-tools".into();
        let el = div()
            .id(id.clone())
            .role(Role::Button)
            .aria_label("Customize tools")
            .aria_expanded(open)
            .flex()
            .items_center()
            .gap(px(16.))
            .min_h(px(52.))
            .px(px(16.))
            .py(px(10.))
            .cursor_pointer()
            .hover(|s| s.bg(ui.surface_hover))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(2.))
                    .flex_1()
                    .min_w_0()
                    .child(div().text_size(px(text::BODY)).text_color(ui.text).child("Customize tools"))
                    .child(
                        div().text_size(px(text::SMALL)).text_color(ui.muted).child(format!("Toggle individual tools ({total} available)")),
                    ),
            )
            .child((if open { Icon::ChevronDown } else { Icon::ChevronRight }).svg().size(px(16.)).text_color(ui.faint))
            .on_click(cx.listener(|v, _, _, cx| {
                v.customize_tools = !v.customize_tools;
                cx.notify();
            }));
        focus::tab(el, &id, ui, Ring::Inner, Scroller::Page)
    }

    fn tool_row(&self, ui: Ui, t: &Tool, busy: bool, cx: &Context<'_, Self>) -> impl IntoElement {
        let mut r = settings_row(ui, tool_feature_title(t));
        r = match (&t.location, &t.unavailable) {
            (ToolLocation::System { .. }, _) => {
                r.desc(format!("{} · already on your system", t.summary)).control(badge("Installed", Tone::Success, ui))
            }
            (ToolLocation::Managed { version }, _) if t.outdated().is_none() => {
                r.desc(format!("{} · installed by goatty ({version})", t.summary)).control(badge("Installed", Tone::Success, ui))
            }
            (ToolLocation::Managed { version }, Some(why)) => r
                .desc(format!("{} · goatty {version} (pinned {}: {why})", t.summary, t.version))
                .control(badge("Outdated", Tone::Warning, ui)),
            (ToolLocation::Managed { version }, None) => {
                let on = self.chosen.contains(&t.id);
                let id = t.id.clone();
                r.desc(format!("{} · update {version} → {} · {}", t.summary, t.version, setup::size(t.download))).disabled(busy).control(
                    toggle(
                        SharedString::from(format!("welcome-tool-{}", t.id)),
                        on,
                        ui,
                        self.act(cx, move |v, cx| {
                            if !v.chosen.remove(&id) {
                                v.chosen.insert(id.clone());
                            }
                            cx.notify();
                        }),
                    ),
                )
            }
            (ToolLocation::Missing, Some(why)) => r.desc(why.clone()).control(badge("Not available", Tone::Neutral, ui)),
            (ToolLocation::Missing, None) => {
                let on = self.chosen.contains(&t.id);
                let id = t.id.clone();
                let mut extra = if t.default_install { String::new() } else { " · optional".into() };
                if let Some(why) = &t.too_old {
                    extra = format!("{extra} · {why}");
                }
                r.desc(format!("{} · {}{extra}", t.summary, setup::size(t.download))).disabled(busy).control(toggle(
                    SharedString::from(format!("welcome-tool-{}", t.id)),
                    on,
                    ui,
                    self.act(cx, move |v, cx| {
                        if !v.chosen.remove(&id) {
                            v.chosen.insert(id.clone());
                        }
                        cx.notify();
                    }),
                ))
            }
        };
        r
    }

    fn import_section(&self, ui: Ui, windows: bool, cx: &Context<'_, Self>) -> Option<impl IntoElement> {
        let s = self.import.as_ref()?;
        let source = s.source.as_ref()?;
        if windows && source.kind != goatty_shell::import::Kind::PowerShell {
            return None;
        }
        let found: Vec<&str> = s.files.iter().filter(|f| f.exists).map(|f| f.path.as_str()).collect();
        let main = *found.iter().find(|f| f.ends_with("rc") || f.ends_with(".ps1")).or(found.last())?;

        let desc = match (&s.harvest, &s.failure) {
            (Some(h), _) => {
                let mut parts = Vec::new();
                let path = h.added_path().len();
                if path > 0 {
                    parts.push(format!("{path} PATH {}", if path == 1 { "folder" } else { "folders" }));
                }
                let n = h.vars.len();
                if n > 0 {
                    let word = if n == 1 { "variable" } else { "variables" };
                    parts.push(match h.vars.iter().find(|v| v.name == "EDITOR") {
                        Some(e) => format!("{n} {word} (EDITOR={})", e.value),
                        None => format!("{n} {word}"),
                    });
                }
                if parts.is_empty() {
                    format!("Found {main} · it sets nothing up beyond goatty's defaults")
                } else if windows {
                    format!(
                        "Found {main} · imports {} without running your profile's prompt or modules",
                        shell_setup::names(&parts.iter().map(String::as_str).collect::<Vec<_>>())
                    )
                } else {
                    format!(
                        "Found {main} · imports {} without loading old prompts or frameworks",
                        shell_setup::names(&parts.iter().map(String::as_str).collect::<Vec<_>>())
                    )
                }
            }
            (None, Some(f)) => format!("Found {main} · couldn't inspect it: {}", f.message),
            (None, None) if self.import_checking => format!("Found {main} · checking what it sets up…"),
            (None, None) => format!("Found {main} · imports PATH folders and environment variables"),
        };

        let on = s.enabled;
        let mut sec = settings_section(ui, "Your environment").child(
            settings_row(ui, "Bring your PATH and environment variables").desc(desc).control(toggle(
                "welcome-import",
                on,
                ui,
                self.act(cx, move |v, cx| v.set_import(!on, cx)),
            )),
        );
        sec = match &self.import_error {
            Some(e) if e.starts_with("Saved") => sec.footer(e.clone()),
            Some(e) => sec.footer(format!("Couldn't save that: {e}")),
            None => sec.footer("Your files are never modified. Change anytime in Settings → Shell."),
        };
        Some(sec)
    }

    // ---- Step 3: Look & Feel --------------------------------------------------

    fn preview_theme_target(&self, cx: &App) -> ThemeTarget {
        let app = cx.global::<AppSettings>();
        if app.file.value.theme.follow_system {
            if self.theme_target == ThemeTarget::Fixed {
                if app.system_dark { ThemeTarget::Dark } else { ThemeTarget::Light }
            } else {
                self.theme_target
            }
        } else {
            ThemeTarget::Fixed
        }
    }

    fn preview_colors(&self, cx: &App) -> goatty_config::ThemeColors {
        let app = cx.global::<AppSettings>();
        let t = &app.file.value.theme;
        let id = match self.preview_theme_target(cx) {
            ThemeTarget::Fixed => t.name.as_str(),
            ThemeTarget::Light => t.light.as_str(),
            ThemeTarget::Dark => t.dark.as_str(),
        };
        let mut colors = app.themes.get(id).map(|e| e.colors).unwrap_or(app.colors);
        if let Some(o) = t.overrides_for(id) {
            colors = o.apply(colors);
        }
        colors
    }

    fn live_preview_card(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let preview_colors = self.preview_colors(cx);
        let default_prompt = goatty_config::PromptSettings::default();
        let prompt = self.host.as_ref().map_or(&default_prompt, |h| &h.prompt);
        let starship =
            matches!(starship_state(self.status.as_ref(), self.progress.as_ref(), self.host.as_ref()), StarshipState::Available { .. });
        let shell_label = if self.is_windows() { "pwsh" } else { "zsh" };
        previews::live_terminal_preview(ui, &preview_colors, &app.client, prompt, starship, shell_label)
    }

    fn step_look_and_feel(&self, ui: Ui, vw: f32, include_preview: bool, cx: &Context<'_, Self>) -> impl IntoElement {
        let mut page = div().flex().flex_col().gap(px(22.)).child(Self::title(
            ui,
            "Make it yours",
            "Every change updates the preview live. Fine-tune anything later in Settings.",
        ));
        if include_preview {
            page = page.child(self.live_preview_card(ui, cx));
        }
        page =
            page.child(self.theme_section(ui, vw, cx)).child(self.prompt_section(ui, vw, cx)).child(self.tabs_and_text_section(ui, vw, cx));
        page
    }

    fn theme_section(&self, ui: Ui, vw: f32, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let t = app.file.value.theme.clone();
        let target = self.preview_theme_target(cx);
        let selected_id = match target {
            ThemeTarget::Fixed => t.name.clone(),
            ThemeTarget::Light => t.light.clone(),
            ThemeTarget::Dark => t.dark.clone(),
        };
        let lib = app.themes.clone();
        let mono = crate_mono(cx);
        let name = |id: &str| lib.get(id).map(|e| e.name).unwrap_or_else(|| id.to_string());
        let cards: Vec<_> = lib
            .all()
            .into_iter()
            .map(|e| {
                let mut tags = Vec::new();
                if t.follow_system && e.id == t.light {
                    tags.push("light");
                }
                if t.follow_system && e.id == t.dark {
                    tags.push("dark");
                }
                if e.user {
                    tags.push("mine");
                }
                let sel = e.id == selected_id;
                let mut entry = e;
                if let Some(o) = t.overrides_for(&entry.id) {
                    entry.colors = o.apply(entry.colors);
                }
                self.welcome_theme_card(ui, entry, sel, tags, target, mono.clone())
            })
            .collect();

        let cols = if vw >= 820. {
            5
        } else if vw >= 660. {
            4
        } else if vw >= 480. {
            3
        } else {
            2
        };

        let follow = settings_row(ui, "Follow system light/dark")
            .desc(if t.follow_system {
                format!(
                    "Light: {} · dark: {} · system is {} now",
                    name(&t.light),
                    name(&t.dark),
                    if app.system_dark { "dark" } else { "light" }
                )
            } else {
                "Automatically switch between a light and dark theme with your OS".to_string()
            })
            .control(toggle(
                "welcome-follow-system",
                t.follow_system,
                ui,
                self.act(cx, |v, cx| {
                    let follow = !cx.global::<AppSettings>().file.value.theme.follow_system;
                    AppSettings::update(cx, |s| s.theme.follow_system = follow);
                    v.theme_target = if !follow {
                        ThemeTarget::Fixed
                    } else if cx.global::<AppSettings>().system_dark {
                        ThemeTarget::Dark
                    } else {
                        ThemeTarget::Light
                    };
                    cx.notify();
                }),
            ));

        let gallery = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .when(t.follow_system, |d| {
                d.child(div().flex().items_center().justify_between().gap(px(8.)).child(kit::hint(ui, "Editing theme for")).child(
                    segmented(
                        "welcome-theme-target",
                        &[(ThemeTarget::Light, "Light mode"), (ThemeTarget::Dark, "Dark mode")],
                        &target,
                        ui,
                        {
                            let this = cx.entity().downgrade();
                            move |tg, _, cx| {
                                let _ = this.update(cx, |v, cx| {
                                    v.theme_target = tg;
                                    cx.notify();
                                });
                            }
                        },
                    ),
                ))
            })
            .child(div().grid().grid_cols(cols).gap(px(10.)).children(cards));

        settings_section(ui, "Theme").child(follow).child(gallery)
    }

    fn welcome_theme_card(
        &self,
        ui: Ui,
        entry: ThemeEntry,
        selected: bool,
        tags: Vec<&'static str>,
        target: ThemeTarget,
        mono: SharedString,
    ) -> impl IntoElement {
        let id = entry.id.clone();
        let eid: ElementId = SharedString::from(format!("welcome-theme-{}", entry.id)).into();
        previews::theme_card(ui, eid, entry, selected, tags, mono, move |_, _, cx| {
            let id = id.clone();
            AppSettings::update(cx, move |s| match target {
                ThemeTarget::Fixed => s.theme.name = id,
                ThemeTarget::Light => s.theme.light = id,
                ThemeTarget::Dark => s.theme.dark = id,
            });
        })
    }

    fn prompt_section(&self, ui: Ui, vw: f32, cx: &Context<'_, Self>) -> impl IntoElement {
        let colors = self.preview_colors(cx);
        let mono = crate_mono(cx);
        let starship = starship_state(self.status.as_ref(), self.progress.as_ref(), self.host.as_ref());
        let current = self.host.as_ref().and_then(|h| Preset::of(&h.prompt));
        let base_prompt = self.host.as_ref().map(|h| h.prompt.clone()).unwrap_or_default();
        let prompt_cols = if vw >= 680. { 4 } else { 2 };

        let desc = if self.host.is_none() {
            if self.error.is_some() {
                "Go back to Step 2 and retry connecting to pick a prompt".to_string()
            } else {
                "Checking host shell setup…".to_string()
            }
        } else {
            match &starship {
                StarshipState::Available { installing: true } => {
                    "Pick a prompt—it applies as soon as Starship finishes installing".to_string()
                }
                StarshipState::Available { installing: false } => {
                    "Pick a finished prompt; change any part of it anytime in Settings → Prompt".to_string()
                }
                StarshipState::Skipped { .. } => "Prompts other than the built-in one need Starship".to_string(),
                StarshipState::Unavailable(why) => why.clone(),
            }
        };

        let mut sec = settings_section(ui, "Prompt").desc(desc);

        if let StarshipState::Skipped { tool } = &starship {
            let install_btn = tool.clone().map(|t| {
                let label = format!("Install Starship (~{})", setup::size(t.download));
                button_with(
                    "welcome-install-starship",
                    Some(Icon::Download),
                    label,
                    ButtonKind::Primary,
                    ui,
                    self.act(cx, move |v, cx| v.start_install(vec![t.clone()], cx)),
                )
            });
            sec = sec.child(
                div()
                    .flex()
                    .flex_wrap()
                    .items_center()
                    .justify_between()
                    .gap(px(12.))
                    .px(px(16.))
                    .py(px(12.))
                    .child(
                        div().flex().items_center().gap(px(10.)).child(Icon::Info.svg().size(px(16.)).text_color(ui.accent_text)).child(
                            div()
                                .text_size(px(text::SMALL))
                                .text_color(ui.muted)
                                .child("Needs Starship (currently using goatty's minimal built-in prompt)"),
                        ),
                    )
                    .children(install_btn),
            );
        }

        let enabled = matches!(starship, StarshipState::Available { .. }) && self.host.is_some();
        let cards = Preset::ALL.map(|s| {
            let body = previews::preset_card_preview(s, &base_prompt, &colors, &mono);
            let selected = enabled && current == Some(s);
            if enabled {
                choice(ui, SharedString::from(format!("welcome-prompt-{}", s.label())), s.label(), selected, body)
                    .on_click(cx.listener(move |v, _, _, cx| v.set_prompt(s, cx)))
                    .into_any_element()
            } else {
                // Muted, non-interactive preview card when Starship is skipped or unavailable.
                div()
                    .flex_1()
                    .flex()
                    .flex_col()
                    .rounded(px(radius::of(12.)))
                    .overflow_hidden()
                    .border_2()
                    .border_color(ui.divider)
                    .opacity(0.45)
                    .child(body)
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .justify_center()
                            .h(px(32.))
                            .rounded_b(px(radius::of(10.)))
                            .bg(ui.card)
                            .text_size(px(text::SMALL))
                            .text_color(ui.muted)
                            .child(s.label()),
                    )
                    .into_any_element()
            }
        });

        sec = sec.child(div().grid().grid_cols(prompt_cols).gap(px(10.)).p(px(14.)).children(cards));

        if let Some(e) = &self.prompt_error {
            sec = sec.footer(if e.starts_with("Saved") { e.clone() } else { format!("Couldn't save the prompt: {e}") });
        }
        sec
    }

    fn tabs_and_text_section(&self, ui: Ui, vw: f32, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let s = &app.file.value;
        let colors = self.preview_colors(cx);
        let mono = crate_mono(cx);
        let shell_label = if self.is_windows() { "pwsh" } else { "zsh" };
        let tab_cards = [
            ("welcome-tabs-modern", "Modern", TabStyle::Modern),
            ("welcome-tabs-compact", "Compact", TabStyle::Compact),
            ("welcome-tabs-vertical", "Vertical", TabStyle::Vertical),
        ]
        .into_iter()
        .map(|(id, label, style)| {
            let preview = previews::tab_style_preview(style, ui, colors, mono.clone(), shell_label);
            choice(ui, id, label, s.tabs.style == style, preview)
                .on_click(move |_, _, cx| AppSettings::update(cx, |s| s.tabs.style = style))
        });

        let tab_grid = if vw >= 580. {
            div().grid().grid_cols(3).gap(px(10.)).children(tab_cards)
        } else {
            div().flex().flex_col().gap(px(10.)).children(tab_cards)
        };

        let size_hint = if cfg!(target_os = "macos") { "Cmd+= / Cmd+- in any window" } else { "Ctrl+= / Ctrl+- in any window" };

        settings_section(ui, "Tabs & text").child(settings_row(ui, "Tab style").below(tab_grid)).child(
            settings_row(ui, "Text size").desc(size_hint).control(stepper(
                "welcome-font-size",
                format!("{:.0} px", s.font.size),
                ui,
                |_, cx| AppSettings::update(cx, |s| s.font.size = (s.font.size - 1.0).max(goatty_config::FontSettings::MIN_SIZE)),
                |_, cx| AppSettings::update(cx, |s| s.font.size = (s.font.size + 1.0).min(goatty_config::FontSettings::MAX_SIZE)),
            )),
        )
    }

    // ---- Step 4: Ready --------------------------------------------------------

    fn step_ready(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let active_id = app.client.theme.active_id(app.system_dark);
        let theme_name = app.themes.get(active_id).map(|t| t.name).unwrap_or_else(|| active_id.to_string());
        // The preset's name, or the style's once it was changed.
        let prompt_name = self.host.as_ref().map(|h| Preset::of(&h.prompt).map_or(h.prompt.style.label(), Preset::label));
        let starship_active =
            matches!(starship_state(self.status.as_ref(), self.progress.as_ref(), self.host.as_ref()), StarshipState::Available { .. });
        let subtitle = ready_subtitle(&theme_name, prompt_name, starship_active, self.progress.as_ref());

        let overrides = app.client.keybindings.clone();
        let key = |action: &str| goatty_config::keys::keys_for(action, &overrides).into_iter().next();
        let splits_desc = match (key("split_right"), key("split_down")) {
            (Some(r), Some(d)) => {
                format!("Sessions stay alive when you close the window ({} splits right, {} below)", pretty_keys(&r), pretty_keys(&d))
            }
            _ => "Sessions stay alive when you close the window".to_string(),
        };

        let shortcut_row = |label: &'static str, desc: String, keystroke: Option<String>| {
            settings_row(ui, label).desc(desc).control(match keystroke {
                Some(k) => keycaps(&k, ui).into_any_element(),
                None => badge("Not bound", Tone::Neutral, ui).into_any_element(),
            })
        };

        let mut sec = settings_section(ui, "Worth knowing on day one")
            .child(shortcut_row("Command palette", "Search every command, setting, and SSH host".into(), key("command_palette")))
            .child(shortcut_row("Snippets", "Ready-made commands with fill-in-the-blank inputs".into(), key("snippets")))
            .child(shortcut_row("New tab & Splits", splits_desc, key("new_tab")));

        if fzf_ready_or_installing(self.status.as_ref(), self.progress.as_ref()) {
            sec = sec.child(shortcut_row("Fuzzy history", "Search previous commands as you type".into(), Some("ctrl-r".into())));
        }

        sec = sec
            .child(shortcut_row("Connect to a host", "SSH & tailnet hosts with your shell setup".into(), key("connect_to_host")))
            .child(shortcut_row(
                "Settings",
                if self.is_windows() {
                    "Everything else (fonts, plugins, shortcuts, profile import, sync)".into()
                } else {
                    "Everything else (fonts, plugins, shortcuts, use goatty's shell in every terminal, sync)".into()
                },
                key("open_settings"),
            ));

        let mut page = div().flex().flex_col().gap(px(22.)).child(Self::title(ui, "You're all set", subtitle));

        if let Some(p) = &self.progress
            && (!p.finished || !p.failures().is_empty())
        {
            page = page.child(div().flex().flex_col().gap(px(10.)).child(settings_window::progress_card(ui, p)).when(!p.finished, |d| {
                d.child(kit::hint(ui, "No need to wait—clicking \"Start using goatty\" finishes the install in the background.").px(px(4.)))
            }));
            if p.finished && !p.failures().is_empty() {
                page = page.child(div().flex().child(button_with(
                    "welcome-ready-retry",
                    Some(Icon::Refresh),
                    "Retry failed",
                    ButtonKind::Normal,
                    ui,
                    self.act(cx, |v, cx| v.retry_failed(cx)),
                )));
            }
        }

        page.children(self.devices_section(ui, cx)).child(sec)
    }

    /// Whether other devices may reach the host over the local network. It
    /// opens a port there, so it's asked, not assumed.
    fn devices_section(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<impl IntoElement> {
        let s = self.net.as_ref().filter(|s| s.may_share())?;
        let here = match &self.link {
            Some(link) if !link.is_local() => link.label(),
            _ => "this computer".to_string(),
        };
        let on = s.lan_available;
        let problem = self.net_error.clone().or_else(|| s.lan_error.clone().filter(|_| on));
        let request = if on { NetRequest::DisableLan } else { NetRequest::EnableLan { port: None } };
        Some(
            settings_section(ui, "Use it from your other devices")
                .child(
                    settings_row(ui, "Allow local network")
                        .icon(Icon::Globe)
                        .desc(problem.unwrap_or_else(|| lan_offer(&here)))
                        .disabled(self.net_busy)
                        .control(toggle("welcome-lan", on, ui, self.act(cx, move |v, cx| v.ask_net(request.clone(), cx)))),
                )
                .child(
                    settings_row(ui, "goatty on your phone")
                        .icon(Icon::Smartphone)
                        .desc(format!("Scan a code with the app to open {here}'s terminals there"))
                        .control(button(
                            "welcome-pair-phone",
                            "Pair a phone",
                            ButtonKind::Normal,
                            ui,
                            self.act(cx, |_, cx| cx.emit(WelcomeEvent::PairPhone)),
                        )),
                )
                .footer("You find both later in Settings → Network."),
        )
    }

    // ---- Footer ---------------------------------------------------------------

    fn install_status_pill(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let p = self.progress.as_ref()?;
        if !p.finished {
            return Some(
                div()
                    .flex_shrink_0()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(radius::pill()))
                    .bg(ui.field)
                    .flex()
                    .items_center()
                    .gap(px(7.))
                    .child(spinner("welcome-footer-spin", 13., ui.accent_text))
                    .child(div().text_size(px(text::CAPTION)).text_color(ui.muted).child(p.compact_status()))
                    .into_any_element(),
            );
        }
        let failures = p.failures();
        if failures.is_empty() {
            return Some(
                div()
                    .flex_shrink_0()
                    .h(px(28.))
                    .px(px(10.))
                    .rounded(px(radius::pill()))
                    .bg(ui.success.opacity(0.14))
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .child(Icon::Check.svg().size(px(13.)).text_color(ui.success))
                    .child(
                        div()
                            .text_size(px(text::CAPTION))
                            .font_weight(FontWeight::MEDIUM)
                            .text_color(ui.success)
                            .child("Shell tools ready"),
                    )
                    .into_any_element(),
            );
        }
        let n = failures.len();
        let label = if n == 1 { "1 tool failed · Retry".to_string() } else { format!("{n} tools failed · Retry") };
        let id: ElementId = "welcome-footer-retry".into();
        let btn = div()
            .id(id.clone())
            .role(Role::Button)
            .aria_label(SharedString::from(label.clone()))
            .flex_shrink_0()
            .h(px(28.))
            .px(px(10.))
            .rounded(px(radius::pill()))
            .bg(ui.warning.opacity(0.16))
            .hover(|s| s.bg(ui.warning.opacity(0.24)))
            .cursor_pointer()
            .flex()
            .items_center()
            .gap(px(6.))
            .tooltip(crate::ui::controls::tooltip(failures.join("\n")))
            .child(Icon::TriangleAlert.svg().size(px(13.)).text_color(ui.warning))
            .child(div().text_size(px(text::CAPTION)).font_weight(FontWeight::MEDIUM).text_color(ui.warning).child(label))
            .on_click(cx.listener(|v, _, _, cx| v.retry_failed(cx)));
        Some(focus::tab(btn, &id, ui, Ring::Outer, Scroller::Page).into_any_element())
    }

    fn footer(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let back = match self.step {
            Step::Welcome => None,
            Step::Shell => Some(Step::Welcome),
            Step::LookAndFeel => Some(Step::Shell),
            Step::Ready => Some(Step::LookAndFeel),
        };

        let left: AnyElement = match self.step {
            Step::Welcome => button(
                "welcome-skip",
                "Skip & open terminal",
                ButtonKind::Ghost,
                ui,
                self.act(cx, |_, cx| {
                    cx.emit(WelcomeEvent::Done);
                }),
            )
            .into_any_element(),
            Step::Shell | Step::LookAndFeel => {
                let mut row = div().flex().items_center().gap(px(10.)).child(button(
                    "welcome-skip",
                    "Skip setup",
                    ButtonKind::Ghost,
                    ui,
                    self.act(cx, |_, cx| cx.emit(WelcomeEvent::Done)),
                ));
                if let Some(pill) = self.install_status_pill(ui, cx) {
                    row = row.child(pill);
                }
                row.into_any_element()
            }
            Step::Ready => button(
                "welcome-open-settings",
                "Open Settings",
                ButtonKind::Ghost,
                ui,
                self.act(cx, |_, cx| cx.emit(WelcomeEvent::OpenSettings(None))),
            )
            .into_any_element(),
        };

        let selected = self.selected_tools();
        let show_install_cta =
            self.step == Step::Shell && !selected.is_empty() && !self.installing() && self.status.as_ref().is_some_and(|s| s.managed);

        let primary = match self.step {
            Step::Welcome => {
                button("welcome-next", "Get started", ButtonKind::Primary, ui, self.act_window(cx, |v, w, cx| v.go(Step::Shell, w, cx)))
            }
            Step::Shell if show_install_cta => {
                let bytes: u64 = selected.iter().map(|t| t.download).sum();
                let only_updates = selected.iter().all(|t| t.outdated().is_some());
                let label = format!("{} · {}", if only_updates { "Update & continue" } else { "Install & continue" }, setup::size(bytes));
                button_with(
                    "welcome-next",
                    Some(Icon::Download),
                    label,
                    ButtonKind::Primary,
                    ui,
                    self.act_window(cx, move |v, w, cx| {
                        v.start_install(selected.clone(), cx);
                        v.go(Step::LookAndFeel, w, cx);
                    }),
                )
            }
            Step::Shell => {
                button("welcome-next", "Continue", ButtonKind::Primary, ui, self.act_window(cx, |v, w, cx| v.go(Step::LookAndFeel, w, cx)))
            }
            Step::LookAndFeel => {
                button("welcome-next", "Continue", ButtonKind::Primary, ui, self.act_window(cx, |v, w, cx| v.go(Step::Ready, w, cx)))
            }
            Step::Ready => {
                button("welcome-next", "Start using goatty", ButtonKind::Primary, ui, self.act(cx, |_, cx| cx.emit(WelcomeEvent::Done)))
            }
        };

        div()
            .flex()
            .flex_wrap()
            .items_center()
            .gap(px(8.))
            .px(px(28.))
            .py(px(14.))
            .border_t_1()
            .border_color(ui.divider)
            .bg(ui.sidebar)
            .child(left)
            .child(div().flex_1())
            .when_some(back, |d, step| {
                d.child(button("welcome-back", "Back", ButtonKind::Normal, ui, self.act_window(cx, move |v, w, cx| v.go(step, w, cx))))
            })
            .when(show_install_cta, |d| {
                d.child(button(
                    "welcome-skip-tools",
                    "Skip tools",
                    ButtonKind::Normal,
                    ui,
                    self.act_window(cx, |v, w, cx| {
                        v.go(Step::LookAndFeel, w, cx);
                    }),
                ))
            })
            .child(primary)
    }

    fn content(&self, ui: Ui, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let viewport = window.viewport_size();
        let vw = f32::from(viewport.width);
        let vh = f32::from(viewport.height);
        let pin_preview = self.step == Step::LookAndFeel && vh >= 560.;

        let body = match self.step {
            Step::Welcome => self.step_welcome(ui, vw, cx).into_any_element(),
            Step::Shell => self.step_shell(ui, cx).into_any_element(),
            Step::LookAndFeel => self.step_look_and_feel(ui, vw, !pin_preview, cx).into_any_element(),
            Step::Ready => self.step_ready(ui, cx).into_any_element(),
        };

        div()
            .size_full()
            .relative()
            .flex()
            .flex_col()
            .bg(ui.bg)
            .text_color(ui.text)
            .font_family(cx.global::<AppSettings>().ui_font.clone())
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::focus_prev))
            .on_key_down(cx.listener(Self::on_key_down))
            // After layout: if the focused control vanished on a step transition,
            // return focus to the root so keyboard navigation keeps working.
            .child({
                let root = self.focus.clone();
                canvas(|_, _, _| (), move |_, _, window, cx| focus::rescue(&root, window, cx)).absolute().size_0()
            })
            .child(self.header(ui, vw, cx))
            .when(pin_preview, |d| {
                d.child(
                    div()
                        .flex_none()
                        .border_b_1()
                        .border_color(ui.divider)
                        .px(px(28.))
                        .pb(px(14.))
                        .flex()
                        .justify_center()
                        .child(div().w_full().max_w(px(760.)).child(self.live_preview_card(ui, cx))),
                )
            })
            .child(
                div().id("welcome-page").flex_1().min_h_0().overflow_y_scroll().smooth_scroll(&self.scroll).child(
                    div().flex().justify_center().px(px(28.)).child(div().w_full().max_w(px(760.)).pt(px(14.)).pb(px(32.)).child(body)),
                ),
            )
            .child(self.footer(ui, cx))
            .into_any_element()
    }
}

impl Render for Welcome {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        focus::begin(cx, window, &self.scroll, &self.menu_scroll);
        focus::bar(None);
        kit::set_row_notes(window.window_handle().window_id(), Default::default());
        let content = self.content(ui, window, cx);
        if focus::end() {
            window.refresh();
        }
        content
    }
}

fn crate_mono(cx: &App) -> SharedString {
    cx.global::<AppSettings>().client.font.family.clone().unwrap_or_else(|| "monospace".into()).into()
}

fn loading_card(id: impl Into<ElementId>, ui: Ui, text_label: &'static str) -> impl IntoElement {
    div()
        .flex()
        .items_center()
        .gap(px(12.))
        .p(px(18.))
        .rounded(px(radius::of(radius::CARD)))
        .bg(ui.card)
        .border_1()
        .border_color(ui.divider)
        .child(spinner(id, 18., ui.accent_text))
        .child(div().text_size(px(text::BODY)).text_color(ui.muted).child(text_label))
}

fn default_data_dir(windows: bool) -> String {
    if windows { r"%LOCALAPPDATA%\goatty".into() } else { "~/.local/share/goatty".into() }
}

fn shell_header(shell_name: &str, host_suffix: &str, windows: bool) -> (String, String) {
    let title = format!("Set up your shell ({shell_name}){host_suffix}");
    let subtitle = if windows {
        "goatty runs a managed PowerShell setup alongside your own profile—nothing in your files is modified.".to_string()
    } else {
        "goatty runs a managed zsh setup alongside your own files—nothing in your dotfiles is modified.".to_string()
    };
    (title, subtitle)
}

fn tools_reassurance_footer(data_dir: &str, windows: bool) -> String {
    let priv_note = if windows { "No administrator rights needed." } else { "No sudo." };
    format!("Downloads go to {data_dir} and are verified against pinned checksums. {priv_note}")
}

/// The shell goatty's features need on the host, when it's missing or old.
/// An older goattyd doesn't say: then only Windows PowerShell 5.1 is noticed.
fn requirement(status: &Status, windows: bool) -> Option<Requirement> {
    status.requirement.clone().or_else(|| {
        (windows && status.managed && goatty_shell::launch::is_windows_powershell(&status.program))
            .then(|| goatty_shell::requirement::powershell(&status.program, None))
            .flatten()
    })
}

fn tool_feature_title(t: &Tool) -> String {
    match t.id.as_str() {
        "starship" => "Smart prompt (Starship)".into(),
        "fzf" => "Fuzzy history & search (fzf)".into(),
        "fzf-tab" => "Fuzzy Tab completion (fzf-tab)".into(),
        "autosuggestions" => "Autosuggestions".into(),
        "syntax-highlighting" => "Syntax highlighting".into(),
        _ => t.name.clone(),
    }
}

fn tool_short_name(t: &Tool) -> &str {
    match t.id.as_str() {
        "starship" => "Smart prompt (Starship)",
        "fzf" => "Fuzzy search (fzf)",
        "fzf-tab" => "Tab completion",
        "autosuggestions" => "Autosuggestions",
        "syntax-highlighting" => "Syntax highlighting",
        _ => t.name.as_str(),
    }
}

fn starship_ready_state(host: Option<&HostSettings>) -> StarshipState {
    if host.is_some_and(|h| !h.plugin_enabled("starship")) {
        StarshipState::Unavailable("Starship is turned off in Settings → Prompt".into())
    } else {
        StarshipState::Available { installing: false }
    }
}

fn starship_state(status: Option<&Status>, progress: Option<&Progress>, host: Option<&HostSettings>) -> StarshipState {
    let installing = progress.is_some_and(|p| {
        p.tools.iter().any(|(id, _, step)| id == "starship" && matches!(step, shell_setup::Step::Waiting | shell_setup::Step::Running))
    });
    if installing {
        return StarshipState::Available { installing: true };
    }
    if progress.is_some_and(|p| p.tools.iter().any(|(id, _, step)| id == "starship" && *step == shell_setup::Step::Done)) {
        return starship_ready_state(host);
    }
    let Some(status) = status else {
        return StarshipState::Available { installing: false };
    };
    if !status.managed {
        return StarshipState::Unavailable(status.unmanaged.clone().unwrap_or_else(|| "Needs goatty's managed shell".into()));
    }
    let Some(tool) = status.tool("starship") else {
        return StarshipState::Unavailable("Starship isn't available on this host".into());
    };
    match &tool.location {
        ToolLocation::System { .. } | ToolLocation::Managed { .. } => starship_ready_state(host),
        ToolLocation::Missing => match &tool.unavailable {
            Some(why) => StarshipState::Unavailable(why.clone()),
            None => StarshipState::Skipped { tool: Some(tool.clone()) },
        },
    }
}

fn fzf_ready_or_installing(status: Option<&Status>, progress: Option<&Progress>) -> bool {
    let in_progress = progress.is_some_and(|p| {
        p.tools.iter().any(|(id, _, step)| {
            id == "fzf" && matches!(step, shell_setup::Step::Waiting | shell_setup::Step::Running | shell_setup::Step::Done)
        })
    });
    in_progress
        || status
            .and_then(|s| s.tool("fzf"))
            .is_some_and(|t| matches!(t.location, ToolLocation::System { .. } | ToolLocation::Managed { .. }))
}

fn ready_subtitle(theme_name: &str, prompt_name: Option<&str>, starship_active: bool, progress: Option<&Progress>) -> String {
    let mut parts = vec![format!("{theme_name} theme")];
    if starship_active && let Some(name) = prompt_name {
        parts.push(format!("{name} prompt"));
    }
    if let Some(p) = progress {
        let done: Vec<&str> = p.tools.iter().filter(|t| t.2 == shell_setup::Step::Done).map(|t| t.1.as_str()).collect();
        if !p.finished {
            parts.push("tools installing in the background".into());
        } else if !done.is_empty() {
            parts.push(format!("{} ready", shell_setup::names(&done)));
        }
    }
    format!("{}. Here's what's worth knowing on day one.", parts.join(" · "))
}

/// What allowing the local network means, before one does.
fn lan_offer(here: &str) -> String {
    format!("Phones and computers in your network can then find {here}. Only those you pair get in, always encrypted.")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tool(id: &str, location: ToolLocation, unavailable: Option<&str>) -> Tool {
        Tool {
            id: id.into(),
            name: id.into(),
            summary: String::new(),
            enabled: true,
            default_install: true,
            location,
            download: 5_000_000,
            version: "1.27.0".into(),
            unavailable: unavailable.map(Into::into),
            too_old: None,
        }
    }

    #[test]
    fn first_run_checks_marker_settings_and_cli_override() {
        let tmp = tempfile::tempdir().unwrap();
        let marker = tmp.path().join("welcome-shown");
        let client = tmp.path().join("settings.json");

        assert!(should_show_first_run_with(true, Some(&marker), Some(&client)));
        assert!(!should_show_first_run_with(false, Some(&marker), Some(&client)));

        std::fs::write(&client, "{}").unwrap();
        assert!(!should_show_first_run_with(true, Some(&marker), Some(&client)));

        std::fs::remove_file(&client).unwrap();
        std::fs::write(&marker, "").unwrap();
        assert!(!should_show_first_run_with(true, Some(&marker), Some(&client)));
    }

    #[test]
    fn windows_copy_avoids_unix_paths_and_zsh_terms() {
        let (title, subtitle) = shell_header("PowerShell", "", true);
        let footer = tools_reassurance_footer(&default_data_dir(true), true);
        let combined = format!("{title}\n{subtitle}\n{footer}").to_lowercase();
        assert!(title.contains("PowerShell"));
        assert!(footer.contains(r"%LOCALAPPDATA%\goatty"));
        assert!(footer.contains("No administrator rights needed."));
        for forbidden in ["~/.local/share/goatty", "sudo", "zsh", ".zshrc", ".zshenv", "dotfiles"] {
            assert!(!combined.contains(forbidden), "unexpected Unix term {forbidden:?} in {combined:?}");
        }

        let (utitle, usub) = shell_header("zsh", " on box", false);
        let ufoot = tools_reassurance_footer(&default_data_dir(false), false);
        assert_eq!(utitle, "Set up your shell (zsh) on box");
        assert!(usub.contains("managed zsh"));
        assert!(ufoot.contains("~/.local/share/goatty"));
        assert!(ufoot.contains("No sudo."));
    }

    #[test]
    fn requirement_falls_back_for_older_daemons() {
        let mut status =
            Status { managed: true, program: r"C:\Windows\System32\WindowsPowerShell\v1.0\powershell.exe".into(), ..Status::default() };
        assert!(requirement(&status, true).is_some_and(|r| !r.required));
        assert!(requirement(&status, false).is_none());
        status.program = r"C:\Program Files\PowerShell\7\pwsh.exe".into();
        assert!(requirement(&status, true).is_none());
        status.requirement = Some(goatty_shell::requirement::zsh_missing("/bin/bash"));
        assert!(requirement(&status, false).is_some_and(|r| r.required), "the host's own answer wins");
    }

    #[test]
    fn starship_state_tracks_skipped_and_installing() {
        let missing = Status {
            managed: true,
            tools: vec![tool("starship", ToolLocation::Missing, None), tool("fzf", ToolLocation::Missing, None)],
            ..Status::default()
        };
        assert!(matches!(starship_state(Some(&missing), None, None), StarshipState::Skipped { tool: Some(_) }));

        let mut progress = Progress::new(&missing.tools);
        progress.tools[0].2 = shell_setup::Step::Running;
        assert_eq!(starship_state(Some(&missing), Some(&progress), None), StarshipState::Available { installing: true });

        progress.tools[0].2 = shell_setup::Step::Done;
        progress.tools[1].2 = shell_setup::Step::Running;
        assert!(!progress.finished);
        assert_eq!(starship_state(Some(&missing), Some(&progress), None), StarshipState::Available { installing: false });

        let unavail = Status { managed: true, tools: vec![tool("starship", ToolLocation::Missing, Some("no build"))], ..Status::default() };
        assert_eq!(starship_state(Some(&unavail), None, None), StarshipState::Unavailable("no build".into()));
    }

    #[test]
    fn ready_subtitle_summarizes_selections_and_installs() {
        let starship = tool("starship", ToolLocation::Missing, None);
        let mut progress = Progress::new([&starship]);
        progress.tools[0].2 = shell_setup::Step::Running;
        let running = ready_subtitle("Goatty Night", Some("Rainbow"), true, Some(&progress));
        assert!(running.contains("Goatty Night theme"));
        assert!(running.contains("Rainbow prompt"));
        assert!(running.contains("tools installing in the background"));

        progress.tools[0].2 = shell_setup::Step::Done;
        progress.finished = true;
        let finished = ready_subtitle("Nord", Some("Lean"), true, Some(&progress));
        assert!(finished.contains("Nord theme · Lean prompt · starship ready"));
    }
}

/// Headless screenshots of the last step, written to `target/ui-gallery/`:
/// `cargo test -p goatty-app --features ui-snapshots welcome_gallery --
/// --ignored` (with a sandboxed `HOME`).
#[cfg(all(test, feature = "ui-snapshots", target_os = "linux"))]
mod snapshots {
    use std::path::PathBuf;
    use std::sync::Arc;

    use gpui::{HeadlessAppContext, size};

    use super::*;

    #[test]
    #[ignore = "renders PNGs; run with --features ui-snapshots -- --ignored"]
    fn welcome_gallery() {
        let text = Arc::new(gpui_wgpu::CosmicTextSystem::new("Inter"));
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(crate::ui::icons::Assets), gpui_platform::current_headless_renderer);
        cx.update(|cx| AppSettings::init(cx, Some((None, Default::default())), Default::default()));
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-gallery");
        std::fs::create_dir_all(&out).unwrap();
        for (width, on) in [(1000., false), (620., true)] {
            let w = cx.open_window(size(px(width), px(820.)), |window, cx| cx.new(|cx| Welcome::new(window, cx))).unwrap();
            cx.update(|cx| {
                w.update(cx, |v, _, _| {
                    v.step = Step::Ready;
                    v.net = Some(NetStatus {
                        tailscale: goatty_net::tailscale::State::NotInstalled,
                        available: false,
                        port: 7422,
                        route: goatty_net::api::RouteStatus::Off,
                        listening: false,
                        pairing: None,
                        devices: Vec::new(),
                        key: String::new(),
                        lan_available: on,
                        lan_port: 7422,
                        lan_listening: on,
                        lan_addrs: Vec::new(),
                        lan_error: None,
                        access: None,
                    });
                })
            })
            .unwrap();
            cx.run_until_parked();
            cx.update_window(w.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
            cx.capture_screenshot(w.into()).unwrap().save(out.join(format!("welcome-ready-{width}.png"))).unwrap();
        }
    }
}
