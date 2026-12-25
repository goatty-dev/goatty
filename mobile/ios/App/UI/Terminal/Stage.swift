import SwiftUI

/// What the panes on screen have in common.
struct StageLook {
    let settings: Settings
    let options: TerminalOptions
    let fonts: FontSet
}

/// The tab in front, and while one follows another both of them. `splits`:
/// there's room for a tab's panes next to each other.
struct Stage: View {
    let state: AppState
    let term: TerminalState
    let tab: TabView_
    let tabs: [TabView_]
    let look: StageLook
    let splits: Bool
    let size: CGSize

    private struct Front: Equatable {
        let tab: UInt64
        let host: String?
        let session: UInt64?
        let pane: UInt64?
        let free: Bool
    }

    var body: some View {
        let pager = term.pager
        let page = StagePage(tab: tab.id, pane: splits && !tab.zoomed ? nil : term.under(tab)?.session)
        ZStack(alignment: .topLeading) {
            goatty.sidebar.c
            Pictures(state: state, term: term, tabs: tabs, look: look, splits: splits, size: size)
            Panes(state: state, term: term, tab: tab, look: look, splits: splits, size: size, live: true).modifier(Slides(pager: pager, page: page))
        }
        .frame(width: size.width, height: size.height).clipped()
        // Before anything is drawn, or the new tab is there for a moment and then comes in. Does nothing for the page it knows.
        .onChange(of: page, initial: true) {
            term.splits = splits
            pager.show(page, term.order)
        }
        .onChange(of: size.width, initial: true) { pager.span = size.width + 14 }
        // The pane in use has the keyboard, whichever view it's in now.
        .onChange(of: Front(tab: tab.id, host: tab.front?.hostId, session: tab.front?.session, pane: tab.front?.pane, free: term.sheet == nil && state.finder == nil && state.top == .terminal), initial: true) { _, now in
            guard let host = now.host, let session = now.session else { return }
            term.changed(host, session)
            // The views have to be there first.
            if now.free { DispatchQueue.main.async { term.focus(host, session) } }
        }
    }
}

/// Moves with the pager, without anything in it being made again.
private struct Slides: ViewModifier {
    let pager: Pager
    let page: StagePage
    func body(content: Content) -> some View { content.offset(x: pager.offsetOf(page).rounded()) }
}

/// The tabs on their way in or out that aren't live.
private struct Pictures: View {
    let state: AppState
    let term: TerminalState
    let tabs: [TabView_]
    let look: StageLook
    let splits: Bool
    let size: CGSize
    var body: some View {
        ForEach(term.pager.still, id: \.self) { other in
            if let its = tabs.first(where: { $0.id == other.tab }) {
                Panes(state: state, term: term, tab: with(its, other.pane), look: look, splits: splits, size: size, live: false)
                    .modifier(Slides(pager: term.pager, page: other)).accessibilityHidden(true).allowsHitTesting(false)
            }
        }
    }
    private func with(_ tab: TabView_, _ pane: UInt64?) -> TabView_ {
        guard let pane else { return tab }
        var t = tab
        t.focused = pane
        return t
    }
}

/// A pane and where it is on the stage.
private struct PanePlace {
    let spot: PaneSpot
    let at: CGRect
    var window = false
}

/// A tab's panes: all of them next to each other where there's room
/// (`splits`), else the one in use, and a floating one over it. Not `live`:
/// how they look right now, for the way in or out.
private struct Panes: View {
    let state: AppState
    let term: TerminalState
    let tab: TabView_
    let look: StageLook
    let splits: Bool
    let size: CGSize
    let live: Bool

    private var side: Bool { splits && !tab.zoomed }

    private func place(_ a: Area) -> CGRect {
        let (x, y, w, h) = (CGFloat(a.x), CGFloat(a.y), CGFloat(a.width), CGFloat(a.height))
        let left = (x * size.width).rounded() + (x > 0.001 ? 0.5 : 0)
        let top = (y * size.height).rounded() + (y > 0.001 ? 0.5 : 0)
        let right = ((x + w) * size.width).rounded() - (x + w < 0.999 ? 0.5 : 0)
        let bottom = ((y + h) * size.height).rounded() - (y + h < 0.999 ? 0.5 : 0)
        return CGRect(x: left, y: top, width: max(0, right - left), height: max(0, bottom - top))
    }

