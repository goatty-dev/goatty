import Foundation

/// Where an action makes sense.
enum Needs {
    case nothing
    /// A terminal in front.
    case terminal
    /// More than one tab, or something detached.
    case tabs
    /// A tab with several panes.
    case panes
    /// Panes next to each other on screen.
    case wide
}

/// Something the app does by name: goatty's names, so shortcuts and the key bar find it too.
struct AppAction {
    let name: String
    let label: String
    let icon: Icon
    let needs: Needs
    /// What else one may call it.
    let words: String

    init(_ name: String, _ label: String, _ icon: Icon, _ needs: Needs = .terminal, words: String = "") {
        self.name = name
        self.label = label
        self.icon = icon
        self.needs = needs
        self.words = words
    }
}

/// Everything the search offers. What's on a menu as well is there because it's needed often.
let ACTIONS: [AppAction] = TAB_ACTIONS + PANE_ACTIONS + SCREEN_ACTIONS + APP_ACTIONS

private let TAB_ACTIONS: [AppAction] = [
    AppAction("new_tab", "New tab", .plus, words: "shell open"),
    AppAction("duplicate_tab", "New tab in the same folder", .folderOpen, words: "duplicate"),
    AppAction("connect_to_host", "New tab on another host", .server, .nothing, words: "connect ssh"),
    AppAction("list_sessions", "All tabs", .list, words: "sessions overview detached"),
    AppAction("next_tab", "Next tab", .chevronRight, .tabs),
    AppAction("previous_tab", "Previous tab", .chevronLeft, .tabs),
    AppAction("select_last_tab", "Last tab", .chevronRight, .tabs),
    AppAction("rename_tab", "Rename the tab", .tag, words: "name title"),
    AppAction("move_tab_left", "Move the tab left", .arrowLeft, .tabs, words: "order"),
    AppAction("move_tab_right", "Move the tab right", .arrowRight, .tabs, words: "order"),
    AppAction("merge_tab", "Bring another tab into this one", .squareArrowInDownLeft, .tabs, words: "join split"),
    AppAction("detach_tab", "Detach the tab", .archive, words: "keep running background"),
    AppAction("reattach_detached", "Bring back a detached tab", .history, words: "undo close"),
    AppAction("close_tab", "Close the tab", .x, words: "end kill"),
    AppAction("detach_other_tabs", "Detach the other tabs", .archive, .tabs),
    AppAction("close_other_tabs", "Close the other tabs", .x, .tabs),
    AppAction("next_host", "Next host's tabs", .server, .tabs),
    AppAction("previous_host", "Previous host's tabs", .server, .tabs),
    AppAction("show_only_this_host", "Fold the other hosts", .server, .tabs, words: "collapse group"),
    AppAction("show_all_hosts", "Show every host's tabs", .server, .tabs, words: "expand group"),
    AppAction("detach_host", "Take this host out", .unlink, words: "detach leave workspace"),
]

private let PANE_ACTIONS: [AppAction] = [
    AppAction("split_right", "Split to the right", .columns2, words: "pane vertical"),
    AppAction("split_down", "Split downwards", .rows2, words: "pane horizontal"),
    AppAction("split_left", "Split to the left", .columns2, words: "pane"),
    AppAction("split_up", "Split upwards", .rows2, words: "pane"),
    AppAction("focus_pane_left", "Pane to the left", .arrowLeft, .panes, words: "focus"),
    AppAction("focus_pane_right", "Pane to the right", .arrowRight, .panes, words: "focus"),
    AppAction("focus_pane_up", "Pane above", .arrowUp, .panes, words: "focus"),
    AppAction("focus_pane_down", "Pane below", .arrowDown, .panes, words: "focus"),
    AppAction("toggle_pane_zoom", "Zoom the pane", .maximize2, .wide, words: "full maximize"),
    AppAction("equalize_panes", "Same size for all panes", .columns2, .panes, words: "equal"),
    AppAction("resize_pane_left", "Move the divider left", .arrowLeft, .wide, words: "resize"),
    AppAction("resize_pane_right", "Move the divider right", .arrowRight, .wide, words: "resize"),
    AppAction("resize_pane_up", "Move the divider up", .arrowUp, .wide, words: "resize"),
    AppAction("resize_pane_down", "Move the divider down", .arrowDown, .wide, words: "resize"),
    AppAction("swap_pane_left", "Swap with the pane to the left", .arrowLeftRight, .panes),
    AppAction("swap_pane_right", "Swap with the pane to the right", .arrowLeftRight, .panes),
    AppAction("swap_pane_up", "Swap with the pane above", .arrowUpDown, .panes),
    AppAction("swap_pane_down", "Swap with the pane below", .arrowUpDown, .panes),
    AppAction("rotate_panes", "Rotate the panes", .rotateCw, .panes),
    AppAction("rotate_panes_back", "Rotate the panes back", .rotateCcw, .panes),
    AppAction("move_pane_to_new_tab", "Move the pane to a new tab", .squareArrowOutUpRight, .panes),
    AppAction("move_pane_to_tab", "Move the pane to another tab", .squareArrowOutUpRight, .tabs),
    AppAction("new_floating_pane", "New floating pane", .appWindow, words: "popup window"),
    AppAction("toggle_floating_panes", "Show or hide floating panes", .windowRestore),
    AppAction("toggle_pane_floating", "Float the pane, or put it back", .appWindow, words: "embed"),
    AppAction("minimize_floating_pane", "Minimize the floating pane", .windowMinimize),
    AppAction("detach_pane", "Detach the pane", .archive, words: "keep running background"),
    AppAction("close_pane", "Close the pane", .x, words: "end kill"),
]

