import SwiftUI

/// The host whose shells the settings are about, and what's known of them.
@MainActor func rememberSetup(_ state: AppState) -> (HostView?, HostSetup?) {
    let host = state.core.hosts.of(state.setupHost)
    let setup = host.flatMap { state.core.setups[$0.host.id] }
    // Pages that aren't a `HostPage` may be the first to ask about this host.
    if let id = host?.host.id, setup == nil, !askedAbout.contains(id) {
        askedAbout.insert(id)
        state.edit({ [core = state.core] in core.app.loadSetup(host: id) })
    }
    return (host, setup)
}

@MainActor private var askedAbout = Set<String>()

/// A page about the shells of one host. It's the same on all of them: which
/// host, what stands in the way, and one place that says what became of a
/// change. Changes count at once; there's nothing to apply.
///
///     HostPage(state: state, title: "Aliases", scroll: false) { setup in Text(setup.hostId) }
///
/// - inner: It leads further into a page that says which host already.
/// - about: What it changes, as the beginnings of goatty's names for it: `history.`.
/// - one: It's about one computer, also where hosts share their settings.
/// - plain: There's something to see on a host without goatty too.
struct HostPage<Content: View>: View {
    private let state: AppState
    private let title: String
    private let actions: ((HostSetup) -> AnyView)?
    private let top: (() -> AnyView)?
    private let inner: Bool
    private let scroll: Bool
    private let about: [String]
    private let one: Bool
    private let plain: Bool
    private let content: (HostSetup) -> Content

    init(state: AppState, title: String, inner: Bool = false, scroll: Bool = true, about: [String] = [], one: Bool = false, plain: Bool = false, @ViewBuilder content: @escaping (HostSetup) -> Content) {
        self.init(state, title, nil, nil, inner, scroll, about, one, plain, content)
    }

    init<A: View>(state: AppState, title: String, @ViewBuilder actions: @escaping (HostSetup) -> A, inner: Bool = false, scroll: Bool = true, about: [String] = [], one: Bool = false, plain: Bool = false, @ViewBuilder content: @escaping (HostSetup) -> Content) {
        self.init(state, title, { AnyView(actions($0)) }, nil, inner, scroll, about, one, plain, content)
    }

    init<T: View>(state: AppState, title: String, top: (() -> T)?, inner: Bool = false, scroll: Bool = true, about: [String] = [], one: Bool = false, plain: Bool = false, @ViewBuilder content: @escaping (HostSetup) -> Content) {
        var above: (() -> AnyView)?
        if let top { above = { AnyView(top()) } }
        self.init(state, title, nil, above, inner, scroll, about, one, plain, content)
    }

    init<A: View, T: View>(state: AppState, title: String, @ViewBuilder actions: @escaping (HostSetup) -> A, top: (() -> T)?, inner: Bool = false, scroll: Bool = true, about: [String] = [], one: Bool = false, plain: Bool = false, @ViewBuilder content: @escaping (HostSetup) -> Content) {
        var above: (() -> AnyView)?
        if let top { above = { AnyView(top()) } }
        self.init(state, title, { AnyView(actions($0)) }, above, inner, scroll, about, one, plain, content)
    }

    private init(_ state: AppState, _ title: String, _ actions: ((HostSetup) -> AnyView)?, _ top: (() -> AnyView)?, _ inner: Bool, _ scroll: Bool, _ about: [String], _ one: Bool, _ plain: Bool, _ content: @escaping (HostSetup) -> Content) {
        self.state = state
        self.title = title
        self.actions = actions
        self.top = top
        self.inner = inner
        self.scroll = scroll
        self.about = about
        self.one = one
        self.plain = plain
        self.content = content
    }

    private var sharing: [SyncHost] { state.core.sync.hosts.filter { $0.follows } }

    /// What all share can be changed through any of them that's there.
    private func another(_ host: HostView?, _ setup: HostSetup?) -> String? {
        let all = sharing
        guard let host, let setup, host.phase != .connected, setup.reach != .here, all.contains(where: { $0.hostId == host.host.id }) else { return nil }
        return all.first { $0.connected && $0.hostId != nil }?.hostId
    }

    private func ready(_ setup: HostSetup?) -> Bool {
        guard let setup else { return false }
        return setup.state == .ready || (plain && setup.state == .plain)
    }

