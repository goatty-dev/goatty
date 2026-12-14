//! The Custom commands page (#242): your own commands, which run a
//! program or send keys from the command palette and from a shortcut.
//! Their keys are recorded in the add/edit dialog and listed in the
//! Keyboard page's table; the dialog and its form are in `shortcuts.rs`.
//! Plugin commands' placement overrides (`commands.open_in`, #241) live
//! here too, in their own section.

use std::collections::{BTreeMap, HashMap};

use goatty_config::{CommandOpenIn, keys};
use gpui::{AnyElement, Context, IntoElement, ParentElement, SharedString, Styled, div, px};

use super::kit::{self, opt, row, section};
use super::{Page, SettingsWindow};
use crate::command_palette::registry::{CommandRegistry, Source};
use crate::custom_commands::command_detail;
use crate::plugin_commands;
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
                "Add one to run lazygit in a split, or send keys, from the palette or a shortcut. Only for the shell's prompt? Make it an alias.",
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
                .desc("Record one in a command's dialog, or see them all in Keyboard's table")
                .on_click("commands-keyboard", self.listener_go(cx, Page::Keyboard)),
        );

        let mut page = div().flex().flex_col().gap(px(28.)).children(self.commands_intro(ui, Page::Commands, cx));
        let issues: Vec<String> = app.issues().into_iter().filter(|i| i.concerns("commands.custom")).map(|i| i.to_string()).collect();
        if !issues.is_empty() {
            page = page.child(banner(ui, Tone::Warning, "Some custom commands couldn't be used", issues));
        }
        page.child(list).children(self.plugin_placement_section(ui, cx)).child(keyboard).into_any_element()
    }

    /// Where each plugin command that runs a program opens: the plugin's
    /// own choice, or the user's override. Overrides for plugins that
    /// aren't active on this host stay listed so they can be cleared.
    fn plugin_placement_section(&self, ui: Ui, cx: &Context<'_, Self>) -> Option<AnyElement> {
        let overrides = &cx.global::<AppSettings>().file.value.commands.open_in;
        let active: Vec<(String, String)> = cx
            .try_global::<CommandRegistry>()
            .map(|reg| {
                reg.commands()
                    .iter()
                    .filter(|c| matches!(c.source, Source::Plugin(_)))
                    .filter_map(|c| c.key_action().map(|a| (a.to_string(), c.label())))
                    .collect()
            })
            .unwrap_or_default();
        let rows = placement_rows(active, overrides, |id| plugin_commands::is_keys_command(id, cx));
        if rows.is_empty() {
            return None;
        }
        let ids: Vec<String> = rows.iter().map(|r| placement_select_id(&r.id)).collect();
        let mut sec = section(ui, "Plugin commands")
            .desc("Where commands from your plugins open")
            .footer("Commands that send keys always go to the focused pane, so they aren't listed.");
        for (i, r) in rows.into_iter().enumerate() {
            let default_label = match plugin_commands::plugin_default_open_in(&r.id, cx) {
                Some(p) => format!("Plugin default ({})", p.label()),
                None => "Plugin default".to_string(),
            };
            let mut opts = vec![opt(None, default_label).desc("Use what the plugin specifies")];
            opts.extend(CommandOpenIn::ALL.into_iter().map(|p| opt(Some(p), p.label()).desc(p.description())));
            // Clearing an inactive command's override removes its row: focus
            // goes to the next row, the one before, or Add.
            let after: SharedString =
                ids.get(i + 1).or_else(|| i.checked_sub(1).and_then(|p| ids.get(p))).map_or_else(|| "cmd-add".into(), |n| n.clone().into());
            let (action, active, this) = (r.id.clone(), r.active, cx.entity().downgrade());
            let picker = self.select(&ids[i], &format!("Where {} opens", r.label), opts, &r.choice, cx, move |choice, window, cx| {
                if choice.is_none() && !active {
                    let _ = this.update(cx, |v, cx| {
                        // The trigger is leaving: don't restore focus to it.
                        v.menu_opener = None;
                        focus::hand_over(&v.focus, focus::Handover::Control(after.clone().into()), window, cx);
                    });
                }
                AppSettings::update(cx, |s| match choice {
                    Some(p) => {
                        s.commands.open_in.insert(action.clone(), p);
                    }
                    None => {
                        s.commands.open_in.remove(&action);
                    }
                });
            });
            let line = row(ui, r.label).control(picker);
            sec = sec.child(if r.active { line } else { line.desc("Not active on this host") });
        }
        Some(kit::focus_target(ui, PLACEMENT_LABEL, div().child(sec)).into_any_element())
    }
}

