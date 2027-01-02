import SwiftUI

struct TerminalScreen: View {
    let state: AppState
    @State private var term: TerminalState
    @Environment(\.window) private var window
    @Environment(\.onTop) private var onTop
    /// What there is between the top and the keyboard.
    @State private var free: CGFloat = 800

    init(state: AppState) {
        self.state = state
        _term = State(initialValue: state.terminal ?? TerminalState(state))
    }

    /// A pane next to others needs at least this many columns, or it's shown alone.
    private static let least = 40

    private struct Way: Equatable {
        let workspace: Bool
        let opening: Bool
    }

    private struct Due: Equatable {
        let what: String?
        let ready: Bool
    }

    var body: some View {
        let core = state.core
        let ws = core.workspace
        let tab = ws.flatMap { ws in ws.tabs.first { $0.id == ws.active } ?? ws.tabs.first }
        let way = core.opening
        // Another workspace that's still open isn't what was asked for.
        let arriving = way.map { way in tab == nil || ws?.hosts.contains { $0.hostId == way.hostId } != true } ?? false
        let front = tab?.front
        let pane = core.panes.first { $0.id == front?.pane }
        let live = pane?.link == .connected
        VStack(spacing: 0) {
            if let ws, let tab, !arriving { workspace(ws, tab, pane, way) } else {
                Arriving(state: state, way: way, hosts: core.hosts)
            }
            below(pane, there: tab != nil && !arriving)
        }
        .background(goatty.sidebar.c.ignoresSafeArea())
        .measure { free = $0.height }
        .background { AskForNotifications(state: state, ready: live && front?.hostId != DEMO && term.sheet == nil && state.asking == nil && state.finder == nil && !arriving && onTop) }
        .background { if let ws, let tab { Sheets(term: term, ws: ws, tab: tab, pane: pane, hosts: core.hosts, panes: core.panes) } }
        .onAppear { state.terminal = term }
        .onDisappear {
            if state.terminal === term { state.terminal = nil }
            state.due = nil
        }
        // What was on screen is over: closed, or ended while the app was away.
        .onChange(of: Way(workspace: ws != nil, opening: way != nil), initial: true) { _, now in
            if now.opening { return }
            state.run({ core.app.takeNote() }, done: { note in
                if let note { state.say(note) }
                if core.workspace == nil, core.opening == nil, state.top == .terminal { state.back() }
            })
        }
        // A coding agent wants whole messages, not keys.
        .onChange(of: [front?.hostId, front.map { "\($0.session)" }, pane?.report?.app], initial: true) { if pane?.report?.app != nil, core.settings.composerForAgents { term.composer = true } }
        // The place of last time is there, and live.
        .onChange(of: live, initial: true) { if live, state.resuming != nil { state.resuming = nil } }
        .task(id: Due(what: state.due, ready: !arriving && live)) {
            guard let due = state.due, !arriving, live else { return }
            // A shell that just started has yet to show its prompt.
            try? await Task.sleep(for: .seconds(0.4))
            if Task.isCancelled { return }
            state.due = nil
            _ = term.onAction(due)
        }
        .onChange(of: core.settings.keepScreenOn && onTop, initial: true) { _, on in UIApplication.shared.isIdleTimerDisabled = on }
        .onDisappear { UIApplication.shared.isIdleTimerDisabled = false }
    }

    private var roomy: Bool { free > 380 }

    // ---- the workspace ----

