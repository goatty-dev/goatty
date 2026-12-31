//! Which hosts the shell pages edit (#313, #534): the "Applies to" picker
//! in the page header (or a host section's heading). **All synced hosts**
//! edits the shared config; a member host shows the values it actually
//! uses, and changing one there makes an override for that host only. The
//! picker only offers those: hosts that don't follow the shared config are
//! edited on their own, through a tab on them, and when the active tab's
//! host doesn't follow, the header shows a plain pill instead.
//!
//! Settings about one machine (`HostSettings::MACHINE`: its shell program,
//! PATH folders, startup files, editor) always edit the active tab's host,
//! whatever the picker says, and their rows carry an "Only on <host>" chip
//! where the picker is shown. Pages with only such settings (Environment)
//! show the pill.

use std::collections::HashMap;
use std::rc::Rc;

use goatty_config::shared::{self as model, Scope as SettingScope};
use goatty_config::{HostSettings, Loaded, store};
use gpui::{AnyElement, App, Context, SharedString};

use super::kit::{MenuFooter, NoteAction, RowNote, ScopeNote, opt};
use super::search::INDEX;
use super::{HostLink, HostView, Outcome, Page, SettingsWindow};
use crate::shared_sync::{self, HostProblem, Standing};
use crate::toast::{self, Toast};
use crate::ui::controls::BannerLine;
use crate::ui::style::{Ui, text};

/// What the shell pages edit.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Scope {
    /// The shared config: every host that follows it.
    All,
    /// One host, by id.
    Host(String),
}

const ALL: &str = "all";

/// Whether `page` holds settings the shared config carries, so the picker
/// means something there. Environment only has settings about one machine
/// (PATH folders); Troubleshooting is about one host's status.
pub(super) fn holds_shared(page: Page) -> bool {
    page.edits_host() && page != Page::Environment
}

/// How a host the picker offers is doing, for its dot.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Reach {
    /// Connected and up to date.
    Online,
    /// Connected, but behind or its last apply failed.
    Waiting,
    /// Not connected: its overrides wait until it connects.
    Offline,
}

/// A host goatty knows of, as the picker sees it.
#[derive(Debug, Clone)]
pub(super) struct Candidate {
    pub id: String,
    pub label: String,
    /// Follows this computer's shared config.
    pub member: bool,
    pub reach: Reach,
}

/// A host the picker offers.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct Target {
    pub id: String,
    pub label: String,
    pub this_tab: bool,
    pub reach: Reach,
}

/// The hosts the picker offers: the active tab's host first, then the
/// other members in `hosts`' order. Hosts that don't follow aren't
/// targets. `None`: no picker, because the active tab's host doesn't
/// follow (or isn't known yet).
pub(super) fn picker_targets(link: Option<&str>, hosts: &[Candidate]) -> Option<Vec<Target>> {
    let link = link?;
    let first = hosts.iter().find(|h| h.id == link && h.member)?;
    let target = |h: &Candidate| Target { id: h.id.clone(), label: h.label.clone(), this_tab: h.id == link, reach: h.reach };
    Some(std::iter::once(target(first)).chain(hosts.iter().filter(|h| h.member && h.id != link).map(target)).collect())
}

/// The picker's choices for `targets`: All synced hosts, then each host
/// under "Only one host" with a status dot.
fn picker_options(targets: &[Target], ui: Ui) -> Vec<super::kit::Opt<String>> {
    let mut out = vec![opt(ALL.to_owned(), format!("All synced hosts ({})", targets.len())).desc("Changes reach every host that syncs")];
    for (i, t) in targets.iter().enumerate() {
        let (label, desc, dot) = target_text(t);
        let o = opt(t.id.clone(), label).desc(desc).dot(match dot {
            Reach::Online => ui.success,
            Reach::Waiting => ui.warning,
            Reach::Offline => ui.faint,
        });
        out.push(if i == 0 { o.group("Only one host") } else { o });
    }
    out
}

/// A target's label and description in the picker.
fn target_text(t: &Target) -> (String, String, Reach) {
    let label = match (t.this_tab, t.reach) {
        (true, _) => format!("{} · this tab", t.label),
        (false, Reach::Offline) => format!("{} · not connected", t.label),
        (false, _) => t.label.clone(),
    };
    let desc = match t.reach {
        Reach::Offline => "A change here reaches it with the next sync".to_string(),
        Reach::Waiting => format!("Waiting to sync · a change here becomes an override for {}", t.label),
        Reach::Online => format!("A change here becomes an override for {}", t.label),
    };
    (label, desc, t.reach)
}

