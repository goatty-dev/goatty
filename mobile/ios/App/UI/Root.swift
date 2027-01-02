import SwiftUI

struct Root: View {
    let state: AppState
    let front: Front

    var body: some View {
        let core = state.core
        ZStack {
            Color(goatty.bg.c).ignoresSafeArea()
            Screens(state: state)
            if let finder = state.finder { FinderScreen(state: state, finder: finder).zIndex(1).transition(.opacity) }
            WorkspaceDialogs(state: state)
            SavedFades(state: state)
        }
        .animation(.easeOut(duration: 0.16), value: state.finder != nil)
        .modifier(WindowSize())
        .environment(\.aim, state.aim)
        .modifier(LostHosts(state: state))
        .background { InWindow { front.attach($0) } }
        .onChange(of: core.colors, initial: true) {
            Palette.shared.set(core.colors)
            front.dress()
        }
        // Behind a lock nothing happens yet.
        .onChange(of: state.lock.locked, initial: true) { if !state.lock.locked { state.start() } }
        .onChange(of: Arrival(workspace: core.workspace?.uid, opening: core.opening != nil, wanted: state.wanted)) {
            if core.opening == nil, core.workspace != nil { state.arrived() }
        }
        // Elsewhere no terminal is on screen, and those that aren't cost less.
        .onChange(of: state.stack.contains(.terminal), initial: true) { _, there in if !there { core.showPanes([]) } }
    }

    private struct Arrival: Equatable {
        let workspace: String?
        let opening: Bool
        let wanted: Bool
    }
}

/// Tells which window it's in.
private struct InWindow: UIViewRepresentable {
    let found: (UIWindow) -> Void
    func makeUIView(context: Context) -> Probe { Probe(found) }
    func updateUIView(_ view: Probe, context: Context) {}

    final class Probe: UIView {
        private let found: (UIWindow) -> Void
        init(_ found: @escaping (UIWindow) -> Void) {
            self.found = found
            super.init(frame: .zero)
            isUserInteractionEnabled = false
        }
        required init?(coder: NSCoder) { fatalError() }
        override func didMoveToWindow() { if let window { found(window) } }
    }
}

private let RAIL: CGFloat = 80
private let LIST: CGFloat = 360

/// What the app is showing, and the way it changes. Screens lie over each
/// other: those below keep everything, those that were left are gone.
private struct Screens: View {
    let state: AppState
    @Environment(\.window) private var window

    /// The places that were seen. They stay, like the tabs of any app.
    @State private var seen: Set<Screen> = []
    /// How far a finger has pushed the screen on top away.
    @State private var pushed: CGFloat = 0

    private struct Entry: Identifiable {
        let id: String
        let screen: Screen
        let at: Int
        var beside = false
    }

    /// What a screen does now.
    private enum Role { case whole, list, page, covered, under }

    /// Which part of the window is a screen's. It keeps it while it's covered, comes
    /// and goes: a screen that got another width on its way would change its layout while it moves.
    private enum Part { case all, list, page }

    private func part(_ at: Int) -> Part {
        guard window.kind == .expanded, let list = state.listOf(at) else { return .all }
        return list == at ? .list : .page
    }

