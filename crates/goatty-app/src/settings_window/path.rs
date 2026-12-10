//! The Environment page (#90, #385): the folders goatty adds to PATH on the
//! connected host (`shell.path`, edited in the host draft like every host
//! setting), with what became of each one, and the whole PATH a new shell
//! gets, each folder with where it came from. Editable entries — Windows User
//! and System Registry PATHs, writable user startup files (`.zshenv`,
//! `.zprofile`, `.zshrc`, `$PROFILE`), and `shell.path` — can be edited or
//! removed right here; external edits are staged and applied in one click
//! (prompting once for administrator rights if Windows System PATH changes).

use goatty_config::{HostSettings, is_windows_abs_path, normalize_path_entry, path_entry_problem_for};
use goatty_shell::path_edit::{self, EditSource, PathEdit, PathOp};
use goatty_shell::path_report::{self, Entry, FolderState, Origin, Report};
use gpui::{
    AnyElement, Context, Entity, FocusHandle, Focusable, FontWeight, IntoElement, MouseButton, ParentElement, SharedString, Styled,
    Subscription, Window, div, prelude::*, px,
};

use super::kit::{self, card, chip, divider, modal, row, search_field, section};
use super::{Page, SettingsWindow};
use crate::toast::{self, Toast};
use crate::ui::controls::{ButtonKind, Tone, badge, banner, button, button_with, icon_button};
use crate::ui::focus;
use crate::ui::icons::Icon;
use crate::ui::style::radius;
use crate::ui::style::{Ui, text};
use crate::ui::text_input::{TextInput, TextInputEvent};

const KEY: &str = "shell.path";
const EDIT_KEY: &str = "shell.path.edit";

/// Which entry the "Edit PATH entry" modal is currently editing.
#[derive(Clone)]
enum EditTarget {
    /// Entry at `index` in `shell.path` ("Your folders").
    Settings { index: usize, original: String },
    /// An external PATH entry (Windows User/System Registry PATH or a writable dotfile).
    External { source: EditSource, expanded: String },
}

pub struct PathPage {
    pub report: Option<Report>,
    pub loading: bool,
    pub applying: bool,
    pub error: Option<String>,
    /// The host generation the report was made with.
    generation: Option<u32>,
    /// "Find a folder" over the whole PATH.
    filter: Entity<TextInput>,
    /// Only folders that don't exist.
    missing_only: bool,
    /// Staged edits to Windows Registry PATH and/or user dotfiles, applied
    /// together when the user clicks Apply.
    staged: Vec<PathEdit>,
    /// Open "Edit PATH entry" modal state.
    edit_target: Option<EditTarget>,
    edit_input: Entity<TextInput>,
    pub modal_focus: FocusHandle,
    opener: Option<FocusHandle>,
    pub restore: Option<FocusHandle>,
    _subs: Vec<Subscription>,
}

impl PathPage {
    pub fn new(cx: &mut Context<'_, SettingsWindow>) -> Self {
        let filter = cx.new(|cx| TextInput::new("Find a folder on PATH", "", cx).bare());
        let edit_input = cx.new(|cx| TextInput::new("Folder path", "", cx).label("PATH entry"));
        let modal_focus = cx.focus_handle();
        let subs = vec![
            cx.subscribe(&filter, |_, _, ev: &TextInputEvent, cx| {
                if let TextInputEvent::Changed(_) = ev {
                    cx.notify();
                }
            }),
            cx.subscribe(&edit_input, |this, _, ev: &TextInputEvent, cx| match ev {
                TextInputEvent::Changed(_) => cx.notify(),
                TextInputEvent::Submitted(_) => this.commit_path_edit_modal(cx),
            }),
        ];
        Self {
            report: None,
            loading: false,
            applying: false,
            error: None,
            generation: None,
            filter,
            missing_only: false,
            staged: Vec::new(),
            edit_target: None,
            edit_input,
            modal_focus,
            opener: None,
            restore: None,
            _subs: subs,
        }
    }

    /// Forget the report and staged edits (another host).
    pub fn reset(&mut self) {
        self.invalidate_report();
        self.loading = false;
        self.applying = false;
        self.staged.clear();
        self.edit_target = None;
    }

    /// Mark the cached report stale after a same-host generation change,
    /// preserving any staged external PATH edits and active apply state.
    pub fn invalidate_report(&mut self) {
        self.report = None;
        self.error = None;
        self.generation = None;
    }

    /// Whether there are staged edits to external PATH sources waiting for Apply.
    pub fn has_staged(&self) -> bool {
        !self.staged.is_empty()
    }

    /// Whether applying the staged edits will prompt for Windows administrator rights.
    pub fn needs_admin(&self) -> bool {
        let elevated = self.windows_elevated();
        self.staged.iter().any(|e| e.source.requires_admin(elevated))
    }

    fn windows_elevated(&self) -> bool {
        self.report.as_ref().and_then(|r| r.windows.as_ref()).is_some_and(|w| w.elevated)
    }

    fn staged_for(&self, source: &EditSource) -> Option<&PathOp> {
        self.staged.iter().find(|e| &e.source == source).map(|e| &e.op)
    }

    fn stage(&mut self, source: EditSource, op: PathOp) {
        if let PathOp::Replace { ref new_raw } = op
            && new_raw.trim() == source.raw_value()
        {
            self.unstage(&source);
            return;
        }
        if let Some(existing) = self.staged.iter_mut().find(|e| e.source == source) {
            existing.op = op;
        } else {
            self.staged.push(PathEdit { source, op });
        }
    }

    fn unstage(&mut self, source: &EditSource) {
        self.staged.retain(|e| &e.source != source);
    }

