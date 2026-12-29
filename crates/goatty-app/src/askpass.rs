//! goatty as ssh's askpass program: ssh's questions as a dialog in goatty's
//! window.
//!
//! goatty runs ssh with `SSH_ASKPASS` pointing at its own binary and
//! `GOATTY_ASKPASS` naming the goatty process that runs ssh (see
//! `goatty_client::askpass`). ssh then starts `goatty "<prompt>"` for each
//! passphrase, password or host key question; `main` notices and calls
//! [`run`] instead of opening a terminal. [`run`] hands the question to that
//! goatty over its app socket (`crate::links`), which shows it as a dialog
//! over its terminal window ([`show`], `Workspace::ask_ssh`), and waits for
//! the answer. Only when that goatty can't show it (it's gone, has no
//! terminal window, or is an older build) does this process open a small
//! window of its own. The answer goes to stdout, the verdict into the exit
//! status, and the process ends.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use goatty_client::askpass::{AskKind, AskRequest};
use gpui::{
    App, AppContext, Bounds, ClipboardItem, Context, EventEmitter, FocusHandle, Focusable, FontWeight, KeyDownEvent, MouseButton, Render,
    SharedString, Window, WindowBounds, WindowOptions, div, prelude::*, px, size,
};
use serde::{Deserialize, Serialize};

use crate::settings::AppSettings;
use crate::ui::controls::{ButtonKind, button};
use crate::ui::dialog::{Dialog, Size};
use crate::ui::focus::Stops;
use crate::ui::icons::Icon;
use crate::ui::style::{Tone, Ui, radius};

/// A question from ssh, as it travels to the goatty that shows it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Question {
    pub prompt: String,
    pub kind: WireKind,
}

/// [`AskKind`] on the wire. A notice ("touch your security key") isn't
/// sent: ssh ends the askpass program when it's done, and only a window of
/// its own goes away with it.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WireKind {
    Secret,
    HostKey,
    Confirm,
}

impl WireKind {
    fn of(kind: AskKind) -> Option<Self> {
        match kind {
            AskKind::Secret => Some(Self::Secret),
            AskKind::HostKey => Some(Self::HostKey),
            AskKind::Confirm => Some(Self::Confirm),
            AskKind::Notice => None,
        }
    }

    fn kind(self) -> AskKind {
        match self {
            Self::Secret => AskKind::Secret,
            Self::HostKey => AskKind::HostKey,
            Self::Confirm => AskKind::Confirm,
        }
    }
}

/// What the user answered.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Answer {
    /// OK / Trust and connect / Yes (else Cancel, No, Esc).
    pub accepted: bool,
    /// The password or passphrase, for [`WireKind::Secret`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub secret: Option<String>,
}

/// A question waiting for a goatty window (from the app socket's thread).
pub struct PendingAsk {
    pub question: Question,
    /// Gets the answer. Dropped unanswered: the askpass program shows the
    /// question in a window of its own.
    pub reply: mpsc::SyncSender<Answer>,
    /// The askpass program went away (ssh gave up): the dialog closes.
    pub gone: Arc<AtomicBool>,
}

/// Show the question and exit with the answer.
pub fn run(req: AskRequest) -> ! {
    if let (Some(pid), Some(kind)) = (req.gui, WireKind::of(req.kind))
        && let Some(answer) = crate::links::ask_running(pid, &Question { prompt: req.prompt.clone(), kind })
    {
        respond(req.kind, &answer)
    }
    run_window(req)
}

/// Print what ssh expects for `answer` and exit.
fn respond(kind: AskKind, answer: &Answer) -> ! {
    match (kind, answer.accepted) {
        (AskKind::Secret, true) => finish(Some(answer.secret.as_deref().unwrap_or("")), 0),
        (AskKind::HostKey, true) => finish(Some("yes"), 0),
        (_, true) => finish(None, 0),
        (AskKind::HostKey, false) => finish(Some("no"), 1),
        (_, false) => finish(None, 1),
    }
}