    var body: some View {
        let (host, setup) = rememberSetup(state)
        let there = ready(setup)
        let id = host?.host.id
        let connected = host?.phase == .connected
        let other = another(host, setup)
        Page(title, onBack: { state.back() }, scroll: scroll || !there) {
            rows(host, setup, there)
        }
        .actions {
            if there, let setup, let actions { actions(setup) }
        }
        .top(there && top != nil) {
            if let top { top() }
        }
        .overlay(alignment: .bottom) {
            if let setup { Saved(setup: setup, state: state) }
        }
        .watching(state.core, .sync)
        .task(id: "\(id ?? "") \(connected)") {
            if let id { state.edit({ [core = state.core] in core.app.loadSetup(host: id) }) }
        }
        .task(id: other) {
            if let other { state.setupHost = other }
        }
    }

    @ViewBuilder private func rows(_ host: HostView?, _ setup: HostSetup?, _ there: Bool) -> some View {
        let hosts = state.core.hosts
        if hosts.isEmpty {
            EmptyNote(.server, "No host yet", "These settings belong to a computer you connect to.") {
                PrimaryButton("Add a host", .plus) { state.go(.addHost) }
            }
        } else {
            if !inner, let host { HostChoice(host: host, hosts: hosts, setup: setup, sharing: one ? [] : sharing, onPick: { pick($0, $1) }) }
            if let host, let setup, there {
                notes(hosts, host, setup)
                content(setup)
                if scroll { Color.clear.frame(height: 56) }
            } else {
                NotReady(state: state, host: host, setup: setup)
            }
        }
    }

    @ViewBuilder private func notes(_ hosts: [HostView], _ host: HostView, _ setup: HostSetup) -> some View {
        if !setup.problems.isEmpty && !inner {
            NoticeCard(goatty.warningTone, "Some settings there couldn't be read", setup.problems.joined(separator: "\n"), icon: .triangleAlert)
        }
        if !inner && !one && setup.reach == .apart {
            Apart(name: hosts.nameOf(host.host)) { state.go(.sync) }
        }
        if !one {
            // An inner page has no choice of its own, but says what was chosen.
            if inner {
                if let whom = setup.reach.words(hosts.nameOf(host.host)) { BodyText("What you change here is for \(whom).", goatty.muted.c) }
            } else {
                Differences(setup: setup, sharing: sharing, about: about) { state.go(.syncHost($0)) }
            }
        }
    }

    private func pick(_ all: Bool, _ id: String) {
        let shares = sharing.contains { $0.hostId == id }
        state.edit({ [core = state.core] in
            if all || shares { try core.app.setOnlyHere(host: id, only: !all) }
        }, done: { state.setupHost = id })
    }
}

extension Reach {
    /// Whom a change is for, where there's more than one answer.
    func words(_ host: String) -> String? {
        switch self {
        case .all: "all synced hosts"
        case .here: "\(host) only"
        default: nil
        }
    }
}

/// What hosts have of their own among the things a page is about: what's shown for all isn't true there.
struct Differences: View {
    let setup: HostSetup
    let sharing: [SyncHost]
    let about: [String]
    var onOpen: (String) -> Void = { _ in }

    private struct Own {
        let host: SyncHost
        let values: [SharedValue]
    }

    private var found: [Own] {
        let hosts: [SyncHost]
        switch setup.reach {
        case .all: hosts = sharing
        case .here: hosts = sharing.filter { $0.hostId == setup.hostId }
        default: return []
        }
        return hosts.compactMap { h in
            let values = (h.own + h.local).filter { v in about.contains { v.key.hasPrefix($0) } }
            return values.isEmpty ? nil : Own(host: h, values: values)
        }
    }

    var body: some View {
        let all = found
        if !all.isEmpty {
            RowGroup {
                ForEach(all.indices, id: \.self) { i in
                    let h = all[i].host
                    Item("Different on \(h.name)", summary(all[i].values), icon: .info, iconTint: goatty.accentText.c, onClick: { onOpen(h.device) })
                        .trailing { Leads() }
                }
            }
        }
    }

    private func summary(_ values: [SharedValue]) -> String {
        var lines = values.prefix(2).map { line($0) }
        if values.count > 2 { lines.append("and \(values.count - 2) more") }
        return lines.joined(separator: "\n")
    }

    private func line(_ value: SharedValue) -> String {
        var name = value.name
        if let colon = name.range(of: ": ") { name = String(name[colon.upperBound...]) }
        return "\(name.prefix(1).uppercased())\(name.dropFirst()): \(value.value)"
    }
}