    private var places: [PanePlace] {
        guard let front = tab.front else { return [] }
        let whole = CGRect(origin: .zero, size: size)
        if side {
            let floats = tab.panes.filter { $0.floating && !$0.hidden }.sorted { $0.session != tab.focused && $1.session == tab.focused }
            return tab.panes.filter { !$0.floating }.map { PanePlace(spot: $0, at: place($0.area)) } + floats.map {
                let a = $0.area
                return PanePlace(spot: $0, at: CGRect(
                    x: (CGFloat(a.x) * size.width).rounded(), y: (CGFloat(a.y) * size.height).rounded(),
                    width: (CGFloat(a.width) * size.width).rounded(), height: (CGFloat(a.height) * size.height).rounded()), window: true)
            }
        }
        guard front.floating, let behind = term.under(tab), behind != front else { return [PanePlace(spot: front, at: whole)] }
        let top = (size.height / 8).rounded()
        return [PanePlace(spot: behind, at: whole), PanePlace(spot: front, at: CGRect(x: 0, y: top, width: size.width, height: size.height - top), window: true)]
    }

    var body: some View {
        let places = places
        let shown = places.map { Shown(hostId: $0.spot.hostId, session: $0.spot.session) }
        ZStack(alignment: .topLeading) {
            goatty.divider.c
            ForEach(places.indices, id: \.self) { i in pane(i, places[i], places) }
            if side, live { ForEach(tab.dividers, id: \.self.key) { d in Handle(state: state, tab: tab, d: d, size: size) } }
        }
        .frame(width: size.width, height: size.height)
        .onChange(of: shown, initial: true) { if live { state.run { [core = state.core] in core.app.setVisible(panes: shown) } } }
        .onChange(of: state.top == .terminal) { _, there in if live, there { state.run { [core = state.core] in core.app.setVisible(panes: shown) } } }
    }

    @ViewBuilder private func pane(_ i: Int, _ p: PanePlace, _ all: [PanePlace]) -> some View {
        let front = tab.front
        let inUse = p.spot.session == front?.session && p.spot.hostId == front?.hostId
        if p.window, !side {
            // Over the others like a sheet: a touch beside it goes back to them.
            goatty.scrim.c.contentShape(.rect).onTapGesture { if let below = all.first(where: { !$0.window }) { state.act(.focusPane(tab: tab.id, session: below.spot.session)) } }
                .accessibilityLabel("Back to the tab").accessibilityAddTraits(.isButton)
        }
        VStack(spacing: 0) {
            if p.window { WindowBar(state: state, term: term, tab: tab, spot: p.spot, whole: size, at: side ? p.at : nil) }
            Slot(state: state, term: term, slot: i, tab: tab, spot: p.spot, look: look, inUse: inUse, among: side && all.count > 1, live: live)
        }
        .padding(p.window ? 1 : 0).background(p.window ? goatty.sidebar.c : .clear).clipShape(.round(p.window ? Round.medium : 0))
        .overlay { if p.window { RoundedRectangle(cornerRadius: Round.medium, style: .continuous).strokeBorder(inUse ? goatty.accent.c : goatty.border.c).allowsHitTesting(false) } }
        .shadow(color: .black.opacity(p.window ? 0.35 : 0), radius: p.window ? 10 : 0, y: p.window ? 4 : 0)
        .frame(width: p.at.width, height: p.at.height).offset(x: p.at.minX, y: p.at.minY)
        if p.window, side, live { Corner(state: state, tab: tab, spot: p.spot, at: p.at, whole: size) }
    }
}

private extension DividerView {
    var key: String { "\(path) \(index)" }
}

/// One pane: its terminal, and what there is to know about it.
private struct Slot: View {
    let state: AppState
    let term: TerminalState
    let slot: Int
    let tab: TabView_
    let spot: PaneSpot
    let look: StageLook
    let inUse: Bool
    let among: Bool
    let live: Bool

    /// Without a network, and not only on the way from one to the next.
    @State private var offline = false

