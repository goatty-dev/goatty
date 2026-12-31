//! The settings window's frame: sidebar, page header, the floating bar for
//! unapplied host changes, dialogs, and `Render`.

use std::time::Duration;

use gpui::{
    AnyElement, Context, FontWeight, IntoElement, KeyDownEvent, ParentElement, Render, SharedString, Styled, Window, canvas, div,
    prelude::*, px, relative,
};

use super::kit::{self, search_field};
use super::{Group, Page, SettingsWindow, prompt};
use crate::settings::AppSettings;
use crate::ui::brand;
use crate::ui::controls::{ButtonKind, Tone, banner_lines, button, button_with, icon_button, keycap, spinner};
use crate::ui::focus::{self, Ring};
use crate::ui::icons::Icon;
use crate::ui::smooth_scroll::SmoothScrollExt;
use crate::ui::style::{Ui, radius, text};
use crate::workspace::{Caption, title_strip};
use gpui::Focusable;

/// Narrower windows get a navigation rail instead of the sidebar.
pub(super) const RAIL_BELOW: f32 = 920.;

/// How long a row opened from a search result stays highlighted.
const HIGHLIGHT: Duration = Duration::from_millis(1800);

impl SettingsWindow {
    /// Whether the draft changes something `page` shows (its sidebar dot).
    fn page_changed(&self, page: Page) -> bool {
        if page == Page::Environment && self.path.has_staged() {
            return true;
        }
        let (Some(d), Some(h)) = (&self.draft, &self.host) else { return false };
        let h = &h.loaded.value;
        let plugin = |id: &str| d.plugins.get(id) != h.plugins.get(id);
        match page {
            Page::Shell => {
                (
                    &d.shell.program,
                    d.shell.managed,
                    (d.shell.import.enabled, d.shell.import.from),
                    (d.shell.zsh.user_env, d.shell.zsh.user_rc, d.shell.powershell.user_profile),
                    d.shell.correct_commands,
                    &d.shell.editor,
                    d.shell.zsh.integration,
                    d.shell.zsh.highlight_paste,
                    d.shell.powershell.integration,
                ) != (
                    &h.shell.program,
                    h.shell.managed,
                    (h.shell.import.enabled, h.shell.import.from),
                    (h.shell.zsh.user_env, h.shell.zsh.user_rc, h.shell.powershell.user_profile),
                    h.shell.correct_commands,
                    &h.shell.editor,
                    h.shell.zsh.integration,
                    h.shell.zsh.highlight_paste,
                    h.shell.powershell.integration,
                )
            }
            // After a reboot, a host section on Tabs & panes.
            Page::Tabs => d.restore != h.restore,
            // Idle distributions, a host section on Hosts (#568).
            Page::Hosts => d.wsl != h.wsl,
            Page::Environment => (&d.shell.path, &d.shell.import.skip_vars) != (&h.shell.path, &h.shell.import.skip_vars),
            Page::Prompt => d.prompt != h.prompt || plugin("starship"),
            Page::History => d.history != h.history || plugin("fzf") || plugin("fzf-tab"),
            Page::Aliases => {
                (&d.aliases, &d.suffix_aliases) != (&h.aliases, &h.suffix_aliases)
                    || d.plugins.keys().chain(h.plugins.keys()).any(|id| {
                        let (a, b) = (d.plugins.get(id), h.plugins.get(id));
                        a.map(|p| (&p.disabled_aliases, &p.disabled_suffix_aliases))
                            != b.map(|p| (&p.disabled_aliases, &p.disabled_suffix_aliases))
                    })
            }
            Page::Snippets => d.snippets != h.snippets,
            Page::Expansions => {
                (&d.expansions, d.shell.expansions, d.shell.expansion_hint) != (&h.expansions, h.shell.expansions, h.shell.expansion_hint)
                    || d.plugins
                        .keys()
                        .chain(h.plugins.keys())
                        .any(|id| d.plugins.get(id).map(|p| &p.disabled_expansions) != h.plugins.get(id).map(|p| &p.disabled_expansions))
            }
            Page::Plugins => d.plugins != h.plugins,
            _ => false,
        }
    }

    /// The host the shell pages edit, for labels.
    pub(super) fn host_label(&self) -> String {
        self.link.as_ref().map(|l| l.label()).unwrap_or_else(|| "no host".into())
    }

    /// Where a host page (in its header) or a host section on a page for
    /// this computer (`kit::Section::host`) applies: the "Applies to"
    /// picker when the page holds shared settings and the active tab's
    /// host follows the shared config, else a pill naming that host ("On
    /// devbox", or "On devbox · not synced" with a link to Sync) (#534).
    pub(super) fn host_chip(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        if let Some(picker) = self.scope_picker(ui, cx) {
            return picker;
        }
        let (label, to_sync) = self.host_pill_text(cx);
        let pill = host_pill(ui, label);
        if !to_sync {
            return pill.into_any_element();
        }
        let id: gpui::ElementId = "host-pill-sync".into();
        let link = div()
            .id(id.clone())
            .role(gpui::Role::Link)
            .aria_label("Set up sync")
            .text_size(px(text::LABEL))
            .text_color(ui.accent_text)
            .cursor_pointer()
            .hover(|s| s.underline())
            .child("Set up sync")
            .on_click(self.listener_go(cx, Page::Sync));
        let link = focus::tab(link, &id, ui, Ring::Outer, focus::Scroller::Page);
        div().flex().items_center().gap(px(8.)).child(pill).child(link).into_any_element()
    }

