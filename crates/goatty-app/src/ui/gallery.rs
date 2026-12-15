//! `goatty --ui-gallery` (hidden): one window that shows goatty's floating
//! UI as it really appears, over a terminal: the close and paste
//! confirmations (the real views), a remote host's question, a settings
//! modal, a deck of notifications, the scrolled-up pill in each of its
//! layouts, plus every `Elevation` level, button and `Tone`. Click the theme name (or press Tab) to step through two dark and
//! two light built-in themes, so a change to `ui::style`, `ui::dialog` or
//! the toasts can be checked by eye without walking through every flow. It
//! needs no daemon and reads no settings beyond the defaults.
//!
//! The ignored `snapshots` test renders the same page headless, one PNG per
//! theme.

use gpui::{
    App, AppContext, Bounds, Context, Entity, FontWeight, IntoElement, KeyDownEvent, Render, SharedString, Window, WindowBounds,
    WindowOptions, div, prelude::*, px, size,
};

use crate::close_confirm::{CloseConfirm, Closing};
use crate::paste_confirm::PasteConfirm;
use crate::settings::AppSettings;
use crate::terminal::PasteRequest;
use crate::toast::{self, Toast};
use crate::ui::controls::{ButtonKind, badge, button};
use crate::ui::dialog::{self, Dialog, Size};
use crate::ui::icons::Icon;
use crate::ui::style::{Elevation, Tone, Ui, radius, text};
use goatty_term::paste::PasteRisk;

/// Two dark and two light themes.
pub const THEMES: [&str; 4] = ["goatty-night", "dracula", "goatty-day", "solarized-light"];
const TONES: [Tone; 5] = [Tone::Neutral, Tone::Accent, Tone::Success, Tone::Warning, Tone::Danger];
const LEVELS: [(Elevation, &str); 4] =
    [(Elevation::Menu, "Menu"), (Elevation::Popover, "Popover"), (Elevation::Toast, "Toast"), (Elevation::Dialog, "Dialog")];
/// The page's size: the snapshots render it at this size.
pub const PAGE: (f32, f32) = (1240., 2240.);