    var body: some View {
        let core = state.core
        let host = core.hosts.first { $0.host.id == spot.hostId }
        let pane = core.panes.first { $0.id == spot.pane }
        let surface = live ? term.surface(slot) : nil
        VStack(spacing: 0) {
            // Next to others, the one in use speaks for all of them.
            if let pane, inUse || pane.link.gone {
                LinkBar(
                    pane: pane, host: host, onSignIn: { core.app.connect(id: pane.hostId) },
                    onClose: { state.actAll([.focusPane(tab: tab.id, session: spot.session), .closePane]) }, onNew: { state.act(.newTab(host: spot.hostId)) },
                    onClaim: {
                        core.app.pane(id: pane.id)?.claimSize()
                        surface?.view?.wrote()
                    }, offline: offline)
            }
            ZStack {
                TerminalSurface(core: core, surface: surface, spot: spot, tab: tab.id, look: look, covered: state.finder != nil).id(live)
                if pane == nil {
                    PaneWaiting(spot: spot, host: host, onConnect: { core.app.connect(id: spot.hostId) }, onHost: { state.go(.host(spot.hostId)) })
                } else if let surface, let status = surface.status, status.offset > 0 {
                    Scrolling(status: status, surface: surface, term: term)
                }
                if term.sizing > 0, inUse, live { SizeSign(size: term.sizing, status: surface?.status) }
                if among, !inUse, look.settings.dimInactive > 0 { goatty.bg.c.opacity(Double(look.settings.dimInactive) / 100).allowsHitTesting(false) }
                if among, let waits = spot.report, waits.state == .blocked {
                    Rectangle().strokeBorder(goatty.warning.c, lineWidth: 2).allowsHitTesting(false)
                    Pill(waits.words() ?? "", goatty.warningTone, icon: .hand).padding(10).frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .topTrailing).allowsHitTesting(false)
                }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .task(id: core.network?.online == false) {
            offline = false
            guard core.network?.online == false else { return }
            try? await Task.sleep(for: .seconds(1.5))
            if !Task.isCancelled { offline = true }
        }
    }
}

private extension PaneLink {
    var gone: Bool {
        switch self {
        case .exited, .lost: true
        default: false
        }
    }
}

/// The terminal of a pane. Without a `surface` it's a picture of what's in it.
private struct TerminalSurface: UIViewRepresentable {
    let core: Core
    let surface: TermSlot?
    let spot: PaneSpot
    let tab: UInt64
    let look: StageLook
    /// Under the search nothing gives it the focus back, or what's typed there runs here.
    let covered: Bool

    final class Holder {
        var number: UInt64?
        var source: PaneSource?
        let core: Core
        init(_ core: Core) { self.core = core }
        func leave() { if let number { core.unwatchPane(number) } }
    }

    func makeCoordinator() -> Holder { Holder(core) }

    func makeUIView(context: Context) -> TerminalView { TerminalView(still: surface == nil) }

    func updateUIView(_ view: TerminalView, context: Context) {
        let held = context.coordinator
        if held.source == nil || held.number != spot.pane {
            if surface != nil { held.leave() }
            held.number = spot.pane
            held.source = spot.pane.flatMap { core.app.pane(id: $0) }.map(PaneSource.init)
            if surface != nil, let number = spot.pane { core.watchPane(number) { [weak view] in view?.paneDirty() } }
        }
        if let surface {
            view.covered = covered
            surface.view = view
            view.host = surface
            surface.show(held.source, spot.pane ?? 0, spot, inTab: tab)
        }
        view.apply(look.options, look.fonts)
        view.show(held.source)
    }

    static func dismantleUIView(_ view: TerminalView, coordinator: Holder) {
        if !view.still { coordinator.leave() }
        view.show(nil)
        view.host = nil
    }
}

/// A pane that isn't here yet, or can't be.
struct PaneWaiting: View {
    let spot: PaneSpot
    let host: HostView?
    var onConnect: () -> Void = {}
    var onHost: () -> Void = {}

