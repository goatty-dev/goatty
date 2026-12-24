//! Shortcuts: the actions users can bind, their default keys, and how the
//! `keybindings` overrides combine with them.
//!
//! Keystrokes use GPUI's spelling (`ctrl-shift-c`, `ctrl-,`). The app maps
//! action names to GPUI actions and checks that keystrokes parse.
//!
//! # Symbols and Shift
//!
//! A symbol key is named by the character it types, never by Shift plus the
//! unshifted character: GPUI on Linux reports Ctrl+Shift+= on a US layout as
//! `ctrl-+`, and Ctrl+Shift+(the + key) on a German one as `ctrl-*`, without
//! `shift`. So `ctrl-shift-+` could never fire. [`canonical_keystroke`] drops
//! Shift in front of symbols and digits, and the defaults list the characters
//! the common layouts type.

use std::collections::BTreeMap;

/// A bindable action.
#[derive(Debug)]
pub struct ActionInfo {
    /// Stable name used in settings.
    pub name: &'static str,
    pub label: &'static str,
    /// What it's about, for grouping lists of shortcuts ([`GROUPS`]).
    pub group: &'static str,
}

/// Action groups in display order.
pub const GROUPS: &[&str] =
    &["Clipboard", "Command line", "Scrolling", "Output", "Text size", "goatty", "Notifications", "Workspaces", "Tabs", "Panes"];

