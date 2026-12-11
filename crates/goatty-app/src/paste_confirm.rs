//! "Paste this?": the dialog for pastes that deserve a second look (#29).
//!
//! The terminal checks every paste (`goatty_term::paste::check`) and, when
//! the `paste.confirm` setting says so, hands it to the
//! [`Workspace`](crate::workspace::Workspace) as a [`PasteRequest`]. The
//! workspace shows a [`PasteConfirm`] over the pane; it explains what's
//! risky, previews the text with control and invisible characters made
//! visible, and emits [`PasteConfirmEvent::Done`] with what to paste (the
//! text as is, cleaned, or joined into one line) or `None`.

use goatty_term::paste::{self, PasteRisk};
use gpui::{
    App, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyBinding, KeyDownEvent, SharedString, Window, actions, div,
    prelude::*, px,
};

use crate::settings::AppSettings;
use crate::terminal::PasteRequest;
use crate::ui::controls::{ButtonKind, button};
use crate::ui::dialog::{self, Dialog, Size};
use crate::ui::focus::Stops;
use crate::ui::icons::Icon;
use crate::ui::style::{Tone, Ui, radius, text};

pub const CONTEXT: &str = "PasteConfirm";

const PREVIEW_LINES: usize = 12;
const PREVIEW_COLS: usize = 160;

actions!(paste_confirm, [Cancel, FocusNext, FocusPrev]);

pub fn bindings() -> Vec<KeyBinding> {
    let c = Some(CONTEXT);
    vec![
        KeyBinding::new("escape", Cancel, c),
        KeyBinding::new("tab", FocusNext, c),
        KeyBinding::new("right", FocusNext, c),
        KeyBinding::new("shift-tab", FocusPrev, c),
        KeyBinding::new("left", FocusPrev, c),
    ]
}

pub enum PasteConfirmEvent {
    /// Paste this (`None`: don't paste).
    Done(Option<String>),
}

pub struct PasteConfirm {
    request: PasteRequest,
    focus: FocusHandle,
    stops: Stops,
    /// Control or invisible characters that "Paste without them" removes.
    unsafe_chars: usize,
    lines: usize,
}

impl EventEmitter<PasteConfirmEvent> for PasteConfirm {}

impl Focusable for PasteConfirm {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.stops.last().cloned().unwrap_or_else(|| self.focus.clone())
    }
}

/// One risk as a heading and an explanation; `true` for the serious ones.
pub fn describe(risk: &PasteRisk) -> (String, &'static str, bool) {
    let n = |count: usize, one: &str, many: &str| if count == 1 { format!("1 {one}") } else { format!("{count} {many}") };
    match *risk {
        PasteRisk::RunsCommands { commands } => (
            format!("Runs {} right away", n(commands, "command", "commands")),
            "The program in this terminal didn't turn on bracketed paste, so every line break presses Enter.",
            true,
        ),
        PasteRisk::DownloadToShell => (
            "Pipes a download into a shell".into(),
            "Whatever the server sends runs on this computer. Check where the URL points first.",
            true,
        ),
        PasteRisk::ControlChars { count } => (
            format!("Contains {}", n(count, "control character", "control characters")),
            "Escape sequences can rewrite the screen or act as keystrokes. They're marked in the preview.",
            true,
        ),
        PasteRisk::HiddenChars { count } => (
            format!("Contains {}", n(count, "invisible character", "invisible characters")),
            "Bidi overrides and zero-width spaces can make text read differently from what runs.",
            true,
        ),
        PasteRisk::Large { bytes } => (format!("Large paste ({})", size(bytes)), "The program may take a while to take it all in.", false),
        PasteRisk::Multiline { lines } => {
            (format!("{lines} lines"), "Nothing runs until you press Enter; you can still edit the command first.", false)
        }
    }
}

fn size(bytes: usize) -> String {
    if bytes >= 1024 * 1024 { format!("{:.1} MiB", bytes as f64 / (1024. * 1024.)) } else { format!("{} KiB", bytes.div_ceil(1024)) }
}

/// A piece of a preview line; `marked` pieces stand for characters that
/// don't show (or shouldn't run) as themselves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Piece {
    pub text: String,
    pub marked: bool,
}