    var body: some View {
        let stack = state.stack
        // The places are beside everything but a terminal, or below them on a phone.
        let rail = window.kind != .compact
        let list = window.kind == .expanded ? state.listAt : nil
        let last = stack.count - 1
        // A phone's screens push each other away. In a large window a screen on its way
        // through all of it would be a show of its own, and next to a list only the page changes.
        let way: CGFloat = window.kind == .compact ? 80 : list == nil ? 40 : 0
        ZStack(alignment: .topLeading) {
            ForEach(PLACES.filter { seen.contains($0) || $0 == stack[0] }, id: \.self) { place in
                let here = place == stack[0]
                let role: Role = !here ? .covered : list == 0 ? .list : last == 0 ? .whole : last == 1 && pushed > 0 ? .under : .covered
                // One place doesn't lie over another: they take turns where they are.
                show(place, role, window.kind == .expanded && place != .home ? .list : .all, rail: rail, way: here ? way : 0) {
                    VStack(spacing: 0) {
                        Show(state: state, screen: place)
                        if !rail { Places(current: place, waiting: waits(state)) { state.goTo($0) } }
                    }
                }
                .watching(state.core, .sync)
            }
            ForEach(entries(stack, list)) { e in
                let role: Role = if e.at == list { .list } else if let list, e.at > list { e.at == last || e.beside ? .page : .covered } else if e.at == last { .whole } else if e.at == last - 1, pushed > 0 { .under } else { .covered }
                let side: Part = e.beside ? .page : part(e.at)
                show(e.screen, role, side, rail: rail, way: way) {
                    // The first page beside a list has nowhere to go back to.
                    Show(state: state, screen: e.screen).environment(\.beside, side == .page && (e.beside || state.listOf(e.at) == e.at - 1))
                }
                .zIndex(Double(e.at)).transition(coming(way))
            }
            if rail {
                Rail(current: stack[0], waiting: waits(state)) { state.goTo($0) }.frame(width: RAIL)
                    .opacity(state.top.alone ? 0 : 1).allowsHitTesting(!state.top.alone).accessibilityHidden(state.top.alone).zIndex(1000)
            }
            if list != nil, !state.top.alone {
                Rectangle().fill(goatty.divider.c).frame(width: 1).ignoresSafeArea().padding(.leading, RAIL + LIST).zIndex(999)
            }
        }
        .background { EdgeSwipe(enabled: list == nil && stack.count > 1, moved: { pushed = WayBack.stays ? $0 * 0.2 : $0 }, over: { goes in
            withAnimation(.smooth(duration: 0.25)) {
                if goes, !WayBack.take() { state.back() }
                pushed = 0
            }
        }) }
        .onChange(of: stack[0], initial: true) { seen.insert(stack[0]) }
        .onChange(of: window.kind == .expanded, initial: true) { state.pairs = window.kind == .expanded }
    }

    private func coming(_ way: CGFloat) -> AnyTransition {
        if UIAccessibility.isReduceMotionEnabled || way == 0 { return .opacity }
        // A finger that has pushed it half away pushes it away.
        return window.kind == .compact || pushed > 0 ? .move(edge: .trailing) : .offset(x: way).combined(with: .opacity)
    }

    private func entries(_ stack: [Screen], _ list: Int?) -> [Entry] {
        var all = stack.indices.dropFirst().map { Entry(id: "\($0) \(stack[$0])", screen: stack[$0], at: $0) }
        // What's next to a list before something in it was picked.
        if let list, list == stack.count - 1, let page = beside(stack[list]) { all.append(Entry(id: "beside \(page)", screen: page, at: list + 1, beside: true)) }
        return all
    }

    private func beside(_ list: Screen) -> Screen? {
        switch list {
        case .settings: .settingsOf(.appearance)
        case .hosts: state.core.hosts.recent().first.map { .host($0.host.id) }
        default: nil
        }
    }

    private func show(_ screen: Screen, _ role: Role, _ part: Part, rail: Bool, way: CGFloat, @ViewBuilder _ content: () -> some View) -> some View {
        let there = role != .covered && role != .under
        let on = role == .whole || role == .page
        let share = min(1, max(0, pushed / max(1, window.width)))
        return content().frame(maxWidth: part == .list ? LIST : .infinity, maxHeight: .infinity)
            // What appears in it while it glides in comes along.
            .geometryGroup()
            .padding(.leading, (rail && !screen.alone ? RAIL : 0) + (part == .page ? LIST + 1 : 0))
            // The one on top follows the finger, the one below comes closer.
            .offset(x: role == .whole ? pushed : role == .under ? -way * (1 - share) : role == .covered ? -way : 0)
            .opacity(there ? 1 : role == .under ? 0.3 + 0.7 * share : 0)
            .shadow(color: .black.opacity(on && pushed > 0 ? 0.3 : 0), radius: 16)
            .allowsHitTesting(there).accessibilityElement(children: there ? .contain : .ignore).accessibilityHidden(!there).environment(\.onTop, there)
    }
}

/// The way back that every iPhone has: from the left edge of the screen.
private struct EdgeSwipe: UIViewRepresentable {
    var enabled: Bool
    var moved: (CGFloat) -> Void
    /// Whether it goes back.
    var over: (Bool) -> Void

    func makeUIView(context: Context) -> Catcher { Catcher() }
    func updateUIView(_ view: Catcher, context: Context) {
        view.moved = moved
        view.over = over
        view.enabled = enabled
        if !enabled, view.pan.state == .possible { view.pan.isEnabled = false } else { view.pan.isEnabled = true }
    }

    final class Catcher: UIView, UIGestureRecognizerDelegate {
        var enabled = false
        var moved: (CGFloat) -> Void = { _ in }
        var over: (Bool) -> Void = { _ in }
        let pan = UIScreenEdgePanGestureRecognizer()

