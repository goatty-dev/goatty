//! A plugin's showcase (`showcase.toml`, #537) as a small terminal sample
//! in the user's theme and terminal font: prompt and command (or keys),
//! the `# does` comment, then the output. It describes the plugin; the
//! install plan next to it decides what happens.

use goatty_plugin::showcase::{Example, Showcase, Span};
use gpui::{AnyElement, App, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, prelude::*, px};

use super::kit;
use crate::settings::AppSettings;
use crate::ui::style::{Ui, h, radius, text};

/// How to show `keys` (`Ctrl+Shift+P`): a goatty shortcut as the user's
/// binding for its action (Cmd on macOS, a rebinding), anything else (a
/// shell's key, like Atuin's Ctrl+R) as written, with this platform's
/// modifier names.
pub fn keys_label(keys: &str, cx: &App) -> String {
    let Ok(canonical) = goatty_config::keys::canonical_keystroke(&keys.replace('+', "-")) else { return keys.to_owned() };
    let action = goatty_config::keys::DEFAULT_BINDINGS.iter().find(|(k, _)| *k == canonical).map(|(_, a)| *a);
    match action {
        Some(a) => crate::ui::context_menu::shortcut(a, cx).map_or_else(|| keys.to_owned(), |k| k.to_string()),
        None => crate::ui::controls::pretty_keys(&canonical),
    }
}

/// What a Browse card shows as the plugin's trigger: the first example's
/// first word, or its keys.
pub fn trigger(s: &Showcase, cx: &App) -> Option<String> {
    let e = s.examples.first()?;
    match (&e.typed, &e.keys) {
        (Some(_), _) => e.trigger().map(str::to_owned),
        (None, Some(k)) => Some(keys_label(k, cx)),
        (None, None) => None,
    }
}

/// The examples (at most `max`) as one terminal sample.
pub fn sample(ui: Ui, s: &Showcase, max: usize, cx: &App) -> AnyElement {
    let colors = cx.global::<AppSettings>().colors;
    let fg = h(colors.foreground);
    let faint = fg.opacity(0.55);
    let ansi = |i: u8| h(colors.ansi[usize::from(i.min(15))]);
    let mono = kit::mono(cx);
    let line = || div().flex().whitespace_nowrap().min_h(px(text::LABEL * 1.45));
    let span = |sp: &Span| {
        let st = sp.style;
        let mut color = st.color.map_or(fg, ansi);
        if st.dim {
            color = color.opacity(0.6);
        }
        div()
            .text_color(color)
            .when(st.bold, |d| d.font_weight(FontWeight::BOLD))
            .when(st.italic, |d| d.italic())
            .when(st.underline, |d| d.underline())
            .child(SharedString::from(sp.text.clone()))
    };
    let example = |e: &Example| {
        let mut first = line().gap(px(8.)).child(div().text_color(ansi(2)).child("❯"));
        match (&e.typed, &e.keys) {
            (Some(t), _) => first = first.child(div().text_color(if e.fails { ansi(1) } else { fg }).child(SharedString::from(t.clone()))),
            (None, Some(k)) => {
                first = first.child(div().text_color(faint).child("press")).child(
                    div()
                        .px(px(5.))
                        .rounded(px(radius::of(radius::SMALL)))
                        .border_1()
                        .border_color(fg.opacity(0.3))
                        .text_color(fg)
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(SharedString::from(keys_label(k, cx))),
                )
            }
            (None, None) => {}
        }
        if let Some(d) = &e.does {
            first = first.child(div().text_color(faint).child(SharedString::from(format!("# {d}"))));
        }
        div().flex().flex_col().child(first).children(e.output_lines().into_iter().map(|l| {
            // An empty line keeps its height.
            line().children(l.iter().map(span)).when(l.is_empty(), |d| d.child(" "))
        }))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .p(px(14.))
        .rounded(px(radius::of(radius::CONTROL)))
        .bg(h(colors.background))
        .border_1()
        .border_color(ui.divider)
        .overflow_hidden()
        .font(crate::fonts::terminal(&mono))
        .text_size(px(text::LABEL))
        .children(s.examples.iter().take(max).map(example))
        .into_any_element()
}