impl SettingsWindow {
    /// The active tab's host in the shared config, once an exchange met it.
    pub(super) fn link_host_id(&self, cx: &App) -> Option<String> {
        let link = self.link.as_ref()?;
        if !link.shares_config() {
            return None;
        }
        shared_sync::state(cx)?.id_of(link)
    }

    /// The pages show and edit the active tab's host's own file (no shared
    /// config there, or that host is the scope).
    pub(super) fn scope_is_link(&self, cx: &App) -> bool {
        match &self.scope {
            None => true,
            Some(Scope::All) => false,
            Some(Scope::Host(id)) => self.link_host_id(cx).as_deref() == Some(id.as_str()),
        }
    }

    /// Choose the scope the first time the shared config is known: never open
    /// on an empty `All synced hosts` when `This computer` isn't a member
    /// (#382); otherwise All synced hosts when the active tab's host follows.
    pub(super) fn pick_scope(&mut self, cx: &mut Context<'_, Self>) {
        // A plugin change in flight decides on the scope it started in.
        if self.scope.is_some() || self.draft.is_some() || self.plugins.is_changing() {
            return;
        }
        let Some(link_id) = self.link_host_id(cx) else { return };
        let Some(state) = shared_sync::state(cx) else { return };
        let follows = state.is_local_member() && state.member(&link_id) == Some(true);
        self.scope = Some(if follows { Scope::All } else { Scope::Host(link_id) });
        self.reload_scope(cx);
    }

    /// Reconcile the current scope when `Shared` state changes (e.g. local
    /// membership turned off while viewing `All synced hosts`).
    pub(super) fn reconcile_scope(&mut self, cx: &mut Context<'_, Self>) {
        if self.draft.is_some() || self.busy || self.plugins.is_changing() {
            return;
        }
        if self.scope.is_none() {
            self.pick_scope(cx);
            return;
        }
        if self.leave_unavailable_scope(cx) {
            return;
        }
        if self.page.edits_host() {
            self.reload_scope(cx);
        }
    }

    /// Leave a scope the picker no longer offers: `All synced hosts` once
    /// `This computer` stops following the shared config, another host once
    /// it stops following. Only when nothing
    /// blocks a scope change: a draft is never retargeted. Called again when
    /// the blocking state clears (discard, an apply finishing).
    pub(super) fn leave_unavailable_scope(&mut self, cx: &mut Context<'_, Self>) -> bool {
        if self.draft.is_some() || self.busy || self.plugins.is_changing() {
            return false;
        }
        if self.scope == Some(Scope::All)
            && shared_sync::state(cx).is_some_and(|s| !s.is_local_member())
            && let Some(link_id) = self.link_host_id(cx)
        {
            self.scope = Some(Scope::Host(link_id));
            self.reload_scope(cx);
            return true;
        }
        // A host that stopped following isn't a target any more (#534).
        if let (Some(Scope::Host(id)), Some(state), Some(link_id)) = (&self.scope, shared_sync::state(cx), self.link_host_id(cx))
            && *id != link_id
            && state.member(id) != Some(true)
        {
            self.scope = Some(if self.link_follows(cx) { Scope::All } else { Scope::Host(link_id) });
            self.reload_scope(cx);
            return true;
        }
        false
    }

    /// Switch the shell pages to `scope` (refused while changes are unapplied).
    pub(crate) fn set_scope(&mut self, scope: Scope, cx: &mut Context<'_, Self>) {
        if self.scope.as_ref() == Some(&scope) {
            return;
        }
        if self.draft.is_some()
            || self.applying
            || self.plugins.follow.is_some()
            || self.plugins.batch.is_some()
            || self.plugins.is_changing()
        {
            let (title, body) = if self.draft.is_some() {
                ("You have unapplied changes", "Apply or discard them, then choose which hosts to change.")
            } else if self.applying {
                ("Your last change is still being applied", "Choose other hosts once it's done.")
            } else {
                ("A plugin is still being installed or removed", "Choose other hosts once it's done.")
            };
            // A toast, not the result bar: nothing failed, and it goes away by itself.
            super::show_toast(cx, Toast::info(title).body(body).key("settings.scope"));
            return;
        }
        self.scope = Some(scope);
        self.outcome = None;
        self.reload_scope(cx);
    }

    /// Show the settings of the scope.
    pub(super) fn reload_scope(&mut self, cx: &mut Context<'_, Self>) {
        if self.scope_is_link(cx) {
            self.load_host(cx);
        } else if let Some(view) = self.scoped_view(cx) {
            self.host = Some(view);
            self.host_error = None;
            self.sync_prompt_inputs(cx);
        } else if let (Some(Scope::Host(id)), Some(state)) = (&self.scope, shared_sync::state(cx)) {
            // A host that keeps its own settings is only reachable through a tab on it.
            self.host = None;
            self.host_error = Some(format!("{} keeps its own settings. Open a tab on it to change them there.", state.label(id)));
        }
        cx.notify();
    }

