//! The Appearance page: a live preview, the theme gallery (built-in themes
//! and the user's own), text, cursor, how tabs look, and window settings;
//! and the theme editor sub-page. Built-in themes never change: editing one
//! makes a copy, and the editor writes into that theme's file.

use std::rc::Rc;

use goatty_config::colorspace::contrast_ratio;
use goatty_config::themes::ThemeFile;
use goatty_config::{
    ClientSettings, Color, ColorSlot, CursorShape, FontSettings, Renderer, TabBarShow, TabSettings, TabStyle, TerminalSettings,
    ThemeColors, ThemeEntry, TitleBar, WindowSettings,
};
use gpui::{
    AnyElement, App, Context, Entity, FocusHandle, Focusable, FontWeight, Hsla, IntoElement, MouseButton, ParentElement, SharedString,
    Styled, Window, div, prelude::*, px, rgb,
};

use super::kit::{self, Opt, chip, choice_card, field, menu, menu_item, modal, opt, row, search_field, section, select_trigger};
use super::{Page, SettingsWindow, ThemeTarget, client};
use crate::settings::AppSettings;
use crate::toast::{self, Toast};
use crate::ui::color_picker::ContrastRef;
use crate::ui::controls::{
    ButtonKind, Tone, badge, banner, button, button_with, icon_button, icon_button_tinted, segmented, slider, stepper, toggle,
};
use crate::ui::focus::{self, Ring, Scroller};
use crate::ui::icons::Icon;
use crate::ui::previews;
use crate::ui::prompt_preview::{Moment, Preview};
use crate::ui::style::{Ui, radius, text};
use crate::ui::text_input::TextInput;
use crate::window_effects::{BlurSupport, OpacitySupport, SetupHelp, WindowEffects};

fn c(color: goatty_config::Color) -> Hsla {
    rgb(color.0).into()
}

/// Opacity in 5 % steps, between the minimum and opaque.
pub(super) fn snap_opacity(v: f32) -> f32 {
    ((v * 20.0).round() / 20.0).clamp(TerminalSettings::MIN_OPACITY, 1.0)
}

/// Roundness in 5 % steps, from square to twice the default.
pub(super) fn snap_roundness(t: f32) -> u16 {
    let max = f32::from(WindowSettings::MAX_ROUNDNESS);
    ((t.clamp(0.0, 1.0) * max / 5.0).round() * 5.0) as u16
}

