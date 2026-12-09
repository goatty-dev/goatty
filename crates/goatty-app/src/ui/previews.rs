//! Reusable visual previews shared between the Settings window and the
//! first-run onboarding flow.

use goatty_config::prompt::{ContentPreset, Frame, ModuleSet, Preset, PromptSettings};
use goatty_config::{ClientSettings, CursorShape, TabStyle, ThemeColors, ThemeEntry};
use gpui::{
    AnyElement, App, ClickEvent, Div, ElementId, FontWeight, Hsla, IntoElement, ParentElement, Role, SharedString, Styled, Window, div,
    prelude::*, px,
};

use super::controls::{Tone, badge};
use super::focus::{self, Ring, Scroller};
use super::icons::Icon;
use super::prompt_preview::{Moment, Preview};
use super::style::{Ui, h, mix, radius, text};

/// Theme card outer radius and border width; the preview and name strip round to the difference.
pub const THEME_CARD_RADIUS: f32 = 12.;
pub const THEME_CARD_BORDER: f32 = 2.;

/// A selectable theme card showing a mini prompt preview, 6 ANSI color dots, and optional tags.
#[allow(clippy::too_many_arguments)]
pub fn theme_card(
    ui: Ui,
    id: impl Into<ElementId>,
    entry: ThemeEntry,
    selected: bool,
    tags: Vec<&'static str>,
    mono: SharedString,
    on_click: impl Fn(&ClickEvent, &mut Window, &mut App) + 'static,
) -> impl IntoElement {
    let col = entry.colors;
    let eid: ElementId = id.into();
    let el = div()
        .id(eid.clone())
        .role(Role::RadioButton)
        .aria_label(SharedString::from(entry.name.clone()))
        .aria_selected(selected)
        .flex()
        .flex_col()
        .rounded(px(radius::of(THEME_CARD_RADIUS)))
        .overflow_hidden()
        .border(px(THEME_CARD_BORDER))
        .border_color(if selected { ui.accent } else { ui.divider })
        .cursor_pointer()
        .hover(|s| s.border_color(if selected { ui.accent } else { ui.border }))
        .child(
            div()
                .relative()
                .h(px(52.))
                // `overflow_hidden` clips to a rectangle, so the children round their own outer corners.
                .rounded_t(px(radius::of(THEME_CARD_RADIUS - THEME_CARD_BORDER)))
                .bg(h(col.background))
                .px(px(10.))
                .py(px(8.))
                .flex()
                .flex_col()
                .justify_between()
                .font_family(mono)
                .text_size(px(11.))
                .child(
                    div()
                        .flex()
                        .child(div().text_color(h(col.ansi[4])).child("~ "))
                        .child(div().text_color(h(col.ansi[2])).child("❯ "))
                        .child(div().text_color(h(col.foreground)).child("ls")),
                )
                .child(
                    div()
                        .flex()
                        .gap(px(3.))
                        .children(col.ansi[1..7].iter().map(|x| div().size(px(10.)).rounded(px(radius::pill())).bg(h(*x)))),
                )
                .when(selected, |d| {
                    d.child(
                        div()
                            .absolute()
                            .top(px(6.))
                            .right(px(6.))
                            .size(px(18.))
                            .rounded(px(radius::pill()))
                            .bg(ui.accent)
                            .flex()
                            .items_center()
                            .justify_center()
                            .child(Icon::Check.svg().size(px(12.)).text_color(ui.on_accent)),
                    )
                }),
        )
        .child(
            div()
                .flex()
                .items_center()
                .gap(px(6.))
                .h(px(30.))
                .px(px(10.))
                .rounded_b(px(radius::of(THEME_CARD_RADIUS - THEME_CARD_BORDER)))
                .bg(ui.card)
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .truncate()
                        .text_size(px(text::SMALL))
                        .font_weight(if selected { FontWeight::SEMIBOLD } else { FontWeight::NORMAL })
                        .text_color(ui.text)
                        .child(SharedString::from(entry.name)),
                )
                .children(tags.into_iter().map(|tag| badge(tag, Tone::Neutral, ui).h(px(18.)).px(px(6.)))),
        )
        .on_click(on_click);
    focus::tab(el, &eid, ui, Ring::Inner, Scroller::Page)
}