/// The search entry that lands on the plugin commands section.
const PLACEMENT_LABEL: &str = "Where plugin commands open";

fn placement_select_id(action: &str) -> String {
    format!("cmd-open-in-{action}")
}

struct PlacementRow {
    id: String,
    label: String,
    choice: Option<CommandOpenIn>,
    active: bool,
}

/// Active plugin commands that run a program (`active` holds `(id, label)`
/// in palette order), then overrides for commands not active here.
fn placement_rows(
    active: Vec<(String, String)>,
    overrides: &BTreeMap<String, CommandOpenIn>,
    is_keys: impl Fn(&str) -> bool,
) -> Vec<PlacementRow> {
    let mut seen = std::collections::HashSet::new();
    let mut out: Vec<PlacementRow> = active
        .into_iter()
        .filter(|(id, _)| seen.insert(id.clone()) && (overrides.contains_key(id) || !is_keys(id)))
        .map(|(id, label)| PlacementRow { choice: overrides.get(&id).copied(), id, label, active: true })
        .collect();
    for (id, &p) in overrides {
        if seen.contains(id) {
            continue;
        }
        let Some((plugin, cmd)) = keys::parse_plugin_action(id) else { continue };
        out.push(PlacementRow { label: format!("{plugin}: {cmd}"), id: id.clone(), choice: Some(p), active: false });
    }
    out
}

#[cfg(test)]
mod tests {
    use super::super::search;
    use super::*;

    /// Links to Shortcuts' old custom commands section
    /// (`goatty://settings/shortcuts?setting=commands.custom`) land here:
    /// the named page (now Keyboard) has no row for it, so the setting's
    /// own page wins.
    #[test]
    fn placement_rows_skip_keys_commands_and_keep_inactive_overrides() {
        let active = vec![
            ("plugin.gh.checkout".to_string(), "GitHub CLI: Check out".to_string()),
            ("plugin.vim.save".to_string(), "Vim: Save".to_string()),
        ];
        let overrides = BTreeMap::from([
            ("plugin.gh.checkout".to_string(), CommandOpenIn::Tab),
            ("plugin.gone.run".to_string(), CommandOpenIn::SplitRight),
        ]);
        let rows = placement_rows(active, &overrides, |id| id == "plugin.vim.save");
        let got: Vec<_> = rows.iter().map(|r| (r.id.as_str(), r.choice, r.active)).collect();
        assert_eq!(
            got,
            [("plugin.gh.checkout", Some(CommandOpenIn::Tab), true), ("plugin.gone.run", Some(CommandOpenIn::SplitRight), false)]
        );
        assert_eq!(rows[1].label, "gone: run");
    }

    #[test]
    fn old_shortcuts_links_land_here() {
        assert_eq!(Page::from_name("shortcuts"), Some(Page::Keyboard));
        assert_eq!(Page::from_name("custom-commands"), Some(Page::Commands));
        for key in ["commands.custom", "commands.custom.lazygit"] {
            assert!(search::entry_for_page_for(Page::Keyboard, key, false).is_none(), "{key}");
            assert_eq!(search::entry_for_key_for(key, false).map(|e| e.page), Some(Page::Commands), "{key}");
        }
    }
}
