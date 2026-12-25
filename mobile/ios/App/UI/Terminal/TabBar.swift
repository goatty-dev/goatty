import SwiftUI

/// What the tabs lead to; empty in pictures.
struct BarActions {
    /// All of them on a page.
    var all: () -> Void = {}
    var `switch`: () -> Void = {}
    var select: (TabView_) -> Void = { _ in }
    var options: (TabView_) -> Void = { _ in }
    var new: () -> Void = {}
    var panes: () -> Void = {}
    var menu: () -> Void = {}
    var connect: (Elsewhere) -> Void = { _ in }
    var fold: (String) -> Void = { _ in }
}

@MainActor func barActions(_ state: AppState, _ term: TerminalState) -> BarActions {
    BarActions(
        all: { state.toWorkspace() },
        switch: { state.finder = .workspaces },
        select: { state.act(.selectTab(tab: $0.id)) },
        options: { term.sheet = .tab($0.id) },
        new: { state.act(.newTab(host: nil)) },
        panes: { term.sheet = .panes },
        menu: { term.sheet = .menu },
        connect: { e in
            if let id = e.hostId {
                state.run({ [core = state.core] in core.app.connect(id: id) })
            } else {
                state.go(.addHost)
            }
        },
        fold: { host in
            if term.folded.remove(host) == nil { term.folded.insert(host) }
        }
    )
}

/// A row of the bar: a host's sign, one of its tabs, or a host that isn't connected.
private enum BarPiece: Identifiable {
    case sign(host: String, tabs: Int, folded: Bool)
    case of(TabView_, name: String)
    case away(Elsewhere)

    var id: String {
        switch self {
        case .sign(let host, _, _): "sign \(host)"
        case .of(let tab, _): keyOf(tab.id)
        case .away(let e): "away \(e.label)"
        }
    }
}

private func keyOf(_ tab: UInt64) -> String { "tab \(tab)" }

@MainActor private func pieces(_ ws: WorkspaceView, _ folded: [String]) -> [BarPiece] {
    var names: [UInt64: String] = [:]
    for (tab, name) in zip(ws.tabs, tabNames(ws.tabs)) { names[tab.id] = name }
    var hosts: [String] = []
    var byHost: [String: [TabView_]] = [:]
    for tab in ws.tabs {
        if byHost[tab.hostId] == nil { hosts.append(tab.hostId) }
        byHost[tab.hostId, default: []].append(tab)
    }
    // One host needs no sign.
    let signs = hosts.count > 1
    var all: [BarPiece] = []
    for host in hosts {
        let tabs = byHost[host] ?? []
        let away = signs && folded.contains(host)
        if signs { all.append(.sign(host: host, tabs: tabs.count, folded: away)) }
        // The one in front stays, or nobody knows where they are.
        for tab in tabs where !away || tab.id == ws.active {
            all.append(.of(tab, name: names[tab.id] ?? tab.label))
        }
    }
    all += ws.elsewhere.map { BarPiece.away($0) }
    return all
}

/// The workspace's tabs, over the terminal.
struct TabBar: View {
    let ws: WorkspaceView
    let active: UInt64
    let hosts: [HostView]
    let settings: Settings
    let folded: [String]
    let window: Window
    let splitMap: Bool
    var act = BarActions()
    var pager: Pager?

    var body: some View {
        let slim = window.low || settings.tabLook == .compact
        let high: CGFloat = slim ? 30 : 34
        let several = ws.tabs.first { $0.id == active }?.panes.count ?? 0
        // Everything in this row is as high as a tab.
        HStack(spacing: 0) {
            TabHome(ws: ws, act: act, high: high)
            TabRow(ws: ws, active: active, hosts: hosts, settings: settings, all: pieces(ws, folded), act: act, pager: pager, high: high)
                .padding(.horizontal, 6)
            if splitMap && several > 1 { BarButton(icon: .columns2, label: "\(several) panes", high: high, tint: goatty.accentText.c, onClick: act.panes) }
            BarButton(icon: .plus, label: "New tab", high: high, onClick: act.new)
            BarButton(icon: .ellipsis, label: "Terminal menu", high: high, onClick: act.menu)
        }
        .frame(height: slim ? 36 : 44)
        .padding(.leading, 8).padding(.trailing, 4)
    }
}

