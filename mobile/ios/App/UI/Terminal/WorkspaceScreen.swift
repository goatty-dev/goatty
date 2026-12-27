import SwiftUI

/// What the overview leads to; empty in pictures.
struct WorkspaceActions {
    var back: () -> Void = {}
    var tab: (TabView_) -> Void = { _ in }
    var options: (TabView_) -> Void = { _ in }
    var new: (HostView) -> Void = { _ in }
    var reattach: (TabView_) -> Void = { _ in }
    var end: (TabView_) -> Void = { _ in }
    var session: (RunningCard) -> Void = { _ in }
    /// A first tab on a host the workspace isn't on yet.
    var add: (HostView) -> Void = { _ in }
    var host: (HostView) -> Void = { _ in }
    /// A host the workspace has tabs on, elsewhere.
    var connect: (Elsewhere) -> Void = { _ in }
    var `switch`: () -> Void = {}
    var rename: () -> Void = {}
    var pin: () -> Void = {}
    var close: () -> Void = {}
}

/// The open workspace with all its tabs, to see them all and to find one.
struct WorkspaceScreen: View {
    let state: AppState
    @State private var sheet: Sheet?

    init(state: AppState) { self.state = state }

    private struct Gone: Equatable {
        let workspace: Bool
        let opening: Bool
    }

    var body: some View {
        let core = state.core
        let ws = core.workspace
        let pinned = core.settings.pinned != nil && core.settings.pinned == ws?.uid
        WorkspacePage(ws: ws, hosts: core.hosts, running: core.start.running, way: core.opening, pinned: pinned, act: actions)
            .watching(core, .start)
            .background {
                if let ws { TabSheets(app: state, sheet: sheet, ws: ws, hosts: core.hosts, front: nil, show: { sheet = $0 }) }
            }
            .task(id: Gone(workspace: ws == nil, opening: core.opening == nil)) {
                // Closed, here or on another device. The next one may be on its way.
                try? await Task.sleep(for: .milliseconds(600))
                if Task.isCancelled { return }
                if core.workspace == nil && core.opening == nil && state.top == .workspace { state.back() }
            }
            // What runs there without a tab shows up too.
            .task(id: ws?.uid) {
                if let all = core.workspace?.hosts {
                    state.run({ [core] in all.forEach { core.app.refresh(id: $0.hostId) } }, failed: { _ in })
                }
                core.reread(.workspaces)
            }
    }

    /// Change the workspace, and then see it in the terminal.
    private func there(_ action: WorkspaceAction) {
        state.run({ [core = state.core] in
            try core.app.act(action: action)
            core.reread(.workspaces)
        }, done: { state.go(.terminal) })
    }

    private var actions: WorkspaceActions {
        let core = state.core
        let ws = core.workspace
        return WorkspaceActions(
            back: { state.back() },
            // Where nothing is connected, that's the first thing to do, and it may need the user.
            tab: { tab in
                if core.hosts.of(tab.hostId)?.phase == .connected {
                    there(.selectTab(tab: tab.id))
                } else {
                    state.open(.session(host: tab.hostId, session: tab.focused))
                }
            },
            options: { sheet = .tab($0.id) },
            new: { there(.newTab(host: $0.host.id)) },
            reattach: { there(.reattach(tab: $0.id)) },
            end: { state.act(.endDetached(tab: $0.id)) },
            session: { state.open(.session(host: $0.hostId, session: $0.session)) },
            add: { state.open(.addHost(host: $0.host.id)) },
            host: { state.go(.host($0.host.id)) },
            connect: { elsewhere in
                if let id = elsewhere.hostId {
                    state.run({ [core] in core.app.connect(id: id) })
                } else {
                    state.go(.addHost)
                }
            },
            switch: { state.finder = .workspaces },
            rename: { if let ws { state.asking = .rename(uid: ws.uid, name: ws.name) } },
            pin: {
                if let uid = ws?.uid {
                    state.run({ [core] in core.change { $0.pinned = $0.pinned == uid ? nil : uid } })
                }
            },
            close: { if let ws { state.asking = .close(uid: ws.uid, name: ws.name) } }
        )
    }
}

/// From this many on, looking for one takes longer than typing a part of its name.
private let MANY = 7

struct WorkspacePage: View {
    private let ws: WorkspaceView?
    private let hosts: [HostView]
    /// What runs without being in a tab.
    private let running: [RunningCard]
    private let way: Opening?
    private let pinned: Bool
    private let act: WorkspaceActions
    @State private var query: String

    init(ws: WorkspaceView?, hosts: [HostView], running: [RunningCard], way: Opening? = nil, pinned: Bool = false, act: WorkspaceActions = WorkspaceActions(), look: String = "") {
        self.ws = ws
        self.hosts = hosts
        self.running = running
        self.way = way
        self.pinned = pinned
        self.act = act
        _query = State(initialValue: look)
    }

