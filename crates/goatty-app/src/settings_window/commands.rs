//! The Custom commands page (#242): your own commands, which run a
//! program or send keys from the command palette and from a shortcut.
//! Their keys are set in the Keyboard page's table; the add/edit dialog
//! and its form are in `shortcuts.rs`.

use std::collections::HashMap;

use goatty_config::keys;
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, px};

use super::kit::{self, row, section};
use super::{Page, SettingsWindow};
use crate::custom_commands::command_detail;
use crate::settings::AppSettings;
use crate::ui::controls::{ButtonKind, Tone, banner, button_with, icon_button, keycaps};
use crate::ui::focus;
use crate::ui::icons::Icon;
use crate::ui::style::{Ui, text};

impl SettingsWindow {
    pub(super) fn commands_page(&self, ui: Ui, cx: &Context<'_, Self>) -> AnyElement {
        let app = cx.global::<AppSettings>();
        let s = &app.file.value;
        let mut keys_by_action: HashMap<String, Vec<String>> = HashMap::new();
        for (k, action) in keys::effective_bindings(&s.keybindings) {
            keys_by_action.entry(action).or_default().push(k);
        }

        let add = button_with(
            "cmd-add",
            Some(Icon::Plus),
            "Add command",
            ButtonKind::Primary,
            ui,
            self.act_window(cx, |v, window, cx| v.open_custom_command_form(None, window, cx)),
        );
        let mut list = section(ui, "Your commands")
            .desc("In the command palette, and on a shortcut if you give them one")
            // Search's "Custom commands" lands on the Add button.
            .action(kit::focus_target(ui, "Custom commands", div().child(add)));
        if s.commands.custom.is_empty() {
            list = list.child(kit::empty(
                ui,
                Icon::Play,
                "No custom commands yet",
                "Add one to run a program (lazygit in a split) or send keys from the palette or a shortcut.",
            ));
        }
        let ids: Vec<&String> = s.commands.custom.keys().collect();
        for (i, (id, cmd)) in s.commands.custom.iter().enumerate() {
            let action = keys::custom_command_action(id);
            let shortcut = match keys_by_action.get(&action).and_then(|k| k.first()) {
                Some(k) => keycaps(k, ui).into_any_element(),
                None => div().text_size(px(text::SMALL)).text_color(ui.faint).child("No shortcut").into_any_element(),
            };
            // After a delete, focus goes to the next command, the one before, or Add.
            let after = ids
                .get(i + 1)
                .or_else(|| i.checked_sub(1).and_then(|p| ids.get(p)))
                .map_or_else(|| SharedString::from("cmd-add"), |n| SharedString::from(format!("cmd-edit-{n}")));
            let (edit_id, del_id) = (id.clone(), id.clone());
            let controls = div()
                .flex()
                .items_center()
                .gap(px(4.))
                .child(div().mr(px(6.)).child(shortcut))
                .child(icon_button(
                    SharedString::from(format!("cmd-edit-{id}")),
                    Icon::Pencil,
                    format!("Edit {}", cmd.title),
                    ui,
                    self.act_window(cx, move |v, window, cx| v.open_custom_command_form(Some(edit_id.clone()), window, cx)),
                ))
                .child(icon_button(
                    SharedString::from(format!("cmd-del-{id}")),
                    Icon::Trash,
                    format!("Delete {}", cmd.title),
                    ui,
                    self.act_window(cx, move |v, window, cx| {
                        focus::hand_over(&v.focus, focus::Handover::Control(after.clone().into()), window, cx);
                        v.delete_custom_command(&del_id, cx);
                    }),
                ));
            list = list.child(row(ui, cmd.title.clone()).icon(Icon::Play).desc(command_detail(cmd)).control(controls));
        }
        let list = list.footer("Custom commands live in settings.json and run on whichever host the active tab is connected to.");

        let keyboard = section(ui, "Keys").child(
            row(ui, "Shortcuts for your commands")
                .icon(Icon::Keyboard)
                .desc("Set them in the Custom group of the Keyboard page's table")
                .on_click("commands-keyboard", self.listener_go(cx, Page::Keyboard)),
        );

        let mut page = div().flex().flex_col().gap(px(28.));
        let issues: Vec<String> = app.issues().into_iter().filter(|i| i.concerns("commands.custom")).map(|i| i.to_string()).collect();
        if !issues.is_empty() {
            page = page.child(banner(ui, Tone::Warning, "Some custom commands couldn't be used", issues));
        }
        page.child(list).child(keyboard).into_any_element()
    }
}