pub static ACTIONS: &[ActionInfo] = &[
    ActionInfo { name: "copy", label: "Copy the selection", group: "Clipboard" },
    ActionInfo { name: "copy_or_interrupt", label: "Copy the selection, or interrupt when there's none", group: "Clipboard" },
    ActionInfo { name: "paste", label: "Paste", group: "Clipboard" },
    // The line typed at the prompt (managed zsh with shell integration, #186).
    ActionInfo { name: "copy_command_line", label: "Copy the command typed at the prompt", group: "Command line" },
    ActionInfo { name: "save_command_line", label: "Save the command typed at the prompt as a snippet", group: "Command line" },
    ActionInfo { name: "toggle_sudo", label: "Put sudo in front of the command (or take it away)", group: "Command line" },
    ActionInfo { name: "edit_command_line", label: "Edit the command in your editor ($EDITOR)", group: "Command line" },
    ActionInfo { name: "clear_command_line", label: "Clear the command typed at the prompt", group: "Command line" },
    ActionInfo { name: "clear_screen", label: "Clear the terminal (keep the command typed at the prompt)", group: "Command line" },
    ActionInfo { name: "clear_all", label: "Clear the terminal and the command typed at the prompt", group: "Command line" },
    ActionInfo { name: "scroll_page_up", label: "Scroll back one screen", group: "Scrolling" },
    ActionInfo { name: "scroll_page_down", label: "Scroll forward one screen", group: "Scrolling" },
    ActionInfo { name: "previous_prompt", label: "Scroll to the previous command", group: "Scrolling" },
    ActionInfo { name: "next_prompt", label: "Scroll to the next command", group: "Scrolling" },
    ActionInfo { name: "find", label: "Find in the output", group: "Output" },
    ActionInfo { name: "view_last_output", label: "View the last command's output", group: "Output" },
    ActionInfo { name: "increase_font_size", label: "Bigger text", group: "Text size" },
    ActionInfo { name: "decrease_font_size", label: "Smaller text", group: "Text size" },
    ActionInfo { name: "reset_font_size", label: "Reset text size", group: "Text size" },
    ActionInfo { name: "open_settings", label: "Open settings", group: "goatty" },
    ActionInfo { name: "command_palette", label: "Show the command palette", group: "goatty" },
    ActionInfo { name: "connect_to_host", label: "Connect to a host (SSH)", group: "goatty" },
    ActionInfo { name: "snippets", label: "Find a snippet and fill it in", group: "goatty" },
    ActionInfo { name: "list_sessions", label: "Sessions on this host (open or end one)", group: "goatty" },
    ActionInfo { name: "reload_shells", label: "Reload running shells with new shell settings", group: "goatty" },
    ActionInfo { name: "context_menu", label: "Open the terminal's menu (what a right click shows)", group: "goatty" },
    ActionInfo { name: "open_folder", label: "Open this folder in the file manager", group: "goatty" },
    // Unbound by default: Escape belongs to the terminal (#86).
    ActionInfo { name: "dismiss_notifications", label: "Dismiss all notifications", group: "Notifications" },
    ActionInfo { name: "press_notification_button", label: "Press the newest notification's main button", group: "Notifications" },
    ActionInfo { name: "show_recent_notifications", label: "Show recent notifications", group: "Notifications" },
    // Workspaces (#215): several sets of tabs on one goattyd.
    ActionInfo { name: "switch_workspace", label: "Switch workspace (the list of this host's workspaces)", group: "Workspaces" },
    ActionInfo { name: "next_workspace", label: "Next workspace on this host", group: "Workspaces" },
    ActionInfo { name: "previous_workspace", label: "Previous workspace on this host", group: "Workspaces" },
    ActionInfo { name: "new_workspace", label: "New workspace", group: "Workspaces" },
    ActionInfo { name: "rename_workspace", label: "Rename the workspace", group: "Workspaces" },
    ActionInfo { name: "close_workspace", label: "Close the workspace", group: "Workspaces" },
    ActionInfo { name: "new_tab", label: "New tab", group: "Tabs" },
    ActionInfo { name: "close_pane", label: "Close the pane (the tab with its last pane)", group: "Panes" },
    ActionInfo { name: "detach_pane", label: "Detach the pane (keep its shell running in the background)", group: "Panes" },
    ActionInfo { name: "close_tab", label: "Close the tab", group: "Tabs" },
    ActionInfo { name: "detach_tab", label: "Detach the tab (keep its shells running in the background)", group: "Tabs" },
    ActionInfo { name: "next_tab", label: "Next tab", group: "Tabs" },
    ActionInfo { name: "previous_tab", label: "Previous tab", group: "Tabs" },
    ActionInfo { name: "move_tab_left", label: "Move the tab left", group: "Tabs" },
    ActionInfo { name: "move_tab_right", label: "Move the tab right", group: "Tabs" },
    ActionInfo { name: "select_tab_1", label: "Go to tab 1", group: "Tabs" },
    ActionInfo { name: "select_tab_2", label: "Go to tab 2", group: "Tabs" },
    ActionInfo { name: "select_tab_3", label: "Go to tab 3", group: "Tabs" },
    ActionInfo { name: "select_tab_4", label: "Go to tab 4", group: "Tabs" },
    ActionInfo { name: "select_tab_5", label: "Go to tab 5", group: "Tabs" },
    ActionInfo { name: "select_tab_6", label: "Go to tab 6", group: "Tabs" },
    ActionInfo { name: "select_tab_7", label: "Go to tab 7", group: "Tabs" },
    ActionInfo { name: "select_tab_8", label: "Go to tab 8", group: "Tabs" },
    ActionInfo { name: "select_last_tab", label: "Go to the last tab", group: "Tabs" },
    ActionInfo { name: "rename_tab", label: "Rename the tab", group: "Tabs" },
    ActionInfo { name: "duplicate_tab", label: "Duplicate the tab (a new shell in the same directory)", group: "Tabs" },
    ActionInfo { name: "move_tab_to_new_window", label: "Move the tab to a new window", group: "Tabs" },
    ActionInfo { name: "close_other_tabs", label: "Close the other tabs", group: "Tabs" },
    ActionInfo { name: "detach_other_tabs", label: "Detach the other tabs (keep their shells running)", group: "Tabs" },
    ActionInfo { name: "detach_host", label: "Detach from this host (close its tabs and keep its shells running)", group: "Tabs" },
    ActionInfo { name: "reattach_detached", label: "Reattach what was detached last on this host (its tabs at once)", group: "Tabs" },
    ActionInfo { name: "new_window", label: "New window (on the same workspace)", group: "Tabs" },
    ActionInfo { name: "merge_tab", label: "Bring another tab into this one (side by side)", group: "Tabs" },
    ActionInfo { name: "toggle_tab_sidebar", label: "Fold or unfold the tab sidebar", group: "Tabs" },
    ActionInfo { name: "toggle_vertical_tabs", label: "Switch between vertical and horizontal tabs", group: "Tabs" },
    ActionInfo { name: "next_host", label: "Go to the next host's tabs", group: "Tabs" },
    ActionInfo { name: "previous_host", label: "Go to the previous host's tabs", group: "Tabs" },
    ActionInfo { name: "show_only_this_host", label: "Show only this host's tabs (fold the others)", group: "Tabs" },
    ActionInfo { name: "show_all_hosts", label: "Show every host's tabs", group: "Tabs" },
    ActionInfo { name: "split_right", label: "Split: new pane on the right", group: "Panes" },
    ActionInfo { name: "split_down", label: "Split: new pane below", group: "Panes" },
    ActionInfo { name: "split_left", label: "Split: new pane on the left", group: "Panes" },
    ActionInfo { name: "split_up", label: "Split: new pane above", group: "Panes" },
    ActionInfo { name: "focus_pane_left", label: "Focus the pane on the left", group: "Panes" },
    ActionInfo { name: "focus_pane_right", label: "Focus the pane on the right", group: "Panes" },
    ActionInfo { name: "focus_pane_up", label: "Focus the pane above", group: "Panes" },
    ActionInfo { name: "focus_pane_down", label: "Focus the pane below", group: "Panes" },
    ActionInfo { name: "take_session_size", label: "Size the session to this pane (take over from another window)", group: "Panes" },
    ActionInfo { name: "resize_pane_left", label: "Move the pane's divider left", group: "Panes" },
    ActionInfo { name: "resize_pane_right", label: "Move the pane's divider right", group: "Panes" },
    ActionInfo { name: "resize_pane_up", label: "Move the pane's divider up", group: "Panes" },
    ActionInfo { name: "resize_pane_down", label: "Move the pane's divider down", group: "Panes" },
    ActionInfo { name: "toggle_pane_zoom", label: "Zoom the pane (fill the tab) or back", group: "Panes" },
    ActionInfo { name: "equalize_panes", label: "Make the tab's panes the same size", group: "Panes" },
    ActionInfo { name: "swap_pane_left", label: "Swap the pane with the one on the left", group: "Panes" },
    ActionInfo { name: "swap_pane_right", label: "Swap the pane with the one on the right", group: "Panes" },
    ActionInfo { name: "swap_pane_up", label: "Swap the pane with the one above", group: "Panes" },
    ActionInfo { name: "swap_pane_down", label: "Swap the pane with the one below", group: "Panes" },
    ActionInfo { name: "move_pane_to_new_tab", label: "Move the pane to a new tab", group: "Panes" },
    ActionInfo { name: "move_pane_to_tab", label: "Move the pane to another tab", group: "Panes" },
    ActionInfo { name: "rotate_panes", label: "Rotate the panes (each one place on)", group: "Panes" },
    ActionInfo { name: "rotate_panes_back", label: "Rotate the panes back", group: "Panes" },
    ActionInfo { name: "toggle_floating_panes", label: "Toggle floating panes (open, focus, show, or hide)", group: "Panes" },
    ActionInfo { name: "new_floating_pane", label: "New floating pane", group: "Panes" },
    ActionInfo { name: "minimize_floating_pane", label: "Minimize the floating pane", group: "Panes" },
    ActionInfo { name: "toggle_pane_floating", label: "Float the pane, or embed a floating pane into the split", group: "Panes" },
];