    @ViewBuilder private func workspace(_ ws: WorkspaceView, _ tab: TabView_, _ pane: PaneView?, _ way: Opening?) -> some View {
        let core = state.core
        let settings = core.settings
        let bar = barActions(state, term)
        let aside = window.wide && settings.tabLook == .sidebar
        let alone = settings.hideSingleTab && ws.tabs.count < 2 && ws.elsewhere.isEmpty
        if roomy, !aside, !alone {
            TabBar(ws: ws, active: tab.id, hosts: core.hosts, settings: settings, folded: Array(term.folded), window: window, splitMap: !(window.wide && !tab.zoomed), act: bar, pager: term.pager)
        }
        HStack(spacing: 0) {
            if aside, !alone {
                SideTabs(
                    ws: ws, active: tab.id, hosts: core.hosts, settings: settings, folded: Array(term.folded), act: bar, pager: term.pager, collapsed: settings.sidebarCollapsed,
                    onWidth: { w in state.run { core.change { $0.sidebarWidth = w } } }, onCollapse: { _ = term.onAction("toggle_tab_sidebar") })
            }
            GeometryReader { g in stage(ws, tab, pane, g.size) }
                // These go at once: one that fades while the screen still glides in may never be
                // gone for SwiftUI, and takes every touch from the terminal without being seen.
                .overlay(alignment: .top) { if let way { Going(way: way, hosts: core.hosts) { state.run { core.app.stopOpening() } }.transition(.identity) } }
                .overlay { if let resume = state.resuming, pane?.link != .connected { Returning(state: state, resume: resume, hosts: core.hosts).transition(.identity) } }
        }
    }

    private struct Room: Equatable {
        let size: CellSize
        let splits: Bool
        let covered: Bool
    }

    private func stage(_ ws: WorkspaceView, _ tab: TabView_, _ pane: PaneView?, _ size: CGSize) -> some View {
        let settings = state.core.settings
        let fonts = FontFiles.set(settings.font, settings.fontFallbacks)
        var options = TerminalOptions(settings, term)
        let measure = CellMeasure(options, fonts)
        let base = tab.panes.filter { !$0.floating }
        let splits = window.wide || (window.low && base.allSatisfy { measure.columns(CGFloat($0.area.width) * size.width) >= Self.least })
        // Programs stay wide only where a pane has the screen for itself.
        if splits, tab.panes.count > 1, !tab.zoomed { options.minColumns = 0 }
        let area = measure.size(size)
        return Stage(state: state, term: term, tab: tab, tabs: ws.tabs, look: StageLook(settings: settings, options: options, fonts: fonts), splits: splits, size: size)
            .task(id: Room(size: area, splits: splits, covered: term.picking != nil)) {
                // What's over the bottom for a moment doesn't change the size of anything.
                if term.picking != nil || size.width < 1 || size.height < 1 { return }
                // Once, when the window has settled: every size is a new one for the shell.
                try? await Task.sleep(for: .seconds(0.12))
                if !Task.isCancelled { state.run { [core = state.core] in core.app.setArea(size: area, splits: splits) } }
            }
    }

    // ---- below it ----

    @ViewBuilder private func below(_ pane: PaneView?, there: Bool) -> some View {
        let core = state.core
        let settings = core.settings
        if there {
            if let picking = term.picking {
                Pickings(state: state, term: term, picking: picking, pane: pane, room: free < 380 ? free - 60 : free * 0.56)
            } else {
                if term.composer { Composer(state: state, term: term, pane: pane, enter: settings.composerEnter) }
                if !(term.hardware && settings.hideBarWithKeyboard) {
                    KeyBar(
                        layout: core.keyLayout, program: roomy && !window.low ? pane.flatMap { core.app.programRow(program: $0.process) } : nil, modifiers: core.modifiers, settings: low(settings),
                        on: term.composer ? ["composer"] : [],
                        onKey: { term.press($0, repeated: $1) },
                        onModifier: { m, down, cancelled in
                            if down { core.app.modifierDown(modifier: m) } else { core.app.modifierUp(modifier: m, cancelled: cancelled) }
                            core.reread(.modifiers)
                        })
                }
            }
        }
    }

    private func low(_ s: Settings) -> Settings {
        guard window.low else { return s }
        var s = s
        s.keyHeight = min(s.keyHeight, 40)
        return s
    }
}

extension TerminalOptions {
    @MainActor init(_ s: Settings, _ term: TerminalState) {
        self.init(
            textSize: term.sizing > 0 ? term.sizing : s.fontSize, lineHeight: s.lineHeight, ligatures: s.ligatures, padding: s.padding, cursorBlink: s.cursorBlink,
            composing: s.inputMode == .composing, pinchZoom: s.pinchZoom, swipe: s.swipeSessions || s.swipePanes, touchProgram: term.touchProgram, haptics: s.haptics,
            autoCopy: s.autoCopy, scrollLines: Int(s.scrollLines), touchpadSpeed: Int(s.touchpadSpeed), menuClick: s.menuClick, middleClickPastes: s.middleClickPastes,
            linkMouse: s.linkMouse, accent: goatty.accent, stats: s.showStats, minColumns: Int(s.minColumns))
    }
}

