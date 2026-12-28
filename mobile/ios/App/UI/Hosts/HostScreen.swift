import SwiftUI

/// What the page can do.
struct HostActions {
    var connect: () -> Void = {}
    var disconnect: () -> Void = {}
    var install: (_ endSessions: Bool) -> Void = { _ in }
    var forgetHostKey: () -> Void = {}
    var setUpKey: () -> Void = {}
    var open: (SessionView) -> Void = { _ in }
    var shell: () -> Void = {}
    var end: (SessionView) -> Void = { _ in }
    /// One of its connections.
    var edit: (String) -> Void = { _ in }
    /// Which connection to try first; nil: the app chooses.
    var first: (String?) -> Void = { _ in }
    var remove: () -> Void = {}
    var color: (UInt8?) -> Void = { _ in }
    /// Up (-1) or down (1) in the list.
    var move: (Int32) -> Void = { _ in }
    var resetData: () -> Void = {}
    var back: () -> Void = {}
    var openTailscale: () -> Void = {}
    /// Who may open it without SSH.
    var tailscale: () -> Void = {}
    var pairAgain: () -> Void = {}
    /// Use it through goattyd, or without.
    var way: (Way) -> Void = { _ in }
    /// Let `tmux` keep the terminals.
    var useTmux: () -> Void = {}
}

/// Hosts whose shell stays as it is.
private let LATER = "tools-later"

/// Keeps terminals where goattyd isn't: joins the one that's there, or starts it.
let TMUX = "tmux new -A -s goatty"

struct HostScreen: View {
    let state: AppState
    private let opened: String
    @State private var keyBusy = false
    @State private var counted = 0
    @State private var data: DataUse?
    @State private var later: Set<String>
    @Environment(\.onTop) private var onTop

    init(state: AppState, id: String) {
        self.state = state
        opened = id
        _later = State(initialValue: Set(state.core.prefs.stringArray(forKey: LATER) ?? []))
    }

    /// The connection in use: it may be another one than when this page was opened.
    private var id: String { state.core.hosts.of(opened)?.host.id ?? opened }

    private var ways: [HostView] { state.core.hosts.ways(opened) }

    var body: some View {
        if let view = state.core.hosts.of(opened) {
            page(view)
        } else {
            // Gone: so is its page, once it's the one on top.
            Color.clear.onChange(of: state.top, initial: true) {
                if state.top == .host(opened) { state.back() }
            }
        }
    }

    /// It said no to completing its shell.
    private var dismissed: Bool { ways.contains { later.contains($0.host.id) } }

    private struct Counting: Equatable {
        let counted: Int
        let way: Way
        let onTop: Bool
    }

    private func page(_ view: HostView) -> some View {
        let installing = if case .installing = view.phase { true } else { false }
        // Whether goatty's shell is complete there.
        let fits = view.phase == .connected && view.host.way != .shell && id != DEMO
        let setup = state.core.setups[id]
        let lacking = setup?.plugins.contains { $0.unfitted && $0.enabled } ?? false
        let offered = fits && !dismissed && lacking
        return detail(view, fits: fits)
            .task(id: Counting(counted: counted, way: view.host.way, onTop: onTop)) { await count(view.host.way) }
            // A download's progress comes without a word.
            .task(id: installing) {
                guard installing else { return }
                while !Task.isCancelled {
                    try? await Task.sleep(for: .milliseconds(250))
                    state.core.changed(topic: .hosts)
                }
            }
            .task(id: fits && onTop ? id : nil) {
                if fits && onTop { state.edit({ [core = state.core, id = id] in core.app.loadSetup(host: id) }, failed: { _ in }) }
            }
            .task(id: offered) {
                if offered { state.run({ [core = state.core, id = id] in try core.app.toolsOffered(host: id) }, failed: { _ in }) }
            }
    }

    private func count(_ way: Way) async {
        guard onTop else { return }
        while !Task.isCancelled {
            // What a paired host sends isn't counted.
            if way == .tailscale {
                data = nil
            } else {
                data = await offMain { [core = state.core, id = id] in core.app.dataUse(id: id) }
            }
            try? await Task.sleep(for: .seconds(2))
        }
    }