pub fn find_action(name: &str) -> Option<&'static ActionInfo> {
    ACTIONS.iter().find(|a| a.name == name)
}

/// Split a plugin command action (`plugin.<plugin>.<command>`) into its
/// `(plugin, command)` ids. Same syntax as `goatty_plugin` (`is_id` and
/// `commands::is_command_id`); `goatty-config` stays dependency-free.
pub fn parse_plugin_action(name: &str) -> Option<(&str, &str)> {
    let rest = name.strip_prefix("plugin.")?;
    let (plugin, cmd) = rest.split_once('.')?;
    (crate::host::is_plugin_id(plugin) && is_custom_command_id(cmd)).then_some((plugin, cmd))
}

/// Valid id for a command (`[a-z][a-z0-9-]{0,39}`), shared by plugin commands
/// and user-defined custom commands (`custom.<id>`).
pub fn is_custom_command_id(s: &str) -> bool {
    (1..=40).contains(&s.len())
        && s.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
        && s.as_bytes()[0].is_ascii_lowercase()
}

/// Extract `<id>` from a user-defined custom command action (`custom.<id>`).
pub fn parse_custom_action(name: &str) -> Option<&str> {
    let id = name.strip_prefix("custom.")?;
    is_custom_command_id(id).then_some(id)
}

/// Action name for a user-defined custom command id: `custom.<id>`.
pub fn custom_command_action(id: &str) -> String {
    format!("custom.{id}")
}

/// Turn a human title (like `"Open Lazygit!"`) into a valid custom command id
/// (`"open-lazygit"`). Falls back to `"command"` if the title has no ASCII
/// letters or digits.
pub fn slugify_command_id(title: &str) -> String {
    let mut out = String::new();
    let mut dash = false;
    for ch in title.chars() {
        if ch.is_ascii_alphanumeric() {
            let c = ch.to_ascii_lowercase();
            if out.is_empty() && c.is_ascii_digit() {
                out.push_str("cmd-");
            } else if dash && !out.is_empty() {
                out.push('-');
            }
            dash = false;
            out.push(c);
        } else if !out.is_empty() {
            dash = true;
        }
    }
    out.truncate(40);
    while out.ends_with('-') {
        out.pop();
    }
    if is_custom_command_id(&out) { out } else { "command".into() }
}

/// Whether `name` names a built-in action, a well-formed plugin command
/// action (`plugin.<plugin>.<command>`), or a custom command action
/// (`custom.<id>`).
pub fn is_valid_action(name: &str) -> bool {
    find_action(name).is_some() || parse_plugin_action(name).is_some() || parse_custom_action(name).is_some()
}

/// The default keystroke → action table on this platform: [`MACOS_DEFAULT_BINDINGS`]
/// on macOS and iOS, [`DEFAULT_BINDINGS`] elsewhere. Keybinding overrides in
/// `settings.json` are relative to it.
pub fn default_bindings() -> &'static [(&'static str, &'static str)] {
    #[cfg(test)]
    if let Some(table) = tests::TABLE.with(std::cell::Cell::get) {
        return table;
    }
    if cfg!(any(target_os = "macos", target_os = "ios")) { MACOS_DEFAULT_BINDINGS } else { DEFAULT_BINDINGS }
}

/// Default keystroke → action table on Linux and Windows (canonical spellings).
pub static DEFAULT_BINDINGS: &[(&str, &str)] = &[
    ("ctrl-shift-c", "copy"),
    ("ctrl-c", "copy_or_interrupt"),
    ("ctrl-shift-v", "paste"),
    ("ctrl-v", "paste"),
    ("shift-pageup", "scroll_page_up"),
    ("shift-pagedown", "scroll_page_down"),
    // Between the shell's prompts (OSC 133); without them (a full-screen
    // program, no shell integration) the key goes to the program.
    ("ctrl-shift-up", "previous_prompt"),
    ("ctrl-shift-down", "next_prompt"),
    // The output viewer: everything, searched, or the last command's output.
    ("ctrl-shift-f", "find"),
    ("ctrl-shift-l", "view_last_output"),
    ("ctrl-shift-k", "clear_screen"),
    ("ctrl-alt-shift-k", "clear_all"),
    // Ctrl with the plus key, with or without Shift, on any layout:
    // US Ctrl+= / Ctrl+Shift+= type "=" / "+", German Ctrl++ / Ctrl+Shift++
    // type "+" / "*". The keypad's + matches "+" too.
    ("ctrl-=", "increase_font_size"),
    ("ctrl-+", "increase_font_size"),
    ("ctrl-*", "increase_font_size"),
    // Ctrl with the minus key, with or without Shift ("-" / "_" on US and German).
    ("ctrl--", "decrease_font_size"),
    ("ctrl-_", "decrease_font_size"),
    ("ctrl-0", "reset_font_size"),
    ("ctrl-,", "open_settings"),
    ("ctrl-shift-p", "command_palette"),
    ("ctrl-shift-h", "connect_to_host"),
    ("ctrl-shift-s", "snippets"),
    // The keyboard's way to a context menu (the Menu key, Shift+F10).
    ("shift-f10", "context_menu"),
    ("menu", "context_menu"),
    // Tabs. Alt+digit and Alt+arrows fall through to the shell when there's
    // no such tab or pane, so a single pane loses nothing.
    ("ctrl-shift-t", "new_tab"),
    ("ctrl-shift-n", "new_window"),
    ("ctrl-shift-r", "reattach_detached"),
    ("ctrl-shift-w", "close_pane"),
    ("ctrl-tab", "next_tab"),
    ("ctrl-shift-tab", "previous_tab"),
    ("ctrl-pagedown", "next_tab"),
    ("ctrl-pageup", "previous_tab"),
    ("ctrl-shift-pageup", "move_tab_left"),
    // Workspaces, next to the tabs' keys.
    ("ctrl-alt-pagedown", "next_workspace"),
    ("ctrl-alt-pageup", "previous_workspace"),
    ("ctrl-alt-w", "switch_workspace"),
    ("ctrl-shift-pagedown", "move_tab_right"),
    ("alt-1", "select_tab_1"),
    ("alt-2", "select_tab_2"),
    ("alt-3", "select_tab_3"),
    ("alt-4", "select_tab_4"),
    ("alt-5", "select_tab_5"),
    ("alt-6", "select_tab_6"),
    ("alt-7", "select_tab_7"),
    ("alt-8", "select_tab_8"),
    ("alt-9", "select_last_tab"),
    // Like a browser's sidebar toggle; outside the vertical style it reaches the shell.
    ("ctrl-shift-b", "toggle_tab_sidebar"),
    // Panes (Terminator's split keys, Windows Terminal's focus/resize keys).
    ("ctrl-shift-e", "split_right"),
    ("ctrl-shift-o", "split_down"),
    ("alt-left", "focus_pane_left"),
    ("alt-right", "focus_pane_right"),
    ("alt-up", "focus_pane_up"),
    ("alt-down", "focus_pane_down"),
    ("alt-shift-left", "resize_pane_left"),
    ("alt-shift-right", "resize_pane_right"),
    ("alt-shift-up", "resize_pane_up"),
    ("alt-shift-down", "resize_pane_down"),
    ("ctrl-shift-enter", "toggle_pane_zoom"),
    // Floating panes: toggle (open/show/hide) and open an additional one.
    ("ctrl-alt-f", "toggle_floating_panes"),
    ("ctrl-alt-shift-f", "new_floating_pane"),
];