    /// The hosts the workspace is on.
    private var inside: [String] { ws?.hosts.map(\.hostId) ?? [] }

    private var loose: [RunningCard] { running.filter { $0.workspace == nil && inside.contains($0.hostId) } }

    private var many: Bool {
        guard let ws else { return false }
        return ws.tabs.count + ws.detached.count + loose.count >= MANY
    }

    var body: some View {
        Page(ws?.name ?? "", onBack: act.back) {
            if let error = way?.error { NoticeCard(goatty.dangerTone, "That didn't work", error, icon: .circleX) }
            if let ws {
                content(ws)
            } else if way?.error == nil {
                Spinner().frame(maxWidth: .infinity).padding(48)
            }
        }
        .sign { if let ws { Monogram(uid: ws.uid, name: ws.name, size: 32) } }
        .actions { if ws != nil { WorkspaceMore(pinned: pinned, act: act) } }
        .top(many) { FilterField($query, "Find a tab") }
    }

    // ---- what's in it ----

    /// What's left of the lists once something is looked for.
    private struct Lists {
        var wanted = ""
        var names: [UInt64: String] = [:]
        var tabs: [TabView_] = []
        var detached: [TabView_] = []
        var others: [RunningCard] = []
    }

    private func lists(_ ws: WorkspaceView) -> Lists {
        var all = Lists()
        all.wanted = many ? query.trimmingCharacters(in: .whitespacesAndNewlines) : ""
        for (tab, name) in zip(ws.tabs, tabNames(ws.tabs)) { all.names[tab.id] = name }
        let names = all.names
        all.tabs = fitting(ws.tabs, all.wanted) { tab in [names[tab.id]] + words(tab) }
        all.detached = fitting(ws.detached, all.wanted) { tab in [tab.label] + words(tab) }
        all.others = fitting(loose, all.wanted) { card in [card.label, card.process, card.cwd] }
        return all
    }

    private func fitting<T>(_ all: [T], _ wanted: String, _ labels: (T) -> [String?]) -> [T] {
        if wanted.isEmpty { return all }
        let texts = all.map { one in
            labels(one).compactMap { $0 }.filter { !$0.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }.joined(separator: "\n")
        }
        let hits = Set(search(query: wanted, labels: texts).map { Int($0.index) })
        return all.enumerated().filter { hits.contains($0.offset) }.map { $0.element }
    }

    private func words(_ tab: TabView_) -> [String?] {
        var said: [String?] = []
        for pane in tab.panes { said += [pane.title, pane.process, pane.cwd, pane.report?.app] }
        said.append(host(tab.hostId).map { hosts.nameOf($0.host) })
        said.append(tab.report?.words())
        return said
    }

    private func host(_ id: String) -> HostView? { hosts.of(id) }

    /// Found: next time it's another one.
    private func found(_ go: () -> Void) {
        query = ""
        go()
    }

    @ViewBuilder private func content(_ ws: WorkspaceView) -> some View {
        let shown = lists(ws)
        ForEach(ws.hosts, id: \.hostId) { part in
            section(ws, part.hostId, shown)
        }
        if shown.wanted.isEmpty {
            ForEach(ws.elsewhere, id: \.self) { e in
                RowGroup { elsewhere(e) }
            }
        }
        if !shown.detached.isEmpty { detached(ws, shown.detached) }
        if !shown.others.isEmpty { others(ws, shown.others) }
        if shown.wanted.isEmpty {
            free(ws)
        } else if shown.tabs.isEmpty && shown.detached.isEmpty && shown.others.isEmpty {
            Text("Nothing found").style(.bodyLarge, goatty.muted.c).padding(8)
        }
    }

    /// The tabs of one host.
    @ViewBuilder private func section(_ ws: WorkspaceView, _ hostId: String, _ lists: Lists) -> some View {
        let on = lists.tabs.filter { $0.hostId == hostId }
        if !on.isEmpty || lists.wanted.isEmpty {
            if let h = host(hostId) { WorkspaceHostTitle(h: h, hosts: hosts, act: act) }
            RowGroup {
                ForEach(on) { tab in
                    row(tab, lists.names[tab.id] ?? tab.label, on: tab.id == ws.active)
                }
            }
        }
    }

    private func row(_ tab: TabView_, _ name: String, on: Bool) -> some View {
        tabItem(tab, name, on: on, host: nil, onOptions: { act.options(tab) }, onClick: { found { act.tab(tab) } })
            .controls {
                if tab.report == nil, let mark = tab.mark { Dot(mark.color(), size: 8) }
                IconAction(.ellipsis, "Options for \(name)") { act.options(tab) }
            }
    }

    private func tabItem(_ tab: TabView_, _ name: String, on: Bool, host: HostView?, onOptions: (() -> Void)?, onClick: @escaping () -> Void) -> Item {
        Item(name, on: on, onLongClick: onOptions, onClick: onClick)
            .leading { ProgramTile(icon: tab.front?.icon ?? .terminal) }
            .below { below(tab, host) }
    }