    var body: some View {
        let name = host?.host.label ?? ""
        VStack(spacing: 10) {
            ProgramTile(icon: spot.icon, size: 52)
            Text(spot.label).style(.titleMedium, goatty.text.c).lineLimit(2).multilineTextAlignment(.center)
            switch host?.phase {
            case .connected?, .connecting?, .reconnecting?:
                HStack(spacing: 10) {
                    Spinner(size: 16)
                    BodyText(host?.phase == .connected ? "Opening" : "Connecting to \(name)", goatty.muted.c)
                }
            default:
                BodyText([name, host?.words() ?? ""].filter { !$0.isEmpty }.joined(separator: ": "), goatty.muted.c, align: .center)
                if let host { buttons(host.phase) }
            }
        }
        .padding(20).frame(maxWidth: .infinity, maxHeight: .infinity).background(goatty.bg.c)
    }

    @ViewBuilder private func buttons(_ phase: Phase) -> some View {
        switch phase {
        case .idle, .needsUser: QuietButton("Connect", .plug, action: onConnect)
        case .failed:
            QuietButton("Connect", .plug, action: onConnect)
            QuietButton("Show the host", .server, action: onHost)
        case .needsDaemon, .installing: QuietButton("Show the host", .server, action: onHost)
        default: EmptyView()
        }
    }
}

/// What moves a floating pane, and what else can be done with it.
private struct WindowBar: View {
    let state: AppState
    let term: TerminalState
    let tab: TabView_
    let spot: PaneSpot
    let whole: CGSize
    let at: CGRect?
    @State private var from: CGRect?

    var body: some View {
        HStack(spacing: 0) {
            ProgramMark(icon: spot.icon).padding(.trailing, 8)
            Text(spot.label).style(.labelLarge, goatty.text.c).lineLimit(1).frame(maxWidth: .infinity, alignment: .leading)
            IconAction(.windowMinimize, "Minimize") { then(.minimizeFloating) }
            IconAction(.squareArrowInDownLeft, "Put it back into the tab") { then(.floatPane) }
            IconAction(.x, "Close") { term.closePane(spot) }
        }
        .padding(.leading, 12).frame(height: at == nil ? 44 : 36).clipped().contentShape(.rect)
        .gesture(DragGesture(minimumDistance: 4, coordinateSpace: .global).onChanged { put($0.translation, false) }.onEnded { put($0.translation, true) }, isEnabled: at != nil)
    }

    private func then(_ what: WorkspaceAction) {
        state.act(.focusPane(tab: tab.id, session: spot.session))
        state.act(what)
    }

    private func put(_ by: CGSize, _ done: Bool) {
        guard let start = from ?? at else { return }
        from = done ? nil : start
        let x = min(max(start.minX + by.width, 0), max(0, whole.width - start.width))
        let y = min(max(start.minY + by.height, 0), max(0, whole.height - start.height))
        state.act(.placeFloating(tab: tab.id, session: spot.session, area: Area(CGRect(x: x, y: y, width: start.width, height: start.height), whole), done: done))
    }
}

private extension Area {
    init(_ r: CGRect, _ whole: CGSize) {
        self.init(x: Float(r.minX / whole.width), y: Float(r.minY / whole.height), width: Float(r.width / whole.width), height: Float(r.height / whole.height))
    }
}

/// Changes a floating pane's size.
private struct Corner: View {
    let state: AppState
    let tab: TabView_
    let spot: PaneSpot
    let at: CGRect
    let whole: CGSize
    @State private var from: CGRect?

    var body: some View {
        RoundedRectangle(cornerRadius: Round.extraSmall, style: .continuous).fill(goatty.accent.c).frame(width: 12, height: 12).frame(width: 32, height: 32).contentShape(.rect)
            .gesture(DragGesture(minimumDistance: 2, coordinateSpace: .global).onChanged { put($0.translation, false) }.onEnded { put($0.translation, true) })
            .hoverEffect(.lift).accessibilityLabel("Change the size").offset(x: at.maxX - 16, y: at.maxY - 16)
    }

    private func put(_ by: CGSize, _ done: Bool) {
        let start = from ?? at
        from = done ? nil : start
        let w = min(max(start.width + by.width, 120), max(120, whole.width - start.minX))
        let h = min(max(start.height + by.height, 120), max(120, whole.height - start.minY))
        state.act(.placeFloating(tab: tab.id, session: spot.session, area: Area(CGRect(x: start.minX, y: start.minY, width: w, height: h), whole), done: done))
    }
}

/// The line between panes: drag it, or tap twice for halves.
private struct Handle: View {
    let state: AppState
    let tab: TabView_
    let d: DividerView
    let size: CGSize
    @State private var from: CGFloat?