    private func detail(_ view: HostView, fits: Bool) -> some View {
        let hosts = state.core.hosts
        return HostDetailPage(
            view: view, keyBusy: keyBusy, act: actions(view), opening: state.core.opening != nil, title: hosts.nameOf(view.host),
            data: data, at: hosts.computers().firstIndex(of: view) ?? 0, count: hosts.computers().count, through: hosts.through(view.host),
            ways: ways.map { Connection(way: $0, name: hosts.wayName($0)) },
            tools: { tools(fits) }
        )
    }

    @ViewBuilder private func tools(_ fits: Bool) -> some View {
        if fits, let setup = state.core.setups[id], !dismissed {
            ToolsNotice(state: state, setup: setup, onLater: {
                later.insert(id)
                state.core.prefs.set(Array(later), forKey: LATER)
            })
        }
    }

    private func actions(_ view: HostView) -> HostActions {
        let core = state.core
        let id = self.id
        var act = HostActions()
        act.connect = {
            state.left.subtract(ways.map(\.host.id))
            state.run { core.app.connect(id: id) }
        }
        act.disconnect = {
            state.left.formUnion(ways.map(\.host.id))
            state.run { core.app.disconnect(id: id) }
        }
        act.install = { end in state.run { core.app.installDaemon(id: id, endSessions: end) } }
        act.forgetHostKey = {
            state.run {
                try core.app.forgetHostKey(id: id)
                core.app.connect(id: id)
            }
        }
        act.setUpKey = { setUpKey(view) }
        act.open = { state.open(.session(host: id, session: $0.id)) }
        act.shell = { state.open(.shell(host: id, cwd: nil)) }
        act.end = { s in
            let session = s.id
            state.run {
                try core.app.endSession(id: id, session: session)
                core.reread(.panes)
            }
        }
        act.edit = { state.go(.editHost($0)) }
        act.first = { way in
            state.run {
                try core.app.preferWay(host: id, way: way)
                core.reread(.hosts)
            }
        }
        // Nothing is lost with it, so nothing is asked.
        act.remove = {
            state.run {
                try core.app.forgetHost(id: id)
                core.reread(.hosts)
            }
        }
        act.color = { c in
            state.run {
                try core.app.setHostColor(id: id, ansi: c)
                core.reread(.hosts)
            }
        }
        act.move = { by in
            state.run {
                try core.app.moveHost(id: id, by: by)
                core.reread(.hosts)
            }
        }
        act.resetData = {
            state.run({ core.app.resetDataUse(id: id) }, done: { counted += 1 })
        }
        act.back = { state.back() }
        act.openTailscale = { openTailscale() }
        act.tailscale = { state.go(.hostTailscale(id)) }
        act.pairAgain = { state.go(.scan) }
        act.way = { way in
            state.run {
                core.app.setWay(id: id, way: way)
                core.reread(.hosts)
            }
        }
        act.useTmux = {
            var host = view.host
            host.onConnect = TMUX
            let new = host
            state.run {
                _ = try core.app.saveHost(host: new, password: nil)
                core.reread(.hosts)
            }
        }
        return act
    }

    private func setUpKey(_ view: HostView) {
        let id = self.id
        let current = view.host.key
        let label = state.core.hosts.nameOf(view.host)
        keyBusy = true
        state.run({ [core = state.core] () throws -> SshKey in
            let key = try core.app.setUpKey(host: id, key: current)
            core.reread(.keys)
            return key
        }, done: { key in
            keyBusy = false
            state.say("\(key.name) signs in to \(label) from now on.")
        }, failed: { e in
            keyBusy = false
            if !e.isCancel { state.say(e.words) }
        })
    }
}

/// One way to a host, and what it's called.
struct Connection: Identifiable {
    let way: HostView
    let name: String
    var id: String { way.host.id }
}

/// One host: how it's doing, what runs there, and what can be done about it.
struct HostDetailPage<Tools: View>: View {
    let view: HostView
    let keyBusy: Bool
    let act: HostActions
    let opening: Bool
    let title: String
    let data: DataUse?
    let at: Int
    let count: Int
    let through: String?
    /// All that lead to the host.
    let ways: [Connection]
    @ViewBuilder let tools: () -> Tools