/// Default keystroke → action table on macOS and iOS (canonical spellings,
/// `super` is Cmd): the Mac's own shortcuts (Cmd+C/V/T/W/N/,), iTerm2's for
/// panes (Cmd+D splits, Cmd+Option+arrows focus, Cmd+Ctrl+arrows resize,
/// Cmd+Shift+Enter zooms). Ctrl and Option keep reaching the terminal:
/// Ctrl+C interrupts, Ctrl+R searches history, and Option types characters
/// (`[`, `@`, `|` on many layouts) unless it's set to act as Meta.
pub static MACOS_DEFAULT_BINDINGS: &[(&str, &str)] = &[
    ("super-c", "copy"),
    ("super-v", "paste"),
    ("shift-pageup", "scroll_page_up"),
    ("shift-pagedown", "scroll_page_down"),
    ("super-up", "previous_prompt"),
    ("super-down", "next_prompt"),
    ("super-f", "find"),
    ("shift-super-l", "view_last_output"),
    ("super-k", "clear_screen"),
    ("shift-super-k", "clear_all"),
    // Cmd with the plus/minus keys, with or without Shift, on any layout.
    ("super-=", "increase_font_size"),
    ("super-+", "increase_font_size"),
    ("super-*", "increase_font_size"),
    ("super--", "decrease_font_size"),
    ("super-_", "decrease_font_size"),
    ("super-0", "reset_font_size"),
    ("super-,", "open_settings"),
    ("shift-super-p", "command_palette"),
    ("shift-super-h", "connect_to_host"),
    ("shift-super-s", "snippets"),
    ("shift-f10", "context_menu"),
    ("super-t", "new_tab"),
    ("super-n", "new_window"),
    ("shift-super-r", "reattach_detached"),
    ("super-w", "close_pane"),
    ("shift-super-w", "close_tab"),
    ("ctrl-tab", "next_tab"),
    ("ctrl-shift-tab", "previous_tab"),
    // Cmd+Shift+] / Cmd+Shift+[ (reported as Cmd+} / Cmd+{), like Safari and Terminal.
    ("super-}", "next_tab"),
    ("super-{", "previous_tab"),
    ("ctrl-shift-pageup", "move_tab_left"),
    ("ctrl-shift-pagedown", "move_tab_right"),
    ("ctrl-alt-pagedown", "next_workspace"),
    ("ctrl-alt-pageup", "previous_workspace"),
    ("alt-super-w", "switch_workspace"),
    ("super-1", "select_tab_1"),
    ("super-2", "select_tab_2"),
    ("super-3", "select_tab_3"),
    ("super-4", "select_tab_4"),
    ("super-5", "select_tab_5"),
    ("super-6", "select_tab_6"),
    ("super-7", "select_tab_7"),
    ("super-8", "select_tab_8"),
    ("super-9", "select_last_tab"),
    ("shift-super-b", "toggle_tab_sidebar"),
    ("super-d", "split_right"),
    ("shift-super-d", "split_down"),
    ("alt-super-left", "focus_pane_left"),
    ("alt-super-right", "focus_pane_right"),
    ("alt-super-up", "focus_pane_up"),
    ("alt-super-down", "focus_pane_down"),
    ("ctrl-super-left", "resize_pane_left"),
    ("ctrl-super-right", "resize_pane_right"),
    ("ctrl-super-up", "resize_pane_up"),
    ("ctrl-super-down", "resize_pane_down"),
    ("shift-super-enter", "toggle_pane_zoom"),
    // Floating panes (Ctrl+Cmd+F is the Mac's full-screen key).
    ("alt-super-f", "toggle_floating_panes"),
    ("alt-shift-super-f", "new_floating_pane"),
];

