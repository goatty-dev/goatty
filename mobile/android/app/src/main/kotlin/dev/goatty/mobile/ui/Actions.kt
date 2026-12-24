package dev.goatty.mobile.ui

import androidx.annotation.DrawableRes
import dev.goatty.mobile.R
import dev.goatty.mobile.core.AgentCard
import dev.goatty.mobile.core.PaneSpot
import dev.goatty.mobile.core.PaneView
import dev.goatty.mobile.core.RunningCard
import dev.goatty.mobile.core.TabView

/** Where an action makes sense. */
enum class Needs {
    NOTHING,

    /** A terminal in front. */
    TERMINAL,

    /** More than one tab, or something detached. */
    TABS,

    /** A tab with several panes. */
    PANES,

    /** Panes next to each other on screen. */
    WIDE,
}

/** Something the app does by name: goatty's names, so shortcuts and the key bar find it too. */
class Action(val name: String, val label: String, @param:DrawableRes val icon: Int, val needs: Needs = Needs.TERMINAL, /** What else one may call it. */ val words: String = "")

/** Everything the search offers. What's on a menu as well is there because it's needed often. */
val ACTIONS = listOf(
    Action("new_tab", "New tab", R.drawable.ic_plus, words = "shell open"),
    Action("duplicate_tab", "New tab in the same folder", R.drawable.ic_folder_open, words = "duplicate"),
    Action("connect_to_host", "New tab on another host", R.drawable.ic_server, Needs.NOTHING, "connect ssh"),
    Action("list_sessions", "All tabs", R.drawable.ic_list, words = "sessions overview detached"),
    Action("next_tab", "Next tab", R.drawable.ic_chevron_right, Needs.TABS),
    Action("previous_tab", "Previous tab", R.drawable.ic_chevron_left, Needs.TABS),
    Action("select_last_tab", "Last tab", R.drawable.ic_chevron_right, Needs.TABS),
    Action("rename_tab", "Rename the tab", R.drawable.ic_tag, words = "name title"),
    Action("move_tab_left", "Move the tab left", R.drawable.ic_arrow_left, Needs.TABS, "order"),
    Action("move_tab_right", "Move the tab right", R.drawable.ic_arrow_right, Needs.TABS, "order"),
    Action("merge_tab", "Bring another tab into this one", R.drawable.ic_square_arrow_in_down_left, Needs.TABS, "join split"),
    Action("detach_tab", "Detach the tab", R.drawable.ic_archive, words = "keep running background"),
    Action("reattach_detached", "Bring back a detached tab", R.drawable.ic_history, words = "undo close"),
    Action("close_tab", "Close the tab", R.drawable.ic_x, words = "end kill"),
    Action("detach_other_tabs", "Detach the other tabs", R.drawable.ic_archive, Needs.TABS),
    Action("close_other_tabs", "Close the other tabs", R.drawable.ic_x, Needs.TABS),
    Action("next_host", "Next host's tabs", R.drawable.ic_server, Needs.TABS),
    Action("previous_host", "Previous host's tabs", R.drawable.ic_server, Needs.TABS),
    Action("show_only_this_host", "Fold the other hosts", R.drawable.ic_server, Needs.TABS, "collapse group"),
    Action("show_all_hosts", "Show every host's tabs", R.drawable.ic_server, Needs.TABS, "expand group"),
    Action("detach_host", "Take this host out", R.drawable.ic_unlink, words = "detach leave workspace"),

    Action("split_right", "Split to the right", R.drawable.ic_columns_2, words = "pane vertical"),
    Action("split_down", "Split downwards", R.drawable.ic_rows_2, words = "pane horizontal"),
    Action("split_left", "Split to the left", R.drawable.ic_columns_2, words = "pane"),
    Action("split_up", "Split upwards", R.drawable.ic_rows_2, words = "pane"),
    Action("focus_pane_left", "Pane to the left", R.drawable.ic_arrow_left, Needs.PANES, "focus"),
    Action("focus_pane_right", "Pane to the right", R.drawable.ic_arrow_right, Needs.PANES, "focus"),
    Action("focus_pane_up", "Pane above", R.drawable.ic_arrow_up, Needs.PANES, "focus"),
    Action("focus_pane_down", "Pane below", R.drawable.ic_arrow_down, Needs.PANES, "focus"),
    Action("toggle_pane_zoom", "Zoom the pane", R.drawable.ic_maximize_2, Needs.WIDE, "full maximize"),
    Action("equalize_panes", "Same size for all panes", R.drawable.ic_columns_2, Needs.PANES, "equal"),
    Action("resize_pane_left", "Move the divider left", R.drawable.ic_arrow_left, Needs.WIDE, "resize"),
    Action("resize_pane_right", "Move the divider right", R.drawable.ic_arrow_right, Needs.WIDE, "resize"),
    Action("resize_pane_up", "Move the divider up", R.drawable.ic_arrow_up, Needs.WIDE, "resize"),
    Action("resize_pane_down", "Move the divider down", R.drawable.ic_arrow_down, Needs.WIDE, "resize"),
    Action("swap_pane_left", "Swap with the pane to the left", R.drawable.ic_arrow_left_right, Needs.PANES),
    Action("swap_pane_right", "Swap with the pane to the right", R.drawable.ic_arrow_left_right, Needs.PANES),
    Action("swap_pane_up", "Swap with the pane above", R.drawable.ic_arrow_up_down, Needs.PANES),
    Action("swap_pane_down", "Swap with the pane below", R.drawable.ic_arrow_up_down, Needs.PANES),
    Action("rotate_panes", "Rotate the panes", R.drawable.ic_rotate_cw, Needs.PANES),
    Action("rotate_panes_back", "Rotate the panes back", R.drawable.ic_rotate_ccw, Needs.PANES),
    Action("move_pane_to_new_tab", "Move the pane to a new tab", R.drawable.ic_square_arrow_out_up_right, Needs.PANES),
    Action("move_pane_to_tab", "Move the pane to another tab", R.drawable.ic_square_arrow_out_up_right, Needs.TABS),
    Action("new_floating_pane", "New floating pane", R.drawable.ic_app_window, words = "popup window"),
    Action("toggle_floating_panes", "Show or hide floating panes", R.drawable.ic_window_restore),
    Action("toggle_pane_floating", "Float the pane, or put it back", R.drawable.ic_app_window, words = "embed"),
    Action("minimize_floating_pane", "Minimize the floating pane", R.drawable.ic_window_minimize),
    Action("detach_pane", "Detach the pane", R.drawable.ic_archive, words = "keep running background"),
    Action("close_pane", "Close the pane", R.drawable.ic_x, words = "end kill"),

    Action("take_session_size", "Fit to this screen", R.drawable.ic_maximize_2, words = "take over size columns"),
    Action("paste", "Paste", R.drawable.ic_clipboard_paste),
    Action("copy_last_output", "Copy the last output", R.drawable.ic_copy),
    Action("view_last_output", "Read the last output", R.drawable.ic_file_text),
    Action("find", "Find in the output", R.drawable.ic_search, words = "search"),
    Action("select_all", "Select everything", R.drawable.ic_text_cursor_input),
    Action("snippets", "Snippets", R.drawable.ic_braces, words = "insert template fill in"),
    Action("save_command_line", "Save the typed command as a snippet", R.drawable.ic_bookmark_plus),
    Action("reload_shells", "Reload the shells", R.drawable.ic_refresh, words = "settings aliases source zshrc"),
    Action("composer", "Write in the composer", R.drawable.ic_pencil),
    Action("copy_command_line", "Copy the typed command", R.drawable.ic_copy),
    Action("clear_command_line", "Clear the typed command", R.drawable.ic_eraser),
    Action("edit_command_line", "Edit the command in \$EDITOR", R.drawable.ic_pencil),
    Action("toggle_sudo", "Put sudo in front", R.drawable.ic_shield),
    Action("clear_screen", "Clear the terminal", R.drawable.ic_eraser),
    Action("clear_all", "Clear the terminal and its history", R.drawable.ic_eraser),
    Action("previous_prompt", "Previous command", R.drawable.ic_chevron_up),
    Action("next_prompt", "Next command", R.drawable.ic_chevron_down),
    Action("scroll_to_bottom", "Scroll to the bottom", R.drawable.ic_arrow_down),
    Action("increase_font_size", "Bigger text", R.drawable.ic_case_sensitive, words = "font zoom in"),
    Action("decrease_font_size", "Smaller text", R.drawable.ic_case_sensitive, words = "font zoom out"),
    Action("reset_font_size", "Normal text size", R.drawable.ic_case_sensitive, words = "font zoom"),

    Action("switch_workspace", "Start screen", R.drawable.ic_house, Needs.NOTHING, "switch workspace home"),
    Action("next_workspace", "Next workspace", R.drawable.ic_chevron_right),
    Action("previous_workspace", "Previous workspace", R.drawable.ic_chevron_left),
    Action("new_workspace", "New workspace", R.drawable.ic_plus, Needs.NOTHING),
    Action("rename_workspace", "Rename the workspace", R.drawable.ic_tag),
    Action("close_workspace", "Close the workspace", R.drawable.ic_x, words = "end"),
    Action("toggle_vertical_tabs", "Tabs at the side or on top", R.drawable.ic_panel_left_open, Needs.WIDE, "vertical sidebar"),
    Action("toggle_tab_sidebar", "Fold the tab sidebar", R.drawable.ic_panel_left_close, Needs.WIDE),
    Action("show_recent_notifications", "Recent notifications", R.drawable.ic_bell, Needs.NOTHING),
    Action("press_notification_button", "Go to the newest notification", R.drawable.ic_bell, Needs.NOTHING),
    Action("dismiss_notifications", "Dismiss all notifications", R.drawable.ic_bell, Needs.NOTHING),
    Action("open_settings", "Settings", R.drawable.ic_sliders, Needs.NOTHING, "preferences options"),
)

/** What the pane in front is called. */
fun PaneSpot.label() = nameOf(title, process, cwd)

fun PaneView.label() = nameOf(title, process, cwd)

/** One that runs without a tab. */
fun RunningCard.label() = name?.ifBlank { null } ?: nameOf(title, process, cwd)

/** What an agent is at; its own words first. */
fun AgentCard.label() = listOf(report?.message, report?.title, title).firstNotNullOfOrNull { it?.let { t -> cleanName(t, cwd) } } ?: name

/** The pane a tab is about. */
val TabView.front: PaneSpot? get() = panes.find { it.session == focused } ?: panes.firstOrNull()

val TabView.label get() = name?.ifBlank { null } ?: front?.label() ?: "Shell"