    var body: some View {
        let (w, h) = (size.width, size.height)
        let at = CGFloat(d.at)
        let split = CGRect(x: CGFloat(d.split.x) * w, y: CGFloat(d.split.y) * h, width: CGFloat(d.split.width) * w, height: CGFloat(d.split.height) * h)
        let area = d.upright ? CGRect(x: at * w - 11, y: split.minY, width: 22, height: split.height) : CGRect(x: split.minX, y: at * h - 11, width: split.width, height: 22)
        Rectangle().fill(from != nil ? goatty.accent.c : .clear).frame(width: d.upright ? 3 : nil, height: d.upright ? nil : 3)
            .frame(width: area.width, height: area.height).contentShape(.rect)
            .onTapGesture(count: 2) { state.act(.equalizeSplit(tab: tab.id, path: d.path)) }
            .gesture(DragGesture(minimumDistance: 2, coordinateSpace: .global).onChanged { put($0.translation, false) }.onEnded { put($0.translation, true) })
            .hoverEffect(.highlight).accessibilityLabel("Divider").offset(x: area.minX, y: area.minY)
    }

    private func put(_ by: CGSize, _ done: Bool) {
        let start = from ?? CGFloat(d.at)
        from = done ? nil : start
        let pos = start + (d.upright ? by.width / size.width : by.height / size.height)
        let part = d.upright ? (pos - CGFloat(d.split.x)) / CGFloat(d.split.width) : (pos - CGFloat(d.split.y)) / CGFloat(d.split.height)
        state.act(.setDivider(tab: tab.id, path: d.path, index: d.index, fraction: Float(min(max(part, 0.02), 0.98)), done: done))
    }
}

// ---- over a terminal ----

/// Anything about the connection the user should know. Nothing while all is well.
struct LinkBar: View {
    let pane: PaneView
    let host: HostView?
    var onSignIn: () -> Void = {}
    var onClose: () -> Void = {}
    var onNew: () -> Void = {}
    var onClaim: () -> Void = {}
    var offline = false
    @Environment(\.window) private var window

    var body: some View {
        let name = host?.host.label ?? "the host"
        switch pane.link {
        // Neither the host's fault nor anything to wait for: it's back as soon as the phone is.
        case .connected where offline, .reconnecting where offline: Bar(text: "This phone is offline", color: goatty.warningTone.back)
        case .connected:
            if pane.watching {
                Bar(text: "Sized by another device", color: goatty.accentTone.back, action: window.wide ? "Fit to screen" : "Fit to phone", onAction: onClaim, detail: "\(pane.cols) x \(pane.rows)")
            }
        case .reconnecting:
            let why = if case .reconnecting(let why)? = host?.phase { why } else { "" }
            Bar(text: "Reconnecting to \(name)", color: goatty.warningTone.back, busy: true, detail: why)
        case .needsUser: Bar(text: "Sign in to \(name) again", color: goatty.warningTone.back, action: "Sign in", onAction: onSignIn)
        case .lost(let why): Bar(text: why.isEmpty ? "This session is gone." : why, color: goatty.dangerTone.back, action: "Close", onAction: onClose)
        case .exited(let code):
            Bar(text: code.map { "Ended with code \($0)" } ?? "The shell ended", color: goatty.neutralTone.back, action: "Close", onAction: onClose, second: "New shell", onSecond: onNew)
        }
    }

    private struct Bar: View {
        let text: String
        let color: Color
        var action: String?
        var onAction: () -> Void = {}
        var second: String?
        var onSecond: () -> Void = {}
        var busy = false
        var detail = ""