    /// Title and subtitle for the bottom bar when external PATH edits are staged.
    pub fn staged_summary(&self) -> (String, String) {
        let n = self.staged.len();
        let title = if n == 1 { "1 PATH change ready to apply".into() } else { format!("{n} PATH changes ready to apply") };
        let elevated = self.windows_elevated();
        let mut targets: Vec<String> = Vec::new();
        for e in &self.staged {
            let mut label = e.source.target_label();
            if e.source.requires_admin(elevated) {
                label.push_str(" (asks for administrator)");
            }
            if !targets.contains(&label) {
                targets.push(label);
            }
        }
        (title, targets.join(" · "))
    }

    /// Drop staged edits whose source is no longer present in `report`.
    fn prune_staged(&mut self, report: &Report) {
        self.staged.retain(|edit| report.entries.iter().any(|e| e.edit.as_ref() == Some(&edit.source)));
    }
}

impl SettingsWindow {
    pub(super) fn path_modal_open(&self) -> bool {
        self.path.edit_target.is_some()
    }

    pub(super) fn close_path_edit_modal(&mut self, cx: &mut Context<'_, Self>) {
        if self.path.edit_target.is_none() {
            return;
        }
        self.path.edit_target = None;
        self.path.restore = Some(self.path.opener.take().unwrap_or_else(|| self.focus.clone()));
        cx.notify();
    }

    fn open_path_edit_modal(&mut self, target: EditTarget, initial: String, window: &mut Window, cx: &mut Context<'_, Self>) {
        if matches!(target, EditTarget::External { .. }) && self.path.applying {
            return;
        }
        self.path.opener = window.focused(cx);
        self.path.edit_target = Some(target);
        self.path.edit_input.update(cx, |input, cx| {
            input.set_text(initial, cx);
            input.select_all_text(cx);
        });
        let handle = self.path.edit_input.focus_handle(cx);
        window.focus(&handle, cx);
        cx.notify();
    }

    fn commit_path_edit_modal(&mut self, cx: &mut Context<'_, Self>) {
        let Some(target) = self.path.edit_target.clone() else { return };
        let text = self.path.edit_input.read(cx).text().trim().to_string();
        let windows = self.host_is_windows();
        match target {
            EditTarget::Settings { index, original } => {
                if let Some(problem) = path_entry_problem_for(windows, &text) {
                    toast::show(cx, Toast::warning("Can't save folder").body(problem).key(KEY));
                    return;
                }
                let dir = normalize_path_entry(&text);
                if dir != original
                    && self.host_value().is_some_and(|h| {
                        h.shell.path.iter().enumerate().any(|(i, existing)| i != index && same_dir_for(existing, &dir, windows))
                    })
                {
                    toast::show(cx, Toast::info(format!("{dir} is in your folders already")).key(KEY));
                    return;
                }
                self.edit_host(cx, move |h| {
                    if let Some(slot) = h.shell.path.get_mut(index) {
                        *slot = dir;
                    }
                });
                self.close_path_edit_modal(cx);
            }
            EditTarget::External { source, .. } => {
                if self.path.applying {
                    return;
                }
                if let Some(problem) = path_edit::validate_edit_value(&source, &text, windows) {
                    toast::show(cx, Toast::warning("Can't save PATH entry").body(problem).key(EDIT_KEY));
                    return;
                }
                self.path.stage(source, PathOp::Replace { new_raw: text });
                self.close_path_edit_modal(cx);
            }
        }
    }

    pub(super) fn discard_staged_path_edits(&mut self, cx: &mut Context<'_, Self>) {
        if self.path.applying {
            return;
        }
        self.path.staged.clear();
        cx.notify();
    }

