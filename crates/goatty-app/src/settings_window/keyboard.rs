//! The Keyboard page: how keys behave (what Ctrl+Backspace and friends
//! send, Option as Meta) above the shortcut table (`shortcuts.rs`).

use goatty_config::{CtrlBackspace, CtrlDelete};
use gpui::{AnyElement, Context, IntoElement, ParentElement, Styled, Window, div, prelude::*, px};

use super::appearance::opts;
use super::kit::{row, section};
use super::{SettingsWindow, client};
use crate::settings::AppSettings;
use crate::ui::controls::toggle;
use crate::ui::style::Ui;

impl SettingsWindow {
    pub(super) fn keyboard_page(&self, ui: Ui, window: &Window, cx: &Context<'_, Self>) -> AnyElement {
        let s = &cx.global::<AppSettings>().file.value;
        let keys = section(ui, "How keys behave")
            // Only Macs have an Option key that types characters.
            .when(cfg!(target_os = "macos"), |sec| {
                sec.child(
                    row(ui, "Use Option as Meta")
                        .desc("Option+F moves a word, Option+B back; off, Option types characters like @ and [")
                        .control(toggle(
                            "keyboard-option-as-meta",
                            s.keyboard.option_as_meta,
                            ui,
                            client(|s| s.keyboard.option_as_meta = !s.keyboard.option_as_meta),
                        )),
                )
            })
            .child(
                row(ui, "Ctrl+Backspace")
                    .desc("What Ctrl+Backspace sends to the shell or program")
                    .control(self.select(
                        "keyboard-ctrl-backspace",
                        "Ctrl+Backspace",
                        opts(&[
                            (
                                CtrlBackspace::EscBackspace,
                                "Delete word (Esc+Backspace)",
                                if cfg!(windows) {
                                    "Works in PowerShell, bash, fish and over SSH"
                                } else {
                                    "Works in bash, zsh, fish and over SSH"
                                },
                            ),
                            (CtrlBackspace::CtrlW, "Delete word (Ctrl+W)", "Deletes to the previous space in shells, vim and raw input"),
                            (
                                CtrlBackspace::CtrlH,
                                "Standard (^H)",
                                "xterm default; deletes a word in goatty's managed shell, one character in bash",
                            ),
                        ]),
                        &s.keyboard.ctrl_backspace,
                        cx,
                        |v, _, cx| AppSettings::update(cx, |s| s.keyboard.ctrl_backspace = v),
                    )),
            )
            .child(
                row(ui, "Ctrl+Delete")
                    .desc("What Ctrl+Delete sends to the shell or program")
                    .control(self.select(
                        "keyboard-ctrl-delete",
                        "Ctrl+Delete",
                        opts(&[
                            (
                                CtrlDelete::Standard,
                                "Standard (CSI 3;5~)",
                                "xterm default; works in goatty's managed shell, fish and most TUIs",
                            ),
                            (
                                CtrlDelete::AltD,
                                "Delete word (Alt+D)",
                                if cfg!(windows) {
                                    "Works in PowerShell and bash without extra config"
                                } else {
                                    "Works in bash and plain zsh without extra config"
                                },
                            ),
                        ]),
                        &s.keyboard.ctrl_delete,
                        cx,
                        |v, _, cx| AppSettings::update(cx, |s| s.keyboard.ctrl_delete = v),
                    )),
            )
            .footer("Applies to local and SSH sessions alike. Programs that enable the kitty keyboard protocol still receive Ctrl+Backspace and Ctrl+Delete directly.");

        div()
            .flex()
            .flex_col()
            .gap(px(28.))
            .child(keys)
            .child(section(ui, "Shortcuts").plain().child(self.shortcut_table(ui, window, cx)))
            .into_any_element()
    }
}