/// The question in a small window of this process.
fn run_window(req: AskRequest) -> ! {
    gpui_platform::application().with_assets(crate::ui::icons::Assets).run(move |cx: &mut App| {
        AppSettings::init(cx, None, Default::default());
        let lines = req.prompt.lines().count().max(1) as f32;
        let height = 170. + lines * 20. + if req.kind == AskKind::Secret { 44. } else { 0. };
        let bounds = Bounds::centered(None, size(px(540.), px(height.min(560.))), cx);
        let opened = cx.open_window(
            WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(bounds)),
                app_id: Some("dev.goatty.goatty".into()),
                ..Default::default()
            },
            |window, cx| {
                window.set_window_title(&title(req.kind, &req.prompt));
                cx.new(|cx| Askpass::new(req.prompt, req.kind, false, window, cx))
            },
        );
        if let Err(e) = opened {
            eprintln!("goatty: couldn't show the ssh prompt: {e:#}");
            std::process::exit(1);
        }
        // Closing the window is "no".
        cx.on_window_closed(|_, _| finish(None, 1)).detach();
        cx.activate(true);
    });
    std::process::exit(1)
}

/// Print `answer` (if any) for ssh and exit with `code`.
fn finish(answer: Option<&str>, code: i32) -> ! {
    use std::io::Write;
    if let Some(a) = answer {
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{a}");
        let _ = out.flush();
    }
    std::process::exit(code)
}

fn title(kind: AskKind, prompt: &str) -> String {
    match kind {
        AskKind::Secret if prompt.to_lowercase().contains("password") => "ssh needs your password".into(),
        AskKind::Secret => "ssh needs a passphrase".into(),
        AskKind::HostKey => "Unknown host key".into(),
        AskKind::Confirm => "ssh asks".into(),
        AskKind::Notice => "ssh".into(),
    }
}

// ---- In a terminal window ---------------------------------------------------

/// How long a question waits for a terminal window to open (ssh can ask
/// while goatty's first window is still coming up).
const WINDOW_WAIT: Duration = Duration::from_secs(5);

/// Show `pending` as a dialog over a terminal window: the active one, else
/// one connecting somewhere, else any. With none, wait a moment for one;
/// then give up (the askpass program opens its own window).
pub fn show(cx: &mut App, pending: PendingAsk) {
    let mut pending = Some(pending);
    if try_show(cx, &mut pending) {
        return;
    }
    cx.spawn(async move |cx| {
        let deadline = std::time::Instant::now() + WINDOW_WAIT;
        while std::time::Instant::now() < deadline {
            cx.background_executor().timer(Duration::from_millis(100)).await;
            if cx.update(|cx| try_show(cx, &mut pending)) {
                return;
            }
        }
        // Dropping `pending` answers "no window".
    })
    .detach();
}

fn try_show(cx: &mut App, pending: &mut Option<PendingAsk>) -> bool {
    use crate::workspace::Workspace;
    let Some(p) = pending.as_ref() else { return true };
    if p.gone.load(Ordering::Acquire) {
        *pending = None;
        return true;
    }
    let is_workspace =
        |h: &gpui::AnyWindowHandle, cx: &mut App| h.update(cx, |root, _, _| root.downcast::<Workspace>().is_ok()).unwrap_or(false);
    let connecting = |h: &gpui::AnyWindowHandle, cx: &mut App| {
        h.update(cx, |root, _, cx| root.downcast::<Workspace>().is_ok_and(|ws| ws.read(cx).is_connecting())).unwrap_or(false)
    };
    let mut target = cx.active_window().filter(|h| is_workspace(h, cx));
    if target.is_none() {
        target = cx.windows().into_iter().find(|h| connecting(h, cx));
    }
    if target.is_none() {
        target = cx.windows().into_iter().find(|h| is_workspace(h, cx));
    }
    let Some(handle) = target else { return false };
    let shown = handle.update(cx, |root, window, cx| {
        let Ok(ws) = root.downcast::<Workspace>() else { return false };
        let Some(p) = pending.take() else { return false };
        window.activate_window();
        ws.update(cx, |ws, cx| ws.ask_ssh(p, window, cx));
        true
    });
    shown.unwrap_or(false) || pending.is_none()
}

/// The dialog answered (from [`Askpass`] inside a terminal window).
pub enum AskEvent {
    Done(Answer),
}

// ---- The view ---------------------------------------------------------------

/// The question: a window of its own, or (`embedded`) a dialog card over a
/// terminal window that emits [`AskEvent`].
pub struct Askpass {
    prompt: String,
    kind: AskKind,
    embedded: bool,
    secret: String,
    focus: FocusHandle,
    stops: Stops,
}

impl EventEmitter<AskEvent> for Askpass {}

impl Focusable for Askpass {
    fn focus_handle(&self, _cx: &App) -> gpui::FocusHandle {
        self.focus.clone()
    }
}