    pub(super) fn apply_staged_path_edits(&mut self, cx: &mut Context<'_, Self>) {
        if self.path.applying || self.path.staged.is_empty() {
            return;
        }
        let Some(link) = self.link.clone() else {
            toast::show(cx, Toast::error("Not connected to a host").key(EDIT_KEY));
            return;
        };
        let sent = self.path.staged.clone();
        let edits = sent.clone();
        let needs_admin = self.path.needs_admin();
        self.path.applying = true;
        cx.notify();
        let toast_id = toast::show(
            cx,
            Toast::loading(if needs_admin { "Waiting for administrator permission…" } else { "Updating PATH…" }).key(EDIT_KEY),
        );
        cx.spawn(async move |this, cx| {
            let label = link.label();
            let reload = link.clone();
            let result = cx.background_executor().spawn(async move { link.edit_path(edits) }).await;
            let _ = this.update(cx, |view, cx| {
                view.path.applying = false;
                match result {
                    Ok(res) if res.cancelled => {
                        toast::update(
                            cx,
                            toast_id,
                            Toast::info("Administrator permission was cancelled")
                                .body("Nothing was changed. Your staged PATH edits are still ready to apply.")
                                .key(EDIT_KEY),
                        );
                    }
                    Ok(res) => {
                        // Remove only the edits that actually completed (preserving any
                        // failed targets or edits staged after this snapshot).
                        let to_remove = if res.completed.is_empty() && res.errors.is_empty() { &sent } else { &res.completed };
                        view.path.staged.retain(|e| !to_remove.contains(e));

                        let targets = if res.targets.is_empty() { "PATH".into() } else { res.targets.join(" and ") };
                        if !res.errors.is_empty() {
                            let mut body = res.errors.join("; ");
                            if !res.backups.is_empty() {
                                body.push_str(&format!(" (backup saved to {})", res.backups.join(", ")));
                            }
                            let title = if res.applied > 0 {
                                format!("Updated {targets}, but some changes failed")
                            } else {
                                "Couldn't update PATH".into()
                            };
                            toast::update(cx, toast_id, Toast::warning(title).body(body).key(EDIT_KEY));
                        } else if res.applied > 0 {
                            let mut body = "New terminals pick this up right away.".to_string();
                            if !res.backups.is_empty() {
                                body.push_str(&format!(" Backup saved to {}.", res.backups.join(", ")));
                            }
                            let mut t = Toast::success(format!("Updated {targets}")).body(body).key(EDIT_KEY);
                            if res.refreshed_import {
                                t = t.action("Reload shells", move |_, cx| crate::app::reload_shells_on(reload.clone(), cx));
                            }
                            toast::update(cx, toast_id, t);
                        } else {
                            toast::update(cx, toast_id, Toast::info("PATH was already up to date").key(EDIT_KEY));
                        }
                        view.load_path_report(cx);
                    }
                    Err(e) => {
                        let msg = format!("{e:#}");
                        let body = if msg.contains("unknown variant") {
                            format!("goattyd on {label} is older than this goatty and can't edit PATH entries. Update it first.")
                        } else {
                            msg
                        };
                        toast::update(cx, toast_id, Toast::error("Couldn't update PATH").body(body).key(EDIT_KEY));
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// Ask the host for its PATH again (starts a shell there).
    pub fn load_path_report(&mut self, cx: &mut Context<'_, Self>) {
        let Some(link) = self.link.clone() else {
            self.path.error = Some("This window isn't connected to a goatty host.".into());
            return;
        };
        if self.path.loading {
            return;
        }
        self.path.loading = true;
        let generation = self.host.as_ref().and_then(|h| h.generation);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let label = link.label();
            let result = cx.background_executor().spawn(async move { link.path_report() }).await;
            let _ = this.update(cx, |view, cx| {
                view.path.loading = false;
                match result {
                    Ok(r) => {
                        view.path.prune_staged(&r);
                        view.path.report = Some(r);
                        view.path.error = None;
                        view.path.generation = generation;
                    }
                    Err(e) => {
                        let e = format!("{e:#}");
                        view.path.error = Some(if e.contains("unknown variant") {
                            format!("goattyd on {label} is older than this goatty and can't report its PATH. Update it to see where each folder comes from.")
                        } else {
                            e
                        });
                    }
                }
                cx.notify();
            });
        })
        .detach();
    }

    /// The host's settings changed (applied, rolled back): the report is old.
    pub(super) fn path_host_changed(&mut self, cx: &mut Context<'_, Self>) {
        let generation = self.host.as_ref().and_then(|h| h.generation);
        if self.path.report.is_some() && self.path.generation != generation {
            if self.page == Page::Environment {
                self.load_path_report(cx);
            } else {
                self.path.invalidate_report();
            }
        }
    }

    pub(super) fn path_page(&self, ui: Ui, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let windows = self.host_is_windows();
        let shell_name = crate::shell_path::managed_shell_name(windows);
        let (notes, h) = self.host_status(ui);
        let mut page = div().flex().flex_col().gap(px(28.)).children(notes);
        let Some(h) = h else { return page.into_any_element() };
        if !crate::shell_path::managed_shell(&h, windows) {
            page = page.child(div().flex().flex_col().gap(px(10.)).child(banner(
                ui,
                Tone::Warning,
                "Your folders aren't added",
                vec![format!("Only goatty's managed {shell_name} adds them, and it isn't used on this host. Turn it on in Shell.")],
            )));
        }
        page = page.child(self.path_folders(ui, &h, cx));
        page = page.child(self.path_current(ui, &h, window, cx));
        page.into_any_element()
    }

    /// The editable list (`shell.path`) and the "Add a folder" row.
    fn path_folders(&self, ui: Ui, h: &HostSettings, cx: &Context<'_, Self>) -> impl IntoElement {
        let mono = kit::mono(cx);
        let windows = self.host_is_windows();
        let applied = self.host.as_ref().map(|v| &v.loaded.value.shell.path);
        let report = self.path.report.as_ref();
        let n = h.shell.path.len();
        let mut s = section(ui, "Your folders").desc("goatty adds these to the end of PATH in new shells, in this order");
        if n == 0 {
            s = s.child(kit::empty(
                ui,
                Icon::FolderOpen,
                "No folders added",
                "Add a folder below and the programs in it work in every new shell, without editing your dotfiles.",
            ));
        }
        for (i, entry) in h.shell.path.iter().enumerate() {
            let new = applied.is_some_and(|a| !a.contains(entry));
            let folder = report.and_then(|r| r.folders.iter().find(|f| f.entry == *entry));
            let (status, note) = match (new, folder.map(|f| &f.state)) {
                (true, _) => (Some(badge("Not applied yet", Tone::Accent, ui)), "Apply to add it to new shells".to_string()),
                (false, Some(FolderState::Used)) => {
                    let at = folder
                        .and_then(|f| report.and_then(|r| r.entries.iter().position(|e| same_dir_for(&e.dir, &f.dir, windows))))
                        .map_or(String::new(), |p| format!(", folder {} of {}", p + 1, report.map_or(0, |r| r.entries.len())));
                    (None, format!("On PATH{at}"))
                }
                (false, Some(FolderState::Missing)) => {
                    (Some(badge("Doesn't exist", Tone::Warning, ui)), "Shells skip it until the folder exists".into())
                }
                (false, Some(FolderState::NotAFolder)) => {
                    (Some(badge("Not a folder", Tone::Warning, ui)), "It's a file: shells skip it".into())
                }
                (false, Some(FolderState::Earlier { origin })) => (
                    Some(badge("Already on PATH", Tone::Neutral, ui)),
                    format!("{} adds it earlier, so this entry changes nothing", origin_text(origin)),
                ),
                (false, Some(FolderState::Dropped)) => {
                    (Some(badge("Not on PATH", Tone::Warning, ui)), "Something that runs after goatty removed it again".into())
                }
                (false, Some(FolderState::Unchecked) | None) => (None, String::new()),
            };
            let up = (i > 0).then(|| {
                icon_button(
                    ("path-up", i),
                    Icon::ChevronUp,
                    format!("Move {entry} up"),
                    ui,
                    self.act(cx, move |v, cx| {
                        v.edit_host(cx, |h| h.shell.path.swap(i - 1, i));
                    }),
                )
            });
            let down = (i + 1 < n).then(|| {
                icon_button(
                    ("path-down", i),
                    Icon::ChevronDown,
                    format!("Move {entry} down"),
                    ui,
                    self.act(cx, move |v, cx| {
                        v.edit_host(cx, |h| h.shell.path.swap(i, i + 1));
                    }),
                )
            });
            let edit_entry = entry.clone();
            let edit_btn = icon_button(
                ("path-folder-edit", i),
                Icon::Pencil,
                format!("Edit {entry}"),
                ui,
                self.act_window(cx, move |v, window, cx| {
                    v.open_path_edit_modal(EditTarget::Settings { index: i, original: edit_entry.clone() }, edit_entry.clone(), window, cx);
                }),
            );
            let remove = entry.clone();
            let trash = icon_button(
                ("path-remove", i),
                Icon::Trash,
                format!("Remove {entry} from PATH"),
                ui,
                self.act_window(cx, move |v, window, cx| {
                    // The row is going: focus waits on the Add button.
                    focus::hand_over(&v.focus, focus::Handover::Control("path-add".into()), window, cx);
                    let remove = remove.clone();
                    v.edit_host(cx, move |h| h.shell.path.retain(|d| *d != remove));
                }),
            );
            s = s.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(56.))
                    .px(px(16.))
                    .py(px(8.))
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .flex_1()
                            .min_w_0()
                            .child(
                                div()
                                    .flex()
                                    .items_center()
                                    .gap(px(8.))
                                    .child(
                                        div()
                                            .text_size(px(text::BODY))
                                            .font_family(mono.clone())
                                            .text_color(ui.text)
                                            .truncate()
                                            .child(SharedString::from(entry.clone())),
                                    )
                                    .children(status),
                            )
                            .when(!note.is_empty(), |d| {
                                d.child(div().text_size(px(text::SMALL)).text_color(ui.muted).truncate().child(SharedString::from(note)))
                            }),
                    )
                    .child(div().flex().items_center().gap(px(2.)).child(slot(up)).child(slot(down)).child(edit_btn).child(trash)),
            );
        }
        let entry = self.path_entry.clone();
        let add = self.act(cx, move |v, cx| {
            let text = entry.read(cx).text().to_string();
            v.add_path_entry(&text, cx);
        });
        let mut controls = div().flex().items_center().gap(px(8.));
        if self.link.as_ref().is_some_and(super::HostLink::is_local) {
            controls = controls.child(button_with(
                "path-browse",
                Some(Icon::FolderOpen),
                "Browse…",
                ButtonKind::Ghost,
                ui,
                self.act(cx, |v, cx| v.browse_path_entry(cx)),
            ));
        }
        controls = controls.child(button("path-add", "Add", ButtonKind::Normal, ui, add));
        s.child(row(ui, "Add a folder").desc(self.path_entry_hint(h, cx)).control(controls).below(self.path_entry.clone()))
            .footer("Also in the command palette: \"Add a folder to PATH\". Running shells pick changes up when they reload.")
    }

    /// What adding the typed folder would do, as the user types.
    fn path_entry_hint(&self, h: &HostSettings, cx: &Context<'_, Self>) -> String {
        let windows = self.host_is_windows();
        let text = self.path_entry.read(cx).text().to_string();
        if text.trim().is_empty() {
            return if windows { r"A full path: C:\… or ~\… · Enter adds it" } else { "A full path: /… or ~/… · Enter adds it" }.into();
        }
        if let Some(problem) = path_entry_problem_for(windows, &text) {
            return problem.into();
        }
        let dir = normalize_path_entry(&text);
        if h.shell.path.iter().any(|existing| same_dir_for(existing, &dir, windows)) {
            return "Already in your list".into();
        }
        let report = self.path.report.as_ref();
        let home = report.and_then(|r| r.home.as_deref()).map(std::path::Path::new);
        let expanded = path_report::expand(&dir, home);
        if let Some(e) = report.and_then(|r| r.entries.iter().find(|e| same_dir_for(&e.dir, &expanded, windows))) {
            return format!("Already on PATH: {} adds it", origin_text(&e.origin));
        }
        if self.link.as_ref().is_some_and(super::HostLink::is_local) {
            let local_home = goatty_shell::dirs::Dirs::home_dir();
            let local = path_report::expand(&dir, local_home.as_deref());
            let p = std::path::Path::new(&local);
            if !p.exists() {
                return "This folder doesn't exist yet: shells skip it until it does".into();
            }
            if !p.is_dir() {
                return "That's a file, not a folder".into();
            }
        }
        "Enter adds it".into()
    }

    /// Pick a folder on this computer for the "Add a folder" field.
    fn browse_path_entry(&mut self, cx: &mut Context<'_, Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Add to PATH".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(p) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |view, cx| {
                let text = goatty_shell::setup::tilde(&p);
                view.path_entry.update(cx, |input, cx| input.set_text(text, cx));
                cx.notify();
            });
        })
        .detach();
    }

    /// Pick a folder on this computer for the "Edit PATH entry" modal.
    fn browse_edit_modal(&mut self, cx: &mut Context<'_, Self>) {
        let use_tilde = matches!(self.path.edit_target, Some(EditTarget::Settings { .. }));
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: Some("Choose folder".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let Some(p) = paths.into_iter().next() else { return };
            let _ = this.update(cx, |view, cx| {
                let text = if use_tilde { goatty_shell::setup::tilde(&p) } else { p.display().to_string() };
                view.path.edit_input.update(cx, |input, cx| input.set_text(text, cx));
                cx.notify();
            });
        })
        .detach();
    }

    /// Stage removal of every editable missing entry that does not already have
    /// a staged edit (so staged replacements are preserved).
    fn stage_remove_missing(&mut self, cx: &mut Context<'_, Self>) {
        if self.path.applying {
            return;
        }
        let Some(report) = self.path.report.clone() else { return };
        let mut settings_remove: Vec<String> = Vec::new();
        for e in &report.entries {
            if e.exists {
                continue;
            }
            let Some(src) = &e.edit else { continue };
            match src {
                EditSource::Settings { entry } => settings_remove.push(entry.clone()),
                external => {
                    if self.path.staged_for(external).is_none() {
                        self.path.stage(external.clone(), PathOp::Remove);
                    }
                }
            }
        }
        if !settings_remove.is_empty() {
            self.edit_host(cx, move |h| h.shell.path.retain(|d| !settings_remove.contains(d)));
        }
        cx.notify();
    }

    /// The PATH a new shell gets, each folder with where it came from.
    fn path_current(&self, ui: Ui, h: &HostSettings, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let windows = self.host_is_windows();
        let refresh = button_with(
            "path-refresh",
            Some(Icon::Refresh),
            if self.path.loading { "Checking…" } else { "Check again" },
            ButtonKind::Ghost,
            ui,
            self.act(cx, |v, cx| v.load_path_report(cx)),
        );
        let s = section(ui, "PATH in a new shell")
            .desc(format!("Where shells on {} look for programs: the first folder that has it wins", self.host_label()))
            .action(refresh)
            .plain();
        let Some(r) = &self.path.report else {
            return match &self.path.error {
                Some(e) => s.child(banner(ui, Tone::Danger, "Couldn't read PATH", vec![e.clone()])).into_any_element(),
                None => s
                    .child(card(ui).child(kit::empty(
                        ui,
                        Icon::Loader,
                        "Starting a shell to read its PATH…",
                        "goatty starts your shell the way a new tab does and asks where each folder came from.",
                    )))
                    .into_any_element(),
            };
        };
        let mut s = s;
        if let Some(e) = &self.path.error {
            s = s.child(banner(ui, Tone::Danger, "Couldn't read PATH again", vec![e.clone()]));
        }
        if let Some(p) = &r.problem {
            s = s.child(banner(ui, Tone::Neutral, "Where these come from is unknown", vec![p.clone()]));
        }
        let elevated = self.path.windows_elevated();
        let query = self.path.filter.read(cx).text().trim().to_string();
        let query_lower = query.to_lowercase();
        let home = r.home.as_deref().map(std::path::Path::new);
        let wanted = path_report::expand(&normalize_path_entry(&query), home);
        let missing = r.entries.iter().filter(|e| !e.exists).count();
        let editable_missing = r
            .entries
            .iter()
            .filter(|e| {
                !e.exists
                    && e.edit.as_ref().is_some_and(|src| match src {
                        EditSource::Settings { entry } => h.shell.path.contains(entry),
                        external => self.path.staged_for(external).is_none(),
                    })
            })
            .count();
        let missing_only = self.path.missing_only;
        let shown: Vec<(usize, &Entry)> = r
            .entries
            .iter()
            .enumerate()
            .filter(|(_, e)| !missing_only || !e.exists)
            .filter(|(_, e)| {
                query.is_empty()
                    || e.dir.to_lowercase().contains(&query_lower)
                    || e.shown.to_lowercase().contains(&query_lower)
                    || e.edit.as_ref().is_some_and(|src| src.raw_value().to_lowercase().contains(&query_lower))
                    || same_dir_for(&e.dir, &wanted, windows)
            })
            .collect();
        let toggle_missing = self.act(cx, |v, cx| {
            v.path.missing_only = !v.path.missing_only;
            cx.notify();
        });
        let show_all = self.act(cx, |v, cx| {
            v.path.missing_only = false;
            cx.notify();
        });
        let mut filter_bar = div()
            .flex()
            .items_center()
            .flex_wrap()
            .gap(px(8.))
            .child(div().flex_1().min_w(px(180.)).child(search_field(ui, "path-search", &self.path.filter, window, cx)))
            .child(chip(ui, "path-all", "All", Some(r.entries.len()), !missing_only, show_all))
            .child(chip(ui, "path-missing", "Doesn't exist", Some(missing), missing_only, toggle_missing));
        if editable_missing > 0 && !self.path.applying {
            let label = if editable_missing == 1 { "Remove missing".to_string() } else { format!("Remove {editable_missing} missing") };
            filter_bar = filter_bar.child(button_with(
                "path-remove-missing",
                Some(Icon::Trash),
                label,
                ButtonKind::Ghost,
                ui,
                self.act_window(cx, |v, window, cx| {
                    v.stage_remove_missing(cx);
                    // The bulk button disappears once all missing entries are staged: hand focus
                    // to the active Apply control (external PATH Apply, settings Apply, or the
                    // adjacent filter chip if neither is visible).
                    let target = if v.path.has_staged() {
                        "path-staged-apply"
                    } else if v.draft.is_some() && !v.applying {
                        "apply"
                    } else {
                        "path-missing"
                    };
                    focus::hand_over(&v.focus, focus::Handover::Control(target.into()), window, cx);
                }),
            ));
        }
        s = s.child(filter_bar);

        // A folder typed into the search that isn't on PATH: say so, offer to add it.
        let looks_like_dir = looks_like_dir_for(&query, windows);
        if looks_like_dir && !r.entries.iter().any(|e| same_dir_for(&e.dir, &wanted, windows)) {
            let norm_q = normalize_path_entry(&query);
            let in_list = h.shell.path.iter().any(|d| same_dir_for(d, &norm_q, windows));
            let mut note = row(ui, format!("{query} isn't on PATH")).icon(Icon::Info);
            if in_list {
                note = note.desc("It's in your folders, but not applied yet or skipped");
            } else if path_entry_problem_for(windows, &query).is_none() {
                let q = query.clone();
                note = note.desc("Add it to your folders to use the programs in it").control(button(
                    "path-search-add",
                    "Add it",
                    ButtonKind::Normal,
                    ui,
                    self.act(cx, move |v, cx| v.add_path_entry(&q, cx)),
                ));
            }
            s = s.child(card(ui).child(note));
        }
        if shown.is_empty() {
            let (title, desc) = if missing_only && query.is_empty() {
                ("Every folder exists", "Nothing on PATH points to a folder that's gone.")
            } else {
                ("No folder matches", "Try part of a path, like bin or .cargo.")
            };
            return s.child(card(ui).child(kit::empty(ui, Icon::Search, title, desc))).into_any_element();
        }
        let mono = kit::mono(cx);
        let applying = self.path.applying;
        let mut list = card(ui);
        for (k, (i, e)) in shown.iter().enumerate() {
            if k > 0 {
                list = list.child(divider(ui));
            }
            let staged = e.edit.as_ref().and_then(|src| self.path.staged_for(src));
            let removed_in_settings = matches!(e.edit.as_ref(), Some(EditSource::Settings { entry }) if !h.shell.path.contains(entry));
            let is_removed = matches!(staged, Some(PathOp::Remove)) || removed_in_settings;
            let replacement = match staged {
                Some(PathOp::Replace { new_raw }) => Some(new_raw.as_str()),
                _ => None,
            };
            let needs_admin = e.edit.as_ref().is_some_and(|src| src.requires_admin(elevated));

            let origin = match &e.origin {
                Origin::Settings => badge("Your folders", Tone::Accent, ui),
                o if needs_admin => div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(22.))
                    .px(px(8.))
                    .rounded(px(radius::pill()))
                    .bg(ui.field)
                    .text_size(px(text::CAPTION))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ui.muted)
                    .child(Icon::Shield.svg().size(px(11.)).text_color(ui.muted))
                    .child(SharedString::from(origin_label(o))),
                o => badge(origin_label(o), Tone::Neutral, ui),
            };

            let display_text = replacement.unwrap_or(&e.shown).to_owned();
            let text_color = if is_removed {
                ui.faint
            } else if replacement.is_some() || e.exists {
                ui.text
            } else {
                ui.muted
            };

            let subtitle = if replacement.is_some() {
                Some(format!("was {}", e.shown))
            } else if let Some(src) = &e.edit
                && src.raw_value() != e.dir
                && src.raw_value() != e.shown
            {
                Some(src.raw_value().to_owned())
            } else {
                None
            };

            let mut actions = div().flex().items_center().gap(px(2.)).flex_shrink_0();
            let row_idx = *i;
            if let Some(src) = &e.edit {
                match (src, staged, removed_in_settings) {
                    (EditSource::Settings { entry }, _, true) => {
                        let restore_entry = entry.clone();
                        actions = actions.child(icon_button(
                            ("path-entry-undo", row_idx),
                            Icon::RotateCcw,
                            format!("Keep {entry}"),
                            ui,
                            self.act_window(cx, move |v, window, cx| {
                                focus::hand_over(&v.focus, focus::Handover::Control(("path-entry-remove", row_idx).into()), window, cx);
                                let entry = restore_entry.clone();
                                v.edit_host(cx, move |h| {
                                    if !h.shell.path.contains(&entry) {
                                        h.shell.path.push(entry);
                                    }
                                });
                            }),
                        ));
                    }
                    (EditSource::Settings { entry }, _, false) => {
                        let edit_entry = entry.clone();
                        let remove_entry = entry.clone();
                        let settings_idx = h.shell.path.iter().position(|d| d == entry);
                        if let Some(idx) = settings_idx {
                            actions = actions.child(icon_button(
                                ("path-entry-edit", row_idx),
                                Icon::Pencil,
                                format!("Edit {entry}"),
                                ui,
                                self.act_window(cx, move |v, window, cx| {
                                    v.open_path_edit_modal(
                                        EditTarget::Settings { index: idx, original: edit_entry.clone() },
                                        edit_entry.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                            ));
                        }
                        actions = actions.child(icon_button(
                            ("path-entry-remove", row_idx),
                            Icon::Trash,
                            format!("Remove {entry} from PATH"),
                            ui,
                            self.act_window(cx, move |v, window, cx| {
                                focus::hand_over(&v.focus, focus::Handover::Control(("path-entry-undo", row_idx).into()), window, cx);
                                let entry = remove_entry.clone();
                                v.edit_host(cx, move |h| h.shell.path.retain(|d| *d != entry));
                            }),
                        ));
                    }
                    (_, _, _) if applying => {
                        // External staging actions pause while an apply is in flight.
                    }
                    (external, Some(PathOp::Remove), _) => {
                        let undo_src = external.clone();
                        actions = actions.child(icon_button(
                            ("path-entry-undo", row_idx),
                            Icon::RotateCcw,
                            format!("Undo removing {}", e.shown),
                            ui,
                            self.act_window(cx, move |v, window, cx| {
                                if v.path.applying {
                                    return;
                                }
                                focus::hand_over(&v.focus, focus::Handover::Control(("path-entry-remove", row_idx).into()), window, cx);
                                v.path.unstage(&undo_src);
                                cx.notify();
                            }),
                        ));
                    }
                    (external, Some(PathOp::Replace { new_raw }), _) => {
                        let edit_src = external.clone();
                        let undo_src = external.clone();
                        let expanded = e.dir.clone();
                        let current_raw = new_raw.clone();
                        actions = actions
                            .child(icon_button(
                                ("path-entry-edit", row_idx),
                                Icon::Pencil,
                                format!("Edit {}", e.shown),
                                ui,
                                self.act_window(cx, move |v, window, cx| {
                                    v.open_path_edit_modal(
                                        EditTarget::External { source: edit_src.clone(), expanded: expanded.clone() },
                                        current_raw.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                            ))
                            .child(icon_button(
                                ("path-entry-undo", row_idx),
                                Icon::RotateCcw,
                                format!("Undo edit to {}", e.shown),
                                ui,
                                self.act_window(cx, move |v, window, cx| {
                                    if v.path.applying {
                                        return;
                                    }
                                    focus::hand_over(&v.focus, focus::Handover::Control(("path-entry-edit", row_idx).into()), window, cx);
                                    v.path.unstage(&undo_src);
                                    cx.notify();
                                }),
                            ));
                    }
                    (external, None, _) => {
                        let edit_src = external.clone();
                        let remove_src = external.clone();
                        let expanded = e.dir.clone();
                        let initial = external.raw_value().to_owned();
                        actions = actions
                            .child(icon_button(
                                ("path-entry-edit", row_idx),
                                Icon::Pencil,
                                format!("Edit {}", e.shown),
                                ui,
                                self.act_window(cx, move |v, window, cx| {
                                    v.open_path_edit_modal(
                                        EditTarget::External { source: edit_src.clone(), expanded: expanded.clone() },
                                        initial.clone(),
                                        window,
                                        cx,
                                    );
                                }),
                            ))
                            .child(icon_button(
                                ("path-entry-remove", row_idx),
                                Icon::Trash,
                                format!("Remove {} from PATH", e.shown),
                                ui,
                                self.act_window(cx, move |v, window, cx| {
                                    if v.path.applying {
                                        return;
                                    }
                                    focus::hand_over(&v.focus, focus::Handover::Control(("path-entry-undo", row_idx).into()), window, cx);
                                    v.path.stage(remove_src.clone(), PathOp::Remove);
                                    cx.notify();
                                }),
                            ));
                    }
                }
            }

            list = list.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(12.))
                    .min_h(px(44.))
                    .px(px(16.))
                    .py(px(6.))
                    .child(
                        div()
                            .w(px(28.))
                            .flex_shrink_0()
                            .text_size(px(text::SMALL))
                            .text_color(ui.faint)
                            .child(SharedString::from(format!("{}", i + 1))),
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
                                    .text_size(px(text::LABEL))
                                    .font_family(mono.clone())
                                    .text_color(text_color)
                                    .when(is_removed, Styled::line_through)
                                    .truncate()
                                    .child(SharedString::from(display_text)),
                            )
                            .when_some(subtitle, |d, sub| {
                                d.child(
                                    div()
                                        .text_size(px(text::CAPTION))
                                        .font_family(mono.clone())
                                        .text_color(ui.faint)
                                        .truncate()
                                        .child(SharedString::from(sub)),
                                )
                            }),
                    )
                    .when(is_removed, |d| d.child(badge("Will remove", Tone::Danger, ui)))
                    .when(replacement.is_some(), |d| d.child(badge("Edited", Tone::Accent, ui)))
                    .when(!is_removed && replacement.is_none() && !e.exists, |d| d.child(badge("Doesn't exist", Tone::Warning, ui)))
                    .child(origin)
                    .when(e.edit.is_some(), |d| d.child(actions)),
            );
        }
        s = s.child(list);
        if missing > 0 && !missing_only {
            let note = if editable_missing > 0 || self.path.has_staged() {
                "Folders that don't exist are usually left over from a removed tool. Edit or remove them above, then click Apply below."
            } else {
                "Folders that don't exist are harmless, but usually left over from a tool you removed: the file that adds them is shown on the right."
            };
            s = s.child(kit::hint(ui, note).px(px(4.)));
        }
        s.into_any_element()
    }

    /// Modal dialog for editing a single PATH entry (from `shell.path`, Windows
    /// Registry PATH, or a user startup file).
    pub(super) fn path_edit_modal(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let target = self.path.edit_target.as_ref()?;
        let windows = self.host_is_windows();
        let elevated = self.path.windows_elevated();
        let current_text = self.path.edit_input.read(cx).text().to_string();
        let mono = kit::mono(cx);

        let (location, expanded_note, problem, needs_admin, save_label) = match target {
            EditTarget::Settings { .. } => {
                let p = path_entry_problem_for(windows, &current_text);
                ("Stored in goatty's settings (shell.path)".to_string(), None, p, false, "Save")
            }
            EditTarget::External { source, expanded } => {
                let p = path_edit::validate_edit_value(source, &current_text, windows);
                let admin = source.requires_admin(elevated);
                let loc = if admin {
                    format!("{} · will ask for administrator permission on Apply", source.location_label())
                } else {
                    source.location_label()
                };
                let exp_note = (source.raw_value() != expanded).then(|| format!("Currently expands to {expanded}"));
                (loc, exp_note, p, admin, "Stage change")
            }
        };

        let mut body = div().flex().flex_col().gap(px(14.)).child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .text_size(px(text::SMALL))
                .text_color(ui.muted)
                .when(needs_admin, |d| d.child(Icon::Shield.svg().size(px(14.)).text_color(ui.muted)))
                .child(SharedString::from(location)),
        );

        let mut field_row = div().flex().items_center().gap(px(8.)).child(div().flex_1().min_w_0().child(self.path.edit_input.clone()));
        if self.link.as_ref().is_some_and(super::HostLink::is_local) {
            field_row = field_row.child(button_with(
                "path-edit-browse",
                Some(Icon::FolderOpen),
                "Browse…",
                ButtonKind::Normal,
                ui,
                self.act(cx, |v, cx| v.browse_edit_modal(cx)),
            ));
        }
        body = body.child(field_row);

        if let Some(problem) = problem {
            body = body.child(div().text_size(px(text::SMALL)).text_color(ui.warning).child(SharedString::from(problem)));
        } else if let Some(exp) = expanded_note {
            body = body
                .child(div().text_size(px(text::SMALL)).font_family(mono).text_color(ui.muted).truncate().child(SharedString::from(exp)));
        }

        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(button("path-edit-cancel", "Cancel", ButtonKind::Normal, ui, self.act(cx, |v, cx| v.close_path_edit_modal(cx))))
            .child(button("path-edit-save", save_label, ButtonKind::Primary, ui, self.act(cx, |v, cx| v.commit_path_edit_modal(cx))));

        Some(
            modal(ui, "path-edit-modal", "Edit PATH entry", body, footer)
                .track_focus(&self.path.modal_focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| v.close_path_edit_modal(cx)))
                .into_any_element(),
        )
    }
}