    /// Whether the connected host runs Windows (managed PowerShell instead of zsh).
    pub(super) fn host_is_windows(&self) -> bool {
        self.link.as_ref().map_or(cfg!(windows), super::HostLink::is_windows)
    }

    /// Up and Down on the sidebar (a single tab stop) change the page.
    fn nav_keys(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let k = &ev.keystroke;
        if k.modifiers.modified() {
            return;
        }
        let at = Page::ALL.iter().position(|p| *p == self.page).unwrap_or(0);
        let to = match k.key.as_str() {
            "up" => at.saturating_sub(1),
            "down" => (at + 1).min(Page::ALL.len() - 1),
            "home" => 0,
            "end" => Page::ALL.len() - 1,
            // Into the page.
            "enter" | "space" | "right" => {
                cx.stop_propagation();
                if self.drawer {
                    // The page's controls are behind the drawer and the drawer is
                    // drawn after them: focus waits on the page for its first control.
                    self.drawer = false;
                    focus::hand_over(&self.focus, focus::Handover::FirstOnPage, window, cx);
                } else {
                    window.focus_next(cx);
                }
                cx.notify();
                return;
            }
            _ => return,
        };
        cx.stop_propagation();
        self.search.update(cx, |i, cx| i.set_text("", cx));
        // Up and Down browse the pages: the drawer stays until a page is chosen.
        let drawer = self.drawer;
        self.go(Page::ALL[to], cx);
        self.drawer = drawer;
    }

    /// The pages as one tab stop around `items`: the focus ring is on the current page.
    fn nav_frame(&self, handle: &gpui::FocusHandle, id: &'static str, cx: &Context<'_, Self>) -> gpui::Stateful<gpui::Div> {
        div()
            .id(id)
            .role(gpui::Role::Navigation)
            .aria_label("Settings pages")
            .track_focus(&handle.clone().tab_stop(true))
            .on_key_down(cx.listener(Self::nav_keys))
    }

    fn nav_item(&self, ui: Ui, page: Page, keyboard: bool, cx: &Context<'_, Self>) -> impl IntoElement {
        let on = page == self.page && self.search.read(cx).text().is_empty();
        // While search results show no page is selected, but focus still has a place.
        let ring = keyboard && page == self.page;
        let changed = self.page_changed(page);
        let label = page.title_for(self.host_is_windows());
        div()
            .id(page.title())
            .role(gpui::Role::Link)
            .aria_label(label)
            .aria_selected(on)
            .flex()
            .items_center()
            .gap(px(12.))
            .h(px(38.))
            // The list scrolls instead of squeezing its items (#374).
            .flex_shrink_0()
            .px(px(12.))
            .rounded(px(radius::pill()))
            .cursor_pointer()
            .when(ring, |d| d.shadow(focus::shadow(ui, Ring::Inner)))
            .text_size(px(text::BODY))
            .when(on, |d| d.bg(ui.accent_soft).text_color(ui.accent_text).font_weight(FontWeight::SEMIBOLD))
            .when(!on, |d| d.text_color(ui.text).hover(|s| s.bg(ui.field)))
            .child(page.icon().svg().size(px(18.)).text_color(if on { ui.accent_text } else { ui.muted }))
            .child(div().flex_1().child(label))
            .when(changed, |d| d.child(div().size(px(8.)).rounded(px(radius::pill())).bg(ui.warning)))
            .on_click(cx.listener(move |v, _, window, cx| {
                v.search.update(cx, |i, cx| i.set_text("", cx));
                v.go(page, cx);
                let nav = if v.drawer { v.drawer_focus.clone() } else { v.nav_focus.clone() };
                window.focus(&nav, cx);
            }))
    }

