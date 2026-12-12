//! The Mouse & clipboard page: copying (selecting copies, what programs
//! may copy), pasting (middle click, the paste check), links and the
//! mouse.

use goatty_config::{LinkClick, LinkSettings, MiddleClick, MouseSettings, PasteConfirm, ProgramCopy, RemoteFileOpen, RightClick};
use gpui::{AnyElement, Context, FontWeight, IntoElement, ParentElement, SharedString, Styled, div, px};

use super::appearance::opts;
use super::kit::{row, section};
use super::{SettingsWindow, client};
use crate::settings::AppSettings;
use crate::ui::controls::{icon_button, slider, stepper, toggle};
use crate::ui::focus;
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, text};

/// Linux and FreeBSD have a primary selection (select to copy, middle
/// click to paste); elsewhere those options collapse.
const PRIMARY_SELECTION: bool = cfg!(any(target_os = "linux", target_os = "freebsd"));

impl SettingsWindow {
    pub(super) fn mouse_page(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let s = &cx.global::<AppSettings>().file.value;
        let ctrl = if cfg!(target_os = "macos") { "Cmd+click" } else { "Ctrl+click" };
        let opener_off = matches!(s.links.remote_files, RemoteFileOpen::Fetch | RemoteFileOpen::Copy);
        let max_mb = s.links.remote_max_size_mb.clamp(LinkSettings::MIN_REMOTE_MAX_SIZE_MB, LinkSettings::MAX_REMOTE_MAX_SIZE_MB);
        let sel = s.selection;
        let copying = section(ui, "Copying")
            .child(row(ui, "Copy when you select").desc("Text you select with the mouse goes to the clipboard at once").control(toggle(
                "selection-auto-copy",
                sel.auto_copy,
                ui,
                client(|s| s.selection.auto_copy = !s.selection.auto_copy),
            )))
            .child(
                row(ui, "Unselect after copying")
                    .desc(if sel.auto_copy { "Off keeps the text highlighted" } else { "Only with copy when you select" })
                    .disabled(!sel.auto_copy)
                    .control(toggle(
                        "selection-clear-after-copy",
                        sel.clear_after_copy,
                        ui,
                        client(|s| s.selection.clear_after_copy = !s.selection.clear_after_copy),
                    )),
            )
            // What other apps get, not what goatty's middle click pastes
            // (that's Pasting's "Middle click pastes").
            .when_some_child(PRIMARY_SELECTION.then_some(()), |()| {
                row(ui, "Share what you select with other apps")
                    .desc(if sel.primary {
                        "Other apps paste it with a middle click (the primary selection)"
                    } else {
                        "Off: a middle click elsewhere doesn't paste what you select here"
                    })
                    .control(toggle("selection-primary", sel.primary, ui, client(|s| s.selection.primary = !s.selection.primary)))
                    .into_any_element()
            })
            .child(row(ui, "When a program copies").desc("goatty's copy command, vim, tmux: here or on a remote host").control(self.select(
                "clipboard-programs",
                "When a program copies",
                opts(&[
                    (ProgramCopy::Notify, "Copy and say so", "A toast shows how much and from which host"),
                    (ProgramCopy::Quiet, "Copy quietly", ""),
                    (ProgramCopy::Deny, "Don't copy", "A toast says a program tried"),
                ]),
                &s.clipboard.programs,
                cx,
                |v, _, cx| AppSettings::update(cx, |s| s.clipboard.programs = v),
            )))
            .footer("Pipe into copy (cat file | copy) to put text on this computer's clipboard, even on a remote host. Programs can never read the clipboard.");

        let middle_opts = if PRIMARY_SELECTION {
            opts(&[
                (MiddleClick::Primary, "What you selected", "What you last selected, here or in another app"),
                (MiddleClick::Clipboard, "What you copied", "The clipboard"),
                (MiddleClick::Off, "Nothing", ""),
            ])
        } else {
            // Without a primary selection, `primary` pastes the clipboard.
            opts(&[(MiddleClick::Primary, "What you copied", "The clipboard"), (MiddleClick::Off, "Nothing", "")])
        };
        let pasting = section(ui, "Pasting")
            .child(row(ui, "Middle click pastes").desc("Hold Shift in programs that use the mouse").control(self.select(
                "middle-click",
                "Middle click pastes",
                middle_opts,
                &s.paste.middle_click,
                cx,
                |v, _, cx| AppSettings::update(cx, |s| s.paste.middle_click = v),
            )))
            .child(row(ui, "Ask before pasting").desc("Shows what's in it, cleans it up or makes it one line").control(self.select(
                "paste-confirm",
                "Ask before pasting",
                opts(&[
                    (PasteConfirm::Suspicious, "When it looks risky", "Would run at once, hidden characters, curl | sh, over 256 KiB"),
                    (PasteConfirm::Multiline, "Risky or several lines", "Also any paste with line breaks"),
                    (PasteConfirm::Never, "Never", "Paste everything as is"),
                ]),
                &s.paste.confirm,
                cx,
                |v, _, cx| AppSettings::update(cx, |s| s.paste.confirm = v),
            )));

        let links = section(ui, "Links")
            .child(row(ui, "Open links").desc("Web addresses, file paths and links programs mark up").control(self.select(
                "links-open-on",
                "Open links",
                opts(&[
                    (LinkClick::CtrlClick, ctrl, "Hold the key to see where a link goes"),
                    (LinkClick::Click, "Click", "Any click on a link opens it"),
                    (LinkClick::Off, "Never", "Links are plain text"),
                ]),
                &s.links.open_on,
                cx,
                |v, _, cx| AppSettings::update(cx, |s| s.links.open_on = v),
            )))
            .child(
                row(ui, "Open files with")
                    .desc("A command, or empty for the desktop's default app. Enter saves; {path}, {line} and {column} are filled in")
                    .below(self.file_opener.clone()),
            )
            .child(row(ui, "Remote files").desc("How links to files and folders on remote hosts open").control(self.select(
                "links-remote-files",
                "Remote files",
                opts(&[
                    (RemoteFileOpen::Auto, "Automatic", "Use remote editor if set for SSH, else open read-only copy"),
                    (RemoteFileOpen::Fetch, "Open read-only copy", "Fetch over the session link and open locally"),
                    (RemoteFileOpen::RemoteOpener, "Open in remote editor", "Run the command below for SSH hosts (else fetch)"),
                    (RemoteFileOpen::Copy, "Copy path", "Copy the remote path to the clipboard"),
                ]),
                &s.links.remote_files,
                cx,
                |v, _, cx| AppSettings::update(cx, |s| s.links.remote_files = v),
            )))
            .child(
                row(ui, "Open remote files with")
                    .desc(if opener_off {
                        "Set Remote files to Automatic or Open in remote editor to use this command"
                    } else {
                        "For SSH sessions. Enter saves; {host}, {user}, {hostname}, {path}, {line} and {column} are filled in"
                    })
                    .disabled(opener_off)
                    .below(self.remote_file_opener.clone()),
            )
            .child(
                row(ui, "Max remote file download")
                    .desc(if s.links.remote_files == RemoteFileOpen::Copy {
                        "Fetching is off while Remote files copies paths"
                    } else {
                        "Larger files ask first before fetching over the session link"
                    })
                    .disabled(s.links.remote_files == RemoteFileOpen::Copy)
                    .control(stepper(
                        "links-remote-max-size",
                        format!("{max_mb} MiB"),
                        ui,
                        client(|s| {
                            s.links.remote_max_size_mb = s
                                .links
                                .remote_max_size_mb
                                .saturating_sub(1)
                                .clamp(LinkSettings::MIN_REMOTE_MAX_SIZE_MB, LinkSettings::MAX_REMOTE_MAX_SIZE_MB);
                        }),
                        client(|s| {
                            s.links.remote_max_size_mb = s
                                .links
                                .remote_max_size_mb
                                .saturating_add(1)
                                .clamp(LinkSettings::MIN_REMOTE_MAX_SIZE_MB, LinkSettings::MAX_REMOTE_MAX_SIZE_MB);
                        }),
                    )),
            )
            .footer(
                "Paths count when the file or folder exists on that host. Right-click a link for all options. \
                 The editor programs like git open is on Shell → Editor.",
            );

        let mouse = section(ui, "Mouse")
            .child(row(ui, "Right click").desc("Shift+right-click does the other thing").control(self.select(
                "right-click",
                "Right click",
                opts(&[
                    (RightClick::Menu, "Shows goatty's menu", "Programs that use the mouse (vim, tmux) get the click"),
                    (RightClick::Always, "Always shows goatty's menu", "In vim and tmux too; Shift+right-click reaches them"),
                    (RightClick::Paste, "Copies or pastes", "Copies the selection, else pastes (like Windows Terminal)"),
                    (RightClick::Off, "Does nothing", "Programs that use the mouse still get the click"),
                ]),
                &s.mouse.right_click,
                cx,
                |v, _, cx| AppSettings::update(cx, |s| s.mouse.right_click = v),
            )))
            .child(row(ui, "Wheel scrolls").desc("Lines per notch of the mouse wheel").control(stepper(
                "scroll-lines",
                match s.mouse.scroll_lines {
                    1 => "1 line".to_string(),
                    n => format!("{n} lines"),
                },
                ui,
                client(|s| s.mouse.scroll_lines = s.mouse.scroll_lines.saturating_sub(1).max(MouseSettings::MIN_SCROLL_LINES)),
                client(|s| s.mouse.scroll_lines = (s.mouse.scroll_lines + 1).min(MouseSettings::MAX_SCROLL_LINES)),
            )))
            .child(self.touchpad_speed_row(ui, cx))
            .footer(TOUCHPAD_NOTE);

        div().flex().flex_col().gap(px(28.)).child(copying).child(pasting).child(links).child(mouse).into_any_element()
    }