/// The tabs side by side, which scroll when there are many.
private struct TabRow: View {
    let ws: WorkspaceView
    let active: UInt64
    let hosts: [HostView]
    let settings: Settings
    let all: [BarPiece]
    let act: BarActions
    let pager: Pager?
    let high: CGFloat

    /// Where the row's content lies in what's seen of it.
    @State private var content = CGRect.zero
    @State private var width: CGFloat = 0

    private struct Look: Equatable {
        let front: UInt64
        let count: Int
    }

    var body: some View {
        let front = pager?.front?.tab ?? active
        ScrollViewReader { proxy in
            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 4) {
                    ForEach(all) { piece in
                        TabCapped(width: 200) { view(piece, front) }.id(piece.id)
                    }
                }
                .backgroundPreferenceValue(TabSpots.self) { spots in
                    TabGlide(spots: spots, pager: pager, active: active, tabs: ws.tabs, hosts: hosts, upright: false)
                }
                .background {
                    GeometryReader { g in
                        let at = g.frame(in: .named("tabs"))
                        Color.clear.onAppear { content = at }.onChange(of: at) { content = at }
                    }
                }
                .frame(maxHeight: .infinity)
            }
            .coordinateSpace(name: "tabs")
            .measure { width = $0.width }
            .mask { fades }
            // Moves the list as little as it takes to see the tab in front.
            .onChange(of: Look(front: front, count: all.count), initial: true) {
                DispatchQueue.main.async { withAnimation { proxy.scrollTo(keyOf(front)) } }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    /// Where more tabs are, those at the edge fade instead of being cut.
    private var fades: some View {
        HStack(spacing: 0) {
            LinearGradient(colors: [.clear, .black], startPoint: .leading, endPoint: .trailing).frame(width: content.minX < -0.5 ? 18 : 0)
            Rectangle().fill(.black)
            LinearGradient(colors: [.black, .clear], startPoint: .leading, endPoint: .trailing).frame(width: content.maxX > width + 0.5 ? 18 : 0)
        }
    }

    @ViewBuilder private func view(_ piece: BarPiece, _ front: UInt64) -> some View {
        switch piece {
        case .sign(let host, let tabs, let folded):
            TabSign(host: host, tabs: tabs, folded: folded, hosts: hosts, act: act).frame(height: high)
        case .away(let e):
            TabAway(e: e, hosts: hosts, act: act).frame(height: high)
        case .of(let tab, let name):
            BarTab(tab: tab, name: name, on: tab.id == front, hosts: hosts, settings: settings, act: act, high: high)
        }
    }
}

/// As wide as what's in it, but no wider than `width`: a longer name is cut.
private struct TabCapped: Layout {
    let width: CGFloat

    func sizeThatFits(proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) -> CGSize {
        guard let view = subviews.first else { return .zero }
        return view.sizeThatFits(ProposedViewSize(width: min(proposal.width ?? width, width), height: proposal.height))
    }

    func placeSubviews(in bounds: CGRect, proposal: ProposedViewSize, subviews: Subviews, cache: inout ()) {
        subviews.first?.place(at: bounds.origin, proposal: ProposedViewSize(bounds.size))
    }
}

/// Where each tab is, for what marks the one in front.
private struct TabSpots: PreferenceKey {
    static let defaultValue: [UInt64: Anchor<CGRect>] = [:]
    static func reduce(value: inout [UInt64: Anchor<CGRect>], nextValue: () -> [UInt64: Anchor<CGRect>]) {
        value.merge(nextValue()) { $1 }
    }
}

/// What marks the tab in front, behind the tabs: it goes from one to the next
/// along with the pages under it.
private struct TabGlide: View {
    let spots: [UInt64: Anchor<CGRect>]
    let pager: Pager?
    let active: UInt64
    let tabs: [TabView_]
    let hosts: [HostView]
    let upright: Bool
    var wide: CGFloat?