/// A run of preview text in one color.
type Span = (&'static str, Hsla);

impl SettingsWindow {
    pub(super) fn appearance(&self, ui: Ui, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        if let Some(e) = &self.themes.edit {
            return self.theme_editor(ui, e, cx);
        }
        let colors = cx.global::<AppSettings>().colors;
        div()
            .flex()
            .flex_col()
            .gap(px(28.))
            .child(self.terminal_preview(ui, &colors, cx))
            .child(self.theme_section(ui, cx))
            .child(self.text_section(ui, window, cx))
            .child(self.cursor_section(ui, cx))
            .child(self.tabs_look_section(ui, cx))
            .child(self.window_section(ui, cx))
            .into_any_element()
    }

    // ---- Tabs ------------------------------------------------------------------------

    /// How tabs look: the style cards, the tab bar, the vertical sidebar.
    /// How they behave is on Tabs & panes.
    fn tabs_look_section(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let s = &cx.global::<AppSettings>().file.value;
        let vertical = s.tabs.style == TabStyle::Vertical;
        let (width, min_w, max_w) = (s.tabs.sidebar_width, TabSettings::MIN_SIDEBAR_WIDTH, TabSettings::MAX_SIDEBAR_WIDTH);
        section(ui, "Tabs")
            .child(row(ui, "Style").below(self.tab_style_cards(ui, cx)))
            .child(row(ui, "Show the tab bar").control(segmented(
                "tabs-show",
                &[(TabBarShow::Always, "Always"), (TabBarShow::Multiple, "With 2+ tabs")],
                &s.tabs.show,
                ui,
                |v, _, cx| AppSettings::update(cx, |s| s.tabs.show = v),
            )))
            .child(
                row(ui, "Sidebar width")
                    .desc(if vertical { "Or drag the sidebar's edge" } else { "Only with vertical tabs" })
                    .disabled(!vertical)
                    .control(
                        div()
                            .flex()
                            .items_center()
                            .gap(px(12.))
                            .child(slider("tabs-sidebar-width", (width - min_w) / (max_w - min_w), ui, move |t, done, _, cx| {
                                let v = (min_w + t * (max_w - min_w)).round().clamp(min_w, max_w);
                                if done {
                                    AppSettings::update(cx, |s| s.tabs.sidebar_width = v);
                                } else if cx.global::<AppSettings>().file.value.tabs.sidebar_width != v {
                                    AppSettings::preview(cx, |s| s.tabs.sidebar_width = v);
                                }
                            }))
                            .child(
                                div()
                                    .w(px(48.))
                                    .text_size(px(text::LABEL))
                                    .font_weight(FontWeight::MEDIUM)
                                    .child(SharedString::from(format!("{width:.0} px"))),
                            ),
                    ),
            )
            .child(
                row(ui, "Fold the sidebar to icons")
                    .desc(if vertical {
                        format!("{} folds and unfolds it", crate::ui::context_menu::shortcut_or("toggle_tab_sidebar", "A shortcut", cx))
                    } else {
                        "Only with vertical tabs".to_string()
                    })
                    .disabled(!vertical)
                    .control(toggle(
                        "tabs-sidebar-collapsed",
                        s.tabs.sidebar_collapsed,
                        ui,
                        client(|s| s.tabs.sidebar_collapsed = !s.tabs.sidebar_collapsed),
                    )),
            )
            .child(row(ui, "Program icons").desc("nvim, git, docker… and coding agents' logos in each tab").control(toggle(
                "tabs-icons",
                s.tabs.icons,
                ui,
                client(|s| s.tabs.icons = !s.tabs.icons),
            )))
    }

    fn tab_style_cards(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let s = &cx.global::<AppSettings>().file.value;
        let t = cx.global::<AppSettings>().colors;
        let mono = super::kit::mono(cx);
        let shell_label = if cfg!(windows) { "pwsh" } else { "zsh" };
        let modern = crate::ui::previews::tab_style_preview(TabStyle::Modern, ui, t, mono.clone(), shell_label);
        let compact = crate::ui::previews::tab_style_preview(TabStyle::Compact, ui, t, mono.clone(), shell_label);
        let vertical = crate::ui::previews::tab_style_preview(TabStyle::Vertical, ui, t, mono, shell_label);
        div()
            .flex()
            .gap(px(10.))
            .child(
                choice_card(ui, "tabs-modern", "Modern", s.tabs.style == TabStyle::Modern, modern)
                    .on_click(|_, _, cx| AppSettings::update(cx, |s| s.tabs.style = TabStyle::Modern)),
            )
            .child(
                choice_card(ui, "tabs-compact", "Compact", s.tabs.style == TabStyle::Compact, compact)
                    .on_click(|_, _, cx| AppSettings::update(cx, |s| s.tabs.style = TabStyle::Compact)),
            )
            .child(
                choice_card(ui, "tabs-vertical", "Vertical", s.tabs.style == TabStyle::Vertical, vertical)
                    .on_click(|_, _, cx| AppSettings::update(cx, |s| s.tabs.style = TabStyle::Vertical)),
            )
    }

    // ---- Preview -----------------------------------------------------------------

    /// A small terminal drawn with `t`'s colors and the current font, cursor
    /// and padding. Its prompt is the active host's, as the Prompt page draws
    /// it (a sample one until the host's settings are loaded).
    fn terminal_preview(&self, ui: Ui, t: &ThemeColors, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let s = &app.client;
        let a = |i: usize| c(t.ansi[i]);
        let (fg, bg) = (c(t.foreground), c(t.background));
        let family = s.font.family.clone().unwrap_or_else(|| "monospace".into());
        let size = s.font.size.min(18.0);
        let line_h = (size * s.font.line_height).round();
        let pad = s.terminal.padding;
        let line = |spans: Vec<Span>| {
            div()
                .flex()
                .h(px(line_h))
                .items_center()
                .children(spans.into_iter().map(|(t, col)| div().text_color(col).child(t)))
                .into_any_element()
        };
        let host_prompt = self.host_value().map(|h| {
            let mut p = h.prompt.clone();
            p.sync_to_theme(t);
            (p, h.plugin_enabled("starship"))
        });
        let prompt = |input: AnyElement| -> Vec<AnyElement> {
            match &host_prompt {
                Some((p, starship)) => Preview { p, theme: t, starship: *starship, line_height: line_h }
                    .prompt(Moment::Fresh, input)
                    .into_iter()
                    .map(IntoElement::into_any_element)
                    .collect(),
                None => vec![
                    div()
                        .flex()
                        .h(px(line_h))
                        .items_center()
                        .children([("~/goatty ", a(4)), ("main ", a(5)), ("❯ ", a(2))].map(|(t, col)| div().text_color(col).child(t)))
                        .child(input)
                        .into_any_element(),
                ],
            }
        };
        // The last line: a prompt with the cursor after it, in the configured shape.
        let cursor = c(t.cursor);
        let glyph_w = size * 0.6;
        let cursor_el = match s.terminal.cursor_shape {
            CursorShape::Block => div().w(px(glyph_w)).h(px(size * 1.25)).bg(cursor),
            CursorShape::Bar => div().w(px(2.)).h(px(size * 1.25)).bg(cursor),
            CursorShape::Underline => div().w(px(glyph_w)).h(px(size * 1.25)).flex().items_end().child(div().w_full().h(px(2.)).bg(cursor)),
        };
        let typed = |cmd: &'static str| div().text_color(fg).child(cmd).into_any_element();
        let mut lines = prompt(typed("ls"));
        lines.push(line(vec![("crates/  ", a(12)), ("docs/  ", a(12)), ("Cargo.toml  ", fg), ("README.md", fg)]));
        lines.extend(prompt(typed("git status --short")));
        lines.push(line(vec![(" M ", a(3)), ("crates/goatty-app/src/main.rs", fg)]));
        lines.push(line(vec![("?? ", a(1)), ("notes.txt", fg)]));
        lines.push(
            div()
                .flex()
                .h(px(line_h))
                .items_center()
                .child(div().text_color(fg).child("Selected: "))
                .child(div().px(px(2.)).bg(c(t.selection_background)).text_color(c(t.selection_foreground)).child("this text"))
                .into_any_element(),
        );
        lines.extend(prompt(cursor_el.into_any_element()));
        let opacity = WindowEffects::current(cx).effective_opacity(&s.terminal);
        div()
            .rounded(px(radius::of(radius::CARD)))
            .overflow_hidden()
            .border_1()
            .border_color(ui.divider)
            // Checks behind a transparent background show what opacity does.
            .bg(if opacity < 1.0 { ui.field_hover } else { bg })
            .child(
                div()
                    // Round the inner corners too: `overflow_hidden` doesn't clip to the border radius.
                    .rounded(px(radius::of(radius::CARD - 1.)))
                    .bg(bg.opacity(opacity))
                    .pt(px(pad.top + 10.))
                    .pr(px(pad.right + 14.))
                    .pb(px(pad.bottom + 10.))
                    .pl(px(pad.left + 14.))
                    .font(crate::fonts::terminal(&family))
                    .text_size(px(size))
                    .text_color(fg)
                    .children(lines),
            )
    }

    // ---- Theme -------------------------------------------------------------------

    /// Which theme setting a click in the gallery changes: the theme, or the
    /// highlighted light/dark slot when following the system.
    pub(super) fn gallery_target(&self, cx: &App) -> ThemeTarget {
        let app = cx.global::<AppSettings>();
        match (app.file.value.theme.follow_system, self.theme_target) {
            (false, _) => ThemeTarget::Fixed,
            (true, ThemeTarget::Fixed) => {
                if app.system_dark {
                    ThemeTarget::Dark
                } else {
                    ThemeTarget::Light
                }
            }
            (true, target) => target,
        }
    }

    fn theme_section(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let t = &app.file.value.theme;
        let mode = row(ui, "Light and dark")
            .desc(if t.follow_system {
                format!(
                    "The desktop is {} now · a click in the gallery sets the highlighted one",
                    if app.system_dark { "dark" } else { "light" }
                )
            } else {
                "Keep one theme, or switch with the desktop".to_string()
            })
            .control(segmented("theme-mode", &[(false, "One theme"), (true, "Follow the system")], &t.follow_system, ui, {
                let this = cx.entity().downgrade();
                move |follow, _, cx| {
                    let _ = this.update(cx, |v, cx| v.set_follow_system(follow, cx));
                }
            }))
            .when(t.follow_system, |r| r.below(self.theme_slots(ui, cx)));
        section(ui, "Theme")
            .action(self.add_theme_menu(ui, cx))
            .child(mode)
            .when_some_child(self.overrides_banner(ui, cx), |b| b)
            .when_some_child(self.prompt_fit_note(ui, cx), |n| n)
            .child(self.theme_gallery(ui, cx))
    }

    /// Following the system: the light and the dark theme; the highlighted
    /// one is what a click in the gallery sets.
    fn theme_slots(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let t = &app.file.value.theme;
        let target = self.gallery_target(cx);
        let slot = |which: ThemeTarget, id: &str, icon: Icon, label: &'static str, now: bool| {
            let entry = app.themes.get(id);
            let name = entry.as_ref().map(|e| e.name.clone()).unwrap_or_else(|| format!("{id} (missing)"));
            let colors = entry.map_or(app.colors, |e| e.colors);
            let selected = target == which;
            let eid: gpui::ElementId = SharedString::from(format!("theme-slot-{label}")).into();
            let el = div()
                .id(eid.clone())
                .role(gpui::Role::RadioButton)
                .aria_label(SharedString::from(format!("{label} theme: {name}")))
                .aria_selected(selected)
                .flex_1()
                .min_w_0()
                .flex()
                .items_center()
                .gap(px(12.))
                .p(px(10.))
                .rounded(px(radius::of(14.)))
                .border_2()
                .border_color(if selected { ui.accent } else { ui.divider })
                .when(selected, |d| d.bg(ui.accent_soft))
                .cursor_pointer()
                .hover(move |s| s.border_color(if selected { ui.accent } else { ui.border }))
                .child(
                    div()
                        .flex_shrink_0()
                        .size(px(36.))
                        .rounded(px(radius::of(10.)))
                        .border_1()
                        .border_color(ui.divider)
                        .bg(c(colors.background))
                        .flex()
                        .items_center()
                        .justify_center()
                        .child(icon.svg().size(px(16.)).text_color(c(colors.foreground))),
                )
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .min_w_0()
                        .child(
                            div()
                                .text_size(px(text::CAPTION))
                                .text_color(if selected { ui.accent_text } else { ui.muted })
                                .child(SharedString::from(if now { format!("{label} · in use now") } else { label.to_string() })),
                        )
                        .child(div().truncate().text_size(px(text::LABEL)).font_weight(FontWeight::MEDIUM).child(SharedString::from(name))),
                )
                .on_click(cx.listener(move |v, _, _, cx| {
                    v.theme_target = which;
                    cx.notify();
                }));
            focus::tab(el, &eid, ui, Ring::Outer, Scroller::Page)
        };
        div().flex().gap(px(10.)).child(slot(ThemeTarget::Light, &t.light, Icon::Sun, "Light", !app.system_dark)).child(slot(
            ThemeTarget::Dark,
            &t.dark,
            Icon::Moon,
            "Dark",
            app.system_dark,
        ))
    }

    /// Built-in themes and the user's own, with a filter once there are many.
    fn theme_gallery(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let t = &app.file.value.theme;
        let selected_id = match self.gallery_target(cx) {
            ThemeTarget::Fixed => t.name.clone(),
            ThemeTarget::Light => t.light.clone(),
            ThemeTarget::Dark => t.dark.clone(),
        };
        let all = app.themes.all();
        let filtering = all.len() > FILTER_FROM;
        let filter = if filtering { self.themes.filter } else { ThemeFilter::All };
        let card = |e: &ThemeEntry| {
            let mut tags = Vec::new();
            if t.follow_system {
                if e.id == t.light {
                    tags.push("light");
                }
                if e.id == t.dark {
                    tags.push("dark");
                }
            } else if e.id == t.name {
                tags.push("in use");
            }
            let mut entry = e.clone();
            if let Some(o) = t.overrides_for(&entry.id) {
                entry.colors = o.apply(entry.colors);
            }
            self.theme_card(ui, entry, e.id == selected_id, tags, cx)
        };
        let (mine, builtin): (Vec<ThemeEntry>, Vec<ThemeEntry>) = all.iter().cloned().partition(|e| e.user);
        let shown = |list: &[ThemeEntry]| list.iter().filter(|e| filter.keeps(e)).map(card).collect::<Vec<_>>();
        let (builtin_cards, mine_cards) = (shown(&builtin), shown(&mine));
        let grid = |cards: Vec<AnyElement>| div().grid().grid_cols(5).gap(px(10.)).children(cards).into_any_element();
        let heading = |label: &'static str, n: usize| {
            div()
                .flex()
                .items_baseline()
                .gap(px(6.))
                .text_size(px(text::SMALL))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(ui.muted).child(label))
                .child(div().text_color(ui.faint).child(n.to_string()))
        };
        let none_match = |what: &str| kit::hint(ui, format!("No {} {what}", filter.label().to_lowercase())).into_any_element();
        let chips = filtering.then(|| {
            div().flex().flex_wrap().gap(px(8.)).children([ThemeFilter::All, ThemeFilter::Dark, ThemeFilter::Light].map(|f| {
                let n = all.iter().filter(|e| f.keeps(e)).count();
                chip(ui, SharedString::from(format!("theme-filter-{}", f.label())), f.label(), Some(n), filter == f, {
                    let this = cx.entity().downgrade();
                    move |_, cx| {
                        let _ = this.update(cx, |v, cx| {
                            v.themes.filter = f;
                            cx.notify();
                        });
                    }
                })
            }))
        });
        let mine_body = if mine.is_empty() {
            kit::empty(ui, Icon::Palette, "No themes of your own yet", "Customize a built-in theme or import one")
                .py(px(16.))
                .into_any_element()
        } else if mine_cards.is_empty() {
            none_match("themes of yours")
        } else {
            grid(mine_cards)
        };
        div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .children(chips)
            .child(heading("Built in", builtin.len()))
            .child(if builtin_cards.is_empty() { none_match("built-in themes") } else { grid(builtin_cards) })
            .child(div().pt(px(8.)).child(heading("My themes", mine.len())))
            .child(mine_body)
    }

    /// A gallery card, with its "⋯" menu (also on right-click).
    fn theme_card(&self, ui: Ui, e: ThemeEntry, selected: bool, tags: Vec<&'static str>, cx: &Context<'_, Self>) -> AnyElement {
        let id = e.id.clone();
        let eid: gpui::ElementId = SharedString::from(format!("theme-{id}")).into();
        let group = SharedString::from(format!("theme-card-{id}"));
        let menu_id = SharedString::from(format!("theme-menu-{id}"));
        let more_id: gpui::ElementId = SharedString::from(format!("theme-more-{id}")).into();
        let actions_id: gpui::ElementId = SharedString::from(format!("theme-actions-{id}")).into();
        let open = self.menu.as_ref() == Some(&menu_id);
        let choose = {
            let id = id.clone();
            cx.listener(move |v, _, _, cx| v.choose_theme(id.clone(), cx))
        };
        let card = previews::theme_card(ui, eid, e.clone(), selected, tags, kit::mono(cx), choose);
        let trigger =
            icon_button(more_id.clone(), Icon::Ellipsis, format!("More for {}", e.name), ui, |_, _| {}).bg(ui.card).aria_expanded(open);
        let more = self.dropdown(menu_id.clone(), trigger, self.theme_menu(ui, &e, cx), cx);
        let actions = focus::show_when_focused(
            div().absolute().top(px(5.)).right(px(5.)).opacity(if open { 1. } else { 0. }).group_hover(group.clone(), |s| s.opacity(1.)),
            &actions_id,
        )
        // The card under it must not take the click.
        .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
        .child(more);
        div()
            .relative()
            .group(group)
            .on_mouse_down(
                MouseButton::Right,
                cx.listener(move |v, _, _, cx| {
                    let trigger = focus::handle(&more_id, cx);
                    v.menu_scroll.reset();
                    v.menu_opener = Some(trigger);
                    v.menu = Some(menu_id.clone());
                    cx.notify();
                }),
            )
            .child(card)
            .child(actions)
            .into_any_element()
    }

    /// What can be done with a theme: edit (or customize a copy of a
    /// built-in), duplicate, rename, export, show, delete.
    fn theme_menu(&self, ui: Ui, e: &ThemeEntry, cx: &Context<'_, Self>) -> impl IntoElement {
        let menu_id = format!("theme-menu-{}", e.id);
        let mut list = kit::menu(ui, SharedString::from(format!("{menu_id}-list")));
        if self.menu.as_deref() != Some(menu_id.as_str()) {
            return list;
        }
        type Run = Rc<dyn Fn(&mut SettingsWindow, &mut Window, &mut Context<'_, SettingsWindow>)>;
        let id = e.id.clone();
        let with_id = |f: fn(&mut SettingsWindow, &str, &mut Window, &mut Context<'_, SettingsWindow>)| -> Run {
            let id = id.clone();
            Rc::new(move |v, window, cx| f(v, &id, window, cx))
        };
        let mut items: Vec<(&str, String, Option<String>, Run)> = Vec::new();
        if e.user {
            items.push(("edit", "Edit".into(), None, with_id(|v, id, _, cx| v.open_theme_editor(id, cx))));
        } else {
            items.push((
                "customize",
                "Customize a copy".into(),
                Some(format!("Edit your own copy; {} stays as it is", e.name)),
                with_id(|v, id, _, cx| v.customize_theme(id, cx)),
            ));
        }
        items.push(("duplicate", "Duplicate".into(), None, with_id(|v, id, _, cx| v.duplicate_theme(id, cx))));
        if e.user {
            items.push(("rename", "Rename…".into(), None, with_id(|v, id, window, cx| v.open_rename_theme(id, window, cx))));
        }
        items.push((
            "export",
            "Export…".into(),
            Some("Save it as a goatty theme file".into()),
            with_id(|v, id, _, cx| v.export_theme(id, cx)),
        ));
        if e.user {
            items.push(("show", "Show in folder".into(), None, with_id(|v, id, _, cx| v.show_theme_file(id, cx))));
            items.push(("delete", "Delete".into(), None, with_id(|v, id, window, cx| v.delete_theme(id, window, cx))));
        }
        let autofocus = self.menu_autofocus.replace(false);
        for (i, (key, label, desc, run)) in items.into_iter().enumerate() {
            let item_id = SharedString::from(format!("{menu_id}-{key}"));
            if autofocus && i == 0 {
                focus::autofocus(item_id.clone().into());
            }
            let this = cx.entity().downgrade();
            list = list.child(menu_item(ui, item_id, label.into(), desc.map(Into::into), false).on_click(move |_, window, cx| {
                let run = run.clone();
                let _ = this.update(cx, |v, cx| {
                    v.close_menu(window, cx);
                    run(v, window, cx);
                });
            }));
        }
        list
    }

    /// "Add theme ▾": a new theme, an import from a file or the clipboard, the folder.
    fn add_theme_menu(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let id: SharedString = "theme-add".into();
        let open = self.menu.as_ref() == Some(&id);
        let app = cx.global::<AppSettings>();
        let active = app.themes.get(app.client.theme.active_id(app.system_dark)).map(|e| e.name).unwrap_or_default();
        let mut list = kit::menu(ui, "theme-add-menu");
        if open {
            type Run = fn(&mut SettingsWindow, &mut Context<'_, SettingsWindow>);
            let items: [(&str, String, String, Run); 4] = [
                ("new", "New theme from the current colors".into(), format!("A copy of {active} to edit"), |v, cx| {
                    v.new_theme_from_current(cx)
                }),
                (
                    "file",
                    "Import from a file…".into(),
                    "iTerm2 .itermcolors, Windows Terminal, base16 YAML/JSON, goatty .json".into(),
                    |v, cx| v.import_theme(cx),
                ),
                ("paste", "Paste a color scheme".into(), "From the clipboard, in any of those formats".into(), |v, cx| v.paste_theme(cx)),
                ("folder", "Open the themes folder".into(), "Where your theme files are".into(), |v, cx| v.open_themes_folder(cx)),
            ];
            let autofocus = self.menu_autofocus.replace(false);
            for (i, (key, label, desc, run)) in items.into_iter().enumerate() {
                let item_id = SharedString::from(format!("theme-add-{key}"));
                if autofocus && i == 0 {
                    focus::autofocus(item_id.clone().into());
                }
                let this = cx.entity().downgrade();
                list = list.child(menu_item(ui, item_id, label.into(), Some(desc.into()), false).on_click(move |_, window, cx| {
                    let _ = this.update(cx, |v, cx| {
                        v.close_menu(window, cx);
                        run(v, cx);
                    });
                }));
            }
        }
        let trigger = button_with(id.clone(), Some(Icon::Plus), "Add theme", ButtonKind::Normal, ui, |_, _| {})
            .aria_expanded(open)
            .child(Icon::ChevronDown.svg().size(px(14.)).text_color(ui.muted));
        self.dropdown(id, trigger, list, cx)
    }

    /// Colors changed in `settings.json` for the theme in use (older
    /// versions of goatty, `goatty settings set`): keep them as a theme of
    /// the user's own, or drop them.
    fn overrides_banner(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let app = cx.global::<AppSettings>();
        let id = app.client.theme.active_id(app.system_dark);
        let n = app.file.value.theme.overrides_for(id).map(|o| ColorSlot::all().into_iter().filter(|&s| o.get(s).is_some()).count())?;
        let entry = app.themes.get(id);
        let name = entry.as_ref().map_or_else(|| id.to_string(), |e| e.name.clone());
        let mine = entry.is_some_and(|e| e.user);
        let title = if n == 1 { format!("1 color changed from {name}") } else { format!("{n} colors changed from {name}") };
        Some(
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .px(px(16.))
                .py(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w_0()
                        .text_size(px(text::SMALL))
                        .text_color(ui.muted)
                        .child(Icon::Info.svg().size(px(14.)).text_color(ui.muted))
                        .child(SharedString::from(title)),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(8.))
                        .child(button(
                            "theme-overrides-save",
                            if mine { format!("Save into {name}") } else { "Save as my theme".to_string() },
                            ButtonKind::Normal,
                            ui,
                            self.act(cx, |v, cx| v.save_overrides_as_theme(cx)),
                        ))
                        .child(button(
                            "theme-overrides-remove",
                            "Remove changes",
                            ButtonKind::Ghost,
                            ui,
                            self.act(cx, |v, cx| v.remove_overrides(cx)),
                        )),
                )
                .into_any_element(),
        )
    }

    /// The prompt's colors are hard to read in the theme in use: say so,
    /// with a button that fits them to it (nothing until the host's
    /// settings are loaded).
    fn prompt_fit_note(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let h = self.host_value()?;
        let own_config = h.plugin_bool("starship", "prefer_user_config", super::builtin_bool_default("starship", "prefer_user_config"));
        if !h.plugin_enabled("starship") || own_config || !h.prompt.style.has_segments() {
            return None;
        }
        let theme = cx.global::<AppSettings>().colors;
        let mut p = h.prompt.clone();
        p.sync_to_theme(&theme);
        if p.contrast_problems(&theme).is_empty() {
            return None;
        }
        Some(
            div()
                .flex()
                .items_center()
                .justify_between()
                .gap(px(10.))
                .px(px(16.))
                .py(px(10.))
                .child(
                    div()
                        .flex()
                        .items_center()
                        .gap(px(8.))
                        .min_w_0()
                        .text_size(px(text::SMALL))
                        .text_color(ui.muted)
                        .child(Icon::TriangleAlert.svg().size(px(14.)).text_color(ui.warning))
                        .child("The prompt's colors are hard to read in this theme"),
                )
                .child(button(
                    "theme-prompt-match",
                    "Match",
                    ButtonKind::Normal,
                    ui,
                    self.act(cx, move |v, cx| v.edit_host(cx, |h| h.prompt.fit_to_theme(&theme))),
                ))
                .into_any_element(),
        )
    }

    // ---- Theme editor ---------------------------------------------------------------

    /// The editor sub-page is open.
    pub(super) fn theme_editing(&self) -> bool {
        self.page == Page::Appearance && self.themes.edit.is_some()
    }

    /// The header while the editor is open.
    pub(super) fn theme_editor_title(&self) -> Option<(SharedString, SharedString)> {
        if self.page != Page::Appearance {
            return None;
        }
        let e = self.themes.edit.as_ref()?;
        Some((format!("Edit theme · {}", e.name).into(), "Changes are saved into the theme as you go".into()))
    }

    /// The editor sub-page: a preview, the name, the colors and the picker.
    fn theme_editor(&self, ui: Ui, e: &ThemeEdit, cx: &Context<'_, Self>) -> AnyElement {
        let colors = e.colors;
        let edit = self.edit_slot;
        let hard = hard_to_read(&colors);
        let source = e.based_on.as_deref().and_then(|id| cx.global::<AppSettings>().themes.get(id)).filter(|s| s.id != e.id);
        let swatch = |slot: ColorSlot, big: bool| {
            let on = slot == edit;
            let eid: gpui::ElementId = SharedString::from(format!("swatch-{}", slot.label())).into();
            let el = div()
                .id(eid.clone())
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!("Edit the {} color", slot.label())))
                .aria_selected(on)
                .flex()
                .flex_col()
                .gap(px(4.))
                .items_center()
                .min_w_0()
                .cursor_pointer()
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(if big { 34. } else { 26. }))
                        .rounded(px(radius::of(8.)))
                        .border_2()
                        .border_color(if on { ui.accent } else { ui.divider })
                        .bg(c(colors.get(slot)))
                        .when(hard.contains(&slot), |d| {
                            d.child(
                                div()
                                    .absolute()
                                    .top(px(-3.))
                                    .right(px(-3.))
                                    .size(px(9.))
                                    .rounded(px(radius::pill()))
                                    .border_2()
                                    .border_color(ui.card)
                                    .bg(ui.warning),
                            )
                        }),
                )
                .when(big, |d| {
                    d.child(
                        div()
                            .truncate()
                            .text_size(px(text::CAPTION))
                            .text_color(if on { ui.accent_text } else { ui.muted })
                            .child(SharedString::from(slot.label())),
                    )
                })
                .tooltip(crate::ui::controls::tooltip(slot.label()))
                .on_click(cx.listener(move |v, _, _, cx| v.select_slot(slot, cx)));
            focus::tab(el, &eid, ui, Ring::Outer, Scroller::Page)
        };
        let slots = ColorSlot::all();
        let group = |label: &'static str, cols: u16, items: &[ColorSlot], big: bool| {
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().text_size(px(text::SMALL)).font_weight(FontWeight::SEMIBOLD).text_color(ui.muted).child(label))
                .child(div().grid().grid_cols(cols).gap(px(8.)).children(items.iter().map(|&s| swatch(s, big))))
        };
        let swatches = div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .child(group("Basics", 6, &slots[..6], true))
            .child(group("Normal colors", 8, &slots[6..14], false))
            .child(group("Bright colors", 8, &slots[14..], false));
        let contrast = (!hard.is_empty()).then(|| {
            div()
                .flex()
                .flex_wrap()
                .items_center()
                .gap(px(8.))
                .child(Icon::TriangleAlert.svg().size(px(14.)).text_color(ui.warning))
                .child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(if hard.len() == 1 {
                    "1 color is hard to read:".to_string()
                } else {
                    format!("{} colors are hard to read:", hard.len())
                })))
                .children(hard.iter().map(|&slot| {
                    chip(ui, SharedString::from(format!("hard-{}", slot.label())), capitalize(&slot.label()), None, slot == edit, {
                        let this = cx.entity().downgrade();
                        move |_, cx| {
                            let _ = this.update(cx, |v, cx| v.select_slot(slot, cx));
                        }
                    })
                }))
        });
        let changed = (e.name.as_str(), e.colors) != (e.original.0.as_str(), e.original.1);
        let mut actions = div().flex().gap(px(4.));
        if changed {
            actions = actions.child(button_with(
                "theme-undo",
                Some(Icon::RotateCcw),
                "Undo changes",
                ButtonKind::Ghost,
                ui,
                self.act(cx, |v, cx| v.undo_theme_edits(cx)),
            ));
        }
        if let Some(s) = source.filter(|s| s.colors != colors) {
            actions = actions.child(button(
                "theme-reset",
                format!("Reset to {}", s.name),
                ButtonKind::Ghost,
                ui,
                self.act(cx, |v, cx| v.reset_theme_to_source(cx)),
            ));
        }
        div()
            .flex()
            .flex_col()
            .gap(px(28.))
            .child(self.terminal_preview(ui, &colors, cx))
            .child(section(ui, "Theme").child(row(ui, "Name").control(div().w(px(260.)).min_w(px(140.)).child(self.theme_name.clone()))))
            .child(
                section(ui, "Colors")
                    .action(actions)
                    .child(div().flex().flex_col().gap(px(16.)).p(px(16.)).children(contrast).child(swatches).child(self.picker.clone()))
                    .footer("Changes are saved into the theme's file as you go. Built-in themes don't change: customize a copy instead."),
            )
            .into_any_element()
    }

    pub(super) fn rename_theme_modal(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        self.themes.renaming.as_ref()?;
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(field(ui, "Name", self.themes.rename_name.clone()))
            .children(self.themes.rename_error.clone().map(|e| banner(ui, Tone::Danger, e, Vec::new())));
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(button("rename-theme-cancel", "Cancel", ButtonKind::Ghost, ui, self.act(cx, |v, cx| v.close_rename_theme(cx))))
            .child(button("rename-theme-submit", "Rename", ButtonKind::Primary, ui, self.act(cx, |v, cx| v.submit_rename_theme(cx))));
        Some(
            modal(ui, "rename-theme-modal", "Rename theme", body, footer)
                .track_focus(&self.themes.modal_focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| v.close_rename_theme(cx)))
                .into_any_element(),
        )
    }

    // ---- Text --------------------------------------------------------------------

    fn font_picker(&self, ui: Ui, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let app = cx.global::<AppSettings>();
        let current = app.file.value.font.family.clone();
        let resolved = app.client.font.family.clone().unwrap_or_default();
        self.font_dropdown(
            ui,
            "font",
            "Font",
            current,
            resolved,
            &self.font_filter,
            self.show_all_fonts,
            "Monospace",
            true,
            |v, all| v.show_all_fonts = all,
            |s, val| s.font.family = val,
            window,
            cx,
        )
    }

    fn ui_font_picker(&self, ui: Ui, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let app = cx.global::<AppSettings>();
        let current = app.file.value.font.ui_family.clone();
        let resolved = app.ui_font.to_string();
        self.font_dropdown(
            ui,
            "ui-font",
            "Interface font",
            current,
            resolved,
            &self.ui_font_filter,
            self.show_all_ui_fonts,
            "Proportional",
            false,
            |v, all| v.show_all_ui_fonts = all,
            |s, val| s.font.ui_family = val,
            window,
            cx,
        )
    }

    #[allow(clippy::too_many_arguments)]
    fn font_dropdown(
        &self,
        ui: Ui,
        id: &'static str,
        name: &'static str,
        current: Option<String>,
        resolved: String,
        filter_input: &Entity<TextInput>,
        show_all: bool,
        kind_label: &'static str,
        kind_mono: bool,
        set_show_all: fn(&mut Self, bool),
        set_font: fn(&mut ClientSettings, Option<String>),
        window: &Window,
        cx: &Context<'_, Self>,
    ) -> AnyElement {
        let app = cx.global::<AppSettings>();
        let id: SharedString = id.into();
        let open = self.menu.as_ref() == Some(&id);
        let label = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .max_w(px(220.))
                    .truncate()
                    .font_family(SharedString::from(resolved.clone()))
                    .child(SharedString::from(resolved.clone())),
            )
            .when(current.is_none(), |d| d.child(badge("Auto", Tone::Neutral, ui).h(px(18.)).px(px(6.))));
        let filter = filter_input.clone();
        let trigger =
            select_trigger(ui, id.clone(), name, resolved.clone(), label, open).on_mouse_down(MouseButton::Left, move |_, window, cx| {
                window.focus(&filter.focus_handle(cx), cx);
            });
        let mut list = div()
            .flex()
            .flex_col()
            .w(px(320.))
            .p(px(5.))
            .rounded(px(crate::ui::style::Elevation::Menu.radius()))
            .bg(ui.menu)
            .shadow(crate::ui::style::Elevation::Menu.shadow(ui));
        if open {
            let query = filter_input.read(cx).text().to_lowercase();
            // Until the monospace scan is done, the kind filter lets everything through.
            let of_kind = |f: &String| app.mono_fonts.as_ref().is_none_or(|m| m.contains(f) == kind_mono);
            let fonts: Vec<String> = app
                .fonts
                .iter()
                .filter(|f| show_all || of_kind(f) || current.as_deref() == Some(f.as_str()))
                .filter(|f| query.is_empty() || f.to_lowercase().contains(&query))
                .take(300)
                .cloned()
                .collect();
            let pick = |value: Option<String>| {
                cx.listener(move |v, _, window, cx| {
                    let value = value.clone();
                    AppSettings::update(cx, |s| set_font(s, value));
                    v.close_menu(window, cx);
                })
            };
            let item_prefix = id.clone();
            list = list
                .child(
                    div()
                        .flex()
                        .flex_col()
                        .gap(px(8.))
                        .p(px(6.))
                        .pb(px(8.))
                        .child(search_field(ui, &format!("{id}-search"), filter_input, window, cx))
                        .child(
                            div()
                                .flex()
                                .gap(px(6.))
                                .child(chip(
                                    ui,
                                    SharedString::from(format!("{id}-kind")),
                                    kind_label,
                                    None,
                                    !show_all,
                                    self.act(cx, move |v, cx| {
                                        set_show_all(v, false);
                                        cx.notify();
                                    }),
                                ))
                                .child(chip(
                                    ui,
                                    SharedString::from(format!("{id}-all")),
                                    "All fonts",
                                    None,
                                    show_all,
                                    self.act(cx, move |v, cx| {
                                        set_show_all(v, true);
                                        cx.notify();
                                    }),
                                )),
                        ),
                )
                .child(
                    menu(ui, SharedString::from(format!("{id}-list")))
                        .p_0()
                        .border_0()
                        .shadow_none()
                        .bg(ui.menu)
                        .min_w_0()
                        .max_h(px(320.))
                        .child(
                            menu_item(
                                ui,
                                SharedString::from(format!("{id}-auto")),
                                "Automatic".into(),
                                Some("The first installed of goatty's list".into()),
                                current.is_none(),
                            )
                            .on_click(pick(None)),
                        )
                        .children(fonts.into_iter().enumerate().map(move |(i, f)| {
                            let selected = current.as_deref() == Some(f.as_str());
                            menu_item(ui, (item_prefix.clone(), i), f.clone().into(), None, selected).on_click(pick(Some(f)))
                        })),
                );
        }
        self.dropdown(id, trigger, list, cx)
    }

    fn text_section(&self, ui: Ui, window: &Window, cx: &Context<'_, Self>) -> impl IntoElement {
        let s = &cx.global::<AppSettings>().file.value;
        let (size, lh) = (s.font.size, s.font.line_height);
        section(ui, "Text")
            .child(row(ui, "Font").desc("Monospace fonts keep columns lined up").control(self.font_picker(ui, window, cx)))
            .child(
                row(ui, "Interface font")
                    .desc("Used in tabs, settings, the command palette and dialogs")
                    .control(self.ui_font_picker(ui, window, cx)),
            )
            .child(row(ui, "Size").control(stepper(
                "font-size",
                format!("{size:.0} px"),
                ui,
                client(|s| s.font.size = (s.font.size - 1.0).max(FontSettings::MIN_SIZE)),
                client(|s| s.font.size = (s.font.size + 1.0).min(FontSettings::MAX_SIZE)),
            )))
            .child(row(ui, "Line height").desc("Space between lines, as a multiple of the font size").control(stepper(
                "line-height",
                format!("{lh:.2}×"),
                ui,
                client(|s| s.font.line_height = ((s.font.line_height - 0.05) * 100.0).round() / 100.0),
                client(|s| s.font.line_height = ((s.font.line_height + 0.05) * 100.0).round() / 100.0),
            )))
            .child(
                row(ui, "Ligatures")
                    .desc("Draw => or != as one symbol in fonts that have them. A little slower on full-screen output")
                    .control(toggle(
                        "ligatures",
                        s.terminal.renderer == Renderer::Shaped,
                        ui,
                        client(|s| {
                            s.terminal.renderer = if s.terminal.renderer == Renderer::Shaped { Renderer::Glyphs } else { Renderer::Shaped }
                        }),
                    )),
            )
            .child(row(ui, "Bold text in bright colors").desc("How xterm draws bold; off keeps the original color").control(toggle(
                "bold-bright",
                s.theme.bold_is_bright,
                ui,
                client(|s| s.theme.bold_is_bright = !s.theme.bold_is_bright),
            )))
    }

    // ---- Cursor ------------------------------------------------------------------

    fn cursor_section(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let s = &app.file.value;
        let t = &app.colors;
        let mono = kit::mono(cx);
        let card = |shape: CursorShape, label: &'static str| {
            let on = s.terminal.cursor_shape == shape;
            let (fg, bg, cur) = (c(t.foreground), c(t.background), c(t.cursor));
            let cell = |ch: &'static str| div().w(px(11.)).flex().justify_center().child(ch);
            let cursor_cell = match shape {
                CursorShape::Block => div().w(px(11.)).h(px(20.)).bg(cur).text_color(bg).flex().items_center().justify_center().child("t"),
                CursorShape::Bar => div()
                    .relative()
                    .w(px(11.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child("t")
                    .child(div().absolute().left_0().top(px(1.)).w(px(2.)).h(px(18.)).bg(cur)),
                CursorShape::Underline => div()
                    .relative()
                    .w(px(11.))
                    .h(px(20.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child("t")
                    .child(div().absolute().left_0().bottom(px(0.)).w_full().h(px(2.)).bg(cur)),
            };
            kit::choice_card(
                ui,
                label,
                label,
                on,
                div()
                    .h(px(52.))
                    .bg(bg)
                    .text_color(fg)
                    .font_family(mono.clone())
                    .text_size(px(15.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .child(cell("c"))
                    .child(cell("a"))
                    .child(cursor_cell),
            )
            .on_click(move |_, _, cx| AppSettings::update(cx, |s| s.terminal.cursor_shape = shape))
        };
        section(ui, "Cursor")
            .child(
                row(ui, "Shape").desc("Programs like vim can still change it while they run").below(
                    div()
                        .flex()
                        .gap(px(10.))
                        .child(card(CursorShape::Block, "Block"))
                        .child(card(CursorShape::Bar, "Bar"))
                        .child(card(CursorShape::Underline, "Underline")),
                ),
            )
            .child(row(ui, "Blinking").control(toggle(
                "blink",
                s.terminal.cursor_blink,
                ui,
                client(|s| s.terminal.cursor_blink = !s.terminal.cursor_blink),
            )))
    }

    // ---- Window ------------------------------------------------------------------

    fn padding_row(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let pad = cx.global::<AppSettings>().file.value.terminal.padding;
        let max = TerminalSettings::MAX_PADDING;
        let linked = self.padding_linked;
        let side_stepper = |i: usize, label: &'static str| {
            div().flex().flex_col().gap(px(6.)).child(div().text_size(px(text::CAPTION)).text_color(ui.muted).child(label)).child(stepper(
                &format!("pad-{i}"),
                format!("{:.0} px", pad.sides()[i]),
                ui,
                client(move |s| {
                    let v = s.terminal.padding.side_mut(i);
                    *v = (*v - 1.0).max(0.0);
                }),
                client(move |s| {
                    let v = s.terminal.padding.side_mut(i);
                    *v = (*v + 1.0).min(max);
                }),
            ))
        };
        let link = icon_button_tinted(
            "pad-link",
            if linked { Icon::Link } else { Icon::Unlink },
            if linked { "Set each side on its own" } else { "Use the same padding on all sides" },
            linked.then_some(ui.accent_text),
            ui,
            self.act(cx, move |v, cx| {
                v.padding_linked = !v.padding_linked;
                if v.padding_linked {
                    AppSettings::update(cx, |s| s.terminal.padding = goatty_config::Padding::all(s.terminal.padding.top));
                }
                cx.notify();
            }),
        );
        let control = div().flex().items_center().gap(px(8.)).child(link).when(linked, |d| {
            d.child(stepper(
                "padding",
                format!("{:.0} px", pad.top),
                ui,
                client(|s| s.terminal.padding = goatty_config::Padding::all((s.terminal.padding.top - 1.0).max(0.0))),
                client(move |s| s.terminal.padding = goatty_config::Padding::all((s.terminal.padding.top + 1.0).min(max))),
            ))
        });
        let r = row(ui, "Padding").desc("Space between the text and the window's edges").control(control);
        if linked {
            r
        } else {
            r.below(
                div()
                    .grid()
                    .grid_cols(4)
                    .gap(px(10.))
                    .child(side_stepper(0, "Top"))
                    .child(side_stepper(1, "Right"))
                    .child(side_stepper(2, "Bottom"))
                    .child(side_stepper(3, "Left")),
            )
        }
    }

    fn roundness_row(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let v = cx.global::<AppSettings>().file.value.window.roundness;
        let max = f32::from(WindowSettings::MAX_ROUNDNESS);
        let control = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(slider("roundness", f32::from(v) / max, ui, move |t, done, _, cx| {
                let v = snap_roundness(t);
                if done {
                    AppSettings::update(cx, |s| s.window.roundness = v);
                } else if cx.global::<AppSettings>().file.value.window.roundness != v {
                    AppSettings::preview(cx, |s| s.window.roundness = v);
                }
            }))
            .child(
                div()
                    .w(px(40.))
                    .text_size(px(text::LABEL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ui.text)
                    .child(SharedString::from(format!("{v} %"))),
            )
            // Only off the default; its room stays so the slider doesn't move.
            .child(if v == WindowSettings::DEFAULT_ROUNDNESS {
                div().size(px(30.)).flex_shrink_0().into_any_element()
            } else {
                icon_button(
                    "roundness-reset",
                    Icon::RotateCcw,
                    "Reset to the default",
                    ui,
                    self.act_window(cx, |v, window, cx| {
                        // The button goes away once the setting is back to its default.
                        focus::hand_over(&v.focus, focus::Handover::Control("roundness".into()), window, cx);
                        AppSettings::update(cx, |s| s.window.roundness = WindowSettings::DEFAULT_ROUNDNESS);
                    }),
                )
                .into_any_element()
            });
        row(ui, "Corner roundness").desc("How round corners are, from square to extra round").control(control)
    }

    fn window_effect_help(&self, ui: Ui, id: &'static str, help: &SetupHelp, cx: &Context<'_, Self>) -> impl IntoElement {
        let copied = self.copied.as_ref().is_some_and(|(p, at)| p.as_ref() == id && at.elapsed().as_millis() < 1500);
        let lines: Vec<String> = help.snippet.iter().map(|s| (*s).to_string()).collect();
        div().flex().flex_col().gap(px(8.)).child(div().text_size(px(text::SMALL)).text_color(ui.muted).child(help.summary)).when(
            !lines.is_empty(),
            |d| {
                d.child(super::everywhere::code_lines(
                    ui,
                    id,
                    kit::mono(cx),
                    &lines,
                    copied,
                    self.act(cx, move |v, cx| {
                        v.copied = Some((id.into(), std::time::Instant::now()));
                        cx.spawn(async move |this, cx| {
                            cx.background_executor().timer(std::time::Duration::from_millis(1500)).await;
                            let _ = this.update(cx, |_, cx| cx.notify());
                        })
                        .detach();
                        cx.notify();
                    }),
                ))
            },
        )
    }

    fn window_section(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let s = &cx.global::<AppSettings>().file.value;
        let effects = WindowEffects::current(cx);
        let opacity = effects.effective_opacity(&s.terminal);
        let min = TerminalSettings::MIN_OPACITY;
        let opacity_control = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(slider("opacity", (opacity - min) / (1.0 - min), ui, move |t, done, _, cx| {
                let v = snap_opacity(min + t * (1.0 - min));
                if done {
                    AppSettings::update(cx, |s| s.terminal.opacity = v);
                } else if cx.global::<AppSettings>().file.value.terminal.opacity != v {
                    AppSettings::preview(cx, |s| s.terminal.opacity = v);
                }
            }))
            .child(
                div()
                    .w(px(40.))
                    .text_size(px(text::LABEL))
                    .font_weight(FontWeight::MEDIUM)
                    .text_color(ui.text)
                    .child(SharedString::from(format!("{:.0} %", opacity * 100.0))),
            );
        let opacity_row = match &effects.opacity {
            OpacitySupport::Supported { note } => {
                row(ui, "Background opacity").desc(note.unwrap_or("Text and colored cells stay opaque")).control(opacity_control)
            }
            OpacitySupport::Unsupported { reason, help } => {
                let r = row(ui, "Background opacity").desc(*reason).disabled(true).control(opacity_control);
                match help {
                    Some(help) => r.below(self.window_effect_help(ui, "opacity-help", help, cx)),
                    None => r,
                }
            }
        };
        let blur_row = if !effects.supports_opacity() {
            let reason = match &effects.blur {
                BlurSupport::Supported { .. } => "Enable window transparency first",
                BlurSupport::CompositorManaged { reason, .. } | BlurSupport::Unsupported { reason, .. } => *reason,
            };
            row(ui, "Blur behind the window").desc(reason).disabled(true).control(toggle(
                "blur",
                false,
                ui,
                client(|s| s.terminal.blur = !s.terminal.blur),
            ))
        } else {
            match &effects.blur {
                BlurSupport::Supported { note } => row(ui, "Blur behind the window")
                    .desc(if s.terminal.is_transparent() { *note } else { "Lower the background opacity to see through the window first" })
                    .disabled(!s.terminal.is_transparent())
                    .control(toggle("blur", s.terminal.blur, ui, client(|s| s.terminal.blur = !s.terminal.blur))),
                BlurSupport::CompositorManaged { reason, help } => row(ui, "Blur behind the window")
                    .desc(*reason)
                    .disabled(true)
                    .control(toggle("blur", false, ui, client(|s| s.terminal.blur = !s.terminal.blur)))
                    .below(self.window_effect_help(ui, "blur-help", help, cx)),
                BlurSupport::Unsupported { reason, help } => {
                    let r = row(ui, "Blur behind the window").desc(*reason).disabled(true).control(toggle(
                        "blur",
                        false,
                        ui,
                        client(|s| s.terminal.blur = !s.terminal.blur),
                    ));
                    match help {
                        Some(help) => r.below(self.window_effect_help(ui, "blur-help", help, cx)),
                        None => r,
                    }
                }
            }
        };
        // Like a compositor's window opacity rule (#415).
        let chrome_row = {
            let r = row(ui, "Tabs and title bar see-through too");
            let r = if !effects.supports_opacity() {
                r.desc("Needs window transparency").disabled(true)
            } else if !s.terminal.is_transparent() {
                r.desc("Lower the background opacity first").disabled(true)
            } else {
                r.desc("The tab bar, sidebar and title bar follow the opacity, not only the terminal")
            };
            r.control(toggle(
                "translucent-chrome",
                s.terminal.translucent_chrome,
                ui,
                client(|s| s.terminal.translucent_chrome = !s.terminal.translucent_chrome),
            ))
        };
        let title_bar_opts = if cfg!(target_os = "windows") {
            opts(&[
                (TitleBar::System, "The desktop's", "Windows title bar above the tabs (applies to new windows)"),
                (TitleBar::Goatty, "goatty's, with the tabs", "Window buttons next to the tabs (applies to new windows)"),
            ])
        } else if cfg!(target_os = "macos") {
            opts(&[
                (TitleBar::System, "The standard one", "macOS's title bar above the tabs (applies to new windows)"),
                (TitleBar::Goatty, "goatty's, with the tabs", "The tabs beside the window buttons (applies to new windows)"),
            ])
        } else {
            opts(&[
                (TitleBar::System, "The desktop's", "Above the tabs. goatty draws one only where the desktop doesn't (GNOME)"),
                (TitleBar::Goatty, "goatty's, with the tabs", "Window buttons next to the tabs, where the desktop allows it"),
            ])
        };
        section(ui, "Window")
            .child(row(ui, "Title bar").desc("Where the window buttons go").control(self.select(
                "title-bar",
                "Title bar",
                title_bar_opts,
                &s.window.title_bar,
                cx,
                |v, _, cx| AppSettings::update(cx, |s| s.window.title_bar = v),
            )))
            .child(self.padding_row(ui, cx))
            .child(self.roundness_row(ui, cx))
            .child(opacity_row)
            .child(blur_row)
            .child(chrome_row)
    }
}

// ---- Themes: state and actions ----------------------------------------------------

/// More themes than this: the gallery gets All / Dark / Light chips.
const FILTER_FROM: usize = 12;

/// Which themes the gallery shows.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ThemeFilter {
    All,
    Dark,
    Light,
}

impl ThemeFilter {
    fn label(self) -> &'static str {
        match self {
            ThemeFilter::All => "All",
            ThemeFilter::Dark => "Dark",
            ThemeFilter::Light => "Light",
        }
    }

    fn keeps(self, e: &ThemeEntry) -> bool {
        match self {
            ThemeFilter::All => true,
            ThemeFilter::Dark => e.colors.is_dark(),
            ThemeFilter::Light => !e.colors.is_dark(),
        }
    }
}

/// The theme open in the editor sub-page: one of the user's own, written
/// into its file as it changes.
pub struct ThemeEdit {
    pub id: String,
    pub name: String,
    pub colors: ThemeColors,
    pub based_on: Option<String>,
    /// The name and colors when the editor opened ("Undo changes").
    original: (String, ThemeColors),
    /// Shown, not written to the file yet.
    dirty: bool,
}

impl ThemeEdit {
    fn entry(&self) -> ThemeEntry {
        ThemeEntry { id: self.id.clone(), name: self.name.clone(), colors: self.colors, user: true, based_on: self.based_on.clone() }
    }
}

/// The theme editor, the gallery's filter and the rename dialog.
pub struct ThemesState {
    pub edit: Option<ThemeEdit>,
    pub filter: ThemeFilter,
    /// The theme being renamed: the rename dialog is open.
    pub renaming: Option<String>,
    pub rename_name: Entity<TextInput>,
    pub rename_error: Option<String>,
    pub modal_focus: FocusHandle,
    opener: Option<FocusHandle>,
    /// Where focus goes once the dialog is gone.
    pub restore: Option<FocusHandle>,
}

impl ThemesState {
    pub fn new(cx: &mut App) -> Self {
        Self {
            edit: None,
            filter: ThemeFilter::All,
            renaming: None,
            rename_name: cx.new(|cx| TextInput::new("My theme", "", cx).label("Theme name")),
            rename_error: None,
            modal_focus: cx.focus_handle(),
            opener: None,
            restore: None,
        }
    }
}

/// The colors whose text (or cursor) is too faint on what it's drawn on,
/// by the picker's contrast check ([`ColorSlot::contrast_checks`]).
fn hard_to_read(colors: &ThemeColors) -> Vec<ColorSlot> {
    ColorSlot::all()
        .into_iter()
        .filter(|&slot| {
            slot.contrast_checks().iter().any(|check| {
                check.edited_is_text && check.min.is_some_and(|min| contrast_ratio(colors.get(slot), colors.get(check.against)) < min)
            })
        })
        .collect()
}

fn capitalize(s: &str) -> String {
    let mut chars = s.chars();
    chars.next().map(|first| first.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// What the picker compares `slot`'s color with, from the theme's colors.
fn contrast_refs(slot: ColorSlot, colors: &ThemeColors) -> Vec<ContrastRef> {
    slot.contrast_checks()
        .into_iter()
        .map(|c| ContrastRef {
            label: c.against.label().into(),
            color: colors.get(c.against),
            edited_is_text: c.edited_is_text,
            min: c.min,
        })
        .collect()
}

/// The toast after an import: what came in (the first one is now in use),
/// what didn't.
fn import_toast(saved: &[(String, String, &'static str)], failed: &[String]) -> Toast {
    let names: Vec<String> = saved.iter().map(|(_, name, format)| format!("\u{201c}{name}\u{201d} ({format})")).collect();
    let body = names.iter().chain(failed).cloned().collect::<Vec<_>>().join("\n");
    let t = match (saved, failed.len()) {
        ([], 0) => Toast::warning("No color schemes found in the chosen files"),
        ([(_, name, format)], 0) => return Toast::success(format!("Imported \u{201c}{name}\u{201d} ({format})")).key("theme.import"),
        (_, 0) => Toast::success(format!("Imported {} themes", saved.len())),
        ([], 1) => Toast::error("Couldn't import the color scheme"),
        ([], f) => Toast::error(format!("Couldn't import {f} color schemes")),
        (_, f) => Toast::warning(format!(
            "Imported {}, {f} failed",
            if saved.len() == 1 { "1 theme".into() } else { format!("{} themes", saved.len()) }
        )),
    };
    t.body(body).key("theme.import")
}

impl SettingsWindow {
    /// The colors the picker edits: the open theme's, else the ones in use.
    fn edited_colors(&self, cx: &App) -> ThemeColors {
        self.themes.edit.as_ref().map_or(cx.global::<AppSettings>().colors, |e| e.colors)
    }

    fn active_theme_id(cx: &App) -> String {
        let app = cx.global::<AppSettings>();
        app.client.theme.active_id(app.system_dark).to_string()
    }

    /// Point the gallery's target (the theme, or the highlighted light/dark
    /// slot) at theme `id`.
    pub fn choose_theme(&mut self, id: String, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        let target = self.gallery_target(cx);
        AppSettings::update(cx, |s| match target {
            ThemeTarget::Fixed => s.theme.name = id,
            ThemeTarget::Light => s.theme.light = id,
            ThemeTarget::Dark => s.theme.dark = id,
        });
        cx.notify();
    }

    fn set_follow_system(&mut self, follow: bool, cx: &mut Context<'_, Self>) {
        AppSettings::update(cx, |s| s.theme.follow_system = follow);
        self.theme_target = match (follow, cx.global::<AppSettings>().system_dark) {
            (false, _) => ThemeTarget::Fixed,
            (true, true) => ThemeTarget::Dark,
            (true, false) => ThemeTarget::Light,
        };
        cx.notify();
    }

    /// Theme `id` is the one in use, or one of the two when following the system.
    fn theme_in_use(id: &str, cx: &App) -> bool {
        let t = &cx.global::<AppSettings>().file.value.theme;
        if t.follow_system { t.light == id || t.dark == id } else { t.name == id }
    }

    /// Edit `slot`: open its current color in the picker.
    pub fn select_slot(&mut self, slot: ColorSlot, cx: &mut Context<'_, Self>) {
        self.edit_slot = slot;
        let colors = self.edited_colors(cx);
        let refs = contrast_refs(slot, &colors);
        self.picker.update(cx, |p, cx| {
            p.open(colors.get(slot), cx);
            p.set_contrast(refs, cx);
        });
        cx.notify();
    }

    /// The colors changed under the picker: follow them.
    pub(super) fn sync_picker(&mut self, cx: &mut Context<'_, Self>) {
        let colors = self.edited_colors(cx);
        let refs = contrast_refs(self.edit_slot, &colors);
        let color = colors.get(self.edit_slot);
        self.picker.update(cx, |p, cx| {
            p.sync(color, cx);
            p.set_contrast(refs, cx);
        });
        cx.notify();
    }

    /// The picker moved to `color`: show it live, and save it once the changes stop.
    pub(super) fn color_changed(&mut self, color: Color, cx: &mut Context<'_, Self>) {
        let slot = self.edit_slot;
        let Some(e) = self.themes.edit.as_mut() else { return };
        e.colors.set(slot, color);
        self.show_edit(cx);
    }

    /// The editor's name field changed.
    pub(super) fn theme_name_changed(&mut self, name: &str, cx: &mut Context<'_, Self>) {
        let name = name.trim();
        let Some(e) = self.themes.edit.as_mut() else { return };
        if name.is_empty() || e.name == name {
            return;
        }
        e.name = name.to_string();
        self.show_edit(cx);
    }

    /// Show the open theme as edited, and write its file once the changes stop.
    fn show_edit(&mut self, cx: &mut Context<'_, Self>) {
        let Some(e) = self.themes.edit.as_mut() else { return };
        e.dirty = true;
        AppSettings::preview_user_theme(cx, e.entry());
        self.color_save_gen += 1;
        let generation = self.color_save_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(super::COLOR_SAVE_DELAY).await;
            let _ = this.update(cx, |this, cx| {
                if this.color_save_gen == generation {
                    this.flush_color(cx);
                }
            });
        })
        .detach();
        cx.notify();
    }

    /// Write the open theme's file if it changed since the last write.
    pub(super) fn flush_color(&mut self, cx: &mut App) {
        let Some(e) = self.themes.edit.as_mut().filter(|e| e.dirty) else { return };
        e.dirty = false;
        let (id, file) = (e.id.clone(), e.entry().file());
        if let Err(err) = AppSettings::save_user_theme(cx, &id, &file) {
            toast::show(cx, Toast::error("Couldn't save the theme").body(err.to_string()).key("theme.save"));
        }
    }

    /// Open the user theme `id` in the editor sub-page, and use it.
    pub fn open_theme_editor(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        let app = cx.global::<AppSettings>();
        let Some(mut entry) = app.themes.get(id).filter(|e| e.user) else { return };
        // Colors changed in settings.json (older versions) become part of the file.
        if let Some(o) = app.file.value.theme.overrides_for(id).cloned() {
            entry.colors = o.apply(entry.colors);
            if let Err(e) = AppSettings::save_user_theme(cx, id, &entry.file()) {
                toast::show(cx, Toast::error("Couldn't save the theme").body(e.to_string()).key("theme.save"));
                return;
            }
            AppSettings::update(cx, |s| s.theme.clear_overrides(id));
        }
        if !Self::theme_in_use(id, cx) {
            self.choose_theme(id.to_string(), cx);
        }
        self.theme_name.update(cx, |i, cx| i.set_text(entry.name.clone(), cx));
        self.themes.edit = Some(ThemeEdit {
            id: entry.id.clone(),
            name: entry.name.clone(),
            colors: entry.colors,
            based_on: entry.based_on.clone(),
            original: (entry.name.clone(), entry.colors),
            dirty: false,
        });
        self.menu = None;
        self.scroll.reset();
        self.select_slot(ColorSlot::Background, cx);
    }

    /// Back from the editor to Appearance.
    pub(super) fn close_theme_editor(&mut self, cx: &mut Context<'_, Self>) {
        if self.themes.edit.is_none() {
            return;
        }
        self.flush_color(cx);
        self.themes.edit = None;
        self.scroll.reset();
        cx.notify();
    }

    /// "Undo changes": the name and colors the editor opened with.
    fn undo_theme_edits(&mut self, cx: &mut Context<'_, Self>) {
        let Some(e) = self.themes.edit.as_mut() else { return };
        (e.name, e.colors) = e.original.clone();
        let name = e.name.clone();
        self.theme_name.update(cx, |i, cx| i.set_text(name, cx));
        self.show_edit(cx);
        self.flush_color(cx);
        self.select_slot(self.edit_slot, cx);
    }

    /// "Reset to Nord": the colors of the theme this one was copied from.
    fn reset_theme_to_source(&mut self, cx: &mut Context<'_, Self>) {
        let lib = cx.global::<AppSettings>().themes.clone();
        let Some(e) = self.themes.edit.as_mut() else { return };
        let Some(source) = e.based_on.as_deref().and_then(|id| lib.get(id)) else { return };
        e.colors = source.colors;
        self.show_edit(cx);
        self.flush_color(cx);
        self.select_slot(self.edit_slot, cx);
    }

    /// Save theme `id` as a new theme of the user's own, "Nord (custom)" for
    /// `tag` "custom". `take_overrides`: with the colors settings.json
    /// changes for it, which then go. Returns the new theme's id.
    fn copy_theme(&mut self, id: &str, tag: &str, take_overrides: bool, cx: &mut Context<'_, Self>) -> Option<String> {
        self.flush_color(cx);
        let app = cx.global::<AppSettings>();
        let lib = app.themes.clone();
        let mut source = lib.get(id)?;
        let overrides = app.file.value.theme.overrides_for(id).cloned().filter(|_| take_overrides);
        if let Some(o) = &overrides {
            source.colors = o.apply(source.colors);
        }
        let name = lib.copy_name(&source.name, tag);
        let new_id = lib.unique_id(&name);
        let based_on = if source.user { source.based_on.clone() } else { Some(source.id.clone()) };
        match AppSettings::save_user_theme(cx, &new_id, &ThemeFile { name, colors: source.colors, based_on }) {
            Ok(_) => {
                if overrides.is_some() {
                    AppSettings::update(cx, |s| s.theme.clear_overrides(id));
                }
                Some(new_id)
            }
            Err(e) => {
                toast::show(cx, Toast::error("Couldn't save the theme").body(e.to_string()).key("theme.save"));
                None
            }
        }
    }

    /// "Customize a copy": a copy of theme `id`, in use and open in the editor.
    pub fn customize_theme(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let Some(new_id) = self.copy_theme(id, "custom", true, cx) else { return };
        if cx.global::<AppSettings>().env_overrides.contains(&"GOATTY_THEME") {
            toast::show(
                cx,
                Toast::info("GOATTY_THEME sets the theme for this run")
                    .body("Your copy is saved and selected; it shows once GOATTY_THEME is unset.")
                    .key("theme.save"),
            );
        }
        self.open_theme_editor(&new_id, cx);
    }

    /// A copy of the theme in use, open in the editor ("Create custom theme").
    pub fn new_theme_from_current(&mut self, cx: &mut Context<'_, Self>) {
        let id = Self::active_theme_id(cx);
        self.customize_theme(&id, cx);
    }

    fn duplicate_theme(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        let Some(new_id) = self.copy_theme(id, "copy", false, cx) else { return };
        let name = cx.global::<AppSettings>().themes.get(&new_id).map(|e| e.name).unwrap_or(new_id);
        toast::show(cx, Toast::success(format!("Duplicated as \u{201c}{name}\u{201d}")).key("theme.save"));
    }

    fn open_rename_theme(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        let Some(entry) = cx.global::<AppSettings>().themes.get(id).filter(|e| e.user) else { return };
        self.themes.opener = window.focused(cx);
        self.themes.rename_error = None;
        self.themes.renaming = Some(entry.id);
        self.themes.rename_name.update(cx, |i, cx| {
            i.set_text(entry.name, cx);
            i.select_all_text(cx);
        });
        window.focus(&self.themes.rename_name.focus_handle(cx), cx);
        cx.notify();
    }

    pub(super) fn close_rename_theme(&mut self, cx: &mut Context<'_, Self>) {
        self.themes.renaming = None;
        self.themes.rename_error = None;
        self.themes.restore = self.themes.opener.take();
        cx.notify();
    }

    pub(super) fn submit_rename_theme(&mut self, cx: &mut Context<'_, Self>) {
        let Some(id) = self.themes.renaming.clone() else { return };
        let name = self.themes.rename_name.read(cx).text().trim().to_string();
        if name.is_empty() {
            self.themes.rename_error = Some("Give the theme a name.".into());
            cx.notify();
            return;
        }
        if let Some(e) = self.themes.edit.as_mut().filter(|e| e.id == id) {
            e.name = name.clone();
            self.theme_name.update(cx, |i, cx| i.set_text(name.clone(), cx));
            self.show_edit(cx);
            self.flush_color(cx);
        } else {
            let Some(mut entry) = cx.global::<AppSettings>().themes.get(&id).filter(|e| e.user) else { return };
            entry.name = name.clone();
            if let Err(e) = AppSettings::save_user_theme(cx, &id, &entry.file()) {
                self.themes.rename_error = Some(e.to_string());
                cx.notify();
                return;
            }
        }
        self.close_rename_theme(cx);
        toast::show(cx, Toast::success(format!("Renamed to \u{201c}{name}\u{201d}")).key("theme.save"));
    }

    /// Save theme `id` as a goatty theme file where the user picks.
    fn export_theme(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        let Some(entry) = cx.global::<AppSettings>().themes.get(id) else { return };
        let text = ThemeFile { based_on: None, ..entry.file() }.to_text();
        let rx = cx.prompt_for_new_path(&super::dirs_home(), Some(&format!("{}.json", entry.id)));
        cx.spawn(async move |_, cx| {
            let Ok(Ok(Some(path))) = rx.await else { return };
            let result = std::fs::write(&path, text);
            cx.update(|cx| {
                let t = match result {
                    Ok(()) => Toast::success(format!("Exported \u{201c}{}\u{201d}", entry.name)).body(path.display().to_string()),
                    Err(e) => Toast::error(format!("Couldn't write {}", path.display())).body(e.to_string()),
                };
                toast::show(cx, t.key("theme.export"));
            });
        })
        .detach();
    }

    /// Show theme `id`'s file in the file manager.
    fn show_theme_file(&mut self, id: &str, cx: &mut Context<'_, Self>) {
        match cx.global::<AppSettings>().themes.path_of(id) {
            Some(path) if path.exists() => cx.reveal_path(&path),
            _ => self.open_themes_folder(cx),
        }
    }

    /// Delete the user theme `id`, with an Undo. Settings that pointed at it
    /// fall back to the defaults.
    fn delete_theme(&mut self, id: &str, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.flush_color(cx);
        let app = cx.global::<AppSettings>();
        let lib = app.themes.clone();
        let Some(entry) = lib.get(id).filter(|e| e.user) else { return };
        let before = app.file.value.theme.clone();
        if let Err(e) = lib.delete(id) {
            toast::show(cx, Toast::error("Couldn't delete the theme").body(e.to_string()).key("theme.delete"));
            return;
        }
        // Its card goes: focus stays in the section.
        focus::hand_over(&self.focus, focus::Handover::Control("theme-add".into()), window, cx);
        if self.themes.edit.as_ref().is_some_and(|e| e.id == id) {
            self.themes.edit = None;
            self.scroll.reset();
        }
        AppSettings::reload_themes(cx);
        let d = goatty_config::ThemeSettings::default();
        AppSettings::update(cx, |s| {
            s.theme.clear_overrides(id);
            // A user theme may have replaced a built-in of the same id:
            // then the built-in is back and the setting can stay.
            if goatty_config::find_theme(id).is_none() {
                if s.theme.name == id {
                    s.theme.name = d.name.clone();
                }
                if s.theme.light == id {
                    s.theme.light = d.light.clone();
                }
                if s.theme.dark == id {
                    s.theme.dark = d.dark.clone();
                }
            }
        });
        let (id, file) = (id.to_string(), entry.file());
        let undo = move |_: &mut Window, cx: &mut App| {
            if let Err(e) = AppSettings::save_user_theme(cx, &id, &file) {
                toast::show(cx, Toast::error("Couldn't bring the theme back").body(e.to_string()).key("theme.delete"));
                return;
            }
            AppSettings::update(cx, |s| {
                for (now, was) in
                    [(&mut s.theme.name, &before.name), (&mut s.theme.light, &before.light), (&mut s.theme.dark, &before.dark)]
                {
                    if *was == id {
                        *now = id.clone();
                    }
                }
                if let Some(o) = before.overrides.get(&id) {
                    s.theme.overrides.insert(id.clone(), o.clone());
                }
            });
            toast::show(cx, Toast::success(format!("\u{201c}{}\u{201d} is back", file.name)).key("theme.delete"));
        };
        toast::show(cx, Toast::success(format!("Deleted \u{201c}{}\u{201d}", entry.name)).key("theme.delete").action("Undo", undo));
        cx.notify();
    }

    /// Import color schemes from files (iTerm2, Windows Terminal, base16,
    /// goatty) as user themes, and use the first.
    pub fn import_theme(&mut self, cx: &mut Context<'_, Self>) {
        let rx = cx.prompt_for_paths(gpui::PathPromptOptions {
            files: true,
            directories: false,
            multiple: true,
            prompt: Some("Import color schemes".into()),
        });
        cx.spawn(async move |this, cx| {
            let Ok(Ok(Some(paths))) = rx.await else { return };
            let _ = this.update(cx, |view, cx| {
                let (mut saved, mut failed) = (Vec::new(), Vec::new());
                for path in paths {
                    match crate::commands::import_theme_file(&path) {
                        Ok(s) => saved.extend(s),
                        Err(e) => failed.push(format!("{}: {e}", path.display())),
                    }
                }
                view.finish_import(saved, failed, cx);
            });
        })
        .detach();
    }

    /// Import the color scheme on the clipboard.
    fn paste_theme(&mut self, cx: &mut Context<'_, Self>) {
        const FORMATS: &str = "Copy an iTerm2, Windows Terminal, base16 or goatty color scheme, then try again.";
        let text = cx.read_from_clipboard().and_then(|i| i.text()).unwrap_or_default();
        if text.trim().is_empty() {
            toast::show(cx, Toast::warning("The clipboard has no text").body(FORMATS).key("theme.import"));
            return;
        }
        let Some(dir) = goatty_config::themes::themes_dir() else {
            toast::show(cx, Toast::error("Couldn't import the color scheme").body("No $HOME: nowhere to store themes").key("theme.import"));
            return;
        };
        match crate::commands::import_theme_text(&dir, &text, "Pasted theme") {
            Ok(saved) => self.finish_import(saved, Vec::new(), cx),
            Err(e) => {
                toast::show(cx, Toast::error("The clipboard holds no color scheme").body(format!("{e}\n{FORMATS}")).key("theme.import"));
            }
        }
    }

    /// After an import: the first new theme is in use; Undo goes back to
    /// the theme before (the files stay).
    fn finish_import(&mut self, saved: Vec<(String, String, &'static str)>, failed: Vec<String>, cx: &mut Context<'_, Self>) {
        AppSettings::reload_themes(cx);
        let before = cx.global::<AppSettings>().file.value.theme.clone();
        let mut t = import_toast(&saved, &failed);
        if let Some((id, ..)) = saved.first() {
            self.choose_theme(id.clone(), cx);
            t = t.action("Undo", move |_, cx| {
                AppSettings::update(cx, |s| {
                    s.theme.name = before.name.clone();
                    s.theme.light = before.light.clone();
                    s.theme.dark = before.dark.clone();
                });
            });
        }
        toast::show(cx, t);
        cx.notify();
    }

    pub fn open_themes_folder(&mut self, cx: &mut Context<'_, Self>) {
        if let Some(dir) = goatty_config::themes::themes_dir() {
            let _ = std::fs::create_dir_all(&dir);
            cx.open_with_system(&dir);
        }
    }

    /// The banner's "Save as my theme": the theme in use with its changed
    /// colors becomes a theme of the user's own (or, for one of theirs, goes
    /// into its file), and the changes in settings.json go.
    fn save_overrides_as_theme(&mut self, cx: &mut Context<'_, Self>) {
        let id = Self::active_theme_id(cx);
        let app = cx.global::<AppSettings>();
        let Some(entry) = app.themes.get(&id) else { return };
        if entry.user {
            let Some(o) = app.file.value.theme.overrides_for(&id).cloned() else { return };
            let file = ThemeFile { colors: o.apply(entry.colors), ..entry.file() };
            match AppSettings::save_user_theme(cx, &id, &file) {
                Ok(_) => {
                    AppSettings::update(cx, |s| s.theme.clear_overrides(&id));
                    toast::show(cx, Toast::success(format!("Saved the changes into \u{201c}{}\u{201d}", entry.name)).key("theme.save"));
                }
                Err(e) => {
                    toast::show(cx, Toast::error("Couldn't save the theme").body(e.to_string()).key("theme.save"));
                }
            }
            return;
        }
        let Some(new_id) = self.copy_theme(&id, "custom", true, cx) else { return };
        self.choose_theme(new_id.clone(), cx);
        let name = cx.global::<AppSettings>().themes.get(&new_id).map(|e| e.name).unwrap_or(new_id);
        toast::show(cx, Toast::success(format!("Saved as \u{201c}{name}\u{201d}")).body("It's in My themes and in use.").key("theme.save"));
    }

    /// The banner's "Remove changes".
    fn remove_overrides(&mut self, cx: &mut Context<'_, Self>) {
        let id = Self::active_theme_id(cx);
        AppSettings::update(cx, |s| s.theme.clear_overrides(&id));
    }
}

/// For `select`s on other pages that list fixed choices.
pub(super) fn opts<T: Clone>(items: &[(T, &'static str, &'static str)]) -> Vec<Opt<T>> {
    items.iter().map(|(v, l, d)| if d.is_empty() { opt(v.clone(), *l) } else { opt(v.clone(), *l).desc(*d) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hard_to_read_names_each_faint_color_once() {
        let mut t = goatty_config::find_theme(goatty_config::DEFAULT_THEME).unwrap().colors;
        assert!(super::hard_to_read(&t).is_empty(), "{:?}", super::hard_to_read(&t));
        t.foreground = t.background;
        t.ansi[1] = t.background;
        // Text on the background is one problem (not also "background"); black is never one.
        t.ansi[0] = t.background;
        assert_eq!(super::hard_to_read(&t), [ColorSlot::Foreground, ColorSlot::Ansi(1)]);
    }

    #[test]
    fn roundness_snaps_to_five_percent() {
        assert_eq!(snap_roundness(0.0), 0);
        assert_eq!(snap_roundness(0.5), 100);
        assert_eq!(snap_roundness(1.0), 200);
        assert_eq!(snap_roundness(0.26), 50);
        assert_eq!(snap_roundness(-1.0), 0);
    }

    #[test]
    fn opacity_snaps_to_five_percent() {
        assert_eq!(snap_opacity(1.0), 1.0);
        assert_eq!(snap_opacity(0.87), 0.85);
        assert_eq!(snap_opacity(0.0), TerminalSettings::MIN_OPACITY);
        assert_eq!(snap_opacity(0.951), 0.95);
    }
}
