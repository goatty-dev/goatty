//! `goatty --ui-gallery` (hidden): one window that shows every `Elevation`
//! level and every `Tone` (badge, banner, buttons, a dialog, a toast's
//! badge) side by side in two dark and two light built-in themes, so a
//! change to `ui::style` can be checked by eye without walking through
//! every flow. It needs no daemon and reads no settings beyond the defaults.

use gpui::{
    App, AppContext, Bounds, Context, FontWeight, IntoElement, Render, SharedString, Window, WindowBounds, WindowOptions, div, prelude::*,
    px, size,
};

use crate::settings::AppSettings;
use crate::ui::controls::{ButtonKind, badge, banner, button};
use crate::ui::dialog::{Dialog, Size};
use crate::ui::icons::Icon;
use crate::ui::style::{Elevation, Tone, Ui, radius, text};

/// Two dark and two light themes.
const THEMES: [&str; 4] = ["goatty-night", "dracula", "goatty-day", "solarized-light"];
const TONES: [Tone; 5] = [Tone::Neutral, Tone::Accent, Tone::Success, Tone::Warning, Tone::Danger];
const LEVELS: [(Elevation, &str); 4] =
    [(Elevation::Menu, "Menu"), (Elevation::Popover, "Popover"), (Elevation::Toast, "Toast"), (Elevation::Dialog, "Dialog")];

pub fn run() -> ! {
    gpui_platform::application().with_assets(crate::ui::icons::Assets).run(|cx: &mut App| {
        AppSettings::init(cx, None);
        let bounds = Bounds::centered(None, size(px(1640.), px(1000.)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some("dev.goatty.goatty".into()),
                ..Default::default()
            },
            |window, cx| {
                window.set_window_title("goatty UI gallery");
                cx.new(|_| Gallery)
            },
        );
        if let Err(e) = opened {
            eprintln!("goatty: couldn't open the gallery: {e:#}");
            std::process::exit(1);
        }
        cx.on_window_closed(|_, _| std::process::exit(0)).detach();
        cx.activate(true);
    });
    std::process::exit(0)
}

struct Gallery;

impl Render for Gallery {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui_font = cx.global::<AppSettings>().ui_font.clone();
        div()
            .id("gallery")
            .size_full()
            .overflow_y_scroll()
            .flex()
            .font_family(ui_font)
            .text_size(px(text::BODY))
            .children(THEMES.iter().filter_map(|id| goatty_config::find_theme(id).map(|t| column(id, Ui::from_theme(&t.colors)))))
    }
}

fn label(ui: Ui, t: &str) -> impl IntoElement {
    div().text_size(px(text::CAPTION)).font_weight(FontWeight::MEDIUM).text_color(ui.muted).child(t.to_string())
}

fn column(id: &str, ui: Ui) -> impl IntoElement {
    let levels = div().flex().flex_col().gap(px(14.)).children(LEVELS.map(|(level, name)| {
        div()
            .h(px(44.))
            .px(px(14.))
            .flex()
            .items_center()
            .justify_between()
            .rounded(px(level.radius()))
            .bg(level.surface(ui))
            .shadow(level.shadow(ui))
            .child(name)
            .child(div().text_size(px(text::CAPTION)).text_color(ui.muted).child(format!("r {}", level.radius())))
    }));
    let tones = div().flex().flex_wrap().gap(px(6.)).children(TONES.map(|t| badge(format!("{t:?}"), t, ui)));
    let badges = div().flex().gap(px(8.)).children(TONES.map(|t| {
        let c = ui.tone(t);
        div()
            .size(px(32.))
            .rounded(px(radius::of(radius::BADGE)))
            .bg(c.container)
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::Info.svg().size(px(16.)).text_color(c.icon))
    }));
    let solids = div().flex().gap(px(8.)).children(TONES.map(|t| {
        let c = ui.tone(t);
        div()
            .h(px(28.))
            .px(px(10.))
            .flex()
            .items_center()
            .rounded(px(radius::pill()))
            .bg(c.solid)
            .text_color(c.on_solid)
            .text_size(px(text::LABEL))
            .child("Aa")
    }));
    let buttons = div().flex().flex_wrap().gap(px(6.)).children(
        [
            (ButtonKind::Primary, "Primary"),
            (ButtonKind::Normal, "Normal"),
            (ButtonKind::Ghost, "Ghost"),
            (ButtonKind::Danger, "Danger"),
            (ButtonKind::Destructive, "Destructive"),
        ]
        .map(|(kind, name)| button(SharedString::from(format!("{id}-{name}")), name, kind, ui, |_, _| {})),
    );
    let callout = |tone: Tone, t: &str| {
        let c = ui.tone(tone);
        div()
            .px(px(14.))
            .py(px(10.))
            .rounded(px(radius::of(radius::CONTROL)))
            .bg(c.wash)
            .text_color(c.text)
            .text_size(px(text::SMALL))
            .child(t.to_string())
    };
    let dialog = Dialog::new(SharedString::from(format!("{id}-dialog")), "Close this tab?")
        .tone(Tone::Warning)
        .icon(Icon::TriangleAlert)
        .description("vim is still running in it.")
        .body(
            div()
                .flex()
                .flex_col()
                .gap(px(8.))
                .child(div().px(px(14.)).py(px(10.)).rounded(px(radius::of(radius::CONTROL))).bg(ui.inset).child("An inset well"))
                .child(callout(Tone::Danger, "Danger text in a wash")),
        )
        .note("Don't ask again")
        .actions([
            button(SharedString::from(format!("{id}-cancel")), "Cancel", ButtonKind::Normal, ui, |_, _| {}),
            button(SharedString::from(format!("{id}-close")), "Close", ButtonKind::Destructive, ui, |_, _| {}),
        ])
        .size(Size::Small)
        .card(ui);
    div()
        .flex_1()
        .min_w_0()
        .flex()
        .flex_col()
        .gap(px(16.))
        .p(px(20.))
        .bg(ui.bg)
        .text_color(ui.text)
        .child(div().text_size(px(text::HEADING)).font_weight(FontWeight::SEMIBOLD).child(id.to_string()))
        .child(label(ui, "Elevation: card, then menu, popover, toast, dialog"))
        .child(div().p(px(12.)).rounded(px(radius::of(radius::CARD))).bg(ui.card).child(levels))
        .child(label(ui, "Tones: badge, icon badge, solid with on_solid"))
        .child(tones)
        .child(badges)
        .child(solids)
        .child(label(ui, "Buttons"))
        .child(buttons)
        .child(banner(ui, Tone::Warning, "A warning banner", vec!["With a line under it.".into()]))
        .child(label(ui, "Dialog"))
        .child(dialog)
}