private struct Whose: Equatable {
    let all: Bool
    let host: String
}

/// Whose settings the page changes: one host's, or those that all of
/// `sharing` have in common.
struct HostChoice: View {
    let host: HostView
    let hosts: [HostView]
    let setup: HostSetup?
    let sharing: [SyncHost]
    let onPick: (Bool, String) -> Void
    @State private var open = false

    init(host: HostView, hosts: [HostView], setup: HostSetup?, sharing: [SyncHost], onPick: @escaping (Bool, String) -> Void) {
        self.host = host
        self.hosts = hosts
        self.setup = setup
        self.sharing = sharing
        self.onPick = onPick
    }

    private var all: Bool {
        if sharing.isEmpty { return false }
        if case .all? = setup?.reach { return true }
        return false
    }

    private var title: String {
        if all { return "On all synced hosts" }
        let name = hosts.nameOf(host.host)
        return setup?.reach == .here && !sharing.isEmpty ? "Only on \(name)" : "On \(name)"
    }

    private var detail: String? {
        if all { return names(sharing.map { $0.name }) }
        let own = Int(setup?.own ?? 0)
        guard setup?.reach == .here, own > 0 else { return nil }
        return count(own, what: "setting", none: "") + " of its own"
    }

    /// The one that's open already, or one that's there.
    private var through: String? {
        let id = host.host.id
        let best = sharing.first { $0.hostId == id && $0.connected } ?? sharing.first { $0.connected && $0.hostId != nil } ?? sharing.first { $0.hostId != nil }
        return best?.hostId
    }

    private var options: [Option<Whose>] {
        var list: [Option<Whose>] = []
        if let through { list.append(Option(Whose(all: true, host: through), "All synced hosts", names(sharing.map { $0.name }), icon: .arrowLeftRight)) }
        for h in hosts.computers() {
            let only = sharing.contains { $0.hostId == h.host.id } ? " only" : ""
            list.append(Option(Whose(all: false, host: h.host.id), hosts.nameOf(h.host) + only, h.words(), icon: h.icon()))
        }
        return list
    }

    private var chosen: Whose? {
        if all { return through.map { Whose(all: true, host: $0) } }
        return Whose(all: false, host: host.host.id)
    }

    var body: some View {
        if hosts.computers().count >= 2 || !sharing.isEmpty {
            RowGroup { row }
        }
    }

    private var row: some View {
        Item(title, detail, onClick: { open = true })
            .leading {
                if all {
                    IconTile(.arrowLeftRight, tint: goatty.accentTone.front, size: 32, back: goatty.accentTone.back)
                } else {
                    HostTile(host: host, size: 32)
                }
            }
            .trailing { Glyph(.chevronsUpDown, size: 16, tint: goatty.faint.c).padding(.trailing, 6) }
            .choice($open, "Settings of", options, chosen: chosen) { onPick($0.all, $0.host) }
    }
}

/// The host shares its settings, but not with this phone.
struct Apart: View {
    let name: String
    var onSync: () -> Void = {}

    var body: some View {
        NoticeCard(goatty.accentTone, "\(name) shares its settings", "What you change here is for \(name) only.", icon: .arrowLeftRight) {
            QuietButton("Change them for all", .arrowLeftRight, action: onSync)
        }
    }
}

private struct NotReady: View {
    let state: AppState
    let host: HostView?
    let setup: HostSetup?

    var body: some View {
        if let host {
            let name = state.core.hosts.nameOf(host.host)
            let id = host.host.id
            switch setup?.state {
            case .failed(let why)?:
                EmptyNote(.circleX, "Couldn't read the settings", why) {
                    QuietButton("Try again", .refresh) { state.edit({ [core = state.core] in core.app.loadSetup(host: id) }) }
                }
            case .plain?:
                EmptyNote(.package, "goatty isn't on \(name)", "Once it is, you can set up its shells from here.") {
                    QuietButton("Show the host", .server) { state.go(.host(id)) }
                }
            default:
                onTheWay(host, name)
            }
        }
    }

