import SwiftUI

/// What the start screen leads to.
struct HomeActions {
    var workspace: (WorkspaceCard) -> Void = { _ in }
    /// Right into the tab it was left at.
    var lastTab: (WorkspaceCard) -> Void = { _ in }
    var pin: (WorkspaceCard) -> Void = { _ in }
    var rename: (WorkspaceCard) -> Void = { _ in }
    var close: (WorkspaceCard) -> Void = { _ in }
    var newWorkspace: () -> Void = {}
    var agent: (AgentCard) -> Void = { _ in }
    var running: (RunningCard) -> Void = { _ in }
    var shell: (HostView) -> Void = { _ in }
    var host: (HostView) -> Void = { _ in }
    var add: () -> Void = {}
    var scan: () -> Void = {}
    var lookAround: (() -> Void)?
    var search: () -> Void = {}
    var notices: () -> Void = {}
}

/// Contacted without being asked: only those used lately, and only a few.
private let QUIET_HOSTS = 4
private let QUIET_DAYS: Int64 = 7

/// Where the app starts: back into what's there, or into something new.
struct HomeScreen: View {
    let state: AppState
    @Environment(\.onTop) private var onTop

    init(state: AppState) { self.state = state }

    private struct Look: Equatable {
        let network: NetworkState?
        let locked: Bool
        let onTop: Bool
    }

    var body: some View {
        HomePage(hosts: state.core.hosts, start: state.core.start, pinned: state.core.settings.pinned, notices: state.core.notices.count, act: actions)
            .watching(state.core, .start)
            .onChange(of: onTop, initial: true) {
                if onTop { state.run { [core = state.core] in core.reread(.workspaces) } }
            }
            // Look what's going on where it costs little: a login that needs no question.
            .onChange(of: Look(network: state.core.network, locked: state.lock.locked, onTop: onTop), initial: true) { look() }
    }

    private func look() {
        guard onTop, !state.lock.locked, let net = state.core.network, net.online else { return }
        let since = Int64(Date().timeIntervalSince1970) - QUIET_DAYS * 86_400
        let all = state.core.hosts
        let quiet = all.recent().filter { h in
            let asksNothing = all.ways(h.host.id).contains { $0.host.key != nil || $0.host.hasPassword || $0.host.way == .tailscale }
            return h.phase == .idle && asksNothing && Int64(clamping: all.lastUsed(h)) > since && !state.left.contains(h.host.id)
        }
        let most = net.cellular || net.metered ? 1 : QUIET_HOSTS
        let ids: [String] = quiet.prefix(most).map { $0.host.id }
        if ids.isEmpty { return }
        state.run { [core = state.core] in
            for id in ids { core.app.connectQuietly(id: id) }
        }
    }

    private var actions: HomeActions {
        var act = HomeActions()
        act.workspace = { state.look($0.uid) }
        act.lastTab = { state.open(.workspace(uid: $0.uid, tab: nil)) }
        act.pin = { pin($0) }
        act.rename = { state.asking = .rename(uid: $0.uid, name: $0.name) }
        act.close = { state.asking = .close(uid: $0.uid, name: $0.name) }
        act.newWorkspace = { state.asking = .newWorkspace(host: nil) }
        act.agent = { state.open(.session(host: $0.hostId, session: $0.session)) }
        act.running = { state.open(.session(host: $0.hostId, session: $0.session)) }
        act.shell = { state.open(.shell(host: $0.host.id, cwd: nil)) }
        act.host = { state.go(.host($0.host.id)) }
        act.add = { state.go(.addHost) }
        act.scan = { state.go(.scan) }
        #if DEBUG
        act.lookAround = { state.lookAround() }
        #endif
        act.search = { state.finder = .everything }
        act.notices = { state.go(.notices) }
        return act
    }

    private func pin(_ w: WorkspaceCard) {
        let uid = w.uid
        state.run { [core = state.core] in
            core.change { $0.pinned = $0.pinned == uid ? nil : uid }
        }
    }
}

/// New ones go to the end, so nothing moves under a finger.
private final class Steady {
    private var order: [String] = []

    func sorted<T>(_ all: [T], by key: (T) -> String) -> [T] {
        let keys = all.map(key)
        let there = Set(keys)
        order.removeAll { !there.contains($0) }
        let known = Set(order)
        order += keys.filter { !known.contains($0) }
        let places = Dictionary(order.enumerated().map { ($0.element, $0.offset) }, uniquingKeysWith: { first, _ in first })
        return all.sorted { (places[key($0)] ?? 0) < (places[key($1)] ?? 0) }
    }
}

