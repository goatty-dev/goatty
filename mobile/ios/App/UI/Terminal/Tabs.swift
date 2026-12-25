import SwiftUI

/// So many lines of a terminal say what it's about.
let LOOK = 5

/// What `TabMenu` can do; empty in pictures.
struct TabActions {
    var rename: () -> Void = {}
    var duplicate: () -> Void = {}
    var move: (Int) -> Void = { _ in }
    /// Nil: it's the tab in front, or on another host.
    var merge: (() -> Void)?
    var detach: () -> Void = {}
    var detachOthers: () -> Void = {}
    var detachHost: () -> Void = {}
    var close: () -> Void = {}
    var closeOthers: () -> Void = {}
}

struct TabMenu: View {
    let tab: TabView_
    let name: String
    let host: HostView?
    let hosts: [HostView]
    let at: Int
    let count: Int
    let severalHosts: Bool
    var act = TabActions()
    /// The last thing its terminal says.
    var look = ""
    let leave: (@escaping () -> Void) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            head
            VStack(spacing: 12) {
                if !look.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty { preview }
                ways
                detaching
                closing
            }
            .padding(.horizontal, 12)
        }
    }

    private var head: some View {
        HStack(spacing: 12) {
            ProgramTile(icon: tab.front?.icon ?? .terminal)
            VStack(alignment: .leading, spacing: 3) {
                Text(name).style(.titleMedium, goatty.text.c).lineLimit(1)
                Place(host: host, hosts: hosts, folder: tab.front?.cwd)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
            if count > 1 {
                HStack(spacing: 0) {
                    IconAction(.arrowLeft, "Move left", tint: goatty.text.c, enabled: at > 0) { act.move(-1) }
                    IconAction(.arrowRight, "Move right", tint: goatty.text.c, enabled: at < count - 1) { act.move(1) }
                }
            }
        }
        .padding(.leading, 20).padding(.trailing, 8).padding(.bottom, 12)
    }

    /// What the terminal shows, as it is.
    private var preview: some View {
        Text(verbatim: look).style(.labelSmall, goatty.muted.c, mono: true).lineLimit(LOOK).fixedSize(horizontal: true, vertical: true)
            .frame(minWidth: 0, maxWidth: .infinity, alignment: .leading).clipped()
            .padding(12).plate(goatty.inset.c).accessibilityHidden(true)
    }

    private var ways: some View {
        RowGroup {
            Item("Rename", icon: .tag) { leave(act.rename) }
            Item("New tab in the same folder", icon: .folderOpen) { leave(act.duplicate) }
            if let merge = act.merge {
                Item("Bring into the tab in front", icon: .squareArrowInDownLeft) { leave(merge) }
            }
        }
    }

    private var detaching: some View {
        RowGroup {
            Item("Detach", "Keeps running on the host", icon: .archive) { leave(act.detach) }
            if count > 1 { Item("Detach the others", icon: .archive) { leave(act.detachOthers) } }
            if severalHosts { Item("Take this host out", "Its tabs keep running", icon: .unlink) { leave(act.detachHost) } }
        }
    }

    private var closing: some View {
        let red = goatty.dangerTone.front
        return RowGroup {
            Item("Close", icon: .x, iconTint: red, titleColor: red) { leave(act.close) }
            if count > 1 { Item("Close the others", icon: .x, iconTint: red, titleColor: red) { leave(act.closeOthers) } }
        }
    }
}

/// The tab's panes as they lie, and what moves them.
struct PanesSheet: View {
    let tab: TabView_
    let canZoom: Bool
    var onPane: (PaneSpot) -> Void = { _ in }
    var onAction: (String) -> Void = { _ in }
    let leave: (@escaping () -> Void) -> Void

    private var several: Bool { tab.panes.count > 1 }

    private func does(_ name: String) {
        leave { onAction(name) }
    }

    var body: some View {
        VStack(spacing: 12) {
            PaneMap(tab: tab, onPane: { pane in leave { onPane(pane) } })
            makers
            if several { moving }
            RowGroup {
                Item("Move to another tab", icon: .squareArrowOutUpRight) { does("move_pane_to_tab") }
                Item("Bring another tab into this one", icon: .squareArrowInDownLeft) { does("merge_tab") }
            }
            if several { ending }
        }
        .padding(.horizontal, 12)
    }

    private var makers: some View {
        HStack(spacing: 8) {
            Big(icon: .columns2, label: "Split right") { does("split_right") }
            Big(icon: .rows2, label: "Split down") { does("split_down") }
            Big(icon: .appWindow, label: "Floating") { does("new_floating_pane") }
            if canZoom { Big(icon: .maximize2, label: tab.zoomed ? "Show all" : "Zoom") { does("toggle_pane_zoom") } }
        }
    }