/// A 60px mini-preview of a tab layout (`Modern`, `Compact`, `Vertical`).
pub fn tab_style_preview(style: TabStyle, ui: Ui, colors: ThemeColors, mono: SharedString, shell_label: &'static str) -> AnyElement {
    let (bg, fg, bar) = (h(colors.background), h(colors.foreground), h(mix(colors.background, colors.foreground, 0.08)));
    let screen = || {
        div()
            .flex_1()
            .bg(bg)
            .px(px(10.))
            .pt(px(6.))
            .flex()
            .gap(px(5.))
            .font_family(mono.clone())
            .text_size(px(10.))
            .child(div().text_color(h(colors.ansi[4])).child("~"))
            .child(div().text_color(h(colors.ansi[2])).child("❯"))
            .child(div().text_color(fg).child("nvim"))
    };
    match style {
        TabStyle::Modern => {
            let modern_bar = div().h(px(30.)).bg(bar).flex().items_end().px(px(8.)).gap(px(2.)).children(
                [(shell_label, true), ("nvim", false)].map(|(name, on)| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(5.))
                        .h(px(24.))
                        .px(px(9.))
                        .rounded_t(px(radius::of(7.)))
                        .when(on, |d| d.bg(bg))
                        .text_size(px(11.))
                        .text_color(if on { fg } else { fg.opacity(0.6) })
                        .child(Icon::Terminal.svg().size(px(11.)).text_color(if on { ui.accent } else { fg.opacity(0.5) }))
                        .child(name)
                        .child(Icon::Close.svg().size(px(9.)).text_color(fg.opacity(0.5)))
                }),
            );
            div().h(px(60.)).flex().flex_col().child(modern_bar).child(screen()).into_any_element()
        }
        TabStyle::Compact => {
            let first: SharedString = format!("1 {shell_label}").into();
            let second: SharedString = "2 nvim".into();
            let compact_bar = div().h(px(18.)).bg(bar).flex().items_center().gap(px(10.)).px(px(10.)).text_size(px(10.)).children(
                [(first, true), (second, false)].map(|(name, on)| {
                    div().text_color(if on { fg } else { fg.opacity(0.55) }).when(on, |d| d.font_weight(FontWeight::BOLD)).child(name)
                }),
            );
            div().h(px(60.)).flex().flex_col().child(compact_bar).child(screen()).into_any_element()
        }
        TabStyle::Vertical => {
            let side_row = |name: &'static str, on: bool| {
                div()
                    .flex()
                    .items_center()
                    .gap(px(4.))
                    .h(px(15.))
                    .px(px(4.))
                    .rounded(px(radius::of(4.)))
                    .when(on, |d| d.bg(bg))
                    .text_size(px(9.))
                    .text_color(if on { fg } else { fg.opacity(0.6) })
                    .child(Icon::Terminal.svg().size(px(8.)).text_color(if on { ui.accent } else { fg.opacity(0.5) }))
                    .child(name)
            };
            div()
                .h(px(60.))
                .flex()
                .bg(bar)
                .child(
                    div()
                        .w(px(56.))
                        .flex_none()
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .p(px(4.))
                        .child(side_row(shell_label, true))
                        .child(side_row("nvim", false)),
                )
                .child(div().flex_1().flex().py(px(4.)).pr(px(4.)).child(screen().rounded(px(radius::of(5.))).pt(px(5.))))
                .into_any_element()
        }
    }
}

