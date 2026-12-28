import SwiftUI

/// What the Sync page can do. Every one says what went wrong by itself.
struct SyncActions {
    var again: () -> Void = {}
    var join: (SyncOffer) -> Void = { _ in }
    var start: (SyncHost) -> Void = { _ in }
    var stop: () -> Void = {}
    var turn: (SyncHost, Bool) -> Void = { _, _ in }
    var settle: (String?, String) -> Void = { _, _ in }
    var local: (SyncHost, Bool) -> Void = { _, _ in }
    var go: (Screen) -> Void = { _ in }
    var review: (SyncHost) -> Void = { _ in }
}

extension AppState {
    /// Something about shared settings that takes a while.
    func sync(_ said: String? = nil, done: @escaping @MainActor () -> Void = {}, work: @escaping @Sendable () throws -> Void) {
        syncing += 1
        run(work, done: {
            self.syncing -= 1
            if let said { self.say(said) }
            done()
        }, failed: {
            self.syncing -= 1
            self.say($0.words)
        })
    }
}

// ---- turning a host on or off ----

/// Turning a host on may need an answer first.
private struct Turning {
    struct Differs {
        let host: SyncHost
        let what: [String]
    }

    var differs: Differs?
    var elsewhere: SyncHost?
}

@MainActor private func followHost(_ state: AppState, _ h: SyncHost, keep: Bool) {
    let device = h.device
    state.sync { [core = state.core] in try core.app.followSync(device: device, keep: keep) }
}

/// Share a host's settings, or let it keep its own. Asks first where something would be lost.
@MainActor private func turnSharing(_ state: AppState, _ h: SyncHost, _ on: Bool, ask: Binding<Turning>) {
    let device = h.device
    if !on {
        state.sync("\(h.name) keeps what it has now") { [core = state.core] in try core.app.leaveSync(device: device) }
    } else if h.standing == .elsewhere {
        ask.wrappedValue.elsewhere = h
    } else if !h.connected {
        followHost(state, h, keep: true)
    } else {
        state.run({ [core = state.core] in try core.app.syncDifferences(device: device) }, done: { what in
            if what.isEmpty { followHost(state, h, keep: false) } else { ask.wrappedValue.differs = Turning.Differs(host: h, what: what) }
        })
    }
}

/// The questions that turning a host on may bring.
private struct TurnQuestions: ViewModifier {
    let state: AppState
    @Binding var turning: Turning

    func body(content: Content) -> some View {
        content
            .bottom(of: $turning.differs) { a, leave in
                Choices(title: "\(a.host.name) has its own settings", options: [
                    Option(true, "Keep what it has set", a.what.joined(separator: ", "), icon: .hand),
                    Option(false, "Replace it", "It gets what the others have", icon: .replace),
                ]) { keep in
                    followHost(state, a.host, keep: keep)
                    leave {}
                }
            }
            .ask(of: $turning.elsewhere) { h in
                Ask("Combine both?", confirm: "Combine", onConfirm: {
                    turning.elsewhere = nil
                    followHost(state, h, keep: false)
                }, onDismiss: { turning.elsewhere = nil }) {
                    BodyText("\(h.name) already shares settings with others. Together they become one setup. Where they differ, you choose.")
                }
            }
    }
}

/// A choice in a sheet, with nothing chosen yet.
private struct Choices<T: Equatable>: View {
    let title: String
    let options: [Option<T>]
    let onPick: (T) -> Void

    var body: some View {
        SheetTitle(title)
        RowGroup {
            ForEach(options.indices, id: \.self) { i in
                let o = options[i]
                ChoiceItem(o.label, o.detail, selected: false, icon: o.icon) { onPick(o.value) }
            }
        }
        .padding(.horizontal, 12)
    }
}

// ---- the page ----

struct SyncScreen: View {
    let state: AppState
    @State private var turning = Turning()
    @State private var stopping = false

    init(state: AppState) { self.state = state }

    var body: some View {
        let view = state.core.sync
        let connected = state.core.hosts.filter { $0.phase == .connected }.map { $0.host.id }
        Page("Sync", onBack: { state.back() }) {
            SyncPage(view: view, busy: state.syncing > 0, preferred: state.setupHost, on: actions)
        }
        .watching(state.core, .sync)
        .task(id: connected) { again() }
        .modifier(TurnQuestions(state: state, turning: $turning))
        .ask($stopping) {
            Ask("Stop on this phone?", confirm: "Stop", onConfirm: { stop() }, onDismiss: { stopping = false }) {
                BodyText("Your hosts go on sharing. A change on this phone then counts for one host only.")
            }
        }
    }