    var body: some View {
        GeometryReader { g in
            let front = pager?.front?.tab ?? active
            let beside = pager?.beside?.tab ?? front
            let part = CGFloat(pager?.part ?? 0)
            if let at = place(g, front, beside, part) {
                mark(front, beside, Double(part))
                    .frame(width: at.width, height: at.height)
                    .offset(x: at.minX, y: at.minY)
            }
        }
    }

    private func place(_ g: GeometryProxy, _ front: UInt64, _ beside: UInt64, _ part: CGFloat) -> CGRect? {
        let a: CGRect? = spots[front].map { g[$0] }
        let b: CGRect? = spots[beside].map { g[$0] }
        // A folded away tab has no place.
        if a == nil && part == 0 { return nil }
        guard let from = a ?? b, let to = b ?? a else { return nil }
        let mix = { (x: CGFloat, y: CGFloat) in x + (y - x) * part }
        var at = CGRect(x: mix(from.minX, to.minX), y: mix(from.minY, to.minY), width: mix(from.width, to.width), height: mix(from.height, to.height))
        if let wide {
            at.origin.x = (g.size.width - wide) / 2
            at.size.width = wide
        } else if upright {
            at.origin.x = 0
            at.size.width = g.size.width
        }
        return at
    }

    private func color(_ tab: UInt64) -> UInt32? {
        guard let t = tabs.first(where: { $0.id == tab }) else { return nil }
        return hosts.first { $0.host.id == t.hostId }?.color
    }

    private func mark(_ front: UInt64, _ beside: UInt64, _ part: Double) -> some View {
        let line: UInt32? = color(front).map { lerp($0, color(beside) ?? $0, part) }
        return Rectangle().fill(goatty.control.c)
            .overlay(alignment: .top) { if let line { line.c.frame(height: 2) } }
            .clipShape(.round(Round.small))
    }
}

/// A tap, and something else when it's held.
private struct TabTouch: ViewModifier {
    let label: String
    var value = ""
    var on = false
    let holding: String
    let onTap: () -> Void
    let onHold: () -> Void
    @State private var pressed = false

    func body(content: Content) -> some View {
        content
            .background(goatty.text.c.opacity(pressed ? 0.09 : 0), in: .round(Round.small))
            .contentShape(.rect)
            .onTapGesture { onTap() }
            .onLongPressGesture(minimumDuration: 0.4, maximumDistance: 10) {
                UIImpactFeedbackGenerator(style: .medium).impactOccurred()
                onHold()
            } onPressingChanged: { pressed = $0 }
            .hoverEffect(.highlight)
            .accessibilityElement(children: .ignore).accessibilityLabel(label).accessibilityValue(value)
            .accessibilityAddTraits(on ? [.isButton, .isSelected] : .isButton)
            .accessibilityAction { onTap() }
            .accessibilityAction(named: Text(holding)) { onHold() }
    }
}

/// The workspace: leads to all its tabs; held, to another workspace.
private struct TabHome: View {
    let ws: WorkspaceView
    let act: BarActions
    let high: CGFloat
    var named = false

    var body: some View {
        let unsaved = ws.saved ? "" : ", not saved on its host yet"
        HStack(spacing: 10) {
            Monogram(uid: ws.uid, name: ws.name, size: high)
                .overlay(alignment: .topTrailing) { if !ws.saved { Dot(goatty.warning.c, size: 6).padding(3) } }
            if named { Text(ws.name).style(.titleSmall, goatty.text.c).lineLimit(1) }
        }
        .padding(.trailing, named ? 10 : 0).frame(height: high)
        // The whole height of the bar takes the finger.
        .frame(maxWidth: named ? .infinity : nil, maxHeight: .infinity, alignment: .leading)
        .modifier(TabTouch(label: "Workspace \(ws.name)" + unsaved, holding: "Switch workspace", onTap: act.all, onHold: act.switch))
    }
}

/// A button as high as the tabs next to it.
private struct BarButton: View {
    let icon: Icon
    let label: String
    let high: CGFloat
    var tint: Color?
    let onClick: () -> Void