    /// The settings of a scope that isn't the active tab's host: resolved
    /// from the shared config, with the machine values of the active tab's
    /// host, which machine rows edit in every scope (#534).
    pub(super) fn scoped_view(&self, cx: &App) -> Option<HostView> {
        let machine = self.link_settings.clone().unwrap_or_default();
        let value = match self.scope.as_ref()? {
            Scope::All => shared_sync::resolve(None, &machine, cx)?,
            // Only a host that follows has its settings in the shared config.
            Scope::Host(id) if shared_sync::state(cx)?.member(id) == Some(true) => shared_sync::resolve(Some(id), &machine, cx)?,
            Scope::Host(_) => return None,
        };
        Some(HostView {
            loaded: Loaded { value, issues: Vec::new(), unknown: Vec::new() },
            issues: Vec::new(),
            env_overrides: Vec::new(),
            generation: None,
        })
    }

    /// Whether what the pages show reaches a WSL distribution: the active
    /// tab's host is one, "Applies to" names one, or it's All synced hosts
    /// and a distribution syncs (`wsl` settings only matter there, #568).
    pub(super) fn scope_reaches_wsl(&self, cx: &App) -> bool {
        let state = shared_sync::state(cx);
        match &self.scope {
            Some(Scope::All) => state.is_some_and(|s| s.members().iter().any(|id| s.is_wsl(id))),
            Some(Scope::Host(_)) if self.scope_is_link(cx) => self.link.as_ref().is_some_and(HostLink::is_wsl),
            Some(Scope::Host(id)) => state.is_some_and(|s| s.is_wsl(id)),
            None => self.link.as_ref().is_some_and(HostLink::is_wsl),
        }
    }

    /// The "Applies to" choice for the WSL distribution `distro`, when the
    /// picker offers it (it follows the shared config like the active
    /// tab's host).
    pub(super) fn wsl_scope(&self, distro: &str, cx: &App) -> Option<String> {
        if !self.link_follows(cx) {
            return None;
        }
        let state = shared_sync::state(cx)?;
        state.wsl_id(distro).filter(|id| state.member(id) == Some(true))
    }

    /// Whether the active tab's host follows the shared config this
    /// computer follows: only then do the shell pages have a choice of
    /// hosts.
    pub(super) fn link_follows(&self, cx: &App) -> bool {
        let (Some(state), Some(id)) = (shared_sync::state(cx), self.link_host_id(cx)) else { return false };
        state.is_local_member() && state.member(&id) == Some(true)
    }

    /// The "Applies to" picker for the page header or a host section's
    /// heading (`None`: show the host pill instead). Only on pages that hold
    /// shared settings, and only when the active tab's host follows.
    pub(super) fn scope_picker(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        use gpui::{IntoElement, ParentElement, Styled, div, px};

        if !holds_shared(self.page) {
            return None;
        }
        let current = match self.scope.as_ref()? {
            Scope::All => ALL.to_owned(),
            Scope::Host(id) => id.clone(),
        };
        let state = shared_sync::state(cx)?;
        let link_id = self.link_host_id(cx);
        let hosts: Vec<Candidate> = state
            .listed()
            .into_iter()
            .map(|id| {
                let reach = match (state.online(&id), state.standing(&id)) {
                    (false, _) => Reach::Offline,
                    (true, Standing::Synced) => Reach::Online,
                    (true, _) => Reach::Waiting,
                };
                Candidate { label: state.label(&id), member: state.is_local_member() && state.member(&id) == Some(true), reach, id }
            })
            .collect();
        let targets = picker_targets(link_id.as_deref(), &hosts)?;
        let this = cx.entity().downgrade();
        let footer = MenuFooter {
            label: "Manage sync…".into(),
            on_click: Rc::new(move |_, cx| {
                let _ = this.update(cx, |v, cx| v.go(Page::Sync, cx));
            }),
        };
        let this = cx.entity().downgrade();
        let picker = self.select_with("settings-scope", "Applies to", picker_options(&targets, ui), &current, Some(footer), cx, {
            move |v: String, _, cx| {
                let scope = if v == ALL { Scope::All } else { Scope::Host(v) };
                let _ = this.update(cx, |view, cx| view.set_scope(scope, cx));
            }
        });
        Some(
            div()
                .flex()
                .items_center()
                .gap(px(8.))
                .child(div().text_size(px(text::LABEL)).text_color(ui.muted).child("Applies to"))
                .child(picker)
                .into_any_element(),
        )
    }