/// Snippets and commands with blanks, in the key bar's place.
private struct Pickings: View {
    let state: AppState
    let term: TerminalState
    let picking: Picking
    let pane: PaneView?
    let room: CGFloat
    /// Whoever was typing goes on typing.
    @State private var typing: Bool

    init(state: AppState, term: TerminalState, picking: Picking, pane: PaneView?, room: CGFloat) {
        self.state = state
        self.term = term
        self.picking = picking
        self.pane = pane
        self.room = room
        _typing = State(initialValue: term.keyboardShown || term.hardware)
    }

    var body: some View {
        switch picking {
        case .snippets: SnippetPicker(setup: state.core.setups[term.focused.host], height: room, typing: typing, does: actions)
        case .fill(let filling, let back):
            FillPanel(f: filling, cwd: pane?.cwd, most: room, onBack: { term.pick(back ? .snippets : nil) }, onClose: { term.pick(nil) }) { answers, run in term.place(filling, answers, run: run) }
                .id(ObjectIdentifier(filling))
        }
    }

    private var actions: SnippetActions {
        SnippetActions(
            pick: { s in if let missing = s.missing.first { state.say("\(missing) isn't installed there.") } else { term.useSnippet(s.plugin, s.id) } },
            copy: { s in
                copy(s.line.map { part in part.blank.map { "{\($0)}" } ?? part.text }.joined())
                term.pick(nil)
            },
            edit: { s in edit(s.plugin, s.id) },
            pin: { s in term.pin(String(s.title.prefix(14)).trimmingCharacters(in: .whitespaces), s.action) },
            new: { edit("", "") }, saveTyped: pane?.lineEditing == true ? { term.saveTyped() } : nil, close: { term.pick(nil) })
    }

    private func edit(_ plugin: String, _ id: String) {
        state.setupHost = term.focused.host
        state.go(.editSnippet(plugin: plugin, id: id))
    }
}

// ---- on the way ----

/// Nothing to show yet: where it's going, and why that takes a while.
private struct Arriving: View {
    let state: AppState
    let way: Opening?
    let hosts: [HostView]

    var body: some View {
        let host = hosts.of(way?.hostId)
        ArrivingPage(name: host.map { hosts.nameOf($0.host) } ?? "", host: host, way: way, onBack: { state.back() }, onAgain: { state.goTo(.home) })
            .task(id: host?.phase) {
                guard let host else { return }
                switch host.phase {
                case .needsDaemon, .installing, .failed, .needsUser:
                    // It may still be what happened last time.
                    try? await Task.sleep(for: .seconds(0.4))
                    if !Task.isCancelled { state.showHost(host.host.id) }
                default: break
                }
            }
    }
}

struct ArrivingPage: View {
    let name: String
    let host: HostView?
    let way: Opening?
    var onBack: () -> Void = {}
    var onAgain: () -> Void = {}

    var body: some View {
        VStack(alignment: .leading, spacing: 0) {
            IconAction(.arrowLeft, "Back", tint: goatty.text.c, action: onBack)
            VStack(spacing: 14) {
                if let error = way?.error {
                    IconTile(.circleX, tint: goatty.danger.c, size: 56)
                    Text(error).style(.titleMedium, goatty.text.c).multilineTextAlignment(.center)
                    QuietButton("Other places", .house, action: onAgain)
                } else {
                    if let host { HostTile(host: host, size: 56, state: false) } else { IconTile(.server, size: 56) }
                    if !name.isEmpty { Text(name).style(.titleLarge, goatty.text.c) }
                    HStack(spacing: 10) {
                        Spinner(size: 16)
                        Text(host?.phase == .connected ? "Opening" : "Connecting").style(.bodyMedium, goatty.muted.c)
                    }
                }
            }
            .padding(24).frame(maxWidth: .infinity, maxHeight: .infinity)
        }
        .background(goatty.bg.c.ignoresSafeArea())
    }
}