        var body: some View {
            HStack(spacing: 8) {
                if busy { Spinner(size: 14) }
                VStack(alignment: .leading, spacing: 0) {
                    Text(text).style(.bodyMedium, goatty.text.c).lineLimit(2)
                    if !detail.isEmpty { Text(detail).style(.bodySmall, goatty.muted.c).lineLimit(1) }
                }
                .padding(.vertical, 6).frame(maxWidth: .infinity, alignment: .leading)
                if let second { TextAction(second, action: onSecond) }
                if let action { TextAction(action, action: onAction) }
            }
            .padding(.leading, 14).padding(.trailing, 4).frame(minHeight: 40).background(color)
        }
    }
}

/// What's there while looking at older output: a way back, commands, and a scrollbar.
struct Scrolling: View {
    let status: TerminalStatus
    let surface: TermSlot
    let term: TerminalState

    var body: some View {
        let front = status.newOutput ? goatty.onAccent.c : goatty.text.c
        ZStack {
            HStack(spacing: 6) {
                round(.chevronUp, "Previous command") { term.jump(previous: true) }
                Button { surface.view?.scrollToBottom() } label: {
                    HStack(spacing: 6) {
                        Glyph(.arrowDown, size: 16, tint: front)
                        Text(status.newOutput ? "New output" : "Bottom").style(.labelLarge, front)
                    }
                    .padding(.horizontal, 14).frame(height: 40).background(status.newOutput ? goatty.accent.c : goatty.popover.c, in: .capsule)
                }
                .buttonStyle(.plain)
                round(.chevronDown, "Next command") { term.jump(previous: false) }
            }
            .shadow(color: .black.opacity(0.25), radius: 4, y: 1).padding(.bottom, 10).frame(maxHeight: .infinity, alignment: .bottom)
            Scrollbar(status: status) { surface.view?.scrollTo($0) }.frame(maxWidth: .infinity, alignment: .trailing)
        }
    }

    private func round(_ icon: Icon, _ label: String, _ does: @escaping () -> Void) -> some View {
        Button(action: does) { Glyph(icon, size: 18, tint: goatty.text.c).frame(width: 40, height: 40).background(goatty.popover.c, in: .circle) }.buttonStyle(.plain).accessibilityLabel(label)
    }
}

private struct Scrollbar: View {
    let status: TerminalStatus
    let onScrollTo: (Int) -> Void
    @State private var held: CGFloat?
    @State private var from: CGFloat = 0

    private struct Lines: Equatable {
        let history: Int
        let offset: Int
    }

    var body: some View {
        GeometryReader { g in
            let track = g.size.height
            let thumb = min(track, max(44, track * CGFloat(status.rows) / CGFloat(max(1, status.history + status.rows))))
            let room = max(1, track - thumb)
            let seat = room * min(max(1 - CGFloat(status.offset) / CGFloat(max(1, status.history)), 0), 1)
            Capsule().fill(goatty.muted.c.opacity(held != nil ? 0.9 : 0.55)).frame(width: held != nil ? 8 : 4).padding(.trailing, 3).frame(width: 28, height: thumb, alignment: .trailing).contentShape(.rect)
                .offset(y: held ?? seat)
                .gesture(DragGesture(minimumDistance: 1, coordinateSpace: .global).onChanged { v in
                    if held == nil { from = seat }
                    let at = min(max(from + v.translation.height, 0), room)
                    held = at
                    go(at, room)
                }.onEnded { _ in held = nil })
                // Held over lines that weren't here yet: they come while it waits there.
                .onChange(of: Lines(history: status.history, offset: status.offset)) { if let held { go(held, room) } }
        }
        .frame(width: 28).accessibilityLabel("Scrollbar")
    }

    /// Not all the way down: the bar would go away under the finger.
    private func go(_ at: CGFloat, _ room: CGFloat) { onScrollTo(max(1, Int(((1 - at / room) * CGFloat(status.history)).rounded()))) }
}

struct SizeSign: View {
    let size: Float
    let status: TerminalStatus?
    var body: some View {
        VStack(spacing: 0) {
            Text(String(format: "%.1f", size)).style(.headlineSmall, goatty.text.c)
            if let status { Text("\(status.cols) x \(status.rows)").style(.bodySmall, goatty.muted.c) }
        }
        .padding(.horizontal, 18).padding(.vertical, 10).plate(goatty.popover.c.opacity(0.94)).shadow(color: .black.opacity(0.25), radius: 6, y: 2).allowsHitTesting(false)
    }
}