    var body: some View {
        Button(action: onClick) {
            Glyph(icon, size: 20, tint: tint ?? goatty.muted.c)
                .frame(width: high + 6).frame(maxHeight: .infinity).contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: Round.small)).accessibilityLabel(label).hoverEffect(.highlight)
    }
}

private struct TabSign: View {
    let host: String
    let tabs: Int
    let folded: Bool
    let hosts: [HostView]
    let act: BarActions
    var wide = false

    var body: some View {
        let view = hosts.first { $0.host.id == host }
        let name = view.map { hosts.nameOf($0.host) } ?? "Unknown host"
        Button { act.fold(host) } label: {
            HStack(spacing: 6) {
                Glyph(.server, size: 13, tint: view?.color.c ?? goatty.faint.c)
                Text(name).style(.labelMedium, goatty.muted.c).lineLimit(1)
                if folded { Text("\(tabs)").style(.labelMedium, goatty.faint.c) }
                if view?.busy == true { Spinner(size: 10) }
            }
            .padding(.horizontal, 8)
            .frame(maxWidth: wide ? .infinity : nil, maxHeight: .infinity, alignment: .leading)
            .contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: Round.small)).accessibilityHint(folded ? "Show its tabs" : "Fold its tabs")
    }
}

/// A host the workspace also has tabs on.
private struct TabAway: View {
    let e: Elsewhere
    let hosts: [HostView]
    let act: BarActions
    var wide = false

    var body: some View {
        let view = hosts.first { $0.host.id == e.hostId }
        let name = view.map { hosts.nameOf($0.host) } ?? e.label
        Button { act.connect(e) } label: {
            HStack(spacing: 7) {
                if view?.busy == true { Spinner(size: 13) } else { Glyph(e.hostId == nil ? .plus : .plug, size: 14) }
                Text(name).style(.labelLarge, goatty.muted.c).lineLimit(1)
            }
            .padding(.horizontal, 10)
            .frame(maxWidth: wide ? .infinity : nil, maxHeight: .infinity, alignment: .leading)
            .contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: Round.small)).accessibilityHint(e.hostId == nil ? "Add this host" : "Connect")
    }
}

/// What's going on in a tab, for whoever can't see it.
private func going(_ tab: TabView_) -> String? { tab.report?.words() ?? tab.mark?.words() }

private struct BarTab: View {
    let tab: TabView_
    let name: String
    let on: Bool
    let hosts: [HostView]
    let settings: Settings
    let act: BarActions
    /// In a bar; nil: a row of the sidebar, which also says the folder.
    var high: CGFloat?

    var body: some View {
        let host = hosts.first { $0.host.id == tab.hostId }
        let away = host.map { $0.phase != .connected } ?? false
        let percent: UInt8? = tab.report?.state == .working ? tab.report?.percent : nil
        let color = away ? goatty.faint.c : on ? goatty.text.c : goatty.muted.c
        let cwd = high == nil ? tab.front?.cwd : nil
        HStack(spacing: 8) {
            if settings.tabIcons { ProgramMark(icon: tab.front?.icon ?? .terminal, size: 16, tint: on ? goatty.text.c : goatty.muted.c) }
            VStack(alignment: .leading, spacing: 0) {
                Text(name).style(.labelLarge, color).lineLimit(1)
                if let cwd { Text(shortPath(cwd)).style(.labelSmall, goatty.faint.c).lineLimit(1).truncationMode(.head) }
            }
            .frame(maxWidth: high == nil ? .infinity : nil, alignment: .leading)
            TabStateMark(tab: tab, on: on)
        }
        .padding(.horizontal, 10)
        .frame(minHeight: high ?? 46, maxHeight: high)
        .overlay(alignment: .bottomLeading) {
            if let percent {
                GeometryReader { g in
                    goatty.accent.c.frame(width: g.size.width * CGFloat(min(percent, 100)) / 100, height: 2)
                        .frame(maxHeight: .infinity, alignment: .bottom)
                }
                .allowsHitTesting(false)
            }
        }
        .clipShape(.round(Round.small))
        .anchorPreference(key: TabSpots.self, value: .bounds) { [tab.id: $0] }
        .modifier(TabTouch(
            label: name, value: going(tab) ?? "", on: on, holding: "Tab options",
            onTap: { if on { act.options(tab) } else { act.select(tab) } }, onHold: { act.options(tab) }
        ))
    }
}