/// Modifiers in canonical order, with the spellings accepted for each.
const MODIFIERS: &[(&str, &[&str])] = &[
    ("ctrl", &["ctrl", "control"]),
    ("alt", &["alt", "option"]),
    ("shift", &["shift"]),
    ("super", &["super", "cmd", "win", "platform"]),
    ("fn", &["fn", "function"]),
];

/// Key names accepted as aliases (`ctrl-plus` → `ctrl-+`).
const KEY_ALIASES: &[(&str, &str)] =
    &[("plus", "+"), ("minus", "-"), ("equal", "="), ("underscore", "_"), ("esc", "escape"), ("return", "enter"), ("del", "delete")];

/// A keystroke in canonical form: lowercase, modifiers in a fixed order
/// (`ctrl-alt-shift-super-fn`), key aliases resolved, and no `shift` in front
/// of a symbol or digit (see the module docs). `Err` explains what's wrong.
pub fn canonical_keystroke(k: &str) -> Result<String, String> {
    let k = k.trim().to_lowercase();
    if k.is_empty() {
        return Err("empty keystroke".into());
    }
    if k.contains(char::is_whitespace) {
        return Err(format!("{k:?}: one keystroke only (no spaces or key sequences)"));
    }
    // The key itself may be "-": `ctrl--`, `-`.
    let (mods, key) = match k.strip_suffix("--") {
        Some(rest) => (rest, "-"),
        None if k == "-" => ("", "-"),
        None => match k.rsplit_once('-') {
            Some((mods, key)) => (mods, key),
            None => ("", k.as_str()),
        },
    };
    if key.is_empty() {
        return Err(format!("{k:?}: no key after the modifiers"));
    }
    let mut on = [false; MODIFIERS.len()];
    if !mods.is_empty() {
        for m in mods.split('-') {
            let Some(i) = MODIFIERS.iter().position(|(_, names)| names.contains(&m)) else {
                return Err(format!("{k:?}: unknown modifier {m:?} (use ctrl, alt, shift, super)"));
            };
            on[i] = true;
        }
    }
    let key = KEY_ALIASES.iter().find(|(alias, _)| *alias == key).map_or(key, |(_, k)| k);
    if MODIFIERS.iter().any(|(_, names)| names.contains(&key)) {
        return Err(format!("{k:?}: a modifier alone can't be a shortcut"));
    }
    if is_symbol(key) {
        on[2] = false; // shift
    }
    let mut out: Vec<&str> = MODIFIERS.iter().zip(on).filter(|(_, on)| *on).map(|((name, _), _)| *name).collect();
    out.push(key);
    Ok(out.join("-"))
}

/// A single character without case: a symbol or digit, which already says
/// whether Shift was held.
fn is_symbol(key: &str) -> bool {
    let mut c = key.chars();
    matches!((c.next(), c.next()), (Some(ch), None) if !ch.is_alphabetic())
}

/// Canonical spelling for map keys; falls back to trimmed lowercase when the
/// keystroke doesn't parse (validation reports it).
pub fn normalize_keystroke(k: &str) -> String {
    canonical_keystroke(k).unwrap_or_else(|_| k.trim().to_lowercase())
}

/// Rewrite `overrides` to canonical keystrokes. Returns, per problem, the
/// original spelling and what's wrong: a keystroke that doesn't parse (kept
/// as is), or one that names the same keys as another entry (dropped; the
/// first in map order wins).
pub fn canonicalize_overrides(overrides: &mut BTreeMap<String, Option<String>>) -> Vec<(String, String)> {
    let mut problems = Vec::new();
    let mut out: BTreeMap<String, Option<String>> = BTreeMap::new();
    let mut origin: BTreeMap<String, String> = BTreeMap::new();
    for (key, action) in std::mem::take(overrides) {
        let canon = match canonical_keystroke(&key) {
            Ok(c) => c,
            Err(e) => {
                problems.push((key.clone(), e));
                key.clone()
            }
        };
        if let Some(prev) = out.get(&canon) {
            if *prev != action {
                let first = &origin[&canon];
                problems.push((key, format!("same keys as {first:?}; only {first:?} is used")));
            }
            continue;
        }
        origin.insert(canon.clone(), key);
        if action.is_some() && default_action(&canon) == action.as_deref() {
            continue; // repeats a default
        }
        out.insert(canon, action);
    }
    *overrides = out;
    problems
}

/// The defaults with `overrides` applied: a keystroke mapped to an action
/// (re)binds it, mapped to `null` unbinds it. Sorted by keystroke.
pub fn effective_bindings(overrides: &BTreeMap<String, Option<String>>) -> Vec<(String, String)> {
    let mut map: BTreeMap<String, String> = default_bindings().iter().map(|(k, a)| (k.to_string(), a.to_string())).collect();
    for (key, action) in overrides {
        let key = normalize_keystroke(key);
        match action {
            Some(a) if is_valid_action(a) => {
                map.insert(key, a.clone());
            }
            Some(_) => {} // reported by validation
            None => {
                map.remove(&key);
            }
        }
    }
    map.into_iter().collect()
}

/// Keystrokes bound to `action`, given the overrides.
pub fn keys_for(action: &str, overrides: &BTreeMap<String, Option<String>>) -> Vec<String> {
    effective_bindings(overrides).into_iter().filter(|(_, a)| a == action).map(|(k, _)| k).collect()
}

/// The action `key` runs, given the overrides.
pub fn action_for(key: &str, overrides: &BTreeMap<String, Option<String>>) -> Option<String> {
    let key = normalize_keystroke(key);
    effective_bindings(overrides).into_iter().find(|(k, _)| *k == key).map(|(_, a)| a)
}

fn default_action(key: &str) -> Option<&'static str> {
    default_bindings().iter().find(|(k, _)| *k == key).map(|(_, a)| *a)
}