    /// The pill's text when there's no picker: "On devbox", and on a page
    /// with shared settings whose host doesn't follow the shared config,
    /// "On devbox · not synced" (`true`: link to Sync).
    pub(super) fn host_pill_text(&self, cx: &App) -> (String, bool) {
        if self.link.is_none() {
            return ("No host connected".into(), false);
        }
        let on = format!("On {}", self.host_label());
        if holds_shared(self.page) && !self.link_follows(cx) { (format!("{on} · not synced"), true) } else { (on, false) }
    }

    /// Where a plugin install, removal or settings change reaches, for its
    /// review and its page: "on all synced hosts" or "only on devbox",
    /// matching the picker (`None`: no shared config in play).
    pub(super) fn plugin_reach(&self, cx: &App) -> Option<String> {
        if !self.link_follows(cx) {
            return None;
        }
        match &self.scope {
            Some(Scope::All) => Some("on all synced hosts".into()),
            _ => Some(format!("only on {}", self.host_label())),
        }
    }

    /// Non-intrusive banner at the top of Shell pages when an unadopted shared
    /// config was discovered on a connected host, or when active conflicts need
    /// a choice (#382).
    pub(super) fn shared_page_banner(&self, ui: crate::ui::style::Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        use crate::ui::controls::{ButtonKind, Tone, banner, button_with};
        use crate::ui::icons::Icon;
        use gpui::{IntoElement, ParentElement, Styled};

        if !self.page.is_host() {
            return None;
        }
        let state = shared_sync::state(cx)?;
        if !state.is_local_member() {
            let avail = state.available_shared().into_iter().next()?;
            let signers = avail.signer_names();
            let desc = if signers.is_empty() || signers == avail.label {
                format!("{} has a shared shell config. Adopt it or keep this computer separate in Sync.", avail.label)
            } else {
                format!("{} follows a shared shell config (from {signers}). Adopt it or keep separate in Sync.", avail.label)
            };
            let review = button_with(
                "shell-banner-review-shared",
                Some(Icon::ArrowLeftRight),
                "Review in Sync",
                ButtonKind::Primary,
                ui,
                self.act(cx, |v, cx| v.go(Page::Sync, cx)),
            );
            return Some(
                banner(ui, Tone::Accent, format!("Shared shell config available from {}", avail.label), vec![desc])
                    .items_center()
                    .child(review)
                    .into_any_element(),
            );
        }
        let conflicts = state.conflicts();
        if !conflicts.is_empty() {
            let title = if conflicts.len() == 1 {
                "1 shared setting conflict needs a choice".to_string()
            } else {
                format!("{} shared setting conflicts need a choice", conflicts.len())
            };
            let desc = "Concurrent edits on different devices kept each host's current value safe until you choose.".to_string();
            let review = button_with(
                "shell-banner-review-conflicts",
                Some(Icon::TriangleAlert),
                "Review in Sync",
                ButtonKind::Primary,
                ui,
                self.act(cx, |v, cx| v.go(Page::Sync, cx)),
            );
            return Some(banner(ui, Tone::Warning, title, vec![desc]).items_center().child(review).into_any_element());
        }
        None
    }

    /// What the scope adds to each row of `page`: who overrides it, or that
    /// this host overrides it (with "Use shared value"), or, for a setting
    /// about one machine, which host it changes. Never disables a row: the
    /// picker only chooses where shared settings go (#534).
    pub(super) fn scope_notes(&self, page: Page, notes: &mut HashMap<SharedString, RowNote>, cx: &Context<'_, Self>) {
        let Some(scope) = self.scope.clone() else { return };
        let Some(state) = shared_sync::state(cx) else { return };
        // Machine rows say where they go when the header offers other hosts.
        let picker = holds_shared(page) && self.link_follows(cx);
        let here: SharedString = format!("Only on {}", self.host_label()).into();
        let windows = self.host_is_windows();
        for e in INDEX.iter().filter(|e| e.page == page && e.host && e.matches_platform(windows) && !e.keys.is_empty()) {
            let machine = e.keys.iter().all(|k| HostSettings::scope(k) == SettingScope::Machine);
            let note = match &scope {
                _ if machine => picker.then(|| ScopeNote { text: here.clone(), accent: false, action: None, disable: false, chip: true }),
                Scope::All => {
                    let hosts = shared_sync::overridden_on(e.keys, cx);
                    (!hosts.is_empty()).then(|| {
                        let names: Vec<String> = hosts.iter().map(|h| state.label(h)).collect();
                        let first = hosts[0].clone();
                        let this = cx.entity().downgrade();
                        let go: NoteAction = Rc::new(move |_, cx| {
                            let _ = this.update(cx, |v, cx| v.set_scope(Scope::Host(first.clone()), cx));
                        });
                        ScopeNote {
                            text: format!("Overridden on {}", names.join(", ")).into(),
                            accent: false,
                            action: Some((format!("Show {}", names[0]).into(), go)),
                            disable: false,
                            chip: false,
                        }
                    })
                }
                Scope::Host(id) if state.member(id) == Some(true) && shared_sync::overrides_any(id, e.keys, cx) => {
                    let (id, keys, label) = (id.clone(), e.keys, state.label(id));
                    let this = cx.entity().downgrade();
                    let reset: NoteAction = Rc::new(move |window, cx| {
                        let _ = this.update(cx, |v, cx| {
                            // The link goes away with the override: keep the user's place on the page.
                            crate::ui::focus::hand_over(&v.focus, crate::ui::focus::Handover::FirstOnPage, window, cx);
                            v.use_shared_value(&id, keys, cx);
                        });
                    });
                    Some(ScopeNote {
                        text: format!("Only on {label}").into(),
                        accent: true,
                        action: Some(("Use shared value".into(), reset)),
                        disable: false,
                        chip: false,
                    })
                }
                Scope::Host(_) => None,
            };
            if let Some(n) = note {
                notes.entry(SharedString::from(e.label)).or_default().scope = Some(n);
            }
        }
    }