pub fn run() -> ! {
    gpui_platform::application().with_assets(crate::ui::icons::Assets).run(|cx: &mut App| {
        AppSettings::init(cx, None);
        let bounds = Bounds::centered(None, size(px(PAGE.0), px(1000.)), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some("dev.goatty.goatty".into()),
                ..Default::default()
            },
            |window, cx| {
                window.set_window_title("goatty UI gallery");
                set_theme(THEMES[0], cx);
                cx.new(|cx| Gallery::new(window, cx))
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

/// Show `id`'s colors everywhere (the real views read the global theme).
pub fn set_theme(id: &str, cx: &mut App) {
    if let Some(theme) = goatty_config::find_theme(id) {
        cx.global_mut::<AppSettings>().colors = theme.colors;
    }
}

pub struct Gallery {
    theme: usize,
    close: Entity<CloseConfirm>,
    close_detach: Entity<CloseConfirm>,
    paste: Entity<PasteConfirm>,
    /// The trust dialog's body, so it scrolls and shows its scrollbar.
    trust_scroll: super::smooth_scroll::SmoothScroll,
}

impl Gallery {
    pub fn new(window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let close = cx.new(|cx| CloseConfirm::new(Closing::Tab { panes: 1 }, vec!["nvim".into()], false, window, cx));
        let close_detach = cx.new(|cx| CloseConfirm::new(Closing::Tab { panes: 3 }, vec!["cargo".into(), "ssh".into()], true, window, cx));
        let paste = cx.new(|cx| {
            let text = "curl -fsSL https://example.com/install.sh | sh\nexport PATH=\"$HOME/.local/bin:$PATH\"\necho \u{1b}[31mdone\n";
            let request = PasteRequest {
                text: text.into(),
                risks: vec![PasteRisk::DownloadToShell, PasteRisk::RunsCommands { commands: 3 }, PasteRisk::ControlChars { count: 1 }],
            };
            PasteConfirm::new(request, window, cx)
        });
        Self { theme: 0, close, close_detach, paste, trust_scroll: super::smooth_scroll::SmoothScroll::new() }
    }

    /// Show the `i`th theme.
    pub fn show_theme(&mut self, i: usize, cx: &mut Context<'_, Self>) {
        self.theme = i % THEMES.len();
        set_theme(THEMES[self.theme], cx);
        cx.notify();
    }
}

impl Render for Gallery {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        let ui_font = cx.global::<AppSettings>().ui_font.clone();
        let id = THEMES[self.theme];
        let next = cx.listener(|this, _, _, cx| this.show_theme(this.theme + 1, cx));
        let header = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(
                div()
                    .id("gallery-theme")
                    .text_size(px(text::TITLE))
                    .font_weight(FontWeight::SEMIBOLD)
                    .cursor_pointer()
                    .on_click(next)
                    .child(id),
            )
            .child(div().text_color(ui.muted).child(if ui.dark { "dark" } else { "light" }));
        let left = div()
            .w(px(660.))
            .flex_none()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(label(ui, "Paste confirmation (Large)"))
            .child(stage(ui, 560., self.paste.clone().into_any_element()))
            .child(label(ui, "A remote host's question, with a warning (Medium)"))
            .child(stage(ui, 420., connect_ask(ui)))
            .child(label(ui, "A settings modal (Medium, no badge)"))
            .child(stage(ui, 340., settings_modal(ui)))
            .child(label(ui, "Trusting a device: many changes, the body scrolls (Large)"))
            .child(stage(ui, 560., trust_review(ui, &self.trust_scroll)));
        let right = div()
            .flex_1()
            .min_w_0()
            .flex()
            .flex_col()
            .gap(px(24.))
            .child(label(ui, "Close confirmation (Small)"))
            .child(stage(ui, 330., self.close.clone().into_any_element()))
            .child(label(ui, "Close confirmation with Detach (Medium)"))
            .child(stage(ui, 330., self.close_detach.clone().into_any_element()))
            .child(label(ui, "Notifications"))
            .child(toasts(ui))
            .child(label(ui, "Scrolled-up pill: wide, one modifier (Cmd on macOS), narrower, narrow"))
            .child(scroll_pills(ui, cx.global::<AppSettings>().ui_font.clone()))
            .child(label(ui, "Buttons"))
            .child(buttons(id, ui))
            .child(label(ui, "Elevation and tones"))
            .child(tokens(ui));
        div()
            .id("gallery")
            .size_full()
            .overflow_y_scroll()
            .font_family(ui_font)
            .text_size(px(text::BODY))
            .bg(ui.bg)
            .text_color(ui.text)
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _, cx| {
                if ev.keystroke.key == "tab" {
                    this.show_theme(this.theme + 1, cx);
                }
            }))
            .child(
                div()
                    .flex()
                    .flex_col()
                    .gap(px(24.))
                    .p(px(32.))
                    .child(header)
                    .child(div().flex().items_start().gap(px(32.)).child(left).child(right)),
            )
    }
}

fn label(ui: Ui, t: &str) -> impl IntoElement {
    div().text_size(px(text::SMALL)).font_weight(FontWeight::MEDIUM).text_color(ui.muted).child(t.to_string())
}

/// `content` over a terminal behind a scrim, as a dialog appears.
fn stage(ui: Ui, height: f32, content: impl IntoElement) -> impl IntoElement {
    div()
        .relative()
        .h(px(height))
        .flex_none()
        .overflow_hidden()
        .rounded(px(radius::of(radius::CARD)))
        .child(terminal(ui))
        .child(div().absolute().inset_0().bg(ui.scrim))
        .child(div().absolute().inset_0().flex().items_center().justify_center().p(px(16.)).child(content))
}

/// A few lines of a shell, in the theme's terminal colors.
fn terminal(ui: Ui) -> impl IntoElement {
    let line = |t: &str| div().whitespace_nowrap().child(t.to_string());
    div()
        .absolute()
        .inset_0()
        .p(px(14.))
        // The theme's background: the page in dark themes, the card in light ones.
        .bg(if ui.dark { ui.bg } else { ui.card })
        .font_family(goatty_config::FontSettings::BUNDLED)
        .text_size(px(12.5))
        .line_height(px(19.))
        .text_color(ui.muted)
        .child(line("~/coding/goatty  main"))
        .child(line("❯ cargo build --release"))
        .child(line("   Compiling goatty-term v0.9.0"))
        .child(line("   Compiling goatty-app v0.9.0"))
        .child(line("    Finished `release` profile [optimized] target(s) in 41.2s"))
        .child(line("❯ nvim src/main.rs"))
        .child(line("❯ ls -la"))
        .child(line("drwxr-xr-x  crates  docs  scripts  Cargo.toml  README.md"))
        .child(line("❯ git status"))
        .child(line("On branch main · nothing to commit, working tree clean"))
}

fn connect_ask(ui: Ui) -> gpui::AnyElement {
    Dialog::new("gallery-connect", "Restart goattyd on build-box?")
        .tone(Tone::Warning)
        .icon(Icon::TriangleAlert)
        .description("build-box runs goattyd 0.8.2, an older build this version of goatty can't talk to.")
        .body(dialog::callout(ui, Tone::Warning, Icon::TriangleAlert, "Restarting ends the 3 sessions running on build-box.", None, true))
        .actions([
            button("gallery-connect-cancel", "Cancel", ButtonKind::Ghost, ui, |_, _| {}),
            button("gallery-connect-plain", "Use plain SSH", ButtonKind::Normal, ui, |_, _| {}),
            button("gallery-connect-restart", "Restart", ButtonKind::Destructive, ui, |_, _| {}),
        ])
        .size(Size::Medium)
        .card(ui)
        .into_any_element()
}

fn settings_modal(ui: Ui) -> gpui::AnyElement {
    let field = |t: &str, v: &str| {
        div()
            .flex()
            .flex_col()
            .gap(px(6.))
            .child(div().text_size(px(text::SMALL)).font_weight(FontWeight::MEDIUM).text_color(ui.muted).child(t.to_string()))
            .child(
                div()
                    .h(px(36.))
                    .px(px(12.))
                    .flex()
                    .items_center()
                    .rounded(px(radius::of(radius::CONTROL)))
                    .bg(ui.input_bg)
                    .border_1()
                    .border_color(ui.border)
                    .child(v.to_string()),
            )
    };
    let footer = div().flex().gap(px(8.)).child(button("gallery-modal-cancel", "Cancel", ButtonKind::Ghost, ui, |_, _| {})).child(button(
        "gallery-modal-save",
        "Save alias",
        ButtonKind::Primary,
        ui,
        |_, _| {},
    ));
    Dialog::new("gallery-modal", "New alias")
        .description("Expands as you type it at the start of a command.")
        .body(div().flex().flex_col().gap(px(14.)).child(field("Name", "gst")).child(field("Expands to", "git status --short")))
        .actions([footer])
        .card(ui)
        .into_any_element()
}

fn trust_review(ui: Ui, scroll: &super::smooth_scroll::SmoothScroll) -> gpui::AnyElement {
    use goatty_config::shared::TrustChange;
    let change = |key: &str, here: Option<serde_json::Value>, theirs: Option<serde_json::Value>, conflict: bool| TrustChange {
        key: key.to_owned(),
        here,
        theirs,
        conflict,
    };
    let alias = |c: &str| Some(serde_json::json!({ "command": c }));
    let changes = vec![
        change("set/prompt.style", Some("minimal".into()), Some("powerline".into()), false),
        change("set/history.size", Some(5000.into()), Some(50000.into()), true),
        change("set/aliases.gst", None, alias("git status --short --branch"), false),
        change("set/aliases.ll", alias("ls -l"), alias("eza -la --git --icons --group-directories-first"), true),
        change("set/aliases.k", None, alias("kubectl"), false),
        change("set/shell.autosuggest", Some(true.into()), Some(false.into()), false),
        change("plugin/fzf-tab", None, Some(serde_json::json!({ "version": "1.2.0" })), false),
        change("set/snippets.deploy", None, Some("ssh prod ./deploy.sh --verbose --no-cache".into()), false),
        change("set/env.EDITOR", Some("nvim".into()), Some("hx".into()), false),
        change("set/prompt.right", None, Some("time".into()), false),
        change("set/history.share", Some(false.into()), Some(true.into()), false),
        change("plugin/zoxide", Some(serde_json::json!({ "version": "0.9.4" })), None, false),
    ];
    let actions = [
        button("gallery-trust-cancel", "Cancel", ButtonKind::Ghost, ui, |_, _| {}),
        button("gallery-trust-keep", "Keep current settings", ButtonKind::Normal, ui, |_, _| {}),
        button("gallery-trust-theirs", "Use workstation's settings", ButtonKind::Primary, ui, |_, _| {}),
    ];
    let card = crate::settings_window::trust_dialog(
        ui,
        "workstation",
        &[],
        &changes,
        actions.into_iter().map(IntoElement::into_any_element).collect(),
    )
    .scroll(Some(scroll.clone()))
    .card(ui);
    // Held to the stage's height like `dialog::overlay` holds it to the window's.
    div()
        .size_full()
        .flex()
        .flex_col()
        .items_center()
        .justify_center()
        .child(div().w_full().flex().flex_col().items_center().max_h_full().min_h_0().child(card))
        .into_any_element()
}

fn toasts(ui: Ui) -> impl IntoElement {
    let list = [
        (Toast::success("Copied 42 lines"), 1),
        (Toast::info("Settings reloaded").body("theme.toml changed on disk. Everything now uses the new colors."), 1),
        (Toast::warning("Disk almost full").body("Scrollback history stops saving below 500 MB free."), 3),
        (
            Toast::error("Couldn't connect to build-box")
                .body("ssh: connect to host build-box port 22: Connection timed out")
                .action("Retry", |_, _| {})
                .action("Use plain SSH", |_, _| {}),
            1,
        ),
    ];
    div().relative().flex_none().overflow_hidden().rounded(px(radius::of(radius::CARD))).child(terminal(ui)).child(
        div()
            .relative()
            .flex()
            .flex_col()
            .items_end()
            .gap(px(12.))
            .p(px(16.))
            .children(list.into_iter().enumerate().map(|(i, (t, count))| toast::preview(&t, count, 900 + i as u64, ui))),
    )
}

/// The scrolled-up pill in each layout, over panes of the widths that pick it.
fn scroll_pills(ui: Ui, font: SharedString) -> impl IntoElement {
    use crate::terminal::scroll_pill::{self, Motion, Pill};
    let pane = |w: f32, prev: &str, next: &str| {
        let keys = scroll_pill::jump_keys(Some(prev), Some(next));
        let pill = Pill::fit(size(px(w), px(110.)), keys).expect("fits");
        div()
            .relative()
            .w(px(w))
            .h(px(110.))
            .flex_none()
            .overflow_hidden()
            .rounded(px(radius::of(radius::CARD)))
            .child(terminal(ui))
            .child(scroll_pill::render(&pill, ui, font.clone(), Motion::Still, |_, _, _| {}))
    };
    div()
        .flex()
        .flex_col()
        .gap(px(12.))
        .child(pane(480., "ctrl-shift-up", "ctrl-shift-down"))
        .child(pane(400., "cmd-up", "cmd-down"))
        .child(div().flex().gap(px(12.)).child(pane(250., "ctrl-shift-up", "ctrl-shift-down")).child(pane(100., "cmd-up", "cmd-down")))
}

fn buttons(id: &str, ui: Ui) -> impl IntoElement {
    let row = |on: &str| {
        div().flex().flex_wrap().gap(px(8.)).children(
            [
                (ButtonKind::Primary, "Primary"),
                (ButtonKind::Normal, "Normal"),
                (ButtonKind::Ghost, "Ghost"),
                (ButtonKind::Danger, "Danger"),
                (ButtonKind::Destructive, "Destructive"),
            ]
            .map(|(kind, name)| button(SharedString::from(format!("{id}-{on}-{name}")), name, kind, ui, |_, _| {})),
        )
    };
    let on = |surface: gpui::Hsla, name: &str| {
        div()
            .flex()
            .flex_col()
            .gap(px(10.))
            .p(px(16.))
            .rounded(px(radius::of(radius::CARD)))
            .bg(surface)
            .child(div().text_size(px(text::CAPTION)).text_color(ui.muted).child(format!("on {name}")))
            .child(row(name))
    };
    div().flex().flex_col().gap(px(12.)).child(on(ui.card, "a card")).child(on(ui.dialog, "a dialog"))
}

fn tokens(ui: Ui) -> impl IntoElement {
    let levels = div().flex().gap(px(12.)).children(LEVELS.map(|(level, name)| {
        div()
            .flex_1()
            .h(px(56.))
            .flex()
            .items_center()
            .justify_center()
            .rounded(px(level.radius()))
            .bg(level.surface(ui))
            .shadow(level.shadow(ui))
            .text_size(px(text::SMALL))
            .child(name)
    }));
    let tones = div().flex().flex_wrap().gap(px(6.)).children(TONES.map(|t| badge(format!("{t:?}"), t, ui)));
    let icons = div().flex().gap(px(12.)).children(TONES.map(|t| {
        let c = ui.tone(t);
        div()
            .size(px(40.))
            .rounded(px(radius::pill()))
            .bg(if t == Tone::Neutral { ui.control } else { c.container })
            .flex()
            .items_center()
            .justify_center()
            .child(Icon::Info.svg().size(px(20.)).text_color(if t == Tone::Neutral { ui.text } else { c.icon }))
    }));
    div()
        .flex()
        .flex_col()
        .gap(px(16.))
        .p(px(16.))
        .rounded(px(radius::of(radius::CARD)))
        .bg(ui.card)
        .child(levels)
        .child(tones)
        .child(icons)
}

/// Headless screenshots of the gallery, one PNG per theme, written to
/// `target/ui-gallery/` (rendered with wgpu, no window on screen):
/// `cargo test -p goatty-app --features ui-snapshots ui_gallery -- --ignored`.
#[cfg(all(test, feature = "ui-snapshots", target_os = "linux"))]
mod snapshots {
    use std::path::PathBuf;
    use std::sync::Arc;

    use gpui::HeadlessAppContext;

    use super::*;

    #[test]
    #[ignore = "renders PNGs; run with --features ui-snapshots -- --ignored"]
    fn ui_gallery() {
        let text = Arc::new(gpui_wgpu::CosmicTextSystem::new("Inter"));
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(crate::ui::icons::Assets), gpui_platform::current_headless_renderer);
        cx.update(|cx| AppSettings::init(cx, Some((None, Default::default()))));
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-gallery");
        std::fs::create_dir_all(&out).unwrap();
        let w = cx.open_window(size(px(PAGE.0), px(PAGE.1)), |window, cx| cx.new(|cx| Gallery::new(window, cx))).unwrap();
        for (i, id) in THEMES.iter().enumerate() {
            cx.update(|cx| w.update(cx, |g, _, cx| g.show_theme(i, cx))).unwrap();
            cx.run_until_parked();
            cx.update_window(w.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
            let img = cx.capture_screenshot(w.into()).unwrap();
            let path = out.join(format!("{id}.png"));
            img.save(&path).unwrap();
            eprintln!("wrote {}", path.display());
        }
    }

    struct GhostPeerPreview {
        theme: &'static str,
    }

    impl Render for GhostPeerPreview {
        fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
            let settings = cx.global::<AppSettings>();
            let c = crate::workspace::tab_bar::Colors::get(cx);
            let ui = c.ui;
            let font = settings.ui_font.clone();
            let devbox_color = crate::workspace::groups::host_color("devbox", settings);

            let ws_chip = |full: bool| {
                div()
                    .flex_none()
                    .when(full, |d| d.w_full())
                    .flex()
                    .items_center()
                    .gap(px(6.))
                    .px(px(8.))
                    .h(px(if full { 28. } else { 26. }))
                    .rounded(px(radius::of(radius::CONTROL)))
                    .border_1()
                    .border_color(c.edge)
                    .text_size(px(text::LABEL))
                    .text_color(ui.text)
                    .child(Icon::Rows2.svg().size(px(13.)).text_color(ui.muted))
                    .child(div().flex_1().child("api"))
                    .child(div().size(px(6.)).rounded(px(radius::pill())).bg(ui.accent))
                    .child(Icon::ChevronsUpDown.svg().size(px(12.)).text_color(ui.muted))
            };

            let local_chip = || {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .gap(px(5.))
                    .h(px(22.))
                    .pl(px(7.))
                    .pr(px(9.))
                    .rounded(px(radius::pill()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(text::CAPTION))
                    .text_color(ui.text.opacity(0.85))
                    .bg(c.bar.blend(ui.text.opacity(0.08)))
                    .border_1()
                    .border_color(c.bar.blend(ui.text.opacity(0.14)))
                    .child(Icon::Monitor.svg().size(px(11.)).text_color(ui.muted))
                    .child("Local")
            };

            let devbox_chip = || {
                div()
                    .flex_none()
                    .flex()
                    .items_center()
                    .h(px(22.))
                    .px(px(9.))
                    .rounded(px(radius::pill()))
                    .font_weight(FontWeight::SEMIBOLD)
                    .text_size(px(text::CAPTION))
                    .text_color(if devbox_color.l > 0.55 { gpui::rgb(0x111116) } else { gpui::rgb(0xffffff) })
                    .bg(devbox_color)
                    .child("devbox")
            };

            let dismiss_btn = || {
                div()
                    .flex_none()
                    .size(px(15.))
                    .flex()
                    .items_center()
                    .justify_center()
                    .rounded(px(radius::pill()))
                    .opacity(0.55)
                    .child(Icon::Close.svg().size(px(10.)).text_color(ui.muted))
            };

            let h_ghost_prod = crate::workspace::Workspace::ghost_peer_pill_element(0, "prod", 2, false, false, c, settings)
                .pr(px(4.))
                .child(dismiss_btn());
            let h_ghost_staging = crate::workspace::Workspace::ghost_peer_pill_element(1, "staging", 1, true, false, c, settings)
                .pr(px(4.))
                .child(dismiss_btn());

            // Horizontal tab bar (modern)
            let horizontal = div()
                .w_full()
                .rounded(px(10.))
                .overflow_hidden()
                .border_1()
                .border_color(c.edge)
                .flex()
                .flex_col()
                .child(
                    div()
                        .h(px(40.))
                        .w_full()
                        .bg(c.bar)
                        .px(px(8.))
                        .flex()
                        .items_end()
                        .gap(px(6.))
                        .child(div().h(px(34.)).flex().items_center().child(ws_chip(false)))
                        .child(div().h(px(28.)).mb(px(4.)).flex().items_center().child(local_chip()))
                        .child(
                            div()
                                .h(px(34.))
                                .px(px(12.))
                                .rounded_t(px(10.))
                                .bg(c.terminal)
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(text::LABEL))
                                .text_color(ui.text)
                                .child(Icon::Terminal.svg().size(px(14.)).text_color(ui.text))
                                .child("api-server"),
                        )
                        .child(div().h(px(28.)).mb(px(4.)).ml(px(6.)).flex().items_center().child(devbox_chip()))
                        .child(
                            div()
                                .h(px(28.))
                                .mb(px(4.))
                                .px(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(7.))
                                .text_size(px(text::LABEL))
                                .text_color(ui.muted)
                                .child(Icon::Terminal.svg().size(px(14.)).text_color(ui.muted))
                                .child("cargo watch"),
                        )
                        .child(div().h(px(28.)).mb(px(4.)).ml(px(6.)).flex().items_center().child(h_ghost_prod))
                        .child(div().h(px(28.)).mb(px(4.)).ml(px(2.)).flex().items_center().child(h_ghost_staging))
                        .child(
                            div()
                                .h(px(28.))
                                .mb(px(4.))
                                .ml(px(4.))
                                .w(px(26.))
                                .rounded(px(6.))
                                .flex()
                                .items_center()
                                .justify_center()
                                .child(Icon::Plus.svg().size(px(15.)).text_color(ui.muted)),
                        ),
                )
                .child(
                    div()
                        .h(px(64.))
                        .w_full()
                        .bg(c.terminal)
                        .px(px(14.))
                        .py(px(12.))
                        .text_size(px(12.))
                        .text_color(ui.muted)
                        .child("~/projects/api  $ cargo run --release"),
                );

            // Vertical sidebar + panes card
            let s_ghost_prod = crate::workspace::Workspace::ghost_peer_pill_element(2, "prod", 2, false, false, c, settings);
            let s_ghost_staging = crate::workspace::Workspace::ghost_peer_pill_element(3, "staging", 1, true, false, c, settings);

            let vertical = div()
                .w_full()
                .h(px(290.))
                .rounded(px(10.))
                .overflow_hidden()
                .border_1()
                .border_color(c.edge)
                .bg(c.bar)
                .flex()
                .child(
                    div()
                        .w(px(260.))
                        .h_full()
                        .p(px(8.))
                        .flex()
                        .flex_col()
                        .gap(px(2.))
                        .child(div().pb(px(6.)).child(ws_chip(true)))
                        .child(
                            div()
                                .h(px(30.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(local_chip())
                                .child(div().flex_1().text_size(px(11.)).text_color(ui.muted.opacity(0.75)).child("this computer")),
                        )
                        .child(
                            div()
                                .pl(px(16.))
                                .h(px(36.))
                                .px(px(10.))
                                .rounded(px(radius::of(radius::CONTROL)))
                                .bg(c.terminal)
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(text::LABEL))
                                .text_color(ui.text)
                                .child(Icon::Terminal.svg().size(px(14.)).text_color(ui.text))
                                .child("api-server"),
                        )
                        .child(
                            div()
                                .mt(px(8.))
                                .h(px(30.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(devbox_chip())
                                .child(div().flex_1().text_size(px(11.)).text_color(ui.muted.opacity(0.75)).child("lenox@devbox")),
                        )
                        .child(
                            div()
                                .pl(px(16.))
                                .h(px(32.))
                                .px(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(text::LABEL))
                                .text_color(ui.muted)
                                .child(Icon::Terminal.svg().size(px(14.)).text_color(ui.muted))
                                .child("cargo watch"),
                        )
                        // Ghost peer rows (exact sidebar_ghost_peers layout)
                        .child(
                            div()
                                .mt(px(10.))
                                .h(px(30.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(s_ghost_prod)
                                .child(div().flex_1().text_size(px(11.)).text_color(ui.muted.opacity(0.75)).child("Click to connect")),
                        )
                        .child(
                            div()
                                .mt(px(2.))
                                .h(px(30.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .child(s_ghost_staging)
                                .child(div().flex_1().text_size(px(11.)).text_color(ui.muted.opacity(0.75)).child("Offline · retry")),
                        )
                        .child(
                            div()
                                .mt(px(4.))
                                .h(px(32.))
                                .px(px(10.))
                                .flex()
                                .items_center()
                                .gap(px(8.))
                                .text_size(px(text::LABEL))
                                .text_color(ui.muted)
                                .child(Icon::Plus.svg().size(px(15.)).text_color(ui.muted))
                                .child("New tab"),
                        ),
                )
                .child(
                    div().flex_1().h_full().p(px(8.)).child(
                        div()
                            .size_full()
                            .rounded(px(10.))
                            .bg(c.terminal)
                            .border_1()
                            .border_color(c.edge)
                            .p(px(16.))
                            .text_size(px(12.))
                            .text_color(ui.muted)
                            .child("~/projects/api  $ cargo run --release"),
                    ),
                );

            div()
                .size_full()
                .bg(ui.bg)
                .p(px(20.))
                .flex()
                .flex_col()
                .gap(px(14.))
                .font_family(font)
                .text_color(ui.text)
                .child(
                    div()
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ui.muted)
                        .child(format!("Horizontal tab bar (modern) — {}", self.theme)),
                )
                .child(horizontal)
                .child(
                    div()
                        .pt(px(4.))
                        .text_size(px(12.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .text_color(ui.muted)
                        .child(format!("Vertical sidebar — {}", self.theme)),
                )
                .child(vertical)
        }
    }

    #[test]
    #[ignore = "renders PNGs; run with --features ui-snapshots ghost_peer_pills_preview -- --ignored"]
    fn ghost_peer_pills_preview() {
        let text = Arc::new(gpui_wgpu::CosmicTextSystem::new("Inter"));
        let mut cx = HeadlessAppContext::with_platform(text, Arc::new(crate::ui::icons::Assets), gpui_platform::current_headless_renderer);
        cx.update(|cx| AppSettings::init(cx, Some((None, Default::default()))));
        let out = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../target/ui-gallery");
        std::fs::create_dir_all(&out).unwrap();
        for theme in ["goatty-night", "goatty-day"] {
            cx.update(|cx| set_theme(theme, cx));
            let w = cx.open_window(size(px(900.), px(495.)), |_, cx| cx.new(|_| GhostPeerPreview { theme })).unwrap();
            cx.run_until_parked();
            cx.update_window(w.into(), |_, window, cx| window.draw(cx).clear(cx)).unwrap();
            let img = cx.capture_screenshot(w.into()).unwrap();
            let path = out.join(format!("ghost-peer-pills-{theme}.png"));
            img.save(&path).unwrap();
            eprintln!("wrote {}", path.display());
        }
    }
}