/// One sign at most: what an agent does comes before what happened.
private struct TabStateMark: View {
    let tab: TabView_
    let on: Bool

    var body: some View {
        switch tab.report?.state {
        case .working?: Spinner(size: 11, color: goatty.accent.c)
        case .blocked?: Glyph(.hand, size: 14, tint: goatty.warning.c)
        case .error?: Glyph(.circleX, size: 14, tint: goatty.danger.c)
        case .done? where !on: Glyph(.circleCheck, size: 14, tint: goatty.success.c)
        default: happened
        }
    }

    @ViewBuilder private var happened: some View {
        if let mark = tab.mark, !on {
            if mark == .bell { Glyph(.bell, size: 13, tint: goatty.warning.c) } else { Dot(mark.color(), size: 7) }
        }
    }
}

/// The tabs next to the terminal, where there's room for them.
struct SideTabs: View {
    let ws: WorkspaceView
    let active: UInt64
    let hosts: [HostView]
    let settings: Settings
    let folded: [String]
    var act = BarActions()
    var pager: Pager?
    /// Fixed by the window's fold; nil: what the user dragged it to.
    var width: CGFloat?
    var collapsed = false
    var onWidth: (Float) -> Void = { _ in }
    var onCollapse: () -> Void = {}

    var body: some View {
        if collapsed {
            narrow
        } else {
            WideTabs(ws: ws, active: active, hosts: hosts, settings: settings, folded: folded, act: act, pager: pager, width: width, onWidth: onWidth, onCollapse: onCollapse)
        }
    }

    private var narrow: some View {
        VStack(spacing: 0) {
            TabHome(ws: ws, act: act, high: 34).frame(height: 48)
            IconAction(.panelLeftOpen, "Show the tabs", action: onCollapse)
            icons
            IconAction(.plus, "New tab", action: act.new)
            IconAction(.ellipsis, "Terminal menu", action: act.menu)
        }
        .frame(width: 52).frame(maxHeight: .infinity)
    }

    private var icons: some View {
        let front = pager?.front?.tab ?? active
        let names = tabNames(ws.tabs)
        return ScrollViewReader { proxy in
            ScrollView(.vertical, showsIndicators: false) {
                VStack(spacing: 4) {
                    ForEach(Array(ws.tabs.enumerated()), id: \.element.id) { i, t in
                        icon(t, names.indices.contains(i) ? names[i] : t.label, front).id(keyOf(t.id))
                    }
                }
                .frame(maxWidth: .infinity)
                .backgroundPreferenceValue(TabSpots.self) { spots in
                    TabGlide(spots: spots, pager: pager, active: active, tabs: ws.tabs, hosts: hosts, upright: true, wide: 40)
                }
            }
            .onChange(of: front) { withAnimation { proxy.scrollTo(keyOf(front)) } }
        }
        .frame(maxHeight: .infinity)
    }

