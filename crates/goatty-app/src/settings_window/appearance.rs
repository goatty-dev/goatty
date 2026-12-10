//! The Appearance page: a live preview, the theme gallery and color editor,
//! text, cursor, how tabs look, and window settings.

use goatty_config::{
    ClientSettings, ColorSlot, CursorShape, FontSettings, Renderer, TabBarShow, TabSettings, TabStyle, TerminalSettings, ThemeColors,
    ThemeEntry, TitleBar, WindowSettings,
};
use gpui::{
    AnyElement, Context, Entity, Focusable, FontWeight, Hsla, IntoElement, MouseButton, ParentElement, SharedString, Styled, Window, div,
    prelude::*, px, rgb,
};

use super::kit::{self, Opt, chip, choice_card, field, menu, menu_item, modal, opt, row, search_field, section, select_trigger};
use super::{SettingsWindow, ThemeTarget, client};
use crate::settings::AppSettings;
use crate::ui::controls::{
    ButtonKind, Tone, badge, banner, button, button_with, icon_button, icon_button_tinted, segmented, slider, stepper, toggle,
};
use crate::ui::focus::{self, Ring, Scroller};
use crate::ui::icons::Icon;
use crate::ui::previews;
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
        div()
            .flex()
            .flex_col()
            .gap(px(28.))
            .child(self.terminal_preview(ui, cx))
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

    /// A small terminal drawn with the current theme, font, cursor and padding.
    fn terminal_preview(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let s = &app.client;
        let t = &app.colors;
        let a = |i: usize| c(t.ansi[i]);
        let (fg, bg) = (c(t.foreground), c(t.background));
        let font: SharedString = s.font.family.clone().unwrap_or_else(|| "monospace".into()).into();
        let size = s.font.size.min(18.0);
        let line_h = (size * s.font.line_height).round();
        let pad = s.terminal.padding;
        let prompt = |cmd: &'static str| -> Vec<Span> { vec![("~/goatty ", a(4)), ("main ", a(5)), ("❯ ", a(2)), (cmd, fg)] };
        let lines: Vec<Vec<Span>> = vec![
            prompt("ls"),
            vec![("crates/  ", a(12)), ("docs/  ", a(12)), ("Cargo.toml  ", fg), ("README.md", fg)],
            prompt("git status --short"),
            vec![(" M ", a(3)), ("crates/goatty-app/src/main.rs", fg)],
            vec![("?? ", a(1)), ("notes.txt", fg)],
        ];
        let line = |spans: Vec<Span>| {
            div().flex().h(px(line_h)).items_center().children(spans.into_iter().map(|(t, col)| div().text_color(col).child(t)))
        };
        // The last line: a prompt with the cursor after it, in the configured shape.
        let cursor = c(t.cursor);
        let glyph_w = size * 0.6;
        let cursor_el = match s.terminal.cursor_shape {
            CursorShape::Block => div().w(px(glyph_w)).h(px(size * 1.25)).bg(cursor),
            CursorShape::Bar => div().w(px(2.)).h(px(size * 1.25)).bg(cursor),
            CursorShape::Underline => div().w(px(glyph_w)).h(px(size * 1.25)).flex().items_end().child(div().w_full().h(px(2.)).bg(cursor)),
        };
        let last = div()
            .flex()
            .h(px(line_h))
            .items_center()
            .children(prompt("").into_iter().map(|(t, col)| div().text_color(col).child(t)))
            .child(cursor_el);
        let selection = div()
            .flex()
            .h(px(line_h))
            .items_center()
            .child(div().text_color(fg).child("Selected: "))
            .child(div().px(px(2.)).bg(c(t.selection_background)).text_color(c(t.selection_foreground)).child("this text"));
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
                    .font_family(font)
                    .text_size(px(size))
                    .children(lines.into_iter().map(line))
                    .child(selection)
                    .child(last),
            )
    }

    // ---- Theme -------------------------------------------------------------------

    fn theme_card(&self, ui: Ui, t: ThemeEntry, selected: bool, tags: Vec<&'static str>, cx: &Context<'_, Self>) -> impl IntoElement {
        let id = t.id.clone();
        let eid: gpui::ElementId = SharedString::from(format!("theme-{}", t.id)).into();
        previews::theme_card(ui, eid, t, selected, tags, kit::mono(cx), cx.listener(move |v, _, _, cx| v.choose_theme(id.clone(), cx)))
    }

    fn theme_section(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let t = app.file.value.theme.clone();
        let target = if t.follow_system {
            if self.theme_target == ThemeTarget::Fixed { ThemeTarget::Dark } else { self.theme_target }
        } else {
            ThemeTarget::Fixed
        };
        let selected_id = match target {
            ThemeTarget::Fixed => t.name.clone(),
            ThemeTarget::Light => t.light.clone(),
            ThemeTarget::Dark => t.dark.clone(),
        };
        let lib = app.themes.clone();
        let name = |id: &str| lib.get(id).map(|e| e.name).unwrap_or_else(|| format!("{id} (missing)"));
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
                self.theme_card(ui, entry, sel, tags, cx).into_any_element()
            })
            .collect();
        let follow = row(ui, "Follow the system")
            .desc(if t.follow_system {
                format!(
                    "Light: {} · dark: {} · the desktop is {} now",
                    name(&t.light),
                    name(&t.dark),
                    if app.system_dark { "dark" } else { "light" }
                )
            } else {
                "Switch between a light and a dark theme with the desktop".to_string()
            })
            .control(toggle(
                "theme-follow",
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
                    v.select_slot(v.edit_slot, cx);
                }),
            ));
        let gallery = div()
            .flex()
            .flex_col()
            .gap(px(12.))
            .p(px(16.))
            .when(t.follow_system, |d| {
                d.child(div().flex().items_center().justify_between().child(kit::hint(ui, "Pick the theme for")).child(segmented(
                    "theme-target",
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
                )))
            })
            .child(div().grid().grid_cols(5).gap(px(10.)).children(cards));
        section(ui, "Theme")
            .action(
                div()
                    .flex()
                    .gap(px(4.))
                    .child(button_with(
                        "create-custom-theme",
                        Some(Icon::Plus),
                        "Create custom theme",
                        ButtonKind::Normal,
                        ui,
                        self.act_window(cx, |v, window, cx| v.open_create_theme_modal(window, cx)),
                    ))
                    .child(button_with(
                        "import-theme",
                        Some(Icon::Download),
                        "Import…",
                        ButtonKind::Ghost,
                        ui,
                        self.act(cx, |v, cx| v.import_theme(cx)),
                    ))
                    .child(icon_button(
                        "themes-folder",
                        Icon::FolderOpen,
                        "Open the themes folder",
                        ui,
                        self.act(cx, |v, cx| v.open_themes_folder(cx)),
                    )),
            )
            .child(follow)
            .child(gallery)
            .child(self.colors_row(ui, cx))
            .when_some_child(self.colors_open.then_some(()), |_| self.color_editor(ui, cx).into_any_element())
    }

    fn colors_row(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let active_id = app.client.theme.active_id(app.system_dark);
        let changed = app
            .file
            .value
            .theme
            .overrides_for(active_id)
            .map_or(0, |o| ColorSlot::all().into_iter().filter(|&s| o.get(s).is_some()).count());
        let active = app.themes.get(active_id).map(|a| a.name).unwrap_or_default();
        let open = self.colors_open;
        let el =
            div()
                .id("colors-toggle")
                .role(gpui::Role::Button)
                .aria_label("Customize colors")
                .aria_expanded(open)
                .flex()
                .items_center()
                .gap(px(16.))
                .min_h(px(58.))
                .px(px(16.))
                .cursor_pointer()
                .hover(|s| s.bg(ui.surface_hover))
                .when(!open, |d| d.rounded_b(px(radius::of(radius::CARD))))
                .child(div().flex().flex_col().gap(px(2.)).flex_1().child(div().text_size(px(text::BODY)).child("Customize colors")).child(
                    div().text_size(px(text::SMALL)).text_color(ui.muted).child(SharedString::from(match changed {
                        0 => format!("Change single colors of {active}"),
                        1 => format!("1 color changed from {active}"),
                        n => format!("{n} colors changed from {active}"),
                    })),
                ))
                .when(changed > 0, |d| d.child(badge(format!("{changed} changed"), Tone::Warning, ui)))
                .child(div().flex().gap(px(2.)).children(
                    ColorSlot::all().into_iter().take(6).map(|s| {
                        div().size(px(14.)).rounded(px(radius::pill())).border_1().border_color(ui.border).bg(c(app.colors.get(s)))
                    }),
                ))
                .child((if open { Icon::ChevronDown } else { Icon::ChevronRight }).svg().size(px(16.)).text_color(ui.faint))
                .on_click(cx.listener(|v, _, _, cx| {
                    v.colors_open = !v.colors_open;
                    cx.notify();
                }));
        focus::tab(el, &"colors-toggle".into(), ui, Ring::Inner, Scroller::Page)
    }

    /// Swatches, the picker and the theme actions.
    fn color_editor(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let app = cx.global::<AppSettings>();
        let t = &app.file.value.theme;
        let active_id = app.client.theme.active_id(app.system_dark);
        let overrides = t.overrides_for(active_id).cloned().unwrap_or_default();
        let edit = self.edit_slot;
        let active = app.themes.get(active_id);
        let colors: ThemeColors = app.colors;
        let swatch = |slot: ColorSlot, big: bool| {
            let color = colors.get(slot);
            let changed = overrides.get(slot).is_some();
            let on = slot == edit;
            let eid: gpui::ElementId = SharedString::from(format!("swatch-{}", slot.label())).into();
            let el = div()
                .id(eid.clone())
                .role(gpui::Role::Button)
                .aria_label(SharedString::from(format!("Edit the {} color", slot.label())))
                .flex()
                .flex_col()
                .gap(px(4.))
                .items_center()
                .cursor_pointer()
                .child(
                    div()
                        .relative()
                        .w_full()
                        .h(px(if big { 34. } else { 26. }))
                        .rounded(px(radius::of(8.)))
                        .border_2()
                        .border_color(if on { ui.accent } else { ui.divider })
                        .bg(c(color))
                        .when(changed, |d| {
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
        let caption = |t: &'static str| div().w(px(52.)).flex_shrink_0().text_size(px(text::CAPTION)).text_color(ui.muted).child(t);
        let swatches = div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .child(div().grid().grid_cols(6).gap(px(8.)).children(slots[..6].iter().map(|&s| swatch(s, true))))
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(caption("Normal"))
                    .child(div().flex_1().grid().grid_cols(8).gap(px(6.)).children(slots[6..14].iter().map(|&s| swatch(s, false)))),
            )
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap(px(8.))
                    .child(caption("Bright"))
                    .child(div().flex_1().grid().grid_cols(8).gap(px(6.)).children(slots[14..].iter().map(|&s| swatch(s, false)))),
            );

        let mut actions = div().flex().flex_wrap().items_center().gap(px(8.));
        if overrides.get(edit).is_some() {
            actions = actions.child(button_with(
                "revert-color",
                Some(Icon::RotateCcw),
                format!("Revert {}", edit.label().to_lowercase()),
                ButtonKind::Ghost,
                ui,
                self.act(cx, |v, cx| v.revert_color(cx)),
            ));
        }
        if !overrides.is_empty() {
            actions =
                actions.child(button("reset-colors", "Reset all colors", ButtonKind::Ghost, ui, self.act(cx, |v, cx| v.reset_colors(cx))));
            if let Some(a) = active.clone().filter(|a| a.user) {
                let id = a.id.clone();
                actions = actions.child(button(
                    "update-theme",
                    SharedString::from(format!("Save into {}", a.name)),
                    ButtonKind::Primary,
                    ui,
                    self.act(cx, move |v, cx| v.update_theme(id.clone(), cx)),
                ));
            }
        }
        actions = actions.child(div().flex_1());
        if let Some(a) = active.filter(|a| a.user) {
            let id = a.id.clone();
            actions = actions.child(button_with(
                "delete-theme",
                Some(Icon::Trash),
                SharedString::from(format!("Delete {}", a.name)),
                ButtonKind::Danger,
                ui,
                self.act(cx, move |v, cx| v.delete_theme(id.clone(), cx)),
            ));
        }
        let save = div().flex().items_center().gap(px(8.)).child(div().flex_1().child(self.theme_name.clone())).child(button_with(
            "save-theme",
            Some(Icon::Plus),
            "Save as theme",
            ButtonKind::Normal,
            ui,
            self.act(cx, |v, cx| v.save_theme_as(cx)),
        ));
        div()
            .flex()
            .flex_col()
            .gap(px(16.))
            .px(px(16.))
            .pt(px(4.))
            .pb(px(16.))
            .child(swatches)
            .child(self.picker.clone())
            .child(actions)
            .child(save)
    }

    pub(super) fn create_theme_modal(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        if !self.create_theme_open {
            return None;
        }
        let app = cx.global::<AppSettings>();
        let active_id = app.client.theme.active_id(app.system_dark);
        let active_name = app.themes.get(active_id).map(|t| t.name).unwrap_or_else(|| active_id.to_string());
        let body = div()
            .flex()
            .flex_col()
            .gap(px(14.))
            .child(kit::hint(ui, format!("Starts from the current colors of {active_name} and opens them for editing.")))
            .child(field(ui, "Theme name", self.create_theme_name.clone()))
            .children(self.create_theme_error.clone().map(|e| banner(ui, Tone::Danger, e, Vec::new())));
        let footer = div()
            .flex()
            .items_center()
            .gap(px(8.))
            .child(button("create-theme-cancel", "Cancel", ButtonKind::Ghost, ui, self.act(cx, |v, cx| v.close_create_theme_modal(cx))))
            .child(button("create-theme-submit", "Create theme", ButtonKind::Primary, ui, self.act(cx, |v, cx| v.submit_create_theme(cx))));
        Some(
            modal(ui, "create-theme-modal", "Create custom theme", body, footer)
                .track_focus(&self.create_theme_modal_focus)
                .on_mouse_down(MouseButton::Left, cx.listener(|v, _, _, cx| v.close_create_theme_modal(cx)))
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
            .rounded(px(radius::of(14.)))
            .bg(ui.menu)
            .border_1()
            .border_color(ui.border)
            .shadow_lg();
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

/// For `select`s on other pages that list fixed choices.
pub(super) fn opts<T: Clone>(items: &[(T, &'static str, &'static str)]) -> Vec<Opt<T>> {
    items.iter().map(|(v, l, d)| if d.is_empty() { opt(v.clone(), *l) } else { opt(v.clone(), *l).desc(*d) }).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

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