    private var moving: some View {
        let floating = tab.front?.floating
        let tiled = floating == false && tab.panes.filter { !$0.floating }.count > 1
        return RowGroup {
            if tiled { arranging }
            Item(floating == true ? "Put it back into the tab" : "Float the pane", icon: .appWindow) { does("toggle_pane_floating") }
            if tab.panes.contains(where: \.floating) {
                Item("Show or hide floating panes", icon: .windowRestore) { does("toggle_floating_panes") }
            }
            Item("Move to a new tab", icon: .squareArrowOutUpRight) { does("move_pane_to_new_tab") }
        }
    }

    @ViewBuilder private var arranging: some View {
        Item("Swap", icon: .arrowLeftRight).controls {
            IconAction(.arrowLeft, "Swap with the pane to the left", tint: goatty.text.c) { does("swap_pane_left") }
            IconAction(.arrowRight, "Swap with the pane to the right", tint: goatty.text.c) { does("swap_pane_right") }
            IconAction(.arrowUp, "Swap with the pane above", tint: goatty.text.c) { does("swap_pane_up") }
            IconAction(.arrowDown, "Swap with the pane below", tint: goatty.text.c) { does("swap_pane_down") }
        }
        Item("Rotate all", icon: .rotateCw).controls {
            IconAction(.rotateCcw, "Rotate back", tint: goatty.text.c) { does("rotate_panes_back") }
            IconAction(.rotateCw, "Rotate", tint: goatty.text.c) { does("rotate_panes") }
        }
        Item("Same size for all", icon: .columns2) { does("equalize_panes") }
    }

    private var ending: some View {
        let red = goatty.dangerTone.front
        return RowGroup {
            Item("Detach the pane", "Keeps running on the host", icon: .archive) { does("detach_pane") }
            Item("Close the pane", icon: .x, iconTint: red, titleColor: red) { does("close_pane") }
        }
    }
}

/// Tap a pane to go there.
struct PaneMap: View {
    let tab: TabView_
    var onPane: (PaneSpot) -> Void = { _ in }

    var body: some View {
        // Floating ones lie over the others.
        let panes = tab.panes.filter { !$0.floating } + tab.panes.filter(\.floating)
        GeometryReader { g in
            ZStack(alignment: .topLeading) {
                ForEach(panes, id: \.session) { pane in
                    tile(pane)
                        .padding(2)
                        .frame(width: g.size.width * CGFloat(pane.area.width), height: g.size.height * CGFloat(pane.area.height))
                        .offset(x: g.size.width * CGFloat(pane.area.x), y: g.size.height * CGFloat(pane.area.y))
                }
            }
            .frame(width: g.size.width, height: g.size.height, alignment: .topLeading)
        }
        .padding(3).frame(height: 190).frame(maxWidth: .infinity)
        .plate(goatty.inset.c)
    }

    private func tile(_ pane: PaneSpot) -> some View {
        let on = pane.session == tab.focused
        let waits = pane.report?.state == .blocked
        let fill = on ? goatty.accentSoft.c : pane.floating ? goatty.popover.c : goatty.control.c
        let edge = waits ? goatty.warning.c : on ? goatty.accent.c : goatty.border.c
        let color = pane.hidden ? goatty.faint.c : goatty.text.c
        return Button { onPane(pane) } label: {
            VStack(spacing: 4) {
                ProgramMark(icon: pane.icon, size: 18, tint: color)
                Text(pane.label).style(.labelMedium, color).lineLimit(1)
            }
            .padding(4).frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(fill, in: .round(Round.small))
            .overlay {
                if on || waits || pane.floating { RoundedRectangle(cornerRadius: Round.small, style: .continuous).strokeBorder(edge, lineWidth: 1.5) }
            }
            .clipShape(.round(Round.small))
            .contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: Round.small)).accessibilityHint("Go to this pane")
    }
}

struct PickTab: View {
    let merge: Bool
    let tabs: [TabView_]
    let names: [String]
    var onPick: (TabView_?) -> Void = { _ in }
    let leave: (@escaping () -> Void) -> Void

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            Text(merge ? "Bring which tab into this one?" : "Move the pane where?").style(.titleMedium, goatty.text.c)
                .padding(.horizontal, 20).padding(.bottom, 12).accessibilityAddTraits(.isHeader)
            VStack(alignment: .leading, spacing: 12) {
                if !merge {
                    RowGroup { Item("A new tab", icon: .plus) { leave { onPick(nil) } } }
                }
                RowGroup {
                    ForEach(Array(tabs.enumerated()), id: \.element.id) { i, tab in
                        row(tab, names.indices.contains(i) ? names[i] : tab.label)
                    }
                }
                if tabs.isEmpty && merge {
                    Text("There's no other tab on this host.").style(.bodyMedium, goatty.muted.c).padding(8)
                }
            }
            .padding(.horizontal, 12)
        }
    }

    private func row(_ tab: TabView_, _ name: String) -> some View {
        Item(name, (tab.front?.cwd).map { shortPath($0) }) { leave { onPick(tab) } }
            .leading { ProgramTile(icon: tab.front?.icon ?? .terminal) }
    }
}