    /// "Use shared value": drop this host's overrides of `keys`.
    fn use_shared_value(&mut self, host: &str, keys: &[&str], cx: &mut Context<'_, Self>) {
        if self.draft.is_some() || self.applying {
            self.outcome = Some(Outcome {
                ok: false,
                lines: vec!["Apply or discard the changes first, then use the shared value.".into()],
                diff: Vec::new(),
                reload: false,
                warn: false,
            });
            cx.notify();
            return;
        }
        match shared_sync::reset_overrides(host, keys, cx) {
            Ok(entries) => self.publish_entries(entries, Done::new("Uses the shared value again", ""), None, cx),
            Err(e) => {
                self.outcome =
                    Some(Outcome { ok: false, lines: vec![format!("{e:#}").into()], diff: Vec::new(), reload: false, warn: false });
                cx.notify();
            }
        }
    }

    /// Apply the draft through the shared config when the scope asks for
    /// that. Returns `false` when the draft goes to the active tab's host
    /// file as before (a host that doesn't follow).
    pub(super) fn apply_scoped(&mut self, cx: &mut Context<'_, Self>) -> bool {
        let Some(scope) = self.scope.clone() else { return false };
        let (Some(base), Some(draft)) = (self.host.as_ref().map(|h| h.loaded.value.clone()), self.draft.clone()) else { return false };
        let Some(state) = shared_sync::state(cx) else { return false };
        let link_id = self.link_host_id(cx);
        let refuse = |view: &mut Self, why: String, cx: &mut Context<'_, Self>| {
            // The draft stays, to review or discard.
            view.outcome = Some(Outcome { ok: false, lines: vec![why.into()], diff: Vec::new(), reload: false, warn: false });
            cx.notify();
            true
        };
        if scope == Scope::All && !state.is_local_member() {
            return refuse(
                self,
                "This computer no longer follows the shared config, so these changes can't be shared. Discard them, or turn sync back on in Sync.".into(),
                cx,
            );
        }
        let stale = self.changed_underneath(&base, &draft, cx);
        if !stale.is_empty() {
            return refuse(
                self,
                format!(
                    "Changed on another device while you were editing: {}. Discard to see the new values, then make your change again.",
                    stale.join(", ")
                ),
                cx,
            );
        }
        // Settings about one machine go to the active tab's host's own file, in every scope (#534).
        let machine = machine_part(&base, &draft, self.link.is_some());
        let (entries, done) = match &scope {
            Scope::All => (
                shared_sync::shared_edit(&base, &draft, cx),
                Done::new("Shared with all synced hosts", "Hosts that aren't connected get it when they next connect."),
            ),
            Scope::Host(id) => {
                let label = state.label(id);
                if state.member(id) != Some(true) {
                    if link_id.as_deref() == Some(id.as_str()) {
                        return false;
                    }
                    self.outcome = Some(Outcome {
                        ok: false,
                        lines: vec![format!("{label} keeps its own settings: open a tab there to change them.").into()],
                        diff: Vec::new(),
                        reload: false,
                        warn: false,
                    });
                    cx.notify();
                    return true;
                }
                (
                    shared_sync::override_edit(id, &base, &draft, cx),
                    Done::new(format!("Set on {label} only"), "Other hosts keep the shared values."),
                )
            }
        };
        match (entries, machine, self.link.clone()) {
            // Only this machine's own settings changed: nothing to share.
            (Ok(entries), Some(patch), Some(link)) if entries.is_empty() => {
                self.draft = None;
                self.outcome = None;
                let saved = Done::new(format!("Saved on {}", self.host_label()), "").toast();
                self.write_machine(patch, link, Some(saved), cx);
            }
            (Ok(entries), machine, _) => self.publish_entries(entries, done, machine, cx),
            (Err(e), ..) => {
                self.outcome =
                    Some(Outcome { ok: false, lines: vec![format!("{e:#}").into()], diff: Vec::new(), reload: false, warn: false })
            }
        }
        cx.notify();
        true
    }

    /// The shared keys the draft touches whose value changed in the shared
    /// config since the draft's view was loaded. Signing over them would
    /// record the draft as replacing an edit the user never saw.
    fn changed_underneath(&self, base: &HostSettings, draft: &HostSettings, cx: &App) -> Vec<String> {
        let Some(now) = self.scoped_view(cx) else { return Vec::new() };
        let (was, is) = (model::flatten(&model::sparse(base)), model::flatten(&model::sparse(&now.loaded.value)));
        model::changes(base, draft)
            .into_iter()
            .map(|(p, _)| p)
            .filter(|p| HostSettings::scope(p) != SettingScope::Machine && was.get(p) != is.get(p))
            .map(|p| model::display_path(&p))
            .collect()
    }

    /// Spread signed entries, then (optionally) apply machine-only values
    /// on the active tab's host, and show the scope again.
    fn publish_entries(&mut self, entries: Vec<model::Entry>, done: Done, machine: Option<MachinePatch>, cx: &mut Context<'_, Self>) {
        self.busy = true;
        self.applying = true;
        let link = self.link.clone();
        let this = cx.entity().downgrade();
        shared_sync::publish(entries, cx, move |result, cx| {
            let machine = match (machine, link) {
                (Some(patch), Some(link)) => Some((patch, link)),
                _ => None,
            };
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.applying = false;
                let mut lines = Vec::new();
                let mut warn = false;
                // Said once this host's own values are in too (if any).
                let mut success = None;
                let ok = match &result {
                    Ok(o) if !o.saved_anywhere() => {
                        // Not stored anywhere: keep the draft to try again.
                        lines.push("No goatty host stored the change; it's still here to apply again.".into());
                        lines.extend(o.x.errors.iter().map(|(i, e)| BannerLine::warn(format!("{}: {e}", o.links[*i].label()))));
                        false
                    }
                    Ok(o) => {
                        let problems = o.host_problems();
                        if problems.is_empty() {
                            // Everything took it: a toast, not a card over the page.
                            success = Some(done.toast());
                        } else {
                            warn = true;
                            lines = problem_lines(&problems).into_iter().map(BannerLine::from).collect();
                        }
                        true
                    }
                    Err(e) => {
                        lines.push(format!("{e:#}").into());
                        false
                    }
                };
                view.outcome = (!lines.is_empty()).then(|| Outcome { ok, lines, diff: Vec::new(), reload: false, warn });
                if ok {
                    view.draft = None;
                }
                if let (true, Some((patch, link))) = (ok, machine) {
                    view.write_machine(patch, link, success.take(), cx);
                } else if !view.leave_unavailable_scope(cx) {
                    view.reload_scope(cx);
                }
                if let Some(t) = success {
                    toast::show(cx, t);
                }
                crate::plugin_commands::refresh(cx);
                crate::snippets::refresh(cx);
                cx.notify();
            });
        });
    }
}