/// Whether `key` → `action` is one of the defaults.
pub fn is_default(key: &str, action: &str) -> bool {
    default_action(&normalize_keystroke(key)) == Some(action)
}

/// Edit helper: bind `key` to `action`, keeping the override map minimal
/// (an override equal to the default is removed).
pub fn set_binding(overrides: &mut BTreeMap<String, Option<String>>, key: &str, action: Option<&str>) {
    let key = normalize_keystroke(key);
    overrides.retain(|k, _| normalize_keystroke(k) != key);
    if default_action(&key) != action {
        overrides.insert(key, action.map(str::to_owned));
    }
}

/// Edit helper: remove every override for `action` so it's back to its defaults.
pub fn reset_action(overrides: &mut BTreeMap<String, Option<String>>, action: &str) {
    overrides.retain(|key, a| {
        let default = default_action(&normalize_keystroke(key));
        a.as_deref() != Some(action) && !(a.is_none() && default == Some(action))
    });
}

/// A canonical keystroke split into its modifiers and key (`ctrl--` → `["ctrl"]`, `-`).
fn split_canonical(key: &str) -> Option<(Vec<&str>, &str)> {
    let parts: Vec<&str> = if key.ends_with("--") || key == "-" {
        let mut p: Vec<&str> = key.trim_end_matches('-').split('-').filter(|s| !s.is_empty()).collect();
        p.push("-");
        p
    } else {
        key.split('-').collect()
    };
    let (k, mods) = parts.split_last()?;
    Some((mods.to_vec(), k))
}

/// Whether `key` is plain typing: a character on its own or with Shift, or
/// an unmodified editing key (Enter, Tab, Backspace, Space, arrows, …).
/// Bound as a shortcut, it would stop working in every terminal pane, so the
/// Settings recorder and the CLI refuse it. Shift with a non-character key
/// (Shift+Enter, Shift+Tab) is allowed, with a [`shell_conflict`] warning.
pub fn typing_key(key: &str) -> bool {
    let Ok(key) = canonical_keystroke(key) else { return false };
    let Some((mods, k)) = split_canonical(&key) else { return false };
    let single_char = k.chars().count() == 1;
    match mods.as_slice() {
        [] => {
            single_char
                || matches!(k, "enter" | "tab" | "backspace" | "delete" | "space" | "up" | "down" | "left" | "right" | "home" | "end")
        }
        ["shift"] => single_char || k == "space",
        _ => false,
    }
}

/// What a keystroke takes away from the shell or the programs in it, if
/// anything: once bound, the key no longer reaches them.
pub fn shell_conflict(key: &str) -> Option<String> {
    let key = canonical_keystroke(key).ok()?;
    let (mods, k) = split_canonical(&key)?;
    let k = &k;
    let ctrl_only = mods == ["ctrl"];
    if ctrl_only && let Some(what) = ctrl_key_use(k) {
        return Some(format!("Ctrl+{} is {what} in the shell", k.to_uppercase()));
    }
    if mods == ["alt"] && k.len() == 1 && k.chars().all(|c| c.is_ascii_alphanumeric() || c.is_ascii_punctuation()) {
        return Some(format!("Alt+{} is used by shell line editing and many TUIs", k.to_uppercase()));
    }
    if mods.is_empty() || mods == ["shift"] {
        let typing = k.chars().count() == 1
            || matches!(
                *k,
                "enter" | "tab" | "backspace" | "delete" | "escape" | "space" | "up" | "down" | "left" | "right" | "home" | "end"
            );
        if typing {
            return Some("without Ctrl or Alt this key is part of normal typing".into());
        }
    }
    None
}