    private func icon(_ t: TabView_, _ name: String, _ front: UInt64) -> some View {
        Button { act.select(t) } label: {
            ProgramMark(icon: t.front?.icon ?? .terminal, size: 20)
                .frame(width: 40, height: 40)
                .overlay(alignment: .bottomTrailing) { TabStateMark(tab: t, on: t.id == front).padding(2).background(goatty.sidebar.c, in: .circle) }
                .contentShape(.rect)
        }
        .buttonStyle(Pressed(radius: Round.small))
        .anchorPreference(key: TabSpots.self, value: .bounds) { [t.id: $0] }
        .accessibilityLabel(name).accessibilityValue(going(t) ?? "")
        .accessibilityAddTraits(t.id == front ? .isSelected : [])
    }
}

/// The sidebar with its names, whose width can be dragged.
private struct WideTabs: View {
    let ws: WorkspaceView
    let active: UInt64
    let hosts: [HostView]
    let settings: Settings
    let folded: [String]
    let act: BarActions
    let pager: Pager?
    let width: CGFloat?
    let onWidth: (Float) -> Void
    let onCollapse: () -> Void

    /// While it's dragged, and until that's saved.
    @State private var own: CGFloat?
    /// The width the drag began at.
    @State private var from: CGFloat?

    private var shown: CGFloat { own ?? CGFloat(settings.sidebarWidth) }

    var body: some View {
        HStack(spacing: 0) {
            column
            if width == nil { handle }
        }
        .frame(width: width ?? shown).frame(maxHeight: .infinity)
        .onChange(of: settings.sidebarWidth) { own = nil }
    }

    private var column: some View {
        let several = (ws.tabs.first { $0.id == active }?.panes.count ?? 0) > 1
        return VStack(spacing: 0) {
            HStack(spacing: 0) {
                TabHome(ws: ws, act: act, high: 34, named: true)
                if width == nil { IconAction(.panelLeftClose, "Hide the tabs", action: onCollapse) }
            }
            .frame(height: 44)
            list
            HStack(spacing: 0) {
                IconAction(.plus, "New tab", action: act.new)
                Spacer(minLength: 0)
                if several {
                    IconAction(.columns2, "Panes", action: act.panes)
                    Spacer(minLength: 0)
                }
                IconAction(.ellipsis, "Terminal menu", action: act.menu)
            }
        }
        .padding(.horizontal, 6).frame(maxWidth: .infinity)
    }

    private var list: some View {
        let front = pager?.front?.tab ?? active
        return ScrollViewReader { proxy in
            ScrollView {
                VStack(spacing: 3) {
                    ForEach(pieces(ws, folded)) { piece in
                        row(piece, front).id(piece.id)
                    }
                }
                .backgroundPreferenceValue(TabSpots.self) { spots in
                    TabGlide(spots: spots, pager: pager, active: active, tabs: ws.tabs, hosts: hosts, upright: true)
                }
            }
            .onChange(of: front) { withAnimation { proxy.scrollTo(keyOf(front)) } }
        }
        .frame(maxHeight: .infinity)
    }

    @ViewBuilder private func row(_ piece: BarPiece, _ front: UInt64) -> some View {
        switch piece {
        case .sign(let host, let tabs, let folded):
            TabSign(host: host, tabs: tabs, folded: folded, hosts: hosts, act: act, wide: true).frame(height: 34)
        case .away(let e):
            TabAway(e: e, hosts: hosts, act: act, wide: true).frame(height: 40)
        case .of(let tab, let name):
            BarTab(tab: tab, name: name, on: tab.id == front, hosts: hosts, settings: settings, act: act)
        }
    }

    private var handle: some View {
        Color.clear.frame(width: 10).frame(maxHeight: .infinity).contentShape(.rect)
            .gesture(
                DragGesture(minimumDistance: 1, coordinateSpace: .global)
                    .onChanged { drag in
                        let start = from ?? shown
                        from = start
                        own = min(max(start + drag.translation.width, 140), 480)
                    }
                    .onEnded { _ in
                        from = nil
                        onWidth(Float(shown))
                    }
            )
            .accessibilityElement().accessibilityLabel("Change the width")
    }
}