    private func again() {
        state.run({ [core = state.core] in core.app.syncNow() })
    }

    private func stop() {
        stopping = false
        state.sync { [core = state.core] in core.app.stopSync() }
    }

    private var actions: SyncActions {
        let core = state.core
        return SyncActions(
            again: { again() },
            join: { o in
                let device = o.device
                state.sync("Changes here now reach \(names(o.hosts))") { try core.app.joinSync(device: device) }
            },
            start: { h in
                let host = h.hostId ?? ""
                state.sync { try core.app.startSync(host: host) }
            },
            stop: { stopping = true },
            turn: { h, on in turnSharing(state, h, on, ask: $turning) },
            settle: { key, device in state.sync { try core.app.settleConflict(key: key, device: device) } },
            local: { h, share in
                let device = h.device
                state.sync { try core.app.settleLocal(device: device, share: share) }
            },
            go: { state.go($0) },
            review: { h in
                state.setupHost = h.hostId
                state.go(.plugins)
            }
        )
    }
}

struct SyncPage: View {
    let view: SyncView
    var busy = false
    var preferred: String? = nil
    var on = SyncActions()

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if view.on {
                SyncShared(view: view, busy: busy, on: on)
            } else if !view.offers.isEmpty {
                SyncOffers(view: view, busy: busy, on: on)
            } else {
                SyncStart(view: view, busy: busy, preferred: preferred, on: on)
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

/// Hosts share settings already, set up on a computer.
private struct SyncOffers: View {
    let view: SyncView
    let busy: Bool
    let on: SyncActions

    var body: some View {
        ForEach(view.offers, id: \.device) { o in offer(o) }
    }

    private func offer(_ o: SyncOffer) -> some View {
        let by = o.by.filter { !o.hosts.contains($0) }
        let title = o.hosts.count == 1 ? "\(o.hosts[0]) shares its settings" : "\(names(o.hosts)) share settings"
        let who = by.isEmpty ? "" : "Set up by \(names(by)). "
        return EmptyNote(.arrowLeftRight, title, who + "Join, and what you change on this phone reaches all of them.") {
            PrimaryButton("Join", .arrowLeftRight, enabled: !busy, busy: busy) { on.join(o) }
        }
    }
}

private struct SyncStart: View {
    let view: SyncView
    let busy: Bool
    let preferred: String?
    let on: SyncActions
    @State private var picked: String?

    init(view: SyncView, busy: Bool, preferred: String?, on: SyncActions) {
        self.view = view
        self.busy = busy
        self.preferred = preferred
        self.on = on
    }

    var body: some View {
        let ready = view.hosts.filter { $0.connected && $0.standing == .undecided }
        EmptyNote(.arrowLeftRight, "One setup for all your hosts", "The same prompt, aliases, snippets and plugins everywhere. Change something once, and every host gets it.")
        if ready.isEmpty {
            waiting
        } else {
            choose(ready)
        }
    }

    @ViewBuilder private var waiting: some View {
        if view.busy || view.hosts.contains(where: { $0.connected && $0.standing == .away }) {
            Waiting(what: "Asking your hosts")
        } else {
            NoticeCard(goatty.accentTone, "Connect to a host first", "Its settings are what the others get.", icon: .plug) {
                QuietButton("Show hosts", .server) { on.go(.hosts) }
            }
        }
    }

    /// The one picked, or the one the settings are about, or any.
    private func source(_ ready: [SyncHost]) -> SyncHost {
        if let h = ready.first(where: { $0.hostId == picked }) { return h }
        if let h = ready.first(where: { $0.hostId == preferred }) { return h }
        return ready[0]
    }

    @ViewBuilder private func choose(_ ready: [SyncHost]) -> some View {
        let from = source(ready)
        SectionTitle("Start with the settings of")
        RowGroup {
            ForEach(ready.indices, id: \.self) { i in
                let h = ready[i]
                ChoiceItem(h.name, selected: h.device == from.device) { picked = h.hostId }
            }
        }
        PrimaryButton("Start with \(from.name)", .arrowLeftRight, wide: true, enabled: !busy, busy: busy) { on.start(from) }
        BodyText("Nothing changes there. Next you choose who shares it.", goatty.muted.c)
    }
}

private struct SyncShared: View {
    let view: SyncView
    let busy: Bool
    let on: SyncActions

    private var following: [SyncHost] { view.hosts.filter { $0.follows } }
    private var working: Bool { busy || view.busy }

    var body: some View {
        status
        if !view.conflicts.isEmpty { SyncConflicts(all: view.conflicts, on: on) }
        if !view.devices.isEmpty || view.hosts.contains(where: { (!$0.local.isEmpty || !$0.reviews.isEmpty) && $0.follows }) {
            SyncYours(view: view, on: on)
        }
        SectionTitle("Hosts")
        RowGroup {
            ForEach(view.hosts.indices, id: \.self) { i in SyncRow(h: view.hosts[i], on: on, working: working) }
        }
        if !view.trusted.isEmpty { trusted }
        RowGroup {
            Item("Stop on this phone", "Your hosts go on sharing", icon: .unlink, onClick: on.stop)
        }
    }

    private var title: String {
        if working { return "Syncing" }
        if let news = view.news(), news.1 { return news.0 }
        if following.isEmpty { return "No host shares yet" }
        let waiting = following.filter { $0.standing != .synced }
        if waiting.isEmpty { return "Everything is up to date" }
        return waiting.count == 1 ? "Waiting for \(waiting[0].name)" : "Waiting for \(waiting.count) hosts"
    }

    private var detail: String {
        let n = following.count
        if n == 0 || (n == 1 && view.hosts.contains { $0.standing == .undecided }) { return "Turn on the hosts that should share" }
        return count(n, what: "host", none: "") + (n == 1 ? " shares its setup" : " share one setup")
    }

    private var status: some View {
        let decide = view.news()?.1 == true
        let fine = following.allSatisfy { $0.standing == .synced } && !decide
        return RowGroup {
            Item(title, detail)
                .leading {
                    IconTile(fine ? .check : .arrowLeftRight, tint: fine ? goatty.success.c : goatty.text.c, badge: decide ? goatty.warning.c : nil)
                }
                .controls {
                    if working {
                        Spinner().frame(width: 48, height: 48)
                    } else {
                        IconAction(.refresh, "Sync now", action: on.again)
                    }
                }
        }
    }

    @ViewBuilder private var trusted: some View {
        SectionTitle("Who can change them")
        RowGroup {
            ForEach(view.trusted, id: \.device) { d in
                Item(d.thisPhone ? "This phone" : d.name, "Key \(d.device.prefix(8))", icon: d.thisPhone ? .smartphone : .laptop)
            }
        }
    }
}

private struct SyncRow: View {
    let h: SyncHost
    let on: SyncActions
    let working: Bool

    private var detail: String {
        if working && h.connected && h.standing == .waiting && h.problem == nil { return "Getting the changes" }
        return h.words()
    }

    var body: some View {
        let can = !h.busy && !h.device.isEmpty && h.standing != .tooOld
        let tap: (() -> Void)? = h.device.isEmpty ? nil : { on.go(.syncHost(h.device)) }
        Item(h.name, detail, onClick: tap)
            .trailing {
                if h.busy {
                    Spinner()
                } else if !h.device.isEmpty {
                    Glyph(.chevronRight, size: 18, tint: goatty.faint.c)
                }
            }
            .controls {
                Flip(on: h.follows, enabled: can, onChange: { on.turn(h, $0) }).accessibilityLabel("Share settings with \(h.name)")
            }
    }
}

extension SyncView {
    /// What's worth knowing before the page is opened, and whether something waits for the user.
    func news() -> (String, Bool)? {
        var waiting = conflicts.count
        waiting += devices.filter { !$0.ignored }.count
        waiting += hosts.filter { $0.follows && (!$0.local.isEmpty || !$0.reviews.isEmpty) }.count
        let following = hosts.filter { $0.follows }.count
        if waiting > 0 { return (waiting == 1 ? "1 thing waits for you" : "\(waiting) things wait for you", true) }
        if on && following > 1 { return ("\(following) hosts share one setup", false) }
        if !offers.isEmpty { return ("Your hosts share settings already", false) }
        return nil
    }
}

extension SyncHost {
    /// How it stands, on one line.
    func words() -> String {
        switch standing {
        case .synced:
            return own.isEmpty ? "Up to date" : "Up to date, \(count(own.count, what: "setting", none: "")) of its own"
        case .waiting:
            if !connected { return "Gets changes when it connects" }
            return busy ? "Getting the changes" : problem ?? "Hasn't got everything yet"
        case .separate: return "Keeps its own settings"
        case .undecided: return "Has its own settings"
        case .elsewhere: return "Shares settings with others"
        case .away: return follows ? "Shares, but this phone can't reach it" : "Not connected"
        case .tooOld: return "Its goattyd needs an update"
        }
    }
}

/// Settings that were changed on two devices at the same time.
private struct SyncConflicts: View {
    let all: [SyncConflict]
    let on: SyncActions
    @State private var open: SyncConflict?
    @State private var from = false

    init(all: [SyncConflict], on: SyncActions) {
        self.all = all
        self.on = on
    }

    var body: some View {
        SectionTitle("Changed on two devices")
        BodyText("Hosts keep what they have until you choose.", goatty.muted.c)
            .bottom($from) { leave in
                Choices(title: "Take all from", options: devices) { device in
                    on.settle(nil, device)
                    leave {}
                }
            }
        RowGroup {
            ForEach(all.indices, id: \.self) { i in row(all[i]) }
            if all.count > 1 {
                Item("Take all from one device", icon: .check, onClick: { from = true })
            }
        }
        .bottom(of: $open) { c, leave in
            Choices(title: "\(c.name) on \(c.host ?? "all hosts")", options: c.sides.map { Option($0.device, $0.value, "\($0.by), \(ago($0.at))") }) { device in
                on.settle(c.key, device)
                leave {}
            }
        }
    }

    private func row(_ c: SyncConflict) -> some View {
        let title = c.name + (c.host.map { " on \($0)" } ?? "")
        let sides = c.sides.map { "\($0.by): \($0.value)" }.joined(separator: "\n")
        return Item(title, sides, icon: .triangleAlert, iconTint: goatty.warningTone.front, detailLines: 4, onClick: { open = c })
            .trailing { Leads() }
    }

    /// Every device that's on a side, once.
    private var devices: [Option<String>] {
        var seen = Set<String>()
        var options: [Option<String>] = []
        for side in all.flatMap({ $0.sides }) where seen.insert(side.device).inserted {
            let n = all.filter { c in c.sides.contains { $0.device == side.device } }.count
            options.append(Option(side.device, side.by, count(n, what: "setting", none: "")))
        }
        return options
    }
}

/// What only the user can decide.
private struct SyncYours: View {
    let view: SyncView
    let on: SyncActions
    @State private var asking: SyncHost?

    init(view: SyncView, on: SyncActions) {
        self.view = view
        self.on = on
    }

    var body: some View {
        let new = view.devices.filter { !$0.ignored }
        let ignored = view.devices.filter { $0.ignored }
        let local = view.hosts.filter { !$0.local.isEmpty && $0.follows }
        let reviews = view.hosts.filter { !$0.reviews.isEmpty && $0.follows }
        VStack(alignment: .leading, spacing: 12) {
            if !new.isEmpty || !local.isEmpty || !reviews.isEmpty {
                SectionTitle("For you to decide")
                RowGroup {
                    ForEach(new, id: \.device) { d in SyncDeviceRow(d: d, on: on) }
                    ForEach(local.indices, id: \.self) { i in changed(local[i]) }
                    ForEach(reviews.indices, id: \.self) { i in review(reviews[i]) }
                }
            }
            if !ignored.isEmpty {
                SectionTitle("Ignored devices")
                RowGroup {
                    ForEach(ignored, id: \.device) { d in SyncDeviceRow(d: d, on: on) }
                }
            }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
        .bottom(of: $asking) { h, leave in
            LocalChoice(view: view, h: h) { share in
                on.local(h, share)
                leave {}
            }
        }
    }

    private func changed(_ h: SyncHost) -> some View {
        let detail: String = if h.local.count == 1 { "\(h.local[0].name), now \(h.local[0].value)" } else { brief(h.local) }
        return Item("Changed on \(h.name) itself", detail, icon: .squareTerminal, onClick: { asking = h })
            .trailing { Leads() }
    }

    private func review(_ h: SyncHost) -> some View {
        let tap: (() -> Void)? = h.hostId == nil ? nil : { on.review(h) }
        return Item("\(names(h.reviews.map { $0.plugin })) on \(h.name)", h.reviews.first?.why, icon: .puzzle, onClick: tap)
            .trailing { Leads() }
    }

    private func brief(_ all: [SharedValue]) -> String {
        let first = all.prefix(2).map { $0.name }.joined(separator: ", ")
        return all.count > 2 ? first + " and \(all.count - 2) more" : first
    }
}

/// What becomes of something that was changed on a host itself.
private struct LocalChoice: View {
    let view: SyncView
    let h: SyncHost
    let onPick: (Bool) -> Void

    private var one: SharedValue? { h.local.count == 1 ? h.local[0] : nil }

    /// Those with a value of their own don't change either way.
    private var but: String {
        guard let one else { return "" }
        let others = view.hosts.filter { $0.follows && $0.device != h.device }
        let apart = others.filter { x in (x.own + x.local).contains { $0.key == one.key } }
        if apart.isEmpty { return "" }
        return "\nBut not \(names(apart.map { $0.name })), with \(apart.count == 1 ? "its" : "their") own value"
    }

    private var everywhere: String {
        if let one { return "They change from \(one.shared) to \(one.value)\(but)" }
        return h.local.map { "\($0.name): \($0.value), was \($0.shared)" }.joined(separator: "\n")
    }

    private var here: String {
        if let one { return "What all share stays \(one.shared)" }
        return "The others stay as they are"
    }

    var body: some View {
        Choices(title: one?.name ?? "\(h.local.count) changes on \(h.name)", options: [
            Option(true, "Use it on all hosts", everywhere, icon: .arrowLeftRight),
            Option(false, "Keep it on \(h.name) only", here, icon: .server),
        ], onPick: onPick)
    }
}

private struct SyncDeviceRow: View {
    let d: NewDevice
    let on: SyncActions

    var body: some View {
        Item(d.name, d.ignored ? "Ignored on this phone" : "New, not trusted yet", icon: .laptop, onClick: { on.go(.trustDevice(d.device)) })
            .trailing { Leads() }
    }
}

// ---- one host ----

struct SyncHostScreen: View {
    let state: AppState
    let device: String
    @State private var turning = Turning()

    init(state: AppState, device: String) {
        self.state = state
        self.device = device
    }

    var body: some View {
        let view = state.core.sync
        let h = view.hosts.first { $0.device == device }
        Page(h?.name ?? "Host", onBack: { state.back() }) {
            if let h {
                SyncHostPage(
                    h: h, on: view.on, busy: state.syncing > 0,
                    onTurn: { turnSharing(state, h, $0, ask: $turning) },
                    onDrop: { drop(h, $0) }
                )
            } else {
                EmptyNote(.server, "This host is gone")
            }
        }
        .watching(state.core, .sync)
        .modifier(TurnQuestions(state: state, turning: $turning))
    }

    private func drop(_ h: SyncHost, _ value: SharedValue) {
        let device = h.device
        let key = value.key
        state.sync { [core = state.core] in try core.app.dropOwn(device: device, key: key) }
    }
}

struct SyncHostPage: View {
    let h: SyncHost
    let on: Bool
    var busy = false
    var onTurn: (Bool) -> Void = { _ in }
    var onDrop: (SharedValue) -> Void = { _ in }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            if let problem = h.problem, h.follows {
                NoticeCard(goatty.warningTone, "Not everything arrived", problem, icon: .triangleAlert)
            }
            sharing
            if h.follows { own }
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    private var sharing: some View {
        let detail = h.follows && h.problem != nil ? "Hasn't got everything yet" : h.words()
        return RowGroup {
            SwitchItem("Share settings", detail, on: h.follows, enabled: on && !busy && h.standing != .tooOld, onChange: onTurn)
            if let synced = h.synced { Item("Last checked", ago(synced)) }
        }
    }

    @ViewBuilder private var own: some View {
        SectionTitle("Different on this host")
        if h.own.isEmpty {
            BodyText("Nothing. To change something for \(h.name) only, pick it at the top of a settings page.", goatty.muted.c)
        } else {
            RowGroup {
                ForEach(h.own.indices, id: \.self) { i in OwnRow(v: h.own[i], busy: busy, onDrop: onDrop) }
            }
        }
    }
}

private struct OwnRow: View {
    let v: SharedValue
    let busy: Bool
    let onDrop: (SharedValue) -> Void
    @State private var open = false

    init(v: SharedValue, busy: Bool, onDrop: @escaping (SharedValue) -> Void) {
        self.v = v
        self.busy = busy
        self.onDrop = onDrop
    }

    var body: some View {
        Item(v.name, "\(v.value)\nOn the others: \(v.shared)", detailLines: 3)
            .controls {
                IconAction(.ellipsis, "More for \(v.name)", enabled: !busy) { open = true }
                    .dropdown($open) {
                        MenuItem("Use the shared value", .rotateCcw) { onDrop(v) }
                    }
            }
    }
}

// ---- a new device ----

struct TrustDeviceScreen: View {
    let state: AppState
    let device: String
    @State private var review: TrustReview?

    init(state: AppState, device: String) {
        self.state = state
        self.device = device
    }

    var body: some View {
        // Its changes may become more while the user looks.
        let of = state.core.sync.devices.first { $0.device == device }
        Page(review?.name ?? "New device", onBack: { state.back() }) {
            if let r = review {
                TrustPage(
                    r: r, device: device, ignored: of?.ignored == true, busy: state.syncing > 0,
                    onIgnore: { ignore(!(of?.ignored ?? false)) },
                    onTrust: { trust(r.name, theirs: $0) }
                )
            } else {
                Waiting(what: "Comparing the settings")
            }
        }
        .watching(state.core, .sync)
        .task(id: of?.changes) {
            guard of != nil else { return }
            state.run({ [core = state.core, device] in core.app.reviewDevice(device: device) }, done: { review = $0 })
        }
    }

    private func ignore(_ yes: Bool) {
        state.run({ [core = state.core, device] in core.app.ignoreDevice(device: device, ignore: yes) })
        state.back()
    }

    private func trust(_ name: String, theirs: Bool) {
        state.sync("\(name) is trusted", done: { state.back() }) { [core = state.core, device] in
            try core.app.trustDevice(device: device, theirs: theirs)
        }
    }
}

struct TrustPage: View {
    let r: TrustReview
    let device: String
    var ignored = false
    var busy = false
    var onIgnore: () -> Void = {}
    var onTrust: (Bool) -> Void = { _ in }

    private var question: String {
        let first = "Once you trust \(r.name), it can change the shell settings of all hosts that share them."
        return r.others.isEmpty ? first : first + " So can \(names(r.others)), which it trusts."
    }

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            about
            if r.changes.isEmpty { same } else { differences }
            ignoring
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private var about: some View {
        NoticeCard(goatty.accentTone, "Is this one of yours?", question, icon: .laptop)
        if !r.acceptedBy.isEmpty {
            NoticeCard(goatty.warningTone, "\(names(r.acceptedBy)) already \(r.acceptedBy.count == 1 ? "uses" : "use") its changes", "It signed in there. Trusting it brings them to all hosts.", icon: .info)
        }
        RowGroup {
            Item("Its key begins with \(device.prefix(8))", "To compare, run goattyd sync status on that computer. A phone shows its own on the Sync page.", icon: .keyRound)
        }
    }

    @ViewBuilder private var same: some View {
        BodyText("Its settings are the same as yours. Nothing changes now.", goatty.muted.c)
        PrimaryButton("Trust it", .shieldCheck, wide: true, enabled: !busy, busy: busy) { onTrust(true) }
    }

    @ViewBuilder private var differences: some View {
        SectionTitle(count(r.changes.count, what: "setting", none: "") + (r.changes.count == 1 ? " differs" : " differ"))
        RowGroup {
            ForEach(r.changes.indices, id: \.self) { i in difference(r.changes[i]) }
        }
        PrimaryButton("Trust and use its settings", .shieldCheck, wide: true, enabled: !busy, busy: busy) { onTrust(true) }
        QuietButton("Trust, but keep the current ones", .hand, wide: true, enabled: !busy) { onTrust(false) }
    }

    private func difference(_ c: TrustedChange) -> some View {
        Item(c.name + (c.host.map { " on \($0)" } ?? ""))
            .below {
                VStack(alignment: .leading, spacing: 0) {
                    SideLine(who: "This phone", value: c.here)
                    SideLine(who: r.name, value: c.theirs)
                }
            }
            .trailing {
                if c.both { Pill("Both changed it", goatty.warningTone) }
            }
    }

    @ViewBuilder private var ignoring: some View {
        if !ignored { BodyText("Ignored, this phone stops asking. Hosts that use its changes go on doing so. You can trust it later.", goatty.muted.c) }
        QuietButton(ignored ? "Ask about it again" : "Ignore it", ignored ? .eye : .eyeOff, wide: true, enabled: !busy, action: onIgnore)
    }
}

private struct SideLine: View {
    let who: String
    let value: String

    var body: some View {
        Text("\(who): \(value)").style(.bodyMedium, goatty.muted.c).lineLimit(2)
    }
}