/// A button, or the room it takes (the first row can't move up), so the
/// buttons line up from row to row.
fn slot(button: Option<impl IntoElement>) -> AnyElement {
    match button {
        Some(b) => b.into_any_element(),
        None => div().size(px(30.)).flex_shrink_0().into_any_element(),
    }
}

/// Whether `query` looks like a directory path on `windows` or Unix.
fn looks_like_dir_for(query: &str, windows: bool) -> bool {
    if windows {
        is_windows_abs_path(query) || query == "~" || query.starts_with(r"~\") || query.starts_with("~/")
    } else {
        query.starts_with('/') || query == "~" || query.starts_with("~/")
    }
}

/// The same folder, give or take a trailing separator (and case/slash style on Windows).
fn same_dir_for(a: &str, b: &str, windows: bool) -> bool {
    if windows {
        let norm = |s: &str| s.trim_end_matches(['\\', '/']).replace('/', "\\").to_ascii_lowercase();
        norm(a) == norm(b)
    } else {
        std::path::Path::new(a) == std::path::Path::new(b)
    }
}

/// Short, for the badge: `~/.zprofile`, `Inherited`, `System PATH`, `User PATH`.
fn origin_label(o: &Origin) -> String {
    match o {
        Origin::Inherited => "Inherited".into(),
        Origin::Tools => "goatty's tools".into(),
        Origin::Plugins => "A plugin".into(),
        Origin::Later => "After startup".into(),
        o => o.label(),
    }
}

/// In a sentence: "Your ~/.zprofile", "The system's /etc/zsh/zprofile".
fn origin_text(o: &Origin) -> String {
    match o {
        Origin::Inherited => "The environment goatty started in".into(),
        Origin::System { file } if file == "System PATH" => "Windows system PATH".into(),
        Origin::User { file } if file == "User PATH" => "Windows user PATH".into(),
        Origin::System { file } => format!("The system's {file}"),
        Origin::User { file } => format!("Your {file}"),
        Origin::Settings => "goatty's settings".into(),
        Origin::Tools => "goatty's tools folder".into(),
        Origin::Plugins => "A plugin".into(),
        Origin::Later => "Something after startup".into(),
    }
}

impl SettingsWindow {
    /// Add `text` to shell.path, or say why it can't be.
    pub(super) fn add_path_entry(&mut self, text: &str, cx: &mut Context<'_, Self>) {
        let windows = self.host_is_windows();
        if let Some(problem) = path_entry_problem_for(windows, text) {
            toast::show(cx, Toast::warning(format!("Can't add {:?} to PATH", text.trim())).body(problem).key(KEY));
            return;
        }
        let dir = normalize_path_entry(text);
        if self.host_value().is_some_and(|h| h.shell.path.iter().any(|existing| same_dir_for(existing, &dir, windows))) {
            toast::show(cx, Toast::info(format!("{dir} is in your folders already")).key(KEY));
            return;
        }
        self.edit_host(cx, |h| h.shell.path.push(dir));
        self.path_entry.update(cx, |input, cx| input.set_text("", cx));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn folders_match_with_or_without_a_trailing_slash() {
        assert!(same_dir_for("/home/u/.cargo/bin/", "/home/u/.cargo/bin", false));
        assert!(!same_dir_for("/home/u/bin", "/home/u/bin2", false));
        assert!(same_dir_for(r"C:\Users\u\bin\", r"c:/users/u/bin", true));
        assert!(!same_dir_for(r"C:\Users\u\bin", r"C:\Users\u\bin2", true));
        assert!(looks_like_dir_for(r"C:\tools\bin", true));
        assert!(looks_like_dir_for(r"~\bin", true));
        assert!(looks_like_dir_for(r"\\server\share", true));
        assert!(!looks_like_dir_for("/usr/bin", true));
        assert!(looks_like_dir_for("/usr/bin", false));
        assert!(looks_like_dir_for("~/bin", false));
        assert_eq!(origin_text(&Origin::User { file: "~/.zprofile".into() }), "Your ~/.zprofile");
        assert_eq!(origin_text(&Origin::System { file: "System PATH".into() }), "Windows system PATH");
        assert_eq!(origin_text(&Origin::User { file: "User PATH".into() }), "Windows user PATH");
    }
}