        init() {
            super.init(frame: .zero)
            isUserInteractionEnabled = false
            pan.edges = .left
            pan.delegate = self
            pan.addTarget(self, action: #selector(panned))
        }
        required init?(coder: NSCoder) { fatalError() }

        override func willMove(toWindow new: UIWindow?) {
            window?.removeGestureRecognizer(pan)
            new?.addGestureRecognizer(pan)
        }

        override func gestureRecognizerShouldBegin(_ g: UIGestureRecognizer) -> Bool { enabled && window?.rootViewController?.presentedViewController == nil }

        @objc private func panned() {
            let x = max(0, pan.translation(in: window).x)
            switch pan.state {
            case .changed: moved(x)
            case .ended:
                let speed = pan.velocity(in: window).x
                over(speed > 400 || (speed > -200 && x > (window?.bounds.width ?? 400) * 0.4))
            case .cancelled, .failed: over(false)
            default: break
            }
        }
    }
}

// ---- the places ----

private extension Screen {
    var sign: (String, Icon) {
        switch self {
        case .home: ("Home", .house)
        case .hosts: ("Hosts", .server)
        default: ("Settings", .sliders)
        }
    }
}

/// Whether something in the settings waits for the user: only the Sync page has such things.
@MainActor func waits(_ state: AppState) -> Bool { state.core.sync.news()?.1 == true }

private struct PlaceButton: View {
    let place: Screen
    let on: Bool
    let waiting: Bool
    let onGo: (Screen) -> Void
    var body: some View {
        let (label, icon) = place.sign
        Button { onGo(place) } label: {
            VStack(spacing: 4) {
                Glyph(icon, size: 22, tint: on ? goatty.accentText.c : goatty.muted.c)
                    .overlay(alignment: .topTrailing) { if waiting { Dot(goatty.warning.c, size: 7).offset(x: 4, y: -3) } }
                    .frame(width: 56, height: 32).background(on ? goatty.accentSoft.c : .clear, in: .capsule)
                Text(label).font(.custom("Inter-Medium", fixedSize: 12)).foregroundStyle(on ? goatty.text.c : goatty.muted.c)
            }
            .frame(maxWidth: .infinity, minHeight: 56).contentShape(.rect)
        }
        .buttonStyle(.plain).accessibilityLabel(waiting ? "\(label), something waits for you" : label).accessibilityAddTraits(on ? .isSelected : []).hoverEffect(.highlight)
    }
}

/// `Places` at the side, for windows that are wide or low.
struct Rail: View {
    let current: Screen
    var waiting = false
    var onGo: (Screen) -> Void = { _ in }
    var body: some View {
        VStack(spacing: 8) { ForEach(PLACES, id: \.self) { PlaceButton(place: $0, on: $0 == current, waiting: waiting && $0 == .settings, onGo: onGo) } }
            .frame(maxHeight: .infinity).background(goatty.sidebar.c.ignoresSafeArea()).ignoresSafeArea(.keyboard)
    }
}

/// The way to the places everything starts from.
struct Places: View {
    let current: Screen
    var waiting = false
    var onGo: (Screen) -> Void = { _ in }
    var body: some View {
        HStack(spacing: 0) { ForEach(PLACES, id: \.self) { PlaceButton(place: $0, on: $0 == current, waiting: waiting && $0 == .settings, onGo: onGo) } }
            .padding(.top, 6).padding(.horizontal, 12).background(goatty.sidebar.c.ignoresSafeArea(edges: [.bottom, .horizontal]))
    }
}

// ---- screens ----

/// Its editors say which hosts get what's saved.
private struct SaveFor<Content: View>: View {
    let state: AppState
    @ViewBuilder let content: Content
    var body: some View {
        let hosts = state.core.hosts
        let host = hosts.of(state.setupHost)?.host
        let reach = host.flatMap { state.core.setups[$0.id]?.reach }
        let all = if case .all = reach { true } else { false }
        let words = host.flatMap { h in reach?.words(hosts.nameOf(h)) }
        content.environment(\.saveFor, words.map { SaveTo(words: $0, short: all ? "all" : "1 host") })
    }
}

/// Who gets what an editor saves: in a sentence, and on its button.
struct SaveTo: Equatable {
    let words: String
    let short: String
}

private struct SaveForKey: EnvironmentKey { static let defaultValue: SaveTo? = nil }
extension EnvironmentValues {
    var saveFor: SaveTo? {
        get { self[SaveForKey.self] }
        set { self[SaveForKey.self] = newValue }
    }
}

private struct Show: View {
    let state: AppState
    let screen: Screen
    var body: some View {
        switch screen {
        case .home: HomeScreen(state: state)
        case .hosts: HostsScreen(state: state)
        case .editHost(let id): EditHostScreen(state: state, id: id)
        case .addHost: AddHostScreen(state: state)
        case .scan: ScanScreen(state: state)
        case .pair(let address): PairScreen(state: state, address: address)
        case .pairNearby(let computer): PairNearbyScreen(state: state, computer: computer)
        case .nextSteps(let id, let fresh): NextStepsScreen(state: state, id: id, fresh: fresh)
        case .paired(let ids, let problems): PairedScreen(state: state, ids: ids, problems: problems)
        case .shareHosts: ShareHostsScreen(state: state)
        case .import: ImportScreen(state: state)
        case .hostTailscale(let id): HostTailscaleScreen(state: state, id: id)
        case .knownHosts: KnownHostsScreen(state: state)
        case .host(let id): HostScreen(state: state, id: id)
        case .workspace: WorkspaceScreen(state: state)
        case .terminal: TerminalScreen(state: state)
        case .notices: NoticesScreen(state: state)
        case .output(let pane, let last, let find): OutputScreen(state: state, pane: pane, last: last, find: find)
        default: more
        }
    }