impl SettingsWindow {
    /// Write the machine values a draft changed onto what the active tab's
    /// host has now, then show the scope again (`success`: the toast once
    /// they're in). On failure they come back into the draft once the
    /// host's settings load.
    fn write_machine(&mut self, patch: MachinePatch, link: HostLink, success: Option<Toast>, cx: &mut Context<'_, Self>) {
        self.busy = true;
        self.applying = true;
        let retry = (link.clone(), patch.clone());
        cx.spawn(async move |this, cx| {
            let r = cx
                .background_executor()
                .spawn(async move {
                    let current = store::parse::<HostSettings>(&link.get()?.json);
                    let next = with_patch(&current.value, patch);
                    link.set(store::to_json(&next, &current.unknown), true)
                })
                .await;
            let _ = this.update(cx, |view, cx| {
                view.busy = false;
                view.applying = false;
                if r.is_err() {
                    view.pending_machine = Some(retry);
                    // Edits wait until the draft is back from the reload.
                    view.applying = true;
                }
                if !view.leave_unavailable_scope(cx) {
                    // The host's own file changed: load it again (a shared scope
                    // takes its machine values from there).
                    view.load_host(cx);
                }
                if r.is_ok()
                    && let Some(t) = success
                {
                    toast::show(cx, t);
                }
                if let Err(e) = r {
                    let line = format!(
                        "This host's own settings weren't applied: {e:#}. They come back into the draft once the host's settings load."
                    );
                    match view.outcome.as_mut() {
                        Some(o) => {
                            o.ok = false;
                            o.lines.push(line.into());
                        }
                        None => {
                            view.outcome =
                                Some(Outcome { ok: false, lines: vec![line.into()], diff: Vec::new(), reload: false, warn: false })
                        }
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// A shared scope's view loaded again after a failed machine write:
    /// the machine values that didn't make it come back into the draft.
    pub(super) fn restore_pending_machine(&mut self) {
        let Some((for_link, patch)) = self.pending_machine.take() else { return };
        if self.link.as_ref().is_some_and(|l| l.same(&for_link))
            && self.draft.is_none()
            && let Some(h) = &self.host
        {
            let draft = with_patch(&h.loaded.value, patch);
            self.draft = (draft != h.loaded.value).then_some(draft);
        }
        if !self.busy {
            self.applying = false;
        }
    }
}

/// Machine-only values a draft changed: path → new value (`None`: back to its default).
pub(super) type MachinePatch = Vec<(String, Option<serde_json::Value>)>;

/// `settings` with `patch` applied.
fn with_patch(settings: &HostSettings, patch: MachinePatch) -> HostSettings {
    let mut flat = model::flatten(&model::sparse(settings));
    for (p, v) in patch {
        match v {
            Some(v) => flat.insert(p, v),
            None => flat.remove(&p),
        };
    }
    store::parse::<HostSettings>(&model::unflatten(&flat).to_string()).value
}

/// The machine part of a draft, for the active tab's host (`None`: none
/// changed, or no host to write it to).
fn machine_part(base: &HostSettings, draft: &HostSettings, has_link: bool) -> Option<MachinePatch> {
    let patch = machine_patch(base, draft);
    (has_link && !patch.is_empty()).then_some(patch)
}

fn machine_patch(a: &HostSettings, b: &HostSettings) -> MachinePatch {
    let only = |h: &HostSettings| -> std::collections::BTreeMap<String, serde_json::Value> {
        model::flatten(&model::sparse(h)).into_iter().filter(|(p, _)| HostSettings::scope(p) == SettingScope::Machine).collect()
    };
    let (a, b) = (only(a), only(b));
    let mut out: MachinePatch = b.iter().filter(|(p, v)| a.get(*p) != Some(v)).map(|(p, v)| (p.clone(), Some(v.clone()))).collect();
    out.extend(a.keys().filter(|p| !b.contains_key(*p)).map(|p| (p.clone(), None)));
    out
}

impl SettingsWindow {
    /// Where the bar's unapplied changes go: "All synced hosts", a host, or
    /// the active tab's host.
    pub(super) fn draft_target(&self, cx: &App) -> String {
        match (&self.scope, shared_sync::state(cx)) {
            (Some(Scope::All), _) => "all synced hosts".into(),
            (Some(Scope::Host(id)), Some(state)) if !self.scope_is_link(cx) => state.label(id),
            _ => self.host_label(),
        }
    }

    /// A preview builds on the active tab's host: only there does it show
    /// what Apply writes.
    pub(super) fn preview_unavailable(&self, cx: &App) -> Option<String> {
        (!self.scope_is_link(cx)).then(|| {
            "Preview builds the shell configuration on the active tab's host. Pick that host in the picker above to preview, or Apply \
             directly."
                .to_string()
        })
    }

    /// Plugin operations reach the active tab's host only.
    pub(super) fn plugins_unavailable(&self, cx: &App) -> Option<String> {
        match (&self.scope, shared_sync::state(cx)) {
            (Some(Scope::Host(id)), Some(state)) if !self.scope_is_link(cx) => {
                Some(format!("Plugins are installed on one host at a time: open a tab on {} to change its plugins.", state.label(id)))
            }
            _ => None,
        }
    }
}

/// What a shared change says when every host took it (as a toast).
struct Done {
    title: String,
    body: String,
}

impl Done {
    fn new(title: impl Into<String>, body: impl Into<String>) -> Self {
        Self { title: title.into(), body: body.into() }
    }

    fn toast(self) -> Toast {
        let t = Toast::success(self.title).key("settings.shared-apply");
        if self.body.is_empty() { t } else { t.body(self.body) }
    }
}

/// Most lines shown for one host; the rest are on the Sync page.
const PROBLEMS_PER_HOST: usize = 2;

/// The result card for a shared change some hosts couldn't apply: a title
/// that says it was still stored, then a short line per problem, by host.
fn problem_lines(problems: &[HostProblem]) -> Vec<String> {
    let title = match problems {
        [one] => format!("Saved, but {} couldn't apply it", one.host),
        many => format!("Saved, but {} hosts couldn't apply it", many.len()),
    };
    let mut lines = vec![title];
    for p in problems {
        lines.extend(p.problems.iter().take(PROBLEMS_PER_HOST).map(|l| format!("{}: {l}", p.host)));
        if p.problems.len() > PROBLEMS_PER_HOST {
            lines.push(format!("{}: {} more on the Sync page", p.host, p.problems.len() - PROBLEMS_PER_HOST));
        }
    }
    lines.push("The change stays in the shared config; they try again on their next sync.".into());
    lines
}

#[cfg(test)]
mod tests {
    use super::*;

    fn host(id: &str, member: bool, reach: Reach) -> Candidate {
        Candidate { id: id.into(), label: id.into(), member, reach }
    }

    #[test]
    fn the_picker_offers_the_tab_host_first_then_other_members_only() {
        let hosts = [
            host("me", true, Reach::Online),
            host("pi", false, Reach::Online),
            host("devbox", true, Reach::Online),
            host("laptop", true, Reach::Offline),
            host("nas", false, Reach::Offline),
        ];
        let got = picker_targets(Some("devbox"), &hosts).expect("devbox follows");
        let ids: Vec<&str> = got.iter().map(|t| t.id.as_str()).collect();
        assert_eq!(ids, ["devbox", "me", "laptop"], "non-members aren't offered");
        assert!(got[0].this_tab && !got[1].this_tab);
        assert_eq!(target_text(&got[0]).0, "devbox · this tab");
        assert_eq!(
            target_text(&got[2]),
            ("laptop · not connected".into(), "A change here reaches it with the next sync".into(), Reach::Offline)
        );
        let waiting = Target { id: "x".into(), label: "x".into(), this_tab: false, reach: Reach::Waiting };
        assert!(target_text(&waiting).1.starts_with("Waiting to sync"));
    }

    #[test]
    fn no_picker_when_the_tab_host_does_not_follow() {
        let hosts = [host("me", true, Reach::Online), host("pi", false, Reach::Online)];
        assert_eq!(picker_targets(Some("pi"), &hosts), None);
        assert_eq!(picker_targets(Some("unknown"), &hosts), None);
        assert_eq!(picker_targets(None, &hosts), None);
    }

    #[test]
    fn pages_with_only_machine_settings_have_no_picker() {
        assert!(!holds_shared(Page::Environment));
        assert!(!holds_shared(Page::Troubleshooting));
        assert!(!holds_shared(Page::Appearance));
        for p in [Page::Shell, Page::Prompt, Page::History, Page::Aliases, Page::Plugins, Page::Tabs] {
            assert!(holds_shared(p), "{p:?}");
        }
    }

    /// Applying under All synced hosts: the shared part becomes signed
    /// entries, the machine part goes to the active tab's host's own file.
    #[test]
    fn a_shared_apply_writes_the_machine_part_to_the_tab_host() {
        let base = HostSettings::default();
        let mut draft = base.clone();
        draft.shell.path = vec!["~/bin".into()];
        draft.shell.editor = Some("nvim".into());
        draft.shell.zsh.user_rc = true;
        draft.history.size = 123;
        let patch = machine_part(&base, &draft, true).expect("machine values changed");
        let paths: Vec<&str> = patch.iter().map(|(p, _)| p.as_str()).collect();
        assert_eq!(paths, ["shell.editor", "shell.path", "shell.zsh.user_rc"]);
        let shared: Vec<String> = model::changes(&base, &draft).into_iter().map(|(p, _)| p).collect();
        assert_eq!(shared, ["history.size"]);
        // Written onto what the host has now, keeping its other values.
        // A valid value (`history.size` is clamped to 100–…): the patch is parsed like a file.
        let mut on_host = HostSettings::default();
        on_host.history.size = 700;
        let written = with_patch(&on_host, patch);
        assert_eq!((written.shell.path.as_slice(), written.shell.editor.as_deref()), (["~/bin".to_string()].as_slice(), Some("nvim")));
        assert!(written.shell.zsh.user_rc, "the switch is in");
        assert_eq!(written.history.size, 700, "the host's other values stay");
        // Back to a default removes it.
        let reset = machine_patch(&draft, &base);
        assert!(reset.iter().all(|(_, v)| v.is_none()) && reset.len() == 3);
        assert_eq!(machine_part(&base, &draft, false), None, "no host to write to");
        assert_eq!(machine_part(&base, &base, true), None);
    }
}