    private func below(_ tab: TabView_, _ host: HostView?) -> some View {
        let cwd = tab.front?.cwd
        return VStack(alignment: .leading, spacing: 3) {
            ReportLine(report: tab.report)
            if let host {
                Place(host: host, hosts: hosts, folder: cwd)
            } else if cwd != nil || tab.panes.count > 1 {
                Facts {
                    if let cwd { Fact(.folderOpen, shortPath(cwd), path: true) }
                    if tab.panes.count > 1 { Fact(.columns2, "\(tab.panes.count) panes", whole: true) }
                }
            }
        }
    }

    private func elsewhere(_ e: Elsewhere) -> some View {
        let h = e.hostId.flatMap { host($0) }
        let name = h.map { hosts.nameOf($0.host) } ?? e.label
        return Item(name, h == nil ? "Has tabs too, but isn't among your hosts" : "Has tabs too", onClick: { act.connect(e) })
            .leading {
                if let h { HostTile(host: h) } else { Glyph(.server) }
            }
            .trailing {
                if h?.busy == true { Spinner() } else { Glyph(h == nil ? .plus : .plug, size: 20) }
            }
    }

    @ViewBuilder private func detached(_ ws: WorkspaceView, _ tabs: [TabView_]) -> some View {
        SectionTitle("Detached")
        RowGroup {
            ForEach(tabs) { tab in
                tabItem(tab, tab.label, on: false, host: ws.hosts.count > 1 ? host(tab.hostId) : nil, onOptions: nil, onClick: { found { act.reattach(tab) } })
                    .controls { IconAction(.x, "End \(tab.label)") { act.end(tab) } }
            }
        }
    }

    @ViewBuilder private func others(_ ws: WorkspaceView, _ cards: [RunningCard]) -> some View {
        SectionTitle("In no tab")
        RowGroup {
            ForEach(cards, id: \.spot) { card in
                Item(card.label, onClick: { found { act.session(card) } })
                    .leading { ProgramTile(icon: card.icon) }
                    .below { Place(host: ws.hosts.count > 1 ? host(card.hostId) : nil, hosts: hosts, folder: card.cwd, since: card.created) }
            }
        }
    }

    /// The hosts that could get a first tab.
    @ViewBuilder private func free(_ ws: WorkspaceView) -> some View {
        let taken = inside + ws.elsewhere.compactMap(\.hostId)
        let rest = hosts.computers().filter { h in h.host.id != DEMO && !hosts.ways(h.host.id).contains { taken.contains($0.host.id) } }
        if !rest.isEmpty {
            SectionTitle("New tab on another host")
            RowGroup {
                ForEach(rest) { h in
                    Item(hosts.nameOf(h.host), onClick: { act.add(h) })
                        .leading { HostTile(host: h) }
                        .trailing {
                            if h.busy { Spinner() } else { Glyph(h.phase == .connected ? .plus : .plug, size: 20) }
                        }
                }
            }
        }
    }
}

private extension RunningCard {
    /// Which one it is, however its title changes.
    var spot: String { "\(hostId) \(session)" }
}

/// What can be done with the workspace as a whole.
private struct WorkspaceMore: View {
    let pinned: Bool
    let act: WorkspaceActions
    @State private var open = false

    var body: some View {
        IconAction(.ellipsis, "Workspace options") { open = true }
            .dropdown($open) {
                MenuItem("Switch workspace", .arrowLeftRight, onClick: act.switch)
                MenuItem(pinned ? "Don't open at the start" : "Open at the start", .bookmark, onClick: act.pin)
                MenuItem("Rename", .tag, onClick: act.rename)
                MenuItem("Close", .x, danger: true, onClick: act.close)
            }
    }
}

/// The host the tabs below it are on, and what it needs.
private struct WorkspaceHostTitle: View {
    let h: HostView
    let hosts: [HostView]
    let act: WorkspaceActions

    var body: some View {
        let name = hosts.nameOf(h.host)
        HStack(spacing: 10) {
            HostTile(host: h, size: 26, state: false)
            Text(name).style(.titleSmall, goatty.text.c).lineLimit(1)
                .frame(maxWidth: .infinity, alignment: .leading).accessibilityAddTraits(.isHeader)
            if h.phase == .connected {
                IconAction(.plus, "New tab on \(name)", tint: goatty.accentText.c) { act.new(h) }
            } else {
                Text(h.words()).style(.bodyMedium, goatty.muted.c).lineLimit(1)
                if h.busy {
                    Spinner(size: 16).padding(.trailing, 12)
                } else {
                    IconAction(.plug, "Show \(name)") { act.host(h) }
                }
            }
        }
        .padding(.leading, 4).padding(.top, 4).frame(minHeight: 40)
    }
}