private final class Orders {
    let agents = Steady()
    let workspaces = Steady()
    let running = Steady()
    let hosts = Steady()
}

private extension AgentCard {
    var homeKey: String { "\(hostId) \(session)" }
}

private extension RunningCard {
    var homeKey: String { "\(hostId) \(session)" }
}

struct HomePage: View {
    let hosts: [HostView]
    let start: StartView
    let pinned: String?
    let notices: Int
    let act: HomeActions
    @State private var order = Orders()

    init(hosts: [HostView], start: StartView, pinned: String? = nil, notices: Int = 0, act: HomeActions = HomeActions()) {
        self.hosts = hosts
        self.start = start
        self.pinned = pinned
        self.notices = notices
        self.act = act
    }

    var body: some View {
        Page("goatty", big: true) {
            if hosts.isEmpty {
                Welcome(onScan: act.scan, onAdd: act.add, onLookAround: act.lookAround)
            } else {
                demo
                agents
                workspaces
                running
                shells
            }
        }
        .brand { Brand() }
        .actions {
            if !hosts.isEmpty {
                if notices > 0 { IconAction(.bell, "Recent notifications", action: act.notices) }
                IconAction(.search, "Search everything", action: act.search)
            }
        }
    }

    private func on(_ id: String) -> HostView? { hosts.of(id) }

    @ViewBuilder private var demo: some View {
        if hosts.allSatisfy({ $0.host.id == DEMO }) {
            NoticeCard(goatty.accentTone, "Now with your own", "Any computer you reach over SSH.", icon: .server) {
                PrimaryButton("Add a host", .plus, action: act.add)
            }
        }
    }

    @ViewBuilder private var agents: some View {
        let all = order.agents.sorted(start.agents, by: { $0.homeKey })
        agentGroup("Needs you", all.filter { $0.report?.state == .blocked })
        agentGroup("Agents", all.filter { $0.report?.state != .blocked })
    }

    @ViewBuilder private func agentGroup(_ title: String, _ agents: [AgentCard]) -> some View {
        if !agents.isEmpty {
            SectionTitle(title)
            RowGroup {
                ForEach(agents, id: \.homeKey) { agentRow($0) }
            }
        }
    }

    private func agentRow(_ a: AgentCard) -> some View {
        Item(a.label, onClick: { act.agent(a) })
            .leading { ProgramTile(icon: a.icon) }
            .below {
                VStack(alignment: .leading, spacing: 3) {
                    ReportLine(report: a.report)
                    Place(host: on(a.hostId), hosts: hosts, folder: a.cwd)
                }
            }
    }

    @ViewBuilder private var workspaces: some View {
        if !start.workspaces.isEmpty {
            SectionTitle("Workspaces") {
                IconAction(.plus, "New workspace", tint: goatty.accentText.c, action: act.newWorkspace)
            }
            RowGroup {
                ForEach(order.workspaces.sorted(start.workspaces, by: { $0.uid })) { w in
                    WorkspaceRow(w: w, hosts: hosts, pinned: w.uid == pinned, act: act)
                }
            }
        }
    }

    @ViewBuilder private var running: some View {
        let all = order.running.sorted(start.running, by: { $0.homeKey })
        if !all.isEmpty {
            SectionTitle("Still running")
            RowGroup {
                ForEach(all, id: \.homeKey) { runningRow($0) }
            }
        }
    }

    private func runningRow(_ r: RunningCard) -> some View {
        Item(r.label, onClick: { act.running(r) })
            .leading { ProgramTile(icon: r.icon) }
            .below { Place(host: on(r.hostId), hosts: hosts, folder: r.cwd, since: r.created) }
    }

    @ViewBuilder private var shells: some View {
        let recent = hosts.recent()
        SectionTitle("New shell")
        RowGroup {
            ForEach(order.hosts.sorted(recent, by: { $0.host.id })) { shellRow($0) }
        }
    }

    private func shellRow(_ h: HostView) -> some View {
        Item(hosts.nameOf(h.host), h.phase != .connected ? h.words() : nil, onLongClick: { act.host(h) }, onClick: { act.shell(h) })
            .leading { HostTile(host: h) }
            .trailing {
                if h.busy {
                    Spinner()
                } else {
                    Glyph(h.phase == .connected ? .plus : .plug, size: 20)
                }
            }
    }
}