impl Askpass {
    pub fn new(prompt: String, kind: AskKind, embedded: bool, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        let (count, initial) = match kind {
            AskKind::Secret => (3, 0),
            AskKind::HostKey | AskKind::Confirm => (2, 1),
            AskKind::Notice => (1, 0),
        };
        let focus = cx.focus_handle();
        let stops = Stops::new(count, cx);
        stops.focus(initial, window, cx);
        Self { prompt, kind, embedded, secret: String::new(), focus, stops }
    }

    /// A dialog for `q` over a terminal window.
    pub fn embedded(q: &Question, window: &mut Window, cx: &mut Context<'_, Self>) -> Self {
        Self::new(q.prompt.clone(), q.kind.kind(), true, window, cx)
    }

    fn secret_focused(&self, window: &Window) -> bool {
        self.kind == AskKind::Secret && self.stops.focused_index(window) == Some(0)
    }

    fn answer(&mut self, accepted: bool, cx: &mut Context<'_, Self>) {
        let secret = (accepted && self.kind == AskKind::Secret).then(|| std::mem::take(&mut self.secret));
        let answer = Answer { accepted, secret };
        if self.embedded {
            cx.emit(AskEvent::Done(answer));
        } else {
            respond(self.kind, &answer);
        }
    }

    fn answer_with(&self, accepted: bool, cx: &mut Context<'_, Self>) -> impl Fn(&mut Window, &mut App) + 'static {
        let this = cx.entity().downgrade();
        move |_, cx| {
            let _ = this.update(cx, |this, cx| this.answer(accepted, cx));
        }
    }

    fn on_key(&mut self, ev: &KeyDownEvent, window: &mut Window, cx: &mut Context<'_, Self>) {
        let ks = &ev.keystroke;
        let m = ks.modifiers;
        let secret_focused = self.secret_focused(window);
        match ks.key.as_str() {
            "escape" => self.answer(false, cx),
            "tab" if m.shift && !m.control && !m.alt && !m.platform => {
                self.stops.step(-1, window, cx);
            }
            "tab" if !m.modified() => {
                self.stops.step(1, window, cx);
            }
            "left" if !m.modified() && !secret_focused => {
                self.stops.step(-1, window, cx);
            }
            "right" if !m.modified() && !secret_focused => {
                self.stops.step(1, window, cx);
            }
            "enter" if !m.modified() && (secret_focused || !self.stops.any_focused(window)) => self.answer(true, cx),
            _ if !secret_focused => return,
            "backspace" if m.control => self.secret.clear(),
            "backspace" => {
                self.secret.pop();
            }
            "u" if m.control => self.secret.clear(),
            // Ctrl+V, and Cmd+V on a Mac.
            "v" if m.control || (cfg!(target_os = "macos") && m.platform) => {
                if let Some(text) = cx.read_from_clipboard().and_then(|c: ClipboardItem| c.text()) {
                    self.secret.push_str(text.lines().next().unwrap_or(""));
                }
            }
            _ if crate::terminal::keys::is_layout_character(ks) => {
                if let Some(c) = &ks.key_char {
                    self.secret.push_str(c);
                }
            }
            _ if m.control || m.alt || m.platform => return,
            _ => match &ks.key_char {
                Some(c) if !c.chars().any(char::is_control) => self.secret.push_str(c),
                _ => return,
            },
        }
        cx.stop_propagation();
        cx.notify();
    }
}

impl Render for Askpass {
    fn render(&mut self, window: &mut Window, cx: &mut Context<'_, Self>) -> impl IntoElement {
        let ui = Ui::get(cx);
        let s = cx.global::<AppSettings>();
        let ui_font = s.ui_font.clone();
        let mono = s.client.font.family.clone().unwrap_or_default();
        let kind = self.kind;
        let surface = if self.embedded { ui.dialog } else { ui.bg };
        let prompt = self.prompt.trim_end().to_string();
        let prompt_box = div().flex().flex_col().gap_1().children(prompt.lines().map(|l| {
            // Fingerprints and key paths read better in the terminal font.
            let fixed = kind == AskKind::HostKey && (l.contains("SHA256:") || l.contains("fingerprint is"));
            div().when(fixed, |d| d.font_family(mono.clone()).text_xs()).child(SharedString::from(l.to_string()))
        }));
        let secret_focused = self.secret_focused(window);
        let field = (kind == AskKind::Secret).then(|| {
            let dots: String = "•".repeat(self.secret.chars().count());
            let el = div()
                .id("ask-secret")
                .flex()
                .items_center()
                .h(px(32.))
                .px_2()
                .rounded(px(radius::of(6.)))
                .bg(ui.input_bg)
                .border_1()
                .border_color(if secret_focused { ui.accent } else { ui.border })
                .text_color(ui.text)
                .on_mouse_down(
                    MouseButton::Left,
                    cx.listener(|this, _, window, cx| {
                        this.stops.focus(0, window, cx);
                        cx.notify();
                    }),
                )
                .child(dots)
                .when(secret_focused, |d| d.child(div().w(px(1.5)).h(px(16.)).ml(px(1.)).bg(ui.accent)));
            self.stops.wrap(0, el, ui, surface)
        });
        let (yes, no) = match kind {
            AskKind::Secret => ("OK", "Cancel"),
            AskKind::HostKey => ("Trust and connect", "Cancel"),
            AskKind::Confirm => ("Yes", "No"),
            AskKind::Notice => ("Close", ""),
        };
        let hint = match kind {
            AskKind::HostKey => "Only continue if you expected a new host or a changed key.",
            AskKind::Secret => "Asked by ssh for goatty's connection. Esc cancels.",
            _ => "",
        };
        let mut btn_idx = usize::from(kind == AskKind::Secret);
        let mut buttons = Vec::new();
        if !no.is_empty() {
            buttons.push(self.stops.wrap(btn_idx, button("ask-no", no, ButtonKind::Normal, ui, self.answer_with(false, cx)), ui, surface));
            btn_idx += 1;
        }
        buttons.push(self.stops.wrap(btn_idx, button("ask-yes", yes, ButtonKind::Primary, ui, self.answer_with(true, cx)), ui, surface));

        if self.embedded {
            let (tone, icon) = match kind {
                AskKind::HostKey => (Tone::Warning, Icon::TriangleAlert),
                _ => (Tone::Accent, Icon::Info),
            };
            let body = div().flex().flex_col().gap_3().child(prompt_box).children(field);
            return Dialog::new("ssh-ask", title(kind, &self.prompt))
                .tone(tone)
                .icon(icon)
                .body(body)
                .note(hint)
                .actions(buttons)
                .size(Size::Medium)
                .card(ui)
                .track_focus(&self.focus)
                .on_key_down(cx.listener(Self::on_key))
                .font_family(ui_font)
                .into_any_element();
        }

        let color = if kind == AskKind::HostKey { ui.warning } else { ui.accent };
        let icon = if kind == AskKind::HostKey { Icon::TriangleAlert } else { Icon::Info };
        div()
            .track_focus(&self.focus)
            .on_key_down(cx.listener(Self::on_key))
            .size_full()
            .flex()
            .flex_col()
            .gap_3()
            .p_4()
            .bg(ui.bg)
            .font_family(ui_font)
            .text_sm()
            .text_color(ui.text)
            .child(
                div()
                    .flex()
                    .items_center()
                    .gap_2()
                    .child(icon.svg().size(px(18.)).text_color(color))
                    .child(div().text_base().font_weight(FontWeight::BOLD).child(title(kind, &self.prompt))),
            )
            .child(prompt_box)
            .children(field)
            .child(div().flex_1())
            .child(div().flex().items_center().gap_2().child(div().flex_1().text_xs().text_color(ui.muted).child(hint)).children(buttons))
            .into_any_element()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn questions_travel_as_json() {
        let q = Question { prompt: "me@box's password: ".into(), kind: WireKind::Secret };
        let s = serde_json::to_string(&q).unwrap();
        assert_eq!(s, r#"{"prompt":"me@box's password: ","kind":"secret"}"#);
        assert_eq!(serde_json::from_str::<Question>(&s).unwrap(), q);
        let a = Answer { accepted: false, secret: None };
        assert_eq!(serde_json::to_string(&a).unwrap(), r#"{"accepted":false}"#);
        assert_eq!(WireKind::of(AskKind::HostKey).map(WireKind::kind), Some(AskKind::HostKey));
        assert_eq!(WireKind::of(AskKind::Notice), None, "a notice stays in a window ssh can close");
    }

    #[test]
    fn titles_say_what_ssh_wants() {
        assert_eq!(title(AskKind::Secret, "me@box's password: "), "ssh needs your password");
        assert_eq!(title(AskKind::Secret, "Enter passphrase for key '/home/me/.ssh/id_ed25519': "), "ssh needs a passphrase");
    }
}