    fn touchpad_speed_row(&self, ui: Ui, cx: &Context<'_, Self>) -> impl IntoElement {
        let v = cx.global::<AppSettings>().file.value.mouse.touchpad_speed;
        let control = div()
            .flex()
            .items_center()
            .gap(px(12.))
            .child(slider("touchpad-speed", touchpad_speed_t(v), ui, move |t, done, _, cx| {
                let v = snap_touchpad_speed(t);
                if done {
                    AppSettings::update(cx, |s| s.mouse.touchpad_speed = v);
                } else if cx.global::<AppSettings>().file.value.mouse.touchpad_speed != v {
                    AppSettings::preview(cx, |s| s.mouse.touchpad_speed = v);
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
            .child(if v == MouseSettings::DEFAULT_TOUCHPAD_SPEED {
                div().size(px(30.)).flex_shrink_0().into_any_element()
            } else {
                icon_button(
                    "touchpad-speed-reset",
                    Icon::RotateCcw,
                    "Reset to the default",
                    ui,
                    self.act_window(cx, |v, window, cx| {
                        // The button goes away once the setting is back to its default.
                        focus::hand_over(&v.focus, focus::Handover::Control("touchpad-speed".into()), window, cx);
                        AppSettings::update(cx, |s| s.mouse.touchpad_speed = MouseSettings::DEFAULT_TOUCHPAD_SPEED);
                    }),
                )
                .into_any_element()
            });
        row(ui, "Touchpad scrolls").desc("How far a swipe scrolls; 100 % moves the text with your fingers").control(control)
    }
}

/// Where touchpads count as a mouse wheel instead.
const TOUCHPAD_NOTE: &str = if cfg!(any(target_os = "linux", target_os = "freebsd")) {
    "On X11, touchpads scroll by the wheel's lines instead."
} else {
    "Touchpad speed adds to your system's own scrolling speed."
};

/// The slider position for a touchpad speed.
fn touchpad_speed_t(v: u16) -> f32 {
    let (min, max) = (f32::from(MouseSettings::MIN_TOUCHPAD_SPEED), f32::from(MouseSettings::MAX_TOUCHPAD_SPEED));
    (f32::from(v) - min) / (max - min)
}

/// The touchpad speed at slider position `t`, in steps of 25 %.
fn snap_touchpad_speed(t: f32) -> u16 {
    let (min, max) = (f32::from(MouseSettings::MIN_TOUCHPAD_SPEED), f32::from(MouseSettings::MAX_TOUCHPAD_SPEED));
    let v = min + t.clamp(0.0, 1.0) * (max - min);
    ((v / 25.0).round() * 25.0) as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn touchpad_speed_snaps_to_steps_of_25() {
        assert_eq!(snap_touchpad_speed(0.0), MouseSettings::MIN_TOUCHPAD_SPEED);
        assert_eq!(snap_touchpad_speed(1.0), MouseSettings::MAX_TOUCHPAD_SPEED);
        assert_eq!(snap_touchpad_speed(touchpad_speed_t(100)), 100);
        assert_eq!(snap_touchpad_speed(touchpad_speed_t(110)), 100);
        assert_eq!(snap_touchpad_speed(touchpad_speed_t(240)), 250);
    }
}