private let SCREEN_ACTIONS: [AppAction] = [
    AppAction("take_session_size", "Fit to this screen", .maximize2, words: "take over size columns"),
    AppAction("paste", "Paste", .clipboardPaste),
    AppAction("copy_last_output", "Copy the last output", .copy),
    AppAction("view_last_output", "Read the last output", .fileText),
    AppAction("find", "Find in the output", .search, words: "search"),
    AppAction("select_all", "Select everything", .textCursorInput),
    AppAction("snippets", "Snippets", .braces, words: "insert template fill in"),
    AppAction("save_command_line", "Save the typed command as a snippet", .bookmarkPlus),
    AppAction("reload_shells", "Reload the shells", .refresh, words: "settings aliases source zshrc"),
    AppAction("composer", "Write in the composer", .pencil),
    AppAction("copy_command_line", "Copy the typed command", .copy),
    AppAction("clear_command_line", "Clear the typed command", .eraser),
    AppAction("edit_command_line", "Edit the command in $EDITOR", .pencil),
    AppAction("toggle_sudo", "Put sudo in front", .shield),
    AppAction("clear_screen", "Clear the terminal", .eraser),
    AppAction("clear_all", "Clear the terminal and its history", .eraser),
    AppAction("previous_prompt", "Previous command", .chevronUp),
    AppAction("next_prompt", "Next command", .chevronDown),
    AppAction("scroll_to_bottom", "Scroll to the bottom", .arrowDown),
    AppAction("increase_font_size", "Bigger text", .caseSensitive, words: "font zoom in"),
    AppAction("decrease_font_size", "Smaller text", .caseSensitive, words: "font zoom out"),
    AppAction("reset_font_size", "Normal text size", .caseSensitive, words: "font zoom"),
]

private let APP_ACTIONS: [AppAction] = [
    AppAction("switch_workspace", "Start screen", .house, .nothing, words: "switch workspace home"),
    AppAction("next_workspace", "Next workspace", .chevronRight),
    AppAction("previous_workspace", "Previous workspace", .chevronLeft),
    AppAction("new_workspace", "New workspace", .plus, .nothing),
    AppAction("rename_workspace", "Rename the workspace", .tag),
    AppAction("close_workspace", "Close the workspace", .x, words: "end"),
    AppAction("toggle_vertical_tabs", "Tabs at the side or on top", .panelLeftOpen, .wide, words: "vertical sidebar"),
    AppAction("toggle_tab_sidebar", "Fold the tab sidebar", .panelLeftClose, .wide),
    AppAction("show_recent_notifications", "Recent notifications", .bell, .nothing),
    AppAction("press_notification_button", "Go to the newest notification", .bell, .nothing),
    AppAction("dismiss_notifications", "Dismiss all notifications", .bell, .nothing),
    AppAction("open_settings", "Settings", .sliders, .nothing, words: "preferences options"),
]

/// What the pane in front is called.
extension PaneSpot {
    var label: String { nameOf(title, process: process, cwd: cwd) }
}

extension PaneView {
    var label: String { nameOf(title, process: process, cwd: cwd) }
}

extension RunningCard {
    /// One that runs without a tab.
    var label: String {
        if let name, !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return name }
        return nameOf(title, process: process, cwd: cwd)
    }
}

extension AgentCard {
    /// What an agent is at; its own words first.
    var label: String {
        for said in [report?.message, report?.title, title] {
            if let said, let clean = cleanName(said, cwd: cwd) { return clean }
        }
        return name
    }
}

extension TabView_ {
    /// The pane a tab is about.
    var front: PaneSpot? { panes.first { $0.session == focused } ?? panes.first }

    var label: String {
        if let name, !name.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { return name }
        return front?.label ?? "Shell"
    }
}