/// The first lines of `text` for display: control characters as their
/// symbols (␛), invisible ones as `<U+202E>`, long lines cut. Returns the
/// lines and how many more there are.
pub fn preview(text: &str, max_lines: usize, max_cols: usize) -> (Vec<Vec<Piece>>, usize) {
    let body = text.strip_suffix('\n').unwrap_or(text);
    let body = body.strip_suffix('\r').unwrap_or(body);
    let all: Vec<&str> = body.split('\n').collect();
    let lines = all
        .iter()
        .take(max_lines)
        .map(|line| {
            let line = line.strip_suffix('\r').unwrap_or(line);
            let mut pieces: Vec<Piece> = Vec::new();
            let mut cols = 0;
            for c in line.chars() {
                if cols >= max_cols {
                    pieces.push(Piece { text: "…".into(), marked: false });
                    break;
                }
                let (shown, marked) = match c {
                    '\t' => ("⇥".to_string(), false),
                    '\r' => ("␍".to_string(), false),
                    '\x7f' => ("␡".to_string(), true),
                    c if (c as u32) < 0x20 => (char::from_u32(0x2400 + c as u32).unwrap_or('?').to_string(), true),
                    c if paste::is_control(c) || paste::is_hidden(c) => (format!("<U+{:04X}>", c as u32), true),
                    c => (c.to_string(), false),
                };
                cols += shown.chars().count();
                match pieces.last_mut() {
                    Some(p) if p.marked == marked && !marked => p.text.push_str(&shown),
                    _ => pieces.push(Piece { text: shown, marked }),
                }
            }
            pieces
        })
        .collect();
    (lines, all.len().saturating_sub(max_lines))
}

impl PasteConfirm {
    pub fn new(request: PasteRequest, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let focus = cx.focus_handle();
        let unsafe_chars = request.text.chars().filter(|&c| paste::is_control(c) || paste::is_hidden(c)).count();
        let lines = paste::line_count(&request.text);
        let count = 2 + usize::from(lines > 1) + usize::from(unsafe_chars > 0);
        let stops = Stops::new(count, cx);
        stops.focus(count - 1, window, cx);
        Self { request, focus, stops, unsafe_chars, lines }
    }

    /// What Enter does: strip unsafe characters if there are any.
    fn primary(&self) -> String {
        if self.unsafe_chars > 0 { paste::clean(&self.request.text) } else { self.request.text.clone() }
    }

    fn cancel(&mut self, _: &Cancel, _window: &mut Window, cx: &mut Context<'_, Self>) {
        cx.emit(PasteConfirmEvent::Done(None));
    }

    fn focus_next(&mut self, _: &FocusNext, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.stops.step(1, window, cx);
    }

    fn focus_prev(&mut self, _: &FocusPrev, window: &mut Window, cx: &mut Context<'_, Self>) {
        self.stops.step(-1, window, cx);
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        // Focused buttons handle Enter and Space through GPUI's on_click;
        // Enter here is only the fallback when focus sits on the dialog frame.
        if ev.keystroke.key == "enter" && !ev.keystroke.modifiers.modified() && !self.stops.any_focused(window) {
            cx.stop_propagation();
            cx.emit(PasteConfirmEvent::Done(Some(self.primary())));
        }
    }

    fn done(&self, cx: &mut Context<'_, Self>, text: Option<String>) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let text = text.clone();
            let _ = this.update(cx, |_, cx| cx.emit(PasteConfirmEvent::Done(text)));
        }
    }
}

/// A marked piece as it reads in its chip: a control character's name
/// ("ESC") rather than its control picture (`␛`), which is too small to read
/// at preview size.
fn marker_label(piece: &str) -> String {
    const NAMES: [&str; 32] = [
        "NUL", "SOH", "STX", "ETX", "EOT", "ENQ", "ACK", "BEL", "BS", "HT", "LF", "VT", "FF", "CR", "SO", "SI", "DLE", "DC1", "DC2", "DC3",
        "DC4", "NAK", "SYN", "ETB", "CAN", "EM", "SUB", "ESC", "FS", "GS", "RS", "US",
    ];
    let mut chars = piece.chars();
    match (chars.next(), chars.next()) {
        (Some('\u{2421}'), None) => "DEL".into(),
        (Some(c), None) if ('\u{2400}'..='\u{241f}').contains(&c) => NAMES[c as usize - 0x2400].into(),
        _ => piece.into(),
    }
}