/// A workspace: its sign and its name first, then what's in it.
private struct WorkspaceRow: View {
    let w: WorkspaceCard
    let hosts: [HostView]
    let pinned: Bool
    let act: HomeActions
    @State private var menu = false
    @State private var pressed = false

    private var on: [HostView] {
        w.hosts.compactMap { h in hosts.of(h.hostId) }
    }

    private var used: String {
        let tabs = w.tabs == 1 ? "1 tab" : "\(w.tabs) tabs"
        return w.lastUsed > 0 ? "\(tabs), \(ago(w.lastUsed))" : tabs
    }

    private var spoken: String {
        var parts = [w.name]
        if pinned { parts.append("Opens at the start") }
        parts += on.map { hosts.nameOf($0.host) }
        parts.append(used)
        return parts.joined(separator: ", ")
    }

    var body: some View {
        HStack(spacing: 14) {
            HStack(spacing: 14) {
                Monogram(uid: w.uid, name: w.name, size: 48)
                what
            }
            // The tap is the background's, and so is what's read aloud.
            .allowsHitTesting(false).accessibilityHidden(true)
            more
        }
        .padding(.leading, 14).padding(.trailing, 4).padding(.vertical, 12).frame(minHeight: 76)
        .background { tap }
    }

    private var what: some View {
        VStack(alignment: .leading, spacing: 4) {
            HStack(spacing: 8) {
                Text(w.name).style(.titleLarge, goatty.text.c).lineLimit(1)
                if pinned { Glyph(.bookmark, "Opens at the start", size: 15, tint: goatty.accentText.c) }
            }
            HStack(spacing: 12) {
                // Two names fit next to each other on a phone, the rest is a number.
                ForEach(on.prefix(2)) { h in Fact(h.icon(), hosts.nameOf(h.host), tint: h.color.c) }
                if on.count > 2 { Told(text: "+\(on.count - 2)") }
            }
            Text(used).style(.bodySmall, goatty.faint.c).lineLimit(1)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var tap: some View {
        Color.clear.tile(pressed: pressed).contentShape(.rect)
            .onTapGesture { act.workspace(w) }
            .onLongPressGesture(minimumDuration: 0.4, maximumDistance: 10) {
                UIImpactFeedbackGenerator(style: .medium).impactOccurred()
                menu = true
            } onPressingChanged: { pressed = $0 }
            .hoverEffect(.highlight)
            .accessibilityElement().accessibilityLabel(spoken).accessibilityAddTraits(.isButton)
            .accessibilityAction { act.workspace(w) }
            .accessibilityAction(named: "More") { menu = true }
    }

    private var more: some View {
        IconAction(.ellipsis, "Options for \(w.name)") { menu = true }
            .dropdown($menu) {
                MenuItem("Go to its last tab", .squareTerminal) { act.lastTab(w) }
                MenuItem(pinned ? "Don't open at the start" : "Open at the start", .bookmark) { act.pin(w) }
                MenuItem("Rename", .tag) { act.rename(w) }
                MenuItem("Close", .x, danger: true) { act.close(w) }
            }
    }
}

private struct Told: View {
    let text: String

    var body: some View { Text(text).style(.bodyMedium, goatty.muted.c).lineLimit(1) }
}

struct Welcome: View {
    let onScan: () -> Void
    let onAdd: () -> Void
    var onLookAround: (() -> Void)?
    @Environment(\.window) private var window

    var body: some View {
        // On its side a phone has no height to spare, and the buttons are what matters.
        let low = window.low
        VStack(spacing: 12) {
            if !low {
                Logo(size: 112)
                Color.clear.frame(height: 4)
            }
            Text("Your terminals, still running").style(.headlineMedium, goatty.text.c).multilineTextAlignment(.center)
            Text("In goatty on your computer, open the settings, go to Network and choose Pair a phone. Then scan the code.")
                .style(.bodyLarge, goatty.muted.c).multilineTextAlignment(.center).fixedSize(horizontal: false, vertical: true)
            Color.clear.frame(height: 12)
            if low {
                HStack(spacing: 12) { buttons }
            } else {
                VStack(spacing: 12) { buttons }
            }
        }
        .frame(maxWidth: .infinity).padding(.vertical, low ? 12 : 48).padding(.horizontal, 12)
    }

    @ViewBuilder private var buttons: some View {
        PrimaryButton("Scan a code", .scanQrCode, wide: true, action: onScan)
        QuietButton("Add a host", .plus, wide: true, action: onAdd)
        if let onLookAround { QuietButton("Look around first", .play, wide: true, action: onLookAround) }
    }
}