/// A card's small prompt in `preset`'s look (with colors fitted to `colors`):
/// keeps the preset's one-line or two-line rhythm with concise `goatty/src`
/// and git status so nothing clips even in narrow grids.
pub fn preset_card_preview(preset: Preset, _from: &PromptSettings, colors: &ThemeColors, mono: &str) -> Div {
    let mut sample = PromptSettings {
        show: ModuleSet::Essential,
        duration_threshold_ms: 0,
        newline_before: false,
        ..preset.apply(&PromptSettings::default(), Some(colors))
    };
    sample.directory.truncation_length = 2;
    sample.directory.truncate_to_repo = true;
    sample.directory.truncation_symbol = String::new();
    let preview = Preview { p: &sample, theme: colors, starship: true, line_height: 19. };
    div()
        .h(px(62.))
        .px(px(12.))
        .rounded_t(px(radius::of(10.)))
        .flex()
        .flex_col()
        .justify_center()
        .overflow_hidden()
        .bg(h(colors.background))
        .font(crate::fonts::terminal(mono))
        .text_size(px(11.5))
        .children(preview.prompt(Moment::Fresh, div()))
}

/// A card's small prompt showing a [`ContentPreset`] rendered in the user's
/// current visual look (`from`), so they see immediately where modules sit on
/// the left and right.
pub fn content_preset_card_preview(content: ContentPreset, from: &PromptSettings, colors: &ThemeColors, mono: &str) -> Div {
    let mut sample = content.apply(from);
    sample.newline_before = false;
    // Keep the small card uncluttered and unclipped at 760 px window width:
    // show directory, git branch, Rust, duration/clock (and OS when on),
    // hiding the extra package version and git status inside the thumbnail.
    sample.edit_module("package", |c| c.enabled = Some(false));
    sample.edit_module("git_status", |c| c.enabled = Some(false));
    sample.edit_module("status", |c| c.enabled = Some(false));
    sample.directory.truncation_length = 1;
    sample.directory.truncate_to_repo = true;
    sample.directory.truncation_symbol = String::new();
    let preview = Preview { p: &sample, theme: colors, starship: true, line_height: 18. };
    // Full already shows the clock on the right; using Fresh avoids crowding
    // the 2-column thumbnail with both duration and time.
    let moment = if content == ContentPreset::Full { Moment::Fresh } else { Moment::Failed };
    div()
        .h(px(58.))
        .px(px(12.))
        .rounded_t(px(radius::of(10.)))
        .flex()
        .flex_col()
        .justify_center()
        .overflow_hidden()
        .bg(h(colors.background))
        .font(crate::fonts::terminal(mono))
        .text_size(px(11.))
        .children(preview.prompt(moment, div()))
}