/// Something else is on its way into what's on screen.
private struct Going: View {
    let way: Opening
    let hosts: [HostView]
    let onStop: () -> Void

    var body: some View {
        let name = hosts.of(way.hostId).map { hosts.nameOf($0.host) } ?? "the host"
        HStack(spacing: 10) {
            if way.error == nil { Spinner(size: 14) } else { Glyph(.circleX, size: 16, tint: goatty.danger.c) }
            Text(way.error ?? (way.newShell ? "New shell on \(name)" : "Connecting to \(name)")).style(.bodyMedium, goatty.text.c)
            TextAction(way.error == nil ? "Cancel" : "Close", action: onStop)
        }
        .padding(.leading, 14).plate(goatty.popover.c).shadow(color: .black.opacity(0.3), radius: 6, y: 2).padding(8)
    }
}

/// What was on screen when the app was left, until it's live again.
private struct Returning: View {
    let state: AppState
    let resume: Resume
    let hosts: [HostView]
    @State private var picture: UIImage?
    @State private var slow = false

    var body: some View {
        let host = hosts.of(resume.hostId)
        ZStack(alignment: .topLeading) {
            if let picture { Color.clear.overlay(alignment: .topLeading) { Image(uiImage: picture).opacity(0.6) }.background(goatty.bg.c).clipped() }
            ReturningBar(
                name: host.map { hosts.nameOf($0.host) } ?? resume.name, host: host, slow: slow, onAgain: { state.core.app.connect(id: resume.hostId) },
                onHost: { state.showHost(resume.hostId) }, onElsewhere: { state.goTo(.home) })
            .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .bottom)
        }
        .task { picture = await offMain { [core = state.core] in lastScreen(core) } }
        .task {
            try? await Task.sleep(for: .seconds(4))
            slow = true
        }
    }
}

struct ReturningBar: View {
    let name: String
    let host: HostView?
    let slow: Bool
    var onAgain: () -> Void = {}
    var onHost: () -> Void = {}
    var onElsewhere: () -> Void = {}

    /// Trying again gives the same answer until something is done about it there.
    private var there: Bool {
        switch host?.phase {
        case .needsDaemon?: true
        case .failed(_, let kind)?: kind != .network
        default: false
        }
    }

    var body: some View {
        let stuck = host.map { !$0.busy && $0.phase != .connected } ?? false
        VStack(alignment: .leading, spacing: 12) {
            HStack(spacing: 12) {
                if stuck { Glyph(.unlink, size: 18, tint: goatty.warning.c) } else { Spinner(size: 16) }
                Text(stuck ? "\(name): \(host?.words() ?? "")" : "Connecting to \(name)").style(.bodyLarge, goatty.text.c)
            }
            if slow || stuck {
                HStack(spacing: 8) {
                    if there { QuietButton("Show the host", .server, action: onHost) } else { QuietButton("Try again", .refresh, action: onAgain) }
                    QuietButton("Other places", .house, action: onElsewhere)
                }
            }
        }
        .padding(16).frame(maxWidth: 480, alignment: .leading).plate(goatty.popover.c, Round.large).shadow(color: .black.opacity(0.35), radius: 10, y: 3).padding(12)
    }
}

/// Titles. Where several are the same, with the folder, and if that's the same too, with a number.
func tabNames(_ tabs: [TabView_]) -> [String] {
    func told(_ names: [String], _ more: (Int) -> String?) -> [String] {
        let times = Dictionary(names.map { ($0, 1) }, uniquingKeysWith: +)
        return names.enumerated().map { i, name in times[name]! > 1 ? [name, more(i)].compactMap { $0 }.joined(separator: " ") : name }
    }
    let folders = told(tabs.map(\.label)) { i in
        tabs[i].front?.cwd.map { $0.split(separator: "/").last.map(String.init) ?? "/" }
    }
    return told(folders) { i in "\(folders[...i].filter { $0 == folders[i] }.count)" }
}