    @State private var ending: SessionView?
    @State private var trusting = false
    @State private var updating = false
    @State private var picking = false
    @State private var menu = false

    init(view: HostView, keyBusy: Bool, act: HostActions, opening: Bool = false, title: String, data: DataUse? = nil, at: Int = 0, count: Int = 1, through: String? = nil, ways: [Connection] = [], @ViewBuilder tools: @escaping () -> Tools) {
        self.view = view
        self.keyBusy = keyBusy
        self.act = act
        self.opening = opening
        self.title = title
        self.data = data
        self.at = at
        self.count = count
        self.through = through
        self.ways = ways
        self.tools = tools
    }

    private var connected: Bool { view.phase == .connected }

    // It runs in the app itself: there's nothing to sign in to.
    private var demo: Bool { view.host.id == DEMO }

    private var hasButton: Bool {
        switch view.phase {
        case .connected, .idle, .connecting: true
        default: false
        }
    }

    var body: some View {
        ScrollViewReader { proxy in
            Page(title, onBack: act.back) {
                head
                state
                if connected { offers }
                if connected { tools() }
                sessions
                if ways.count > 1 { connections }
                HostDetails(view: view, data: data, at: at, count: count, through: through, act: act, onColor: { picking = true }, onOpen: {
                    // It opens downwards, where there may be no room for it.
                    DispatchQueue.main.async { withAnimation { proxy.scrollTo("details") } }
                })
            }
            .actions {
                if demo {
                    IconAction(.trash, "Remove the demo", action: act.remove)
                } else {
                    IconAction(.pencil, "Edit") { act.edit(view.host.id) }
                }
                hostMenu
            }
            .bottom(hasButton) { mainButton }
        }
        .ask(of: $ending) { s in
            Ask("End \(s.name())?", confirm: "End", danger: true, onConfirm: {
                ending = nil
                act.end(s)
            }, onDismiss: { ending = nil }) {
                BodyText("Everything running in it stops, on all your devices.")
            }
        }
        .ask($trusting) {
            Ask("Trust the new key?", confirm: "Forget the old key", danger: true, onConfirm: {
                trusting = false
                act.forgetHostKey()
            }, onDismiss: { trusting = false }) {
                BodyText("Only if you know why \(view.changedKey?.name ?? view.host.label) has a new key, for example after a reinstall. You see the new key before connecting.")
            }
        }
        .ask($updating) {
            Ask("Update and end sessions?", confirm: "End and update", danger: true, onConfirm: {
                updating = false
                act.install(true)
            }, onDismiss: { updating = false }) {
                BodyText("This goattyd is too old to hand its sessions over. Everything running in them stops.")
            }
        }
        .bottom($picking) { leave in
            SheetTitle("Color")
            colors { c in leave { act.color(c) } }
        }
    }

    @ViewBuilder private var mainButton: some View {
        switch view.phase {
        case .connected: PrimaryButton("New shell", .plus, wide: true, busy: opening, action: act.shell)
        case .idle: PrimaryButton("Connect", .plug, wide: true, action: act.connect)
        case .connecting: QuietButton("Cancel", .x, wide: true, action: act.disconnect)
        default: EmptyView()
        }
    }

    /// What's also done with the host, in words.
    @ViewBuilder private var hostMenu: some View {
        let on = switch view.phase {
        case .connected, .reconnecting, .needsUser: true
        default: false
        }
        let tailscale = view.hasTailscale && !demo
        if on || tailscale {
            IconAction(.ellipsis, "More") { menu = true }
                .dropdown($menu) {
                    if tailscale { MenuItem("Pairing and devices", .link, onClick: act.tailscale) }
                    if on { MenuItem("Disconnect", .unlink, onClick: act.disconnect) }
                }
        }
    }