/// Unified live terminal preview combining window/tab chrome (`TabStyle`),
/// theme colors, text size, cursor shape, and live prompt style.
pub fn live_terminal_preview(
    ui: Ui,
    colors: &ThemeColors,
    client: &ClientSettings,
    prompt: &PromptSettings,
    starship: bool,
    shell_label: &'static str,
) -> Div {
    let term_bg = h(colors.background);
    let fg = h(colors.foreground);
    let bar = h(mix(colors.background, colors.foreground, 0.08));
    let mono = client.font.family.as_deref().unwrap_or("monospace");
    let size = client.font.size.clamp(10.0, 20.0);
    let line_h = (size * client.font.line_height).round().max(16.0);
    let opacity = client.terminal.opacity;
    let preview_ui = Ui::from_theme(colors);

    let mut sample = PromptSettings {
        two_line: false,
        frame: Frame::None,
        show: ModuleSet::Essential,
        modules: Default::default(),
        duration_threshold_ms: 0,
        ..prompt.clone()
    };
    sample.directory.truncation_length = 1;
    let preview = Preview { p: &sample, theme: colors, starship, line_height: line_h };

    let cursor = h(colors.cursor);
    let glyph_w = size * 0.58;
    let cursor_el = match client.terminal.cursor_shape {
        CursorShape::Block => div().w(px(glyph_w)).h(px(size * 1.2)).bg(cursor),
        CursorShape::Bar => div().w(px(2.)).h(px(size * 1.2)).bg(cursor),
        CursorShape::Underline => div().w(px(glyph_w)).h(px(size * 1.2)).flex().items_end().child(div().w_full().h(px(2.)).bg(cursor)),
    };

    let output_line = |badge_txt: &'static str, badge_col: Hsla, file: &'static str| {
        div()
            .flex()
            .h(px(line_h))
            .items_center()
            .whitespace_nowrap()
            .child(div().text_color(badge_col).child(badge_txt))
            .child(div().text_color(fg).child(file))
    };

    let terminal_body = div()
        .flex_1()
        .min_w_0()
        .bg(term_bg.opacity(opacity))
        .px(px(14.))
        .py(px(10.))
        .font(crate::fonts::terminal(mono))
        .text_size(px(size))
        .children(preview.prompt(Moment::Fresh, div().text_color(fg).child("git status -s")))
        .child(output_line(" M ", h(colors.ansi[3]), "src/main.rs"))
        .child(output_line("?? ", h(colors.ansi[1]), "README.md"))
        .children(preview.prompt(Moment::Fresh, cursor_el));

    let shell_tab_first: SharedString = format!("1 {shell_label}").into();
    let body =
        match client.tabs.style {
            TabStyle::Modern => {
                let tab_bar = div().h(px(28.)).bg(bar).flex().items_end().px(px(10.)).gap(px(4.)).children(
                    [(shell_label, true), ("nvim", false)].map(|(name, on)| {
                        div()
                            .flex()
                            .items_center()
                            .gap(px(6.))
                            .h(px(23.))
                            .px(px(10.))
                            .rounded_t(px(radius::of(7.)))
                            .when(on, |d| d.bg(term_bg))
                            .text_size(px(11.))
                            .text_color(if on { fg } else { fg.opacity(0.6) })
                            .child(Icon::Terminal.svg().size(px(11.)).text_color(if on { preview_ui.accent } else { fg.opacity(0.5) }))
                            .child(name)
                            .child(Icon::Close.svg().size(px(9.)).text_color(fg.opacity(0.45)))
                    }),
                );
                div().flex().flex_col().child(tab_bar).child(terminal_body).into_any_element()
            }
            TabStyle::Compact => {
                let compact_bar = div().h(px(22.)).bg(bar).flex().items_center().gap(px(12.)).px(px(12.)).text_size(px(11.)).children(
                    [(shell_tab_first, true), (SharedString::from("2 nvim"), false)].map(|(name, on)| {
                        div().text_color(if on { fg } else { fg.opacity(0.55) }).when(on, |d| d.font_weight(FontWeight::BOLD)).child(name)
                    }),
                );
                div().flex().flex_col().child(compact_bar).child(terminal_body).into_any_element()
            }
            TabStyle::Vertical => {
                let side_row = |name: &'static str, on: bool| {
                    div()
                        .flex()
                        .items_center()
                        .gap(px(6.))
                        .h(px(22.))
                        .px(px(8.))
                        .rounded(px(radius::of(6.)))
                        .when(on, |d| d.bg(term_bg))
                        .text_size(px(11.))
                        .text_color(if on { fg } else { fg.opacity(0.65) })
                        .child(Icon::Terminal.svg().size(px(11.)).text_color(if on { preview_ui.accent } else { fg.opacity(0.5) }))
                        .child(name)
                };
                let backdrop = if opacity < 1.0 { ui.field_hover } else { term_bg };
                div()
                    .flex()
                    .bg(bar)
                    .child(
                        div()
                            .w(px(112.))
                            .flex_none()
                            .flex()
                            .flex_col()
                            .gap(px(3.))
                            .p(px(6.))
                            .child(side_row(shell_label, true))
                            .child(side_row("nvim", false)),
                    )
                    .child(div().flex_1().min_w_0().flex().py(px(6.)).pr(px(6.)).child(
                        div().flex_1().min_w_0().flex().rounded(px(radius::of(8.))).overflow_hidden().bg(backdrop).child(terminal_body),
                    ))
                    .into_any_element()
            }
        };

    div()
        .rounded(px(radius::of(radius::CARD)))
        .overflow_hidden()
        .border_1()
        .border_color(ui.divider)
        .bg(if opacity < 1.0 { ui.field_hover } else { term_bg })
        .child(body)
}