    @ViewBuilder private func onTheWay(_ host: HostView, _ name: String) -> some View {
        let id = host.host.id
        if host.busy || host.phase == .connected || setup?.state == .loading {
            VStack(spacing: 14) {
                Spinner().scaleEffect(1.33).frame(width: 24, height: 24)
                Text(host.phase == .connected ? "Asking \(name)" : "Connecting to \(name)").style(.bodyMedium, goatty.muted.c)
            }
            .frame(maxWidth: .infinity).padding(.vertical, 64)
        } else {
            switch host.phase {
            case .failed, .needsDaemon, .needsUser:
                EmptyNote(.unlink, "\(name) isn't connected", host.words()) {
                    PrimaryButton("Show the host", .server) { state.go(.host(id)) }
                }
            default:
                EmptyNote(.plug, "\(name) isn't connected", "Its settings are kept there.") {
                    PrimaryButton("Connect", .plug) { state.run({ [core = state.core] in core.app.connect(id: id) }) }
                }
            }
        }
    }
}

/// What became of a change is told for a while, on whatever page the user is by then.
struct SavedFades: View {
    let state: AppState

    var body: some View {
        let done = state.core.setups.values.filter { $0.saving == .done }.map { $0.hostId }.sorted()
        ForEach(done, id: \.self) { id in
            Color.clear.frame(width: 0, height: 0).task {
                try? await Task.sleep(for: .seconds(8))
                if !Task.isCancelled { state.edit({ [core = state.core] in core.app.setupSeen(host: id) }) }
            }
        }
    }
}

/// What became of the last change. It goes away by itself, but not while something is wrong.
private struct Saved: View {
    let setup: HostSetup
    let state: AppState

    private var done: String {
        switch setup.reach {
        case .all:
            let away = state.core.sync.hosts.filter { $0.follows && !$0.connected }
            if away.isEmpty { return "All synced hosts get it" }
            return away.count == 1 ? "Saved. \(away[0].name) gets it later" : "Saved. \(away.count) hosts get it later"
        case .here: return "Only this host uses it"
        default: return "New shells use it"
        }
    }

    var body: some View {
        let saving = setup.saving
        let id = setup.hostId
        ZStack {
            // While it goes away it still says what it said.
            if saving != .not {
                SavedBar(
                    saving: saving, undo: setup.canUndo && saving != .now, done: done,
                    onUndo: { state.edit({ [core = state.core] in core.app.undoSetup(host: id) }) },
                    onRetry: { state.edit({ [core = state.core] in core.app.retrySetup(host: id) }) },
                    onReload: { reload() }
                )
                .transition(.move(edge: .bottom).combined(with: .opacity))
            }
        }
        .animation(.easeOut(duration: 0.2), value: saving != .not)
    }

    private func reload() {
        let id = setup.hostId
        var ids = [id]
        if case .all = setup.reach { ids = state.core.sync.hosts.filter { $0.follows && $0.connected }.compactMap { $0.hostId } }
        state.reloadShells(ids)
        state.edit({ [core = state.core] in core.app.setupSeen(host: id) })
    }
}

struct SavedBar: View {
    let saving: Saving
    let undo: Bool
    var done: String = "New shells use it"
    var onUndo: () -> Void = {}
    var onRetry: () -> Void = {}
    var onReload: () -> Void = {}

    private var failed: String? {
        if case .failed(let why) = saving { return why }
        return nil
    }

    private var says: String { failed ?? (saving == .now ? "Saving" : done) }

    var body: some View {
        HStack(spacing: 10) {
            sign
            Text(says).style(.bodyMedium, goatty.text.c).lineLimit(3).padding(.vertical, 8).frame(maxWidth: .infinity, alignment: .leading)
            if undo { TextAction("Undo", action: onUndo) }
            if failed != nil { TextAction("Try again", action: onRetry) }
            if saving == .done { TextAction("Use in open shells", action: onReload).lineLimit(1) }
        }
        .padding(.leading, 16).padding(.trailing, 6).frame(minHeight: 54).frame(maxWidth: 560)
        .plate(goatty.toast.c, Round.large).shadow(color: .black.opacity(0.3), radius: 6, y: 3)
        .padding(12)
        .onChange(of: says, initial: true) { UIAccessibility.post(notification: .announcement, argument: says) }
    }

    @ViewBuilder private var sign: some View {
        if failed != nil {
            Glyph(.circleX, size: 18, tint: goatty.danger.c)
        } else if saving == .now {
            Spinner().scaleEffect(0.89).frame(width: 16, height: 16)
        } else {
            Glyph(.circleCheck, size: 18, tint: goatty.success.c)
        }
    }
}