    /// Which host this is, and how it's doing.
    private var head: some View {
        HStack(spacing: 16) {
            HostTile(host: view, size: 56, state: false)
            VStack(alignment: .leading, spacing: 8) {
                Text(view.host.route).style(.bodyMedium, goatty.text.c, mono: true).lineLimit(1)
                if let through { BodyText("Through \(through)", goatty.muted.c) }
                HStack(spacing: 6) {
                    Pill(view.words(), dot: view.color())
                    if view.busy { spinner(16) }
                    if connected, let ms = view.rttMs { Pill("\(ms) ms", icon: .zap) }
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(4)
    }

    private func spinner(_ size: CGFloat) -> Spinner { Spinner(size: size) }

    /// What the connection needs or has to say.
    @ViewBuilder private var state: some View {
        switch view.phase {
        case .failed(let why, let kind): failure(why, kind)
        case .needsUser(let why):
            NoticeCard(goatty.warningTone, "Sign in again", blank(why) ? "The connection dropped." : why, icon: .lock) {
                PrimaryButton("Sign in", .lock, action: act.connect)
            }
        case .reconnecting(let why):
            if view.tailscaleOff {
                TailscaleOff(near: view.host.onLan, onOpen: act.openTailscale)
            } else if !why.isEmpty {
                BodyText(why, goatty.muted.c)
            }
        case .needsDaemon(let problem, let system, let available): daemon(problem, system, available)
        case .installing(let step, let done, let total): installing(step, done, total)
        default: EmptyView()
        }
    }

    private func blank(_ text: String) -> Bool { text.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty }

    private func installing(_ step: InstallStep, _ done: UInt64, _ total: UInt64) -> some View {
        RowGroup {
            Item(step.words(), total > 0 ? "\(size(done)) of \(size(total))" : nil)
            VStack {
                if total > 0 {
                    ProgressView(value: min(1, max(0, Double(done) / Double(total)))).tint(goatty.accent.c)
                } else {
                    Spinner()
                }
            }
            .padding(16).frame(maxWidth: .infinity).tile()
        }
    }

    @ViewBuilder private var offers: some View {
        if view.updateAvailable {
            NoticeCard(goatty.accentTone, "Update for goattyd", "Your sessions keep running.", icon: .download) {
                QuietButton("Update", .download) { act.install(false) }
            }
        }
        if view.host.way == .shell { plain }
        signIn
    }

    /// Only what this login showed: a saved key may not be welcome there anymore.
    @ViewBuilder private var signIn: some View {
        if demo || view.login == .nothing || view.host.way == .tailscale {
            EmptyView()
        } else if view.host.key == nil {
            NoticeCard(goatty.accentTone, "Sign in without a password", "Makes a key on this phone and adds it to the host.", icon: .shieldCheck) {
                QuietButton("Set up a key", .keyRound, busy: keyBusy, action: act.setUpKey)
            }
        } else if view.login == .password {
            NoticeCard(goatty.warningTone, "The key was refused", "You were signed in with the password instead.", icon: .keyRound) {
                QuietButton("Add the key to the host", .keyRound, busy: keyBusy, action: act.setUpKey)
            }
        }
    }

    /// What to expect of a host without goattyd, and what helps.
    @ViewBuilder private var plain: some View {
        if let command = view.host.onConnect {
            RowGroup {
                Item("Runs on connect", command, icon: .play, onClick: { act.edit(view.host.id) })
                    .trailing { Leads() }
            }
        } else {
            NoticeCard(goatty.accentTone, "Shells end with the connection", "Shells here live only as long as the connection. goattyd keeps them, and so does tmux if the host has it.", icon: .unlink) {
                QuietButton("Use goattyd", .package) { act.way(.goattyd) }
                QuietButton("Use tmux", .terminal, action: act.useTmux)
            }
        }
    }

    /// The ways to a host that has more than one. When one fails, the app takes the next.
    @ViewBuilder private var connections: some View {
        let automatic = Option<String?>(nil, "Automatic", "Without SSH if you paired, else what's nearest")
        let options = [automatic] + ways.map { Option<String?>($0.id, $0.name, $0.way.host.route) }
        SectionTitle("Connections")
        RowGroup {
            ForEach(ways) { connection($0) }
            ChoiceRow("Try first", options, chosen: ways.first(where: { $0.way.picked })?.id, icon: .list, onPick: act.first)
        }
    }

    private func connection(_ c: Connection) -> some View {
        Item(c.name, c.way.host.route, detailLines: 1, onClick: { act.edit(c.id) })
            .leading { IconTile(c.way.host.way == .tailscale ? .link : .terminal) }
            .trailing {
                switch c.way.phase {
                case .connected: Pill("In use", goatty.accentTone)
                case .failed: Pill(c.way.words(), goatty.dangerTone)
                default: if c.way.busy { Spinner() }
                }
            }
    }

    @ViewBuilder private var sessions: some View {
        if !view.sessions.isEmpty {
            SectionTitle("Sessions")
            RowGroup {
                ForEach(view.sessions.sorted { $0.id > $1.id }, id: \.id) { sessionRow($0) }
            }
        } else if connected && view.sessionsAt != nil {
            EmptyNote(.squareTerminal, "No sessions", view.host.way == .shell ? "A shell you start ends with the connection." : "A shell you start keeps running when you leave.")
        }
    }

    private func sessionRow(_ s: SessionView) -> some View {
        let here = s.pane != nil
        let tap: (() -> Void)? = connected || here ? { act.open(s) } : nil
        return Item(s.name(), detailLines: 1, onClick: tap)
            // Most have the same name and folder: how old one is tells it apart.
            .below {
                Facts {
                    if let cwd = s.cwd { Fact(.folderOpen, shortPath(cwd), path: true) }
                    if s.created > 0 { Fact(.history, ago(s.created), whole: true) }
                }
            }
            .leading { IconTile(here ? .squareTerminal : .terminal, tint: here ? goatty.accentText.c : goatty.muted.c) }
            .controls {
                if here {
                    Pill("Open", goatty.accentTone)
                } else if s.attached > 0 {
                    Pill("In use")
                }
                if connected {
                    SessionMenu(s: s, onOpen: { act.open(s) }, onEnd: { ending = s })
                }
            }
    }

    @ViewBuilder private func failure(_ why: String, _ kind: FailureKind) -> some View {
        switch kind {
        case .tailscale: TailscaleOff(near: view.host.onLan, onOpen: act.openTailscale)
        case .notPaired:
            NoticeCard(goatty.warningTone, "Not paired anymore", "The host doesn't know this phone. Someone unpaired it, or goatty was set up anew there.", icon: .unlink) {
                PrimaryButton("Pair again", .scanQrCode, action: act.pairAgain)
            }
        case .hostKeyChanged:
            if view.host.way == .tailscale { pairedKeyChanged } else { keyChanged }
        case .hostKeyUnexpected: keyUnexpected
        case .denied:
            NoticeCard(goatty.dangerTone, "Sign-in refused", why, icon: .lock) { again(edit: true) }
        case .network:
            NoticeCard(goatty.dangerTone, "Can't reach \(view.host.address)", why, icon: .globe) { again(edit: true) }
        case .other:
            NoticeCard(goatty.dangerTone, "That didn't work", why, icon: .circleX) { again(edit: false) }
        }
    }

    private var pairedKeyChanged: some View {
        NoticeCard(goatty.dangerTone, "This may not be \(view.host.label)", "It shows another key than when you paired. If goatty was set up anew there, pair again with a code from the computer itself.", icon: .triangleAlert) {
            QuietButton("Leave", .arrowLeft, action: act.back)
            QuietButton("Pair again", .scanQrCode, danger: true, action: act.pairAgain)
        }
    }

    @ViewBuilder private var keyChanged: some View {
        let key = view.changedKey
        // A jump host's key is that host's matter, not the destination's.
        let other: String? = key.flatMap { $0.hostId != view.host.id ? $0.name : nil }
        let way = other != nil ? "The way leads through it. " : ""
        let shows = whoShows(key) + " shows another key than last time. It was reinstalled, or someone is listening in. No password was sent to it."
        NoticeCard(goatty.dangerTone, "This may not be \(other ?? view.host.label)", way + shows, icon: .triangleAlert) {
            QuietButton("Leave", .arrowLeft, action: act.back)
            QuietButton("It has a new key", .keyRound, danger: true) { trusting = true }
        }
        if let key {
            let before = key.saved.map { "\nBefore: \($0)" } ?? ""
            CodeBlock("New: \(key.fingerprint)" + before)
        }
    }

    private var keyUnexpected: some View {
        let shows = whoShows(view.changedKey) + " shows another key than its code said. Maybe something else has its address in this network. No password was sent to it."
        return NoticeCard(goatty.dangerTone, "This may not be \(view.changedKey?.name ?? view.host.label)", shows, icon: .triangleAlert) {
            PrimaryButton("Try again", .refresh, action: act.connect)
            QuietButton("Compare keys", .keyRound, action: act.forgetHostKey)
        }
    }

    /// Who shows the wrong key: of several addresses, the one that answered.
    private func whoShows(_ key: ChangedKey?) -> String {
        guard let key, !key.address.isEmpty, key.address != key.name else { return "It" }
        return "The computer at \(key.address)"
    }

    @ViewBuilder private func again(edit: Bool) -> some View {
        PrimaryButton("Try again", .refresh, action: act.connect)
        if edit { QuietButton("Edit", .pencil) { act.edit(view.host.id) } }
    }

    @ViewBuilder private func daemon(_ problem: DaemonProblem, _ system: String, _ available: UInt64?) -> some View {
        switch problem {
        case .notInstalled:
            NoticeCard(goatty.accentTone, "Install goattyd", "The small program that keeps your terminals running on the host.", icon: .package)
            if let available {
                RowGroup {
                    Item("Goes into ~/.local/share/goatty", icon: .folderOpen)
                    Item("Needs no admin rights, opens no port", icon: .shieldCheck)
                    Item("\(size(available)) for \(system)", icon: .download)
                }
                PrimaryButton("Install", .download, wide: true) { act.install(false) }
                QuietButton("Use it without goattyd", .terminal, wide: true) { act.way(.shell) }
            } else {
                let what = system.isEmpty ? "this system" : system
                BodyText("There's no ready-made goattyd for \(what). Install it there yourself and try again, or use plain shells.", goatty.muted.c)
                PrimaryButton("Use it without goattyd", .terminal, wide: true) { act.way(.shell) }
                QuietButton("Try again", .refresh, wide: true, action: act.connect)
            }
        case .tooOld(let version):
            NoticeCard(goatty.warningTone, "goattyd is too old", "Version \(version ?? "") doesn't work with this app.", icon: .download)
            if available != nil {
                PrimaryButton("Update", .download, wide: true) { act.install(false) }
                QuietButton("Update and end sessions", .circleX, wide: true, danger: true) { updating = true }
            } else {
                CodeBlock("goatty update")
            }
            without
        case .tooNew(let version):
            NoticeCard(goatty.warningTone, "Update this app", "goattyd \(version ?? "") on the host is newer than the app understands.", icon: .download) {
                QuietButton("Try again", .refresh, action: act.connect)
            }
            without
        }
    }

    /// Plain shells work whatever goattyd is there. A host that is only known over Tailscale has none.
    @ViewBuilder private var without: some View {
        if view.host.way != .tailscale {
            QuietButton("Use it without goattyd", .terminal, wide: true) { act.way(.shell) }
        }
    }

    private func colors(_ pick: @escaping (UInt8?) -> Void) -> some View {
        VStack(alignment: .leading, spacing: 14) {
            BodyText("Marks the host and its tabs everywhere in the app.", goatty.muted.c)
            ForEach([1, 9], id: \.self) { (first: Int) in
                HStack(spacing: 0) {
                    ForEach(first..<(first + 6), id: \.self) { (c: Int) in
                        swatch(c, pick)
                        if c < first + 5 { Spacer(minLength: 0) }
                    }
                }
            }
            QuietButton("Pick one for me", .palette, wide: true) { pick(nil) }
        }
        .padding(.horizontal, 20)
    }

    private func swatch(_ c: Int, _ pick: @escaping (UInt8?) -> Void) -> some View {
        let color: UInt32 = goatty.terminal.indices.contains(c) ? goatty.terminal[c] : 0
        let mine: UInt32 = view.color
        let on = color == mine
        return Button { pick(UInt8(c)) } label: {
            Circle().fill(color.c).padding(6).frame(width: 48, height: 48)
                .overlay { if on { Glyph(.check, size: 18, tint: goatty.bg.c) } }
                .contentShape(.circle)
        }
        .buttonStyle(.plain).accessibilityLabel("Color \(c)").accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// What else can be done with a session, in words: ending one is too much for an icon alone.
private struct SessionMenu: View {
    let s: SessionView
    let onOpen: () -> Void
    let onEnd: () -> Void
    @State private var open = false

    var body: some View {
        IconAction(.ellipsis, "Options for \(s.name())") { open = true }
            .dropdown($open) {
                MenuItem("Open", .squareTerminal, onClick: onOpen)
                MenuItem("End session", .circleX, danger: true, onClick: onEnd)
            }
    }
}

/// What's good to know once in a while.
private struct HostDetails: View {
    let view: HostView
    let data: DataUse?
    let at: Int
    let count: Int
    let through: String?
    let act: HostActions
    let onColor: () -> Void
    let onOpen: () -> Void
    @State private var open = false

    private struct Line: Identifiable {
        let name: String
        let value: String
        var id: String { name }
    }

    private var lines: [Line] {
        let way: String? = switch view.host.way {
        case .tailscale: view.host.pairedWay(view.near)
        case .shell: "Over SSH, without goattyd"
        case .goattyd: nil
        }
        let signedIn: String? = switch view.login {
        case .key?: "SSH key"
        case .keyAndMore?: "SSH key and code"
        case .password?: "Password"
        case .nothing?: "Nothing, none was asked for"
        case nil: nil
        }
        let hostname: String? = view.host.way != .shell ? view.hostname : nil
        let system: String? = view.os.map { $0.prefix(1).uppercased() + String($0.dropFirst()) }
        let version: String? = view.daemonVersion.flatMap { $0.isEmpty ? nil : $0 }
        let all: [(String, String?)] = [
            ("Connected", way),
            ("Through", through),
            ("Reached at", view.reachedAt),
            ("Signed in with", signedIn),
            ("Hostname", hostname),
            ("System", system),
            ("goattyd", version),
        ]
        return all.compactMap { pair in pair.1.map { Line(name: pair.0, value: $0) } }
    }

    var body: some View {
        RowGroup {
            Item("Details", icon: .info, onClick: {
                open.toggle()
                if open { onOpen() }
            })
            .trailing {
                Glyph(open ? .chevronUp : .chevronDown, open ? "Hide" : "Show", size: 18, tint: goatty.faint.c).padding(.trailing, 6)
            }
            if open {
                facts
                usage
                if view.hasTailscale && view.host.id != DEMO {
                    Item("Pairing and devices", "Who may open it without SSH", icon: .link, onClick: act.tailscale)
                        .trailing { Leads() }
                }
                Item("Color", icon: .palette, onClick: onColor)
                    .trailing { Dot(view.color.c, size: 16).padding(.trailing, 6) }
                if count > 1 {
                    Item("Place in the list", "\(at + 1) of \(count)", icon: .list)
                        .controls {
                            IconAction(.chevronUp, "Move up", tint: goatty.text.c, enabled: at > 0) { act.move(-1) }
                            IconAction(.chevronDown, "Move down", tint: goatty.text.c, enabled: at < count - 1) { act.move(1) }
                        }
                }
            }
        }
        .padding(.top, 8)
        .id("details")
    }

    @ViewBuilder private var facts: some View {
        let all = lines
        if !all.isEmpty {
            VStack(spacing: 12) {
                ForEach(all) { line in
                    HStack(alignment: .top, spacing: 16) {
                        Text(line.name).style(.bodyMedium, goatty.muted.c).frame(width: 116, alignment: .leading)
                        Text(line.value).style(.bodyMedium, goatty.text.c).frame(maxWidth: .infinity, alignment: .leading)
                    }
                }
            }
            .padding(16).frame(maxWidth: .infinity).tile()
        }
    }

    @ViewBuilder private var usage: some View {
        if let data {
            let all = data.received + data.sent
            Item("\(size(all)) of data", counted(data), icon: .activity)
                .controls {
                    if all > 0 { IconAction(.rotateCcw, "Count from zero", action: act.resetData) }
                }
        }
    }

    private func counted(_ data: DataUse) -> String {
        var parts: [String] = []
        if data.cellular > 0 { parts.append("\(size(data.cellular)) of it over cellular") }
        if data.since > 0 { parts.append("Counted since \(date(data.since))") }
        return parts.joined(separator: "\n")
    }

    private func date(_ at: UInt64) -> String {
        Date(timeIntervalSince1970: TimeInterval(at)).formatted(date: .abbreviated, time: .omitted)
    }
}