    @ViewBuilder private var more: some View {
        switch screen {
        case .keys: KeysScreen(state: state)
        case .key(let id): KeyScreen(state: state, id: id)
        case .settings: SettingsScreen(state: state)
        case .settingsOf(let page): SettingsOfScreen(state: state, page: page)
        case .themes: ThemesScreen(state: state)
        case .fonts: FontsScreen(state: state)
        case .keyBar: KeyBarScreen(state: state)
        case .about: AboutScreen(state: state)
        case .editTheme(let id): EditThemeScreen(state: state, id: id)
        case .backup: BackupScreen(state: state)
        case .sync: SyncScreen(state: state)
        case .syncHost(let device): SyncHostScreen(state: state, device: device)
        case .trustDevice(let device): TrustDeviceScreen(state: state, device: device)
        case .shortcuts: ShortcutsScreen(state: state)
        case .shortcut(let action): ShortcutScreen(state: state, action: action)
        default: shells
        }
    }

    @ViewBuilder private var shells: some View {
        switch screen {
        case .shellOf(let page): ShellScreen(state: state, page: page)
        case .agentHooks: AgentHooksScreen(state: state)
        case .prompt: PromptScreen(state: state)
        case .promptParts: PromptPartsScreen(state: state)
        case .folders: FoldersScreen(state: state)
        case .health: HealthScreen(state: state)
        case .versions: VersionsScreen(state: state)
        case .plugins: PluginsScreen(state: state)
        case .plugin(let id): PluginScreen(state: state, id: id)
        case .installPlugin(let id): InstallPluginScreen(state: state, id: id)
        case .snippets: SnippetsScreen(state: state)
        case .editSnippet(let plugin, let id, let line): SaveFor(state: state) { EditSnippetScreen(state: state, plugin: plugin, id: id, line: line) }
        case .aliases: AliasesScreen(state: state)
        case .editAlias(let suffix, let name): SaveFor(state: state) { EditAliasScreen(state: state, suffix: suffix, name: name) }
        case .foundAliases: FoundAliasesScreen(state: state)
        case .expansions: ExpansionsScreen(state: state)
        case .editExpansion(let plugin, let id): SaveFor(state: state) { EditExpansionScreen(state: state, plugin: plugin, id: id) }
        case .commands: CommandsScreen(state: state)
        case .editCommand(let action): EditCommandScreen(state: state, action: action)
        default: EmptyView()
        }
    }
}

/// The core didn't start: nothing works, but the reason can be reported.
struct Broken: View {
    let why: Error
    var body: some View {
        let version = Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? ""
        VStack(alignment: .leading, spacing: 16) {
            Text("goatty couldn't start").font(.title2.bold())
            Text(why.words)
            Button("Copy details") { copy("goatty \(version), iOS \(UIDevice.current.systemVersion) (\(UIDevice.current.model))\n\(why)") }
            Spacer()
        }
        .padding(24).frame(maxWidth: .infinity, alignment: .leading).preferredColorScheme(.dark)
    }
}

/// Looks for saved hosts that aren't reached and may have another address by
/// now, while the app is in front. Another network is another chance.
private struct LostHosts: ViewModifier {
    let state: AppState

    private struct Look: Equatable {
        let lost: Bool
        let network: NetworkState?
    }

    func body(content: Content) -> some View {
        let core = state.core
        let lost = core.inFront && core.hosts.computers().contains(where: \.isLost)
        content.task(id: Look(lost: lost, network: core.network)) { if lost { await core.findLost() } }
    }
}