impl Render for PasteConfirm {
    fn render(&mut self, _window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        let app = cx.global::<AppSettings>();
        let ui_font = app.ui_font.clone();
        let mono: SharedString = app.client.font.family.clone().unwrap_or_else(|| "monospace".into()).into();
        let serious = self.request.risks.iter().any(|r| describe(r).2);
        let title = if self.lines > 1 { format!("Paste {} lines?", self.lines) } else { "Paste this?".to_string() };
        let (lines, more) = preview(&self.request.text, PREVIEW_LINES, PREVIEW_COLS);

        let risks = self.request.risks.iter().map(|risk| {
            let (heading, detail, severe) = describe(risk);
            dialog::callout(
                ui,
                if severe { Tone::Warning } else { Tone::Neutral },
                Icon::TriangleAlert,
                heading,
                Some(detail.into()),
                false,
            )
        });

        let preview_box = div()
            .flex()
            .flex_col()
            .px(px(14.))
            .py(px(12.))
            .rounded(px(radius::of(radius::CONTROL)))
            .bg(ui.inset)
            .font_family(mono)
            .text_size(px(text::SMALL))
            .overflow_hidden()
            .children(lines.into_iter().map(|pieces| {
                div().flex().min_h(px(18.)).overflow_hidden().whitespace_nowrap().children(pieces.into_iter().map(|p| {
                    if p.marked {
                        let t = ui.tone(Tone::Danger);
                        div()
                            .mx(px(1.))
                            .px(px(4.))
                            .rounded(px(radius::of(radius::SMALL)))
                            .bg(t.container)
                            .text_color(t.text)
                            .text_size(px(text::CAPTION))
                            .font_weight(FontWeight::BOLD)
                            .child(marker_label(&p.text))
                    } else {
                        div().text_color(ui.text).child(p.text)
                    }
                }))
            }))
            .when(more > 0, |d| {
                d.child(div().pt(px(6.)).text_color(ui.muted).child(if more == 1 {
                    "… 1 more line".to_string()
                } else {
                    format!("… {more} more lines")
                }))
            });

        // What's behind the buttons, for the gap in their focus rings.
        let bar = ui.dialog;
        let mut idx = 0usize;
        let mut next_btn = |btn| {
            let i = idx;
            idx += 1;
            self.stops.wrap(i, btn, ui, bar)
        };
        let mut actions = vec![next_btn(button("paste-cancel", "Cancel", ButtonKind::Ghost, ui, self.done(cx, None)))];
        if self.lines > 1 {
            let one = paste::join_lines(&paste::clean(&self.request.text));
            actions.push(next_btn(button("paste-one-line", "Paste as one line", ButtonKind::Normal, ui, self.done(cx, Some(one)))));
        }
        if self.unsafe_chars > 0 {
            let raw = Some(self.request.text.clone());
            actions.push(next_btn(button("paste-raw", "Paste as is", ButtonKind::Danger, ui, self.done(cx, raw))));
            // Short, so four buttons fit one row: the risk above says how
            // many characters, and the preview marks them.
            actions.push(next_btn(button("paste-clean", "Remove and paste", ButtonKind::Primary, ui, self.done(cx, Some(self.primary())))));
        } else {
            actions.push(next_btn(button("paste-ok", "Paste", ButtonKind::Primary, ui, self.done(cx, Some(self.primary())))));
        }

        let (tone, icon) = if serious { (Tone::Warning, Icon::TriangleAlert) } else { (Tone::Accent, Icon::ClipboardPaste) };
        Dialog::new("paste-confirm", title)
            .tone(tone)
            .icon(icon)
            .body(div().flex().flex_col().gap(px(14.)).children(risks).child(preview_box))
            .note("Settings → Mouse & clipboard decides when goatty asks")
            .actions(actions)
            .size(Size::Large)
            .card(ui)
            .key_context(CONTEXT)
            .track_focus(&self.focus)
            .on_action(cx.listener(Self::cancel))
            .on_action(cx.listener(Self::focus_next))
            .on_action(cx.listener(Self::focus_prev))
            .on_key_down(cx.listener(Self::on_key))
            .on_mouse_down_out(cx.listener(|_, _, _, cx| cx.emit(PasteConfirmEvent::Done(None))))
            .font_family(ui_font)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(line: &[Piece]) -> String {
        line.iter().map(|p| if p.marked { format!("[{}]", p.text) } else { p.text.clone() }).collect()
    }

    #[test]
    fn preview_marks_what_does_not_show() {
        let (lines, more) = preview("echo\thi\x1b[31m\nls \u{202e}gnp.exe\r\n", 10, 100);
        assert_eq!(more, 0);
        assert_eq!(lines.iter().map(|l| plain(l)).collect::<Vec<_>>(), ["echo⇥hi[␛][31m", "ls [<U+202E>]gnp.exe"]);
    }

    #[test]
    fn markers_name_control_characters() {
        assert_eq!(marker_label("\u{241b}"), "ESC");
        assert_eq!(marker_label("\u{2400}"), "NUL");
        assert_eq!(marker_label("\u{2421}"), "DEL");
        assert_eq!(marker_label("<U+202E>"), "<U+202E>");
    }

    #[test]
    fn preview_cuts_long_text() {
        let text = (0..20).map(|i| format!("line {i} {}", "x".repeat(200))).collect::<Vec<_>>().join("\n");
        let (lines, more) = preview(&text, 12, 10);
        assert_eq!(lines.len(), 12);
        assert_eq!(more, 8);
        assert_eq!(plain(&lines[0]), "line 0 xxx…");
    }

    #[test]
    fn every_risk_reads_well() {
        assert_eq!(describe(&PasteRisk::RunsCommands { commands: 1 }).0, "Runs 1 command right away");
        assert_eq!(describe(&PasteRisk::RunsCommands { commands: 3 }).0, "Runs 3 commands right away");
        assert_eq!(describe(&PasteRisk::Large { bytes: 300 * 1024 }).0, "Large paste (300 KiB)");
        assert_eq!(describe(&PasteRisk::Large { bytes: 3 * 1024 * 1024 }).0, "Large paste (3.0 MiB)");
        assert!(!describe(&PasteRisk::Multiline { lines: 2 }).2);
        assert!(describe(&PasteRisk::DownloadToShell).2);
    }
}