    /// The narrow window's navigation: icons with short labels (Material 3's rail).
    fn rail(&self, ui: Ui, bar: Option<Caption>, window: &Window, cx: &Context<'_, Self>) -> impl IntoElement {
        let searching = !self.search.read(cx).text().is_empty();
        let keyboard = self.nav_focus.is_focused(window) && window.last_input_was_keyboard();
        let windows = self.host_is_windows();
        let item = |page: Page| {
            let on = page == self.page && !searching;
            let changed = self.page_changed(page);
            let label = page.title_for(windows);
            div()
                .id(SharedString::from(format!("rail-{}", page.title())))
                .flex()
                .flex_col()
                .items_center()
                .gap(px(3.))
                .w_full()
                .flex_shrink_0()
                .py(px(4.))
                .cursor_pointer()
                .role(gpui::Role::Link)
                .aria_label(label)
                .aria_selected(on)
                .when(keyboard && page == self.page, |d| d.rounded(px(radius::of(radius::CONTROL))).shadow(focus::shadow(ui, Ring::Inner)))
                .group(SharedString::from(format!("rail-{}", page.title())))
                .child(
                    div()
                        .relative()
                        .w(px(52.))
                        .h(px(30.))
                        .rounded(px(radius::pill()))
                        .flex()
                        .items_center()
                        .justify_center()
                        .when(on, |d| d.bg(ui.accent_soft))
                        .when(!on, |d| d.group_hover(SharedString::from(format!("rail-{}", page.title())), |s| s.bg(ui.field)))
                        .child(page.icon().svg().size(px(18.)).text_color(if on { ui.accent_text } else { ui.muted }))
                        .when(changed, |d| {
                            d.child(div().absolute().top(px(3.)).right(px(10.)).size(px(7.)).rounded(px(radius::pill())).bg(ui.warning))
                        }),
                )
                .child(
                    div()
                        .text_center()
                        .text_size(px(11.))
                        .font_weight(if on { FontWeight::SEMIBOLD } else { FontWeight::MEDIUM })
                        .text_color(if on { ui.accent_text } else { ui.muted })
                        .child(label),
                )
                .on_click(cx.listener(move |v, _, window, cx| {
                    v.search.update(cx, |i, cx| i.set_text("", cx));
                    v.go(page, cx);
                    window.focus(&v.nav_focus, cx);
                }))
        };
        let open_drawer = |search: bool| {
            cx.listener(move |v: &mut Self, _: &gpui::ClickEvent, window: &mut Window, cx: &mut Context<'_, Self>| {
                v.drawer = true;
                let handle = if search { v.search.focus_handle(cx) } else { v.drawer_focus.clone() };
                window.focus(&handle, cx);
                cx.notify();
            })
        };
        let rail =
            div().w(px(80.)).flex_shrink_0().h_full().flex().flex_col().items_center().bg(ui.sidebar).border_r_1().border_color(ui.divider);
        crate::workspace::round_top_left(rail, window)
            .map(|d| match bar {
                Some(bar) => d.child(title_strip("rail-title-bar", bar, false, window, cx)),
                None => d.pt(px(14.)),
            })
            .gap(px(4.))
            .child(icon_button("rail-menu", Icon::Menu, "Show the sidebar", ui, |_, _| {}).size(px(40.)).on_click(open_drawer(false)))
            .child(
                icon_button("rail-search", Icon::Search, "Search settings  (/)", ui, |_, _| {}).size(px(40.)).on_click(open_drawer(true)),
            )
            .child(div().h(px(8.)))
            .child(
                self.nav_frame(&self.nav_focus, "rail-nav", cx)
                    .flex_1()
                    .min_h_0()
                    .w_full()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("rail-pages")
                            .flex_1()
                            .w_full()
                            .overflow_y_scroll()
                            .smooth_scroll(&self.rail_scroll)
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            // A divider between the groups.
                            .children(Group::ALL.into_iter().filter(|g| *g != Group::Maintenance).enumerate().flat_map(|(i, g)| {
                                (i > 0)
                                    .then(|| div().flex_shrink_0().mx(px(20.)).my(px(4.)).h(px(1.)).bg(ui.divider).into_any_element())
                                    .into_iter()
                                    .chain(g.pages().map(|p| item(p).into_any_element()))
                            })),
                    )
                    .child(
                        div()
                            .w_full()
                            .py(px(8.))
                            .border_t_1()
                            .border_color(ui.divider)
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(Group::Maintenance.pages().map(item)),
                    ),
            )
    }

    fn sidebar(
        &self,
        ui: Ui,
        handle: &gpui::FocusHandle,
        bar: Option<Caption>,
        window: &Window,
        cx: &Context<'_, Self>,
    ) -> impl IntoElement {
        let keyboard = handle.is_focused(window) && window.last_input_was_keyboard();
        let caption = |t: &'static str| {
            div()
                .flex_shrink_0()
                .px(px(12.))
                .pt(px(18.))
                .pb(px(6.))
                .text_size(px(text::CAPTION))
                .font_weight(FontWeight::SEMIBOLD)
                .text_color(ui.faint)
                .truncate()
                .child(t)
        };
        let in_drawer = handle == &self.drawer_focus;
        let sidebar = div()
            .w(px(252.))
            .flex_shrink_0()
            .h_full()
            .when(self.drawer, |d| d.w_full())
            .flex()
            .flex_col()
            .bg(ui.sidebar)
            .border_r_1()
            .border_color(ui.divider);
        // Where goatty draws the title bar, the sidebar runs to the top of
        // the window and its top moves the window (#416).
        crate::workspace::round_top_left(sidebar, window)
            .children(bar.map(|bar| title_strip(if in_drawer { "drawer-title-bar" } else { "sidebar-title-bar" }, bar, false, window, cx)))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .flex_shrink_0()
                    .gap(px(16.))
                    .px(px(14.))
                    .pt(px(if bar.is_some() { 2. } else { 20. }))
                    .pb(px(6.))
                    .child(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(10.))
                            .px(px(6.))
                            .child(brand::logo(34., &cx.global::<AppSettings>().colors))
                            .child(div().text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child("Settings")),
                    )
                    .child({
                        // While it's idle, the field shows its shortcut.
                        let idle = {
                            let i = self.search.read(cx);
                            i.text().is_empty() && !i.is_focused(window)
                        };
                        search_field(ui, "nav-search", &self.search, window, cx).when(idle, |d| d.child(keycap("/", ui)))
                    }),
            )
            .child(
                self.nav_frame(handle, if self.drawer { "drawer-nav" } else { "sidebar-nav" }, cx)
                    .flex_1()
                    .min_h_0()
                    .flex()
                    .flex_col()
                    .child(
                        div()
                            .id("nav")
                            .flex_1()
                            .overflow_y_scroll()
                            .smooth_scroll(&self.nav_scroll)
                            .px(px(10.))
                            .pb(px(10.))
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .children(Group::ALL.into_iter().filter(|g| *g != Group::Maintenance).flat_map(|g| {
                                g.title()
                                    .map(|t| caption(t).into_any_element())
                                    .into_iter()
                                    .chain(g.pages().map(|p| self.nav_item(ui, p, keyboard, cx).into_any_element()))
                            })),
                    )
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .gap(px(2.))
                            .px(px(10.))
                            .py(px(10.))
                            .border_t_1()
                            .border_color(ui.divider)
                            .children(Group::Maintenance.pages().map(|p| self.nav_item(ui, p, keyboard, cx))),
                    ),
            )
    }

    /// Title, summary (with the host for shell pages) and a back button in sub-views.
    fn header(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let searching = !self.search.read(cx).text().trim().is_empty();
        let (title, summary): (SharedString, SharedString) = if searching {
            ("Search".into(), "Settings on every page".into())
        } else if let Some((title, summary)) = self.sub_view_title() {
            (title, summary)
        } else {
            let windows = self.host_is_windows();
            (self.page.title_for(windows).into(), self.page.summary_for(windows).into())
        };
        let back = !searching && self.sub_view_title().is_some();
        div()
            .flex()
            .items_center()
            .gap(px(12.))
            .when(back, |d| d.child(icon_button("back", Icon::ArrowLeft, "Back", ui, self.act(cx, |v, cx| v.back(cx))).size(px(36.))))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(4.))
                    .min_w_0()
                    .child(div().text_size(px(text::TITLE)).font_weight(FontWeight::SEMIBOLD).text_color(ui.text).child(title))
                    .child(
                        div()
                            .flex()
                            .flex_wrap()
                            .items_center()
                            .gap(px(8.))
                            .text_size(px(text::LABEL))
                            .text_color(ui.muted)
                            .child(summary)
                            .when(
                                self.page.shows_host() && !searching,
                                // The picker (#313, #534), or the host the page is about.
                                |d| d.child(self.host_chip(ui, cx)),
                            ),
                    ),
            )
            // One "Check again" for the PATH report and the import (#529).
            .when(self.page == Page::Environment && !searching, |d| d.child(div().flex_1()).child(self.environment_check(ui, cx)))
    }

    /// A sub-view's title and summary (a plugin, an install review), if one is open.
    fn sub_view_title(&self) -> Option<(SharedString, SharedString)> {
        if let Some(title) = self.theme_editor_title() {
            return Some(title);
        }
        if self.page == Page::Prompt
            && let Some((title, summary)) = self.prompt.sub.title()
        {
            return Some((title.into(), summary.into()));
        }
        if self.page != Page::Plugins {
            return None;
        }
        if let Some(plan) = &self.plugins.plan {
            let title = match &plan.replaces {
                Some(old) if *old != plan.version => format!("Update {}", plan.name),
                Some(_) => format!("Reinstall {}", plan.name),
                None => plan.name.clone(),
            };
            let mut sub = match plan.changes() {
                Some(c) if c.from != c.to => format!("What changes from {} to {}", c.from, c.to),
                Some(_) => "Same version: reinstall it as it is".to_string(),
                None => "Review what it does before installing".to_string(),
            };
            if let Some((n, of)) = self.plugins.review_position() {
                sub.push_str(&format!(" · {n} of {of}"));
            }
            return Some((title.into(), sub.into()));
        }
        if let Some(id) = self.plugins.detail.as_ref() {
            let inst = self.plugins.catalog.as_ref()?.installed.iter().find(|i| &i.id == id)?;
            return Some((inst.manifest.name.clone().into(), inst.manifest.summary.clone().into()));
        }
        let id = self.plugins.browse_detail.as_ref()?;
        let avail = self.plugins.catalog.as_ref()?.available.iter().find(|a| &a.id == id && a.installed.is_none())?;
        Some((avail.name.clone().into(), avail.summary.clone().into()))
    }

    pub(super) fn back(&mut self, cx: &mut Context<'_, Self>) {
        if self.theme_editing() {
            self.close_theme_editor(cx);
        } else if self.page == Page::Prompt {
            self.close_prompt_modules(cx);
        } else if self.plugins.plan.is_some() && self.plugins.from_queue {
            // Back to the list: the review keeps waiting there.
            self.plugins.clear_review();
        } else if let Some(back) = self.plugins.dismiss_plan() {
            if let Some(page) = back {
                self.go(page, cx);
                return;
            }
            // The next queued review shows from its top.
            self.scroll.reset();
        } else {
            self.plugins.detail = None;
            self.plugins.browse_detail = None;
        }
        self.menu = None;
        cx.notify();
    }

    // ---- Host changes ---------------------------------------------------------------

    pub(super) fn diff_view(&self, ui: Ui, cx: &Context<'_, Self>, diff: &[(String, String)]) -> impl IntoElement {
        div()
            .id("diff")
            .max_h(px(240.))
            .overflow_y_scroll()
            .smooth_scroll(&self.diff_scroll)
            .rounded(px(radius::of(10.)))
            .bg(ui.bg)
            .border_1()
            .border_color(ui.divider)
            .p(px(10.))
            .font_family(kit::mono(cx))
            .text_size(px(text::CAPTION))
            .children(diff.iter().flat_map(|(_, text)| text.lines().map(str::to_owned).collect::<Vec<_>>()).map(|line| {
                let color = if line.starts_with("+++") || line.starts_with("---") {
                    ui.muted
                } else if line.starts_with('+') {
                    ui.success
                } else if line.starts_with('-') {
                    ui.danger
                } else if line.starts_with("@@") {
                    ui.accent_text
                } else {
                    ui.text
                };
                div().text_color(color).whitespace_nowrap().child(SharedString::from(if line.is_empty() { " ".to_string() } else { line }))
            }))
    }

    /// The bar below the page: unapplied host changes, staged PATH edits, or
    /// the result of the last preview/apply/rollback.
    fn bottom_bar(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        if self.draft.is_none() && self.outcome.is_none() && !self.path.has_staged() {
            return None;
        }
        let mut stack = div().flex().flex_col().gap(px(10.)).w_full().max_w(px(720.));
        if let Some(o) = &self.outcome {
            let tone = match (o.ok, o.warn) {
                (true, false) => Tone::Success,
                (true, true) => Tone::Warning,
                (false, _) => Tone::Danger,
            };
            let mut lines = o.lines.clone();
            let title = if lines.is_empty() { String::new() } else { lines.remove(0).text };
            let offer_reload = self.draft.is_none() && o.reload;
            let mut card = crate::ui::style::Elevation::Popover
                .card(ui)
                .flex()
                .flex_col()
                .gap(px(10.))
                .p(px(6.))
                .child(banner_lines(ui, tone, title, lines));
            let mut actions = div().flex().items_center().justify_end().gap(px(8.)).px(px(8.)).pb(px(6.));
            if !o.diff.is_empty() {
                actions = actions.child(button_with(
                    "toggle-diff",
                    Some(Icon::Code),
                    if self.show_diff { "Hide changes" } else { "Show changes" },
                    ButtonKind::Ghost,
                    ui,
                    self.act(cx, |v, cx| {
                        v.show_diff = !v.show_diff;
                        cx.notify();
                    }),
                ));
            }
            actions = actions.child(div().flex_1());
            if offer_reload {
                actions = actions.child(button_with(
                    "reload-shells",
                    Some(Icon::Refresh),
                    "Reload running shells",
                    ButtonKind::Primary,
                    ui,
                    self.act_closing_outcome(cx, |v, cx| v.reload_shells(cx)),
                ));
            }
            actions = actions.child(button(
                "dismiss",
                if offer_reload { "Not now" } else { "Dismiss" },
                ButtonKind::Normal,
                ui,
                self.act_closing_outcome(cx, |v, cx| {
                    v.outcome = None;
                    cx.notify();
                }),
            ));
            if self.show_diff && !o.diff.is_empty() {
                card = card.child(div().px(px(8.)).child(self.diff_view(ui, cx, &o.diff)));
            }
            stack = stack.child(card.child(actions));
        }
        if self.draft.is_some() {
            stack = stack.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(56.))
                    .pl(px(20.))
                    .pr(px(10.))
                    .rounded(px(radius::pill()))
                    .bg(ui.popover)
                    .shadow(crate::ui::style::Elevation::Popover.shadow(ui))
                    // While a preview or apply is on its way the pill says so where its
                    // status dot is, and the buttons (which would only be refused) go away.
                    .child(if self.applying {
                        div().flex_none().child(spinner("bar-busy", 16., ui.accent_text)).into_any_element()
                    } else {
                        div().flex_none().size(px(8.)).mx(px(4.)).rounded(px(radius::pill())).bg(ui.warning).into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(div().text_size(px(text::BODY)).font_weight(FontWeight::MEDIUM).child(if self.applying {
                                "Working on your changes…"
                            } else {
                                "Unapplied shell changes"
                            }))
                            .child(
                                div()
                                    .text_size(px(text::CAPTION))
                                    .text_color(ui.muted)
                                    .truncate()
                                    .child(SharedString::from(format!("For new sessions on {}", self.draft_target(cx)))),
                            ),
                    )
                    .when(!self.applying, |d| {
                        d.child(button("discard", "Discard", ButtonKind::Ghost, ui, self.act(cx, |v, cx| v.discard(cx))))
                            .child(button("preview", "Preview", ButtonKind::Normal, ui, self.act(cx, |v, cx| v.preview(cx))))
                            .child(button_with(
                                "apply",
                                Some(Icon::Check),
                                "Apply",
                                ButtonKind::Primary,
                                ui,
                                self.act(cx, |v, cx| v.apply(cx)),
                            ))
                    }),
            );
        }
        if self.path.has_staged() {
            let (title, subtitle) = self.path.staged_summary();
            let needs_admin = self.path.needs_admin();
            let applying = self.path.applying;
            let apply_icon = if applying {
                Icon::Loader
            } else if needs_admin {
                Icon::Shield
            } else {
                Icon::Check
            };
            let apply_label = if applying {
                "Applying…"
            } else if needs_admin {
                "Apply (Admin)"
            } else {
                "Apply"
            };
            let apply_btn = if applying {
                button_with("path-staged-apply", Some(apply_icon), apply_label, ButtonKind::Primary, ui, |_, _| {}).opacity(0.7)
            } else {
                button_with(
                    "path-staged-apply",
                    Some(apply_icon),
                    apply_label,
                    ButtonKind::Primary,
                    ui,
                    self.act(cx, |v, cx| v.apply_staged_path_edits(cx)),
                )
            };
            stack = stack.child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(10.))
                    .h(px(56.))
                    .pl(px(20.))
                    .pr(px(10.))
                    .rounded(px(radius::pill()))
                    .bg(ui.popover)
                    .shadow(crate::ui::style::Elevation::Popover.shadow(ui))
                    .child(if needs_admin {
                        Icon::Shield.svg().size(px(16.)).text_color(ui.warning).into_any_element()
                    } else {
                        div().size(px(8.)).rounded(px(radius::pill())).bg(ui.warning).into_any_element()
                    })
                    .child(
                        div()
                            .flex()
                            .flex_col()
                            .flex_1()
                            .min_w_0()
                            .child(
                                div().text_size(px(text::BODY)).font_weight(FontWeight::MEDIUM).truncate().child(SharedString::from(title)),
                            )
                            .child(div().text_size(px(text::CAPTION)).text_color(ui.muted).truncate().child(SharedString::from(subtitle))),
                    )
                    .child(button(
                        "path-staged-discard",
                        "Discard",
                        ButtonKind::Ghost,
                        ui,
                        self.act(cx, |v, cx| v.discard_staged_path_edits(cx)),
                    ))
                    .child(apply_btn),
            );
        }
        // In the flow below the page, not floating over it: the page's scroll area ends
        // above the bar, so the last row is always reachable however tall the bar is. It
        // scrolls on its own if it would take more than most of the window.
        Some(
            div()
                .id("bottom-bar")
                .flex_none()
                .max_h(relative(0.6))
                .overflow_y_scroll()
                .smooth_scroll(&self.bar_scroll)
                .px(px(32.))
                .pt(px(10.))
                .pb(px(20.))
                .flex()
                // Not stretched: the stack keeps its content height, so the scroll range covers all of it.
                .items_start()
                .justify_center()
                .child(stack)
                .into_any_element(),
        )
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        if self.record_key(ev, cx) {
            return;
        }
        let k = &ev.keystroke;
        if k.key == "escape" && !k.modifiers.modified() {
            if self.menu.is_some() {
                self.close_menu(window, cx);
            } else if self.drawer {
                self.drawer = false;
                window.focus(&self.nav_focus, cx);
            } else if self.themes.renaming.is_some() {
                self.close_rename_theme(cx);
            } else if self.aliases_modal_open() {
                self.close_alias_form(true, cx);
            } else if self.snippets_modal_open() {
                self.close_snippet_form(true, cx);
            } else if self.expansions_modal_open() {
                self.close_expansion_form(true, cx);
            } else if self.prompt_modal_open() {
                self.close_module_dialog(cx);
            } else if self.shortcuts_modal_open() {
                self.close_custom_command_form(true, cx);
            } else if self.everywhere_modal_open() {
                self.close_everywhere_dialog(cx);
            } else if self.agent_skill_modal_open() {
                self.close_agent_skill_dialog(cx);
            } else if self.trust_modal_open() {
                self.close_trust_review(cx);
            } else if self.steps_open() {
                self.close_steps(cx);
            } else if self.path_modal_open() {
                self.close_path_edit_modal(cx);
            } else if !self.search.read(cx).text().is_empty() {
                self.search.update(cx, |i, cx| i.set_text("", cx));
                window.focus(&self.focus, cx);
            } else if self.search.read(cx).is_focused(window) {
                // Empty search: Esc leaves it for the page (Tab goes on from there).
                window.focus(&self.focus, cx);
            } else if self.plugins.plan.is_some()
                || self.plugins.detail.is_some()
                || self.plugins.browse_detail.is_some()
                || self.prompt.sub != prompt::Sub::Main
                || self.theme_editing()
            {
                self.back(cx);
            } else {
                // Nothing left to dismiss: Esc closes the window, like Ctrl+W.
                window.remove_window();
                return;
            }
            cx.stop_propagation();
            cx.notify();
        }
    }

    /// The row a search result opened, while it's still highlighted.
    fn highlighted(&self, cx: &mut Context<'_, Self>) -> Option<SharedString> {
        let (label, at) = self.highlight.clone()?;
        let left = HIGHLIGHT.checked_sub(at.elapsed())?;
        // Repaint once it's over, to drop the highlight.
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(left).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
        Some(label)
    }
}