/// What zsh (emacs mode), the terminal, or common TUIs do with Ctrl+`key`.
fn ctrl_key_use(key: &str) -> Option<&'static str> {
    Some(match key {
        "a" => "start of line",
        "b" => "back one character",
        "c" => "interrupt",
        "d" => "end of input (closes the shell on an empty line)",
        "e" => "end of line",
        "f" => "forward one character",
        "g" => "abort",
        "h" => "backspace",
        "i" => "Tab",
        "j" | "m" => "Enter",
        "k" => "cut to the end of the line",
        "l" => "clear screen",
        "n" => "next history entry",
        "o" => "accept and run the next line",
        "p" => "previous history entry",
        "q" => "resume output (XON)",
        "r" => "history search",
        "s" => "pause output (XOFF) / forward search",
        "t" => "swap characters",
        "u" => "cut the line",
        "v" => "insert the next key literally (also Vim block selection)",
        "w" => "delete the previous word",
        "x" => "the prefix of many editing commands",
        "y" => "paste what was cut",
        "z" => "undo / suspend",
        "[" => "Escape",
        "\\" => "quit (SIGQUIT)",
        "_" | "-" | "/" => "undo",
        "space" | "@" => "set mark",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::Cell;

    thread_local! {
        /// The defaults the tests in this thread see: the Linux/Windows table
        /// on every OS (the expectations below are written for it), unless
        /// a test picks another one.
        pub(super) static TABLE: Cell<Option<&'static [(&'static str, &'static str)]>> = const { Cell::new(Some(DEFAULT_BINDINGS)) };
    }

    #[test]
    fn every_action_has_a_known_group() {
        for a in ACTIONS {
            assert!(GROUPS.contains(&a.group), "{}: {}", a.name, a.group);
        }
    }

    #[test]
    fn defaults_name_real_actions() {
        for table in [DEFAULT_BINDINGS, MACOS_DEFAULT_BINDINGS] {
            let mut seen = std::collections::HashSet::new();
            for (k, a) in table {
                assert!(find_action(a).is_some(), "{k} -> {a}");
                assert_eq!(canonical_keystroke(k).as_deref(), Ok(*k));
                assert!(seen.insert(*k), "{k} is bound twice");
            }
        }
    }

    #[test]
    fn platform_defaults() {
        TABLE.with(|t| t.set(None));
        let expected = if cfg!(any(target_os = "macos", target_os = "ios")) { MACOS_DEFAULT_BINDINGS } else { DEFAULT_BINDINGS };
        assert_eq!(default_bindings(), expected);
    }

    #[test]
    fn macos_defaults_use_cmd_and_leave_ctrl_and_option_to_the_terminal() {
        TABLE.with(|t| t.set(Some(MACOS_DEFAULT_BINDINGS)));
        let none = BTreeMap::new();
        assert_eq!(keys_for("copy", &none), ["super-c"]);
        assert_eq!(keys_for("paste", &none), ["super-v"]);
        assert_eq!(keys_for("new_tab", &none), ["super-t"]);
        assert_eq!(keys_for("close_pane", &none), ["super-w"]);
        assert_eq!(keys_for("open_settings", &none), ["super-,"]);
        // gpui reports Cmd+Shift+] as cmd-} on macOS.
        assert_eq!(action_for("cmd-}", &none).as_deref(), Some("next_tab"));
        assert_eq!(action_for("Cmd-Option-Left", &none).as_deref(), Some("focus_pane_left"));
        // Every Ctrl+letter and Option+letter reaches the shell (Ctrl+C,
        // Ctrl+R; Option types characters on many layouts).
        for c in 'a'..='z' {
            assert_eq!(action_for(&format!("ctrl-{c}"), &none), None, "ctrl-{c}");
            assert_eq!(action_for(&format!("alt-{c}"), &none), None, "alt-{c}");
        }
        for d in '0'..='9' {
            assert_eq!(action_for(&format!("alt-{d}"), &none), None, "alt-{d}");
        }
        // An override equal to a macOS default isn't stored.
        let mut o = BTreeMap::new();
        set_binding(&mut o, "cmd-t", Some("new_tab"));
        assert!(o.is_empty(), "{o:?}");
    }

    #[test]
    fn ctrl_z_and_ctrl_shift_z_reach_the_shell() {
        let none = BTreeMap::new();
        // Linux/Windows: toggle_pane_zoom is on Ctrl+Shift+Enter so Ctrl+Z and
        // Ctrl+Shift+Z stay free for shell undo/redo (#478).
        assert_eq!(action_for("ctrl-z", &none), None);
        assert_eq!(action_for("ctrl-shift-z", &none), None);
        assert_eq!(keys_for("toggle_pane_zoom", &none), ["ctrl-shift-enter"]);

        TABLE.with(|t| t.set(Some(MACOS_DEFAULT_BINDINGS)));
        assert_eq!(action_for("ctrl-z", &none), None);
        assert_eq!(action_for("ctrl-shift-z", &none), None);
        assert_eq!(keys_for("toggle_pane_zoom", &none), ["shift-super-enter"]);
    }

    #[test]
    fn canonical_spelling() {
        let c = |k| canonical_keystroke(k).unwrap();
        assert_eq!(c("Ctrl-Shift-C"), "ctrl-shift-c");
        assert_eq!(c("shift-ctrl-c"), "ctrl-shift-c");
        assert_eq!(c("control-option-cmd-k"), "ctrl-alt-super-k");
        // Shift is implied by the symbol: GPUI never reports it.
        assert_eq!(c("ctrl-shift-+"), "ctrl-+");
        assert_eq!(c("ctrl-shift-_"), "ctrl-_");
        assert_eq!(c("ctrl-shift--"), "ctrl--");
        assert_eq!(c("ctrl-shift-1"), "ctrl-1");
        assert_eq!(c("ctrl-plus"), "ctrl-+");
        assert_eq!(c("ctrl--"), "ctrl--");
        assert_eq!(c("-"), "-");
        assert_eq!(c("shift-pageup"), "shift-pageup");
        assert_eq!(c("alt-shift-ä"), "alt-shift-ä");
        for bad in ["", "ctrl-", "hyper-k", "ctrl-shift", "ctrl-a ctrl-b", "ctrl-+-+"] {
            assert!(canonical_keystroke(bad).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn overrides_get_canonical_keys() {
        let mut o = BTreeMap::new();
        o.insert("ctrl-shift-+".to_string(), Some("paste".to_string()));
        o.insert("Ctrl-Plus".to_string(), Some("copy".to_string()));
        o.insert("ctrl-+-+".to_string(), Some("copy".to_string()));
        let problems = canonicalize_overrides(&mut o);
        assert_eq!(o.len(), 2, "{o:?}");
        assert_eq!(o.get("ctrl-+"), Some(&Some("copy".to_string())), "first in map order wins");
        assert_eq!(problems.len(), 2, "{problems:?}");
        assert!(problems.iter().any(|(k, _)| k == "ctrl-+-+"));
        assert!(problems.iter().any(|(k, e)| k == "ctrl-shift-+" && e.contains("Ctrl-Plus")));

        // Overrides that repeat a default (as recorded before the fix) go away.
        let mut o = BTreeMap::from([("ctrl-shift-*".to_string(), Some("increase_font_size".to_string()))]);
        assert!(canonicalize_overrides(&mut o).is_empty());
        assert!(o.is_empty(), "{o:?}");
    }

    #[test]
    fn zoom_defaults_cover_us_and_german_layouts() {
        let none = BTreeMap::new();
        // What GPUI on Linux reports for Ctrl(+Shift) with the plus/minus keys.
        for typed in ["ctrl-=", "ctrl-+", "ctrl-*"] {
            assert_eq!(action_for(typed, &none).as_deref(), Some("increase_font_size"), "{typed}");
        }
        for typed in ["ctrl--", "ctrl-_"] {
            assert_eq!(action_for(typed, &none).as_deref(), Some("decrease_font_size"), "{typed}");
        }
    }

    #[test]
    fn overrides_rebind_and_unbind() {
        let mut o = BTreeMap::new();
        set_binding(&mut o, "ctrl-v", None);
        set_binding(&mut o, "Ctrl-Alt-S", Some("open_settings"));
        assert_eq!(o.len(), 2);
        assert_eq!(keys_for("paste", &o), ["ctrl-shift-v"]);
        assert_eq!(keys_for("open_settings", &o), ["ctrl-,", "ctrl-alt-s"]);

        // Setting a key back to its default leaves no override.
        set_binding(&mut o, "ctrl-v", Some("paste"));
        assert_eq!(o.len(), 1);

        set_binding(&mut o, "ctrl-,", None);
        reset_action(&mut o, "open_settings");
        assert!(o.is_empty(), "{o:?}");
        assert_eq!(keys_for("open_settings", &o), ["ctrl-,"]);

        // An old non-canonical spelling is replaced, not shadowed.
        o.insert("ctrl-shift-*".into(), Some("paste".into()));
        set_binding(&mut o, "ctrl-*", None);
        assert_eq!(o.len(), 1);
        assert_eq!(o.get("ctrl-*"), Some(&None));
        assert_eq!(action_for("ctrl-*", &o), None);
    }

    #[test]
    fn shell_conflicts() {
        assert!(shell_conflict("ctrl-r").unwrap().contains("history search"));
        assert!(shell_conflict("ctrl-w").is_some());
        assert!(shell_conflict("ctrl-_").unwrap().contains("undo"));
        assert!(shell_conflict("alt-f").is_some());
        assert!(shell_conflict("a").is_some());
        assert!(shell_conflict("shift-enter").is_some());
        assert_eq!(shell_conflict("ctrl-shift-r"), None);
        assert_eq!(shell_conflict("ctrl-,"), None);
        assert_eq!(shell_conflict("shift-pageup"), None);
        assert_eq!(shell_conflict("f5"), None);
    }

    #[test]
    fn typing_keys_are_refused() {
        for k in ["a", "A", "shift-a", "1", "-", "/", "enter", "space", "shift-space", "up", "backspace"] {
            assert!(typing_key(k), "{k:?}");
        }
        for k in ["ctrl-a", "alt-a", "super-a", "shift-enter", "shift-tab", "f5", "escape", "pageup", "shift-pageup", "ctrl--"] {
            assert!(!typing_key(k), "{k:?}");
        }
        // No default binding is plain typing, on either platform's table.
        for (k, _) in DEFAULT_BINDINGS.iter().chain(MACOS_DEFAULT_BINDINGS) {
            assert!(!typing_key(k), "default {k:?}");
        }
    }

    #[test]
    fn plugin_command_actions() {
        assert_eq!(parse_plugin_action("plugin.docker.exec"), Some(("docker", "exec")));
        assert_eq!(parse_plugin_action("plugin.a1.x"), Some(("a1", "x")));
        assert_eq!(parse_plugin_action("plugin.my-plug.run-2"), Some(("my-plug", "run-2")));
        for bad in [
            "docker.exec",
            "plugin.",
            "plugin.docker",
            "plugin.docker.",
            "plugin.d.exec",       // plugin id must be >= 2 chars
            "plugin.docker-.exec", // plugin id cannot end with '-'
            "plugin.docker.Exec",
            "plugin.docker.exec.extra",
            "plugin.docker.exec_1",
        ] {
            assert_eq!(parse_plugin_action(bad), None, "{bad:?}");
            assert!(!is_valid_action(bad), "{bad:?}");
        }
        assert!(is_valid_action("plugin.docker.exec"));
        assert!(is_valid_action("copy"));

        let mut o = BTreeMap::new();
        set_binding(&mut o, "Ctrl-Alt-E", Some("plugin.docker.exec"));
        assert_eq!(keys_for("plugin.docker.exec", &o), ["ctrl-alt-e"]);
        assert_eq!(action_for("ctrl-alt-e", &o).as_deref(), Some("plugin.docker.exec"));

        // Overriding a default key for a plugin command, then resetting it restores the default.
        set_binding(&mut o, "ctrl-shift-t", Some("plugin.docker.logs"));
        assert_eq!(action_for("ctrl-shift-t", &o).as_deref(), Some("plugin.docker.logs"));
        reset_action(&mut o, "plugin.docker.logs");
        assert_eq!(action_for("ctrl-shift-t", &o).as_deref(), Some("new_tab"));
        assert_eq!(keys_for("plugin.docker.exec", &o), ["ctrl-alt-e"]);
        reset_action(&mut o, "plugin.docker.exec");
        assert!(o.is_empty(), "{o:?}");
    }

    #[test]
    fn custom_command_actions_and_slugs() {
        assert_eq!(parse_custom_action("custom.lazygit"), Some("lazygit"));
        assert_eq!(parse_custom_action("custom.vim-save-quit"), Some("vim-save-quit"));
        assert_eq!(custom_command_action("lazygit"), "custom.lazygit");
        assert!(is_valid_action("custom.lazygit"));
        for bad in ["custom.", "custom.Bad", "custom.1abc", "custom.a_b", "custom.a.b", "custom."] {
            assert_eq!(parse_custom_action(bad), None, "{bad:?}");
            assert!(!is_valid_action(bad), "{bad:?}");
        }
        assert_eq!(slugify_command_id("Open Lazygit!"), "open-lazygit");
        assert_eq!(slugify_command_id("2nd Monitor"), "cmd-2nd-monitor");
        assert_eq!(slugify_command_id("   ---  "), "command");
        assert!(is_custom_command_id(&slugify_command_id(&"a".repeat(80))));
    }
}