impl Render for SettingsWindow {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        let bar = crate::workspace::secondary_caption(self, window, cx);
        let content = self.content(ui, bar, window, cx);
        crate::workspace::window_frame(self, content, window, cx)
    }
}

impl SettingsWindow {
    /// The window's content; `title_bar`: goatty draws the title bar, along its top.
    fn content(&mut self, ui: Ui, title_bar: Option<Caption>, window: &mut Window, cx: &mut Context<'_, Self>) -> AnyElement {
        // The page's own close button is only for desktops that draw no
        // window buttons at all (niri, Hyprland). On Windows the system's or
        // goatty's caption buttons are always there, the traffic lights on
        // macOS, and where goatty draws the title bar (GNOME) its close
        // button replaces the page's.
        let own_title_bar =
            cfg!(any(target_os = "windows", target_os = "macos")) || window.window_decorations() != gpui::Decorations::Server;
        if std::mem::take(&mut self.focus_search_on_open) && f32::from(window.viewport_size().width) >= RAIL_BELOW {
            let search = self.search.focus_handle(cx);
            window.focus(&search, cx);
        }
        let opened_snippet = self.take_pending_snippet(window, cx);
        if let Some(d) = self.net.let_in.take().filter(|_| self.page == Page::Network && !self.dialog_open()) {
            self.open_device_steps(&d, window, cx);
        }
        focus::begin(cx, window, &self.scroll, &self.menu_scroll);
        let restore = self
            .themes
            .restore
            .take()
            .or_else(|| self.aliases.restore.take())
            .or_else(|| self.snippets.restore.take())
            .or_else(|| self.expansions.restore.take())
            .or_else(|| self.prompt.restore.take())
            .or_else(|| self.shortcuts.restore.take())
            .or_else(|| self.everywhere.restore.take())
            .or_else(|| self.agent_skill.restore.take())
            .or_else(|| self.sync.restore.take())
            .or_else(|| self.steps.restore.take())
            .or_else(|| self.path.restore.take());
        if !opened_snippet && let Some(back) = restore {
            window.focus(&back, cx);
        }
        let focus_row = self.highlighted(cx);
        kit::set_focus_row(focus_row, &self.scroll);
        kit::set_modal_scroll(Some(&self.modal_scroll));
        let query = self.search.read(cx).text().trim().to_lowercase();
        let notes = if query.is_empty() { self.row_notes(cx) } else { Default::default() };
        kit::set_row_notes(window.window_handle().window_id(), notes);
        let cx: &Context<'_, Self> = cx;
        let compact = f32::from(window.viewport_size().width) < RAIL_BELOW;
        let gutter = if compact { 24. } else { 40. };
        let pin_prompt = query.is_empty()
            && self.page == Page::Prompt
            && f32::from(window.viewport_size().height) >= 640.
            && self.host_value().is_some();
        let pinned_prompt = pin_prompt.then(|| {
            let h = self.host_value().expect("checked above");
            div().flex_shrink_0().border_b_1().border_color(ui.divider).bg(ui.bg).child(
                div().flex().justify_center().px(px(gutter)).child(
                    div()
                        .w_full()
                        .max_w(px(780.))
                        .flex()
                        .flex_col()
                        .gap(px(16.))
                        .pt(px(if title_bar.is_some() { 12. } else { 26. }))
                        .pb(px(16.))
                        .child(self.header(ui, cx))
                        .child(self.prompt_preview(ui, h, cx)),
                ),
            )
        });
        let page = if !query.is_empty() {
            self.search_results(ui, &query, cx)
        } else {
            match self.page {
                Page::Appearance => self.appearance(ui, window, cx),
                Page::Prompt => self.prompt(ui, !pin_prompt, window, cx),
                Page::Keyboard => self.keyboard_page(ui, window, cx),
                Page::Mouse => self.mouse_page(ui, cx),
                Page::Tabs => self.tabs_page(ui, cx),
                Page::Notifications => self.notifications_page(ui, cx),
                Page::Shell => self.shell(ui, cx),
                Page::Environment => self.environment_page(ui, window, cx),
                Page::History => self.history(ui, cx),
                Page::Plugins => self.plugins_page(ui, window, cx),
                Page::Aliases => self.aliases_page(ui, window, cx),
                Page::Expansions => self.expansions_page(ui, window, cx),
                Page::Snippets => self.snippets_page(ui, window, cx),
                Page::Commands => self.commands_page(ui, cx),
                Page::Hosts => self.hosts_page(ui, cx),
                Page::Network => self.network_page(ui, cx),
                Page::Sync => self.sync_page(ui, cx),
                Page::Troubleshooting => self.troubleshooting(ui, cx),
                Page::Backup => self.backup(ui, cx),
                Page::About => self.about(ui, cx),
            }
        };
        let bar = self.bottom_bar(ui, cx);
        focus::bar(bar.is_some().then_some(&self.bar_scroll));
        if bar.is_none() {
            self.bar_scroll.reset();
        }
        if !self.show_diff || self.outcome.is_none() {
            self.diff_scroll.reset();
        }
        let modal = self
            .rename_theme_modal(ui, cx)
            .or_else(|| self.alias_modal(ui, window, cx))
            .or_else(|| self.snippet_modal(ui, cx))
            .or_else(|| self.expansion_modal(ui, window, cx))
            .or_else(|| self.module_modal(ui, cx))
            .or_else(|| self.custom_command_modal(ui, window, cx))
            .or_else(|| self.everywhere_modal(ui, cx))
            .or_else(|| self.agent_skill_modal(ui, cx))
            .or_else(|| self.trust_modal(ui, cx))
            .or_else(|| self.steps_modal(ui, cx))
            .or_else(|| self.path_edit_modal(ui, cx));
        kit::set_modal_scroll(None);
        if modal.is_none() {
            self.modal_scroll.reset();
        }
        let nav = if compact {
            self.rail(ui, title_bar, window, cx).into_any_element()
        } else {
            self.sidebar(ui, &self.nav_focus, title_bar, window, cx).into_any_element()
        };
        // The drawer: the full sidebar over the page, closed by a click beside it.
        let drawer = (compact && self.drawer).then(|| {
            crate::workspace::round_top(div(), window)
                .id("drawer-scrim")
                .absolute()
                .inset_0()
                .bg(ui.scrim)
                .occlude()
                .on_click(cx.listener(|v, _, window, cx| {
                    v.drawer = false;
                    window.focus(&v.nav_focus, cx);
                    cx.notify();
                }))
                .child(
                    div()
                        .id("drawer")
                        .track_focus(&self.drawer_trap)
                        .h_full()
                        .w(px(280.))
                        .occlude()
                        .shadow_2xl()
                        .child(self.sidebar(ui, &self.drawer_focus, title_bar, window, cx))
                        .on_click(|_, _, cx| cx.stop_propagation()),
                )
        });
        let root = crate::workspace::round_top(div(), window)
            .size_full()
            .relative()
            .flex()
            .bg(ui.bg)
            .text_color(ui.text)
            .font_family(cx.global::<AppSettings>().ui_font.clone())
            .key_context(if self.is_recording_shortcut() { "SettingsWindow recording" } else { super::CONTEXT })
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::close))
            .on_action(cx.listener(Self::focus_next_control))
            .on_action(cx.listener(Self::focus_prev_control))
            .on_action(cx.listener(Self::focus_search))
            .on_action(cx.listener(Self::next_page))
            .on_action(cx.listener(Self::prev_page))
            .on_action(cx.listener(Self::dismiss_notifications))
            .on_action(cx.listener(Self::press_notification_button))
            .on_key_down(cx.listener(Self::on_key))
            .child(nav)
            // After layout: a focused control that is gone gives its focus to the page.
            .child({
                let root = self.focus.clone();
                canvas(|_, _, _| (), move |_, _, window, cx| focus::rescue(&root, window, cx)).absolute().size_0()
            })
            .child(
                div()
                    .relative()
                    .flex()
                    .flex_col()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    // Over the page: the window buttons, in the page's color.
                    .children(title_bar.map(|bar| title_strip("page-title-bar", bar, true, window, cx)))
                    .children(pinned_prompt)
                    .child(
                        // Toasts sit over the page's corner, above the bar.
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .child(
                                div().id("page").size_full().overflow_y_scroll().smooth_scroll(&self.scroll).child(
                                    div().flex().justify_center().px(px(gutter)).child(
                                        div()
                                            .w_full()
                                            .max_w(px(780.))
                                            .flex()
                                            .flex_col()
                                            .gap(px(28.))
                                            .pt(px(if pin_prompt {
                                                20.
                                            } else if title_bar.is_some() {
                                                12.
                                            } else {
                                                30.
                                            }))
                                            .pb(px(48.))
                                            .when(!pin_prompt, |d| d.child(self.header(ui, cx)))
                                            .children(query.is_empty().then(|| self.shared_page_banner(ui, cx)).flatten())
                                            .child(page),
                                    ),
                                ),
                            )
                            .child(self.toasts.clone()),
                    )
                    .when(!own_title_bar, |d| {
                        d.child(
                            div().absolute().top(px(14.)).right(px(14.)).child(
                                icon_button(
                                    "close-window",
                                    Icon::Close,
                                    if cfg!(target_os = "macos") { "Close  (Cmd+W)" } else { "Close  (Ctrl+W)" },
                                    ui,
                                    |window, _| window.remove_window(),
                                )
                                .size(px(34.)),
                            ),
                        )
                    })
                    .children(bar),
            )
            .children(drawer)
            .children(modal);
        if focus::end() {
            // Some controls had no focus handle: the next frame has more.
            window.refresh();
        }
        root.into_any_element()
    }
}

/// A pill naming a host (or the hosts a scope covers) in a page header or
/// a host section's heading.
pub(super) fn host_pill(ui: Ui, label: String) -> gpui::Div {
    div()
        .flex()
        .flex_shrink_0()
        .items_center()
        .gap(px(5.))
        .h(px(22.))
        .px(px(8.))
        .rounded(px(radius::pill()))
        .bg(ui.card)
        .border_1()
        .border_color(ui.divider)
        .text_size(px(text::CAPTION))
        .font_weight(FontWeight::MEDIUM)
        .text_color(ui.text)
        .child(Icon::Server.svg().size(px(12.)).text_color(ui.muted))
        .child(SharedString::from(label))
}
