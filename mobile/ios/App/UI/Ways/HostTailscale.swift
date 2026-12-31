import SwiftUI

/// Who may open a host without SSH: over Tailscale, or in its network.
struct HostTailscaleScreen: View {
    let state: AppState
    private let opened: String
    @State private var now: HostTailscale?
    @State private var error: String?
    @State private var busy = false
    /// Counts changes: what was asked before one is old news after it.
    @State private var changes = 0
    @Environment(\.onTop) private var onTop
    @Environment(\.scenePhase) private var phase

    init(state: AppState, id: String) {
        self.state = state
        opened = id
    }

    /// The connection in use: it may be another one than when this page was opened.
    private var id: String { state.core.hosts.of(opened)?.host.id ?? opened }

    private struct Polling: Equatable {
        let id: String
        let open: Bool
        let on: Bool
    }

    var body: some View {
        if let view = state.core.hosts.of(opened) {
            page(view)
        } else {
            Color.clear.onAppear { if state.top == .hostTailscale(opened) { state.back() } }
        }
    }

    private func page(_ view: HostView) -> some View {
        let host = view.host
        let polling = Polling(id: id, open: now?.pairing != nil, on: onTop && phase != .background)
        return HostTailscalePage(
            host: state.core.hosts.nameOf(host), now: now, error: error, busy: busy, over: host.way == .tailscale, near: view.near,
            act: actions(host)
        )
        // Devices knock while a pairing is open; otherwise little changes by itself.
        .task(id: polling) { await poll(polling) }
    }

    private func poll(_ polling: Polling) async {
        guard polling.on else { return }
        let core = state.core
        let id = polling.id
        while !Task.isCancelled {
            let asked = changes
            if !busy {
                do {
                    let answer = try await offMain { try core.app.hostTailscale(host: id) }
                    if Task.isCancelled { return }
                    if !busy && changes == asked { now = answer }
                    error = nil
                } catch let why {
                    if Task.isCancelled { return }
                    if !busy && changes == asked { error = why.words }
                }
            }
            try? await Task.sleep(for: .seconds(polling.open ? 1 : 5))
        }
    }

    private func change(_ work: @escaping @Sendable () throws -> HostTailscale) {
        busy = true
        changes += 1
        state.run(work, done: { result in
            now = result
            busy = false
        }, failed: { e in
            busy = false
            state.say(e.words)
        })
    }

    private func actions(_ host: Host) -> TailscaleActions {
        let core = state.core
        let id = self.id
        return TailscaleActions(
            back: { state.back() },
            available: { on in change { try core.app.setAvailable(host: id, on: on) } },
            nearby: { on in change { try core.app.setNear(host: id, on: on) } },
            pairing: { on in change { try core.app.setPairingOpen(host: id, open: on) } },
            decide: { r, yes in change { try core.app.decidePairing(host: id, request: r.id, accept: yes) } },
            share: { d, on in change { try core.app.letShare(host: id, key: d.key, share: on) } },
            revoke: { d in
                if d.thisPhone && host.way == .tailscale {
                    unpair()
                } else {
                    change { try core.app.revokeDevice(host: id, key: d.key) }
                }
            },
            thisPhone: { pairThisPhone(state.core.hosts.nameOf(host)) },
            copy: {
                copy($0)
                state.say("Copied")
            }
        )
    }

    private func unpair() {
        busy = true
        changes += 1
        state.run({ [core = state.core, id = id] in try core.app.unpairThisPhone(host: id) }, done: {
            busy = false
            state.say("Unpaired")
            if state.top == .hostTailscale(opened) { state.back() }
        }, failed: { e in
            busy = false
            state.say(e.words)
        })
    }

    private func pairThisPhone(_ label: String) {
        busy = true
        state.run({ [core = state.core, id = id] () throws -> String in
            let added = try core.app.pairOverSsh(host: id)
            core.reread(.hosts)
            return added
        }, done: { added in
            busy = false
            state.say("\(label) works without SSH now")
            state.replace(.nextSteps(added, fresh: true))
        }, failed: { e in
            busy = false
            state.say(e.words)
        })
    }
}

struct TailscaleActions {
    var back: () -> Void = {}
    var available: (Bool) -> Void = { _ in }
    var nearby: (Bool) -> Void = { _ in }
    var pairing: (Bool) -> Void = { _ in }
    var decide: (PairRequest, Bool) -> Void = { _, _ in }
    /// Whether a device may add others.
    var share: (PairedDevice, Bool) -> Void = { _, _ in }
    var revoke: (PairedDevice) -> Void = { _ in }
    var thisPhone: () -> Void = {}
    var copy: (String) -> Void = { _ in }
}

extension TailscaleState {
    /// What's in the way on the host, in a few words. Nil: nothing.
    fileprivate func trouble() -> (String, String)? {
        switch self {
        case .running: nil
        case .notInstalled: ("The host has no Tailscale", "Install it there from tailscale.com and sign in.")
        case .notRunning: ("Tailscale doesn't run there", "Start it on the host.")
        case .loggedOut: ("Tailscale isn't signed in there", "Run tailscale up on the host.")
        case .turnedOff: ("Tailscale is off there", "Run tailscale up on the host.")
        case .needsApproval: ("The host waits for approval", "An admin of your Tailscale network has to let it in.")
        case .tooOld(let version): ("Tailscale there is too old", "Version \(version) doesn't have what goatty needs. Update it on the host.")
        }
    }
}

/// What the user is asked about before it happens.
private enum Sure {
    case unpair(PairedDevice)
    case share(PairedDevice)
    case off
    case offNearby
}

struct HostTailscalePage: View {
    let host: String
    let now: HostTailscale?
    var error: String?
    var busy: Bool
    var over: Bool
    var near: Bool
    var act: TailscaleActions
    @State private var asking: Sure?

    init(host: String, now: HostTailscale?, error: String? = nil, busy: Bool = false, over: Bool = false, near: Bool = false, act: TailscaleActions = TailscaleActions()) {
        self.host = host
        self.now = now
        self.error = error
        self.busy = busy
        self.over = over
        self.near = near
        self.act = act
    }

    var body: some View {
        ScrollViewReader { proxy in
            Page("Pairing with \(host)", onBack: act.back) { content(proxy) }
        }
        .ask(of: $asking) { sure in dialog(sure) }
    }

    @ViewBuilder private func content(_ proxy: ScrollViewProxy) -> some View {
        // Without the host, what's below is neither true nor of any use.
        if let error {
            NoticeCard(goatty.dangerTone, "That didn't work", error, icon: .circleX)
        } else if let now {
            ways(now)
            problems(now)
            pairingPart(now, proxy)
            devices(now)
        } else {
            HStack(spacing: 12) {
                Spinner()
                BodyText("Asking the host", goatty.muted.c)
            }
        }
    }

    @ViewBuilder private func ways(_ now: HostTailscale) -> some View {
        let trouble = now.tailscale.trouble()
        if let trouble, now.lan == nil || now.on {
            NoticeCard(goatty.warningTone, trouble.0, trouble.1, icon: .waypoints)
        }
        SectionTitle("Without SSH, for paired devices")
        RowGroup {
            if let lan = now.lan { lanSwitch(lan) }
            SwitchItem("Over Tailscale", overDetail(now), on: now.on, icon: .waypoints, enabled: !busy && (now.on || trouble == nil)) { on in
                if !on && over && !near { asking = .off } else if !busy { act.available(on) }
            }
        }
    }

    private func lanSwitch(_ lan: HostLan) -> some View {
        let at = lan.addresses.first ?? "port \(lan.port)"
        let detail = lan.works ? "At \(at), always encrypted" : "Same Wi-Fi or cable, always encrypted"
        return SwitchItem("In the same network", detail, on: lan.on, icon: .wifi, enabled: !busy) { on in
            if !on && over && near { asking = .offNearby } else if !busy { act.nearby(on) }
        }
    }

    private func overDetail(_ now: HostTailscale) -> String {
        if case .running(let name) = now.tailscale { return "From anywhere, as \(name)" }
        if now.lan != nil, let trouble = now.tailscale.trouble() { return "\(trouble.0). \(trouble.1)" }
        return "From anywhere"
    }

    private func open(_ now: HostTailscale) -> Bool { now.works || now.lan?.works == true }

    @ViewBuilder private func problems(_ now: HostTailscale) -> some View {
        if let problem = now.lan?.problem {
            NoticeCard(goatty.warningTone, "It isn't open to its network", problem, icon: .wifi)
        }
        if let problem = now.problem {
            NoticeCard(goatty.warningTone, "One more step on the host", problem, icon: .terminal)
            if let command = now.command {
                CodeBlock(command)
                QuietButton("Copy the command", .copy) { act.copy(command) }
            }
        }
        if open(now) && !over && !now.devices.contains(where: { $0.thisPhone }) {
            let text = now.works ? "Adds a connection over Tailscale. That works from anywhere, without SSH." : "Adds a connection without SSH. That works while both are in the same network."
            NoticeCard(goatty.accentTone, "Use it from this phone", text, icon: .smartphone) {
                QuietButton("Pair this phone", .link, busy: busy, action: act.thisPhone)
            }
        }
    }

    @ViewBuilder private func pairingPart(_ now: HostTailscale, _ proxy: ScrollViewProxy) -> some View {
        if open(now) {
            if let window = now.pairing, now.mayShare {
                PairingPart(p: window, busy: busy, act: act, proxy: proxy)
            } else if now.mayShare {
                QuietButton("Pair another device", .plus, wide: true, busy: busy) { act.pairing(true) }
            } else if now.mayAllowItself, let me = now.devices.first(where: { $0.thisPhone }) {
                QuietButton("Let this phone add other devices", .qrCode, wide: true, busy: busy) { act.share(me, true) }
            } else {
                BodyText("This phone may not add other devices. You can allow it on \(host), in its settings under Network.", goatty.muted.c)
            }
        }
    }

    /// This phone first, then the newest; those without a date before the last.
    private func sorted(_ devices: [PairedDevice]) -> [PairedDevice] {
        devices.sorted { a, b in
            if a.thisPhone != b.thisPhone { return a.thisPhone }
            if (a.paired == 0) != (b.paired == 0) { return b.paired == 0 }
            return a.paired > b.paired
        }
    }

    @ViewBuilder private func devices(_ now: HostTailscale) -> some View {
        SectionTitle("Paired devices")
        if now.devices.isEmpty {
            BodyText("None yet.", goatty.muted.c)
        } else {
            RowGroup {
                ForEach(sorted(now.devices), id: \.key) { d in device(d, now) }
            }
        }
    }

    private func since(_ d: PairedDevice, _ now: HostTailscale) -> String {
        var parts: [String] = []
        if d.paired > 0 {
            let date = Date(timeIntervalSince1970: TimeInterval(d.paired))
            parts.append("Since " + date.formatted(date: .abbreviated, time: .omitted))
        }
        if !d.thisPhone { parts.append("key " + String(d.key.suffix(6))) }
        if let by = d.sharedBy { parts.append("added by \(by)") }
        if now.knowsAccess && d.mayShare { parts.append("may add others") }
        let text = parts.joined(separator: ", ")
        return text.prefix(1).uppercased() + String(text.dropFirst())
    }

    private func device(_ d: PairedDevice, _ now: HostTailscale) -> some View {
        // Whether it may add others: from here only with a login, or for this phone.
        let change = now.knowsAccess && !busy && (now.mayAllowOthers || (d.thisPhone && now.mayAllowItself))
        return Item(d.name, since(d, now), onClick: change ? { asking = .share(d) } : nil)
            .leading { IconTile(d.thisPhone ? .smartphone : .monitor) }
            .controls {
                if d.thisPhone { Pill("This phone", goatty.accentTone) }
                IconAction(.trash, "Unpair \(d.name)", enabled: !busy) { asking = .unpair(d) }
            }
    }

    @ViewBuilder private func dialog(_ sure: Sure) -> some View {
        switch sure {
        case .unpair(let d):
            Ask("Unpair \(d.name)?", confirm: "Unpair", danger: true, onConfirm: { asking = nil; act.revoke(d) }, onDismiss: { asking = nil }) {
                BodyText(d.thisPhone ? "This phone can't open \(host) without SSH again until you pair it anew." : "It can't connect again. If it's connected right now, an up to date goattyd on \(host) ends that too.")
            }
        case .share(let d):
            let on = !d.mayShare
            Ask(
                on ? "Let \(d.name) add devices?" : "Stop \(d.name) from adding devices?", confirm: on ? "Allow" : "Stop",
                onConfirm: { asking = nil; act.share(d, on) }, onDismiss: { asking = nil }
            ) {
                BodyText(on ? "It can then show codes that let others open \(host). Do this only for a device you trust." : "Devices it added stay paired. Unpair them here if you don't want them.")
            }
        // This very connection goes over it.
        case .off:
            Ask("Stop using Tailscale for \(host)?", confirm: "Turn off", danger: true, onConfirm: { asking = nil; act.available(false) }, onDismiss: { asking = nil }) {
                BodyText(now?.lan?.works == true ? "You are connected over it right now. After that, \(host) is only reached in its own network." : "You are connected over it right now. To turn it on again, you need the computer itself or SSH.")
            }
        case .offNearby:
            Ask("Close \(host) to its network?", confirm: "Turn off", danger: true, onConfirm: { asking = nil; act.nearby(false) }, onDismiss: { asking = nil }) {
                BodyText(now?.works == true ? "You are connected that way right now. After that, \(host) is only reached over Tailscale." : "You are connected that way right now. To turn it on again, you need the computer itself or SSH.")
            }
        }
    }
}

/// For another device to scan, and those that knock.
private struct PairingPart: View {
    let p: PairingWindow
    let busy: Bool
    let act: TailscaleActions
    let proxy: ScrollViewProxy

    var body: some View {
        VStack(alignment: .leading, spacing: 12) {
            ForEach(p.requests, id: \.id) { r in request(r) }
            if let code = p.code, p.requests.isEmpty { shown(code) }
            if p.requests.isEmpty { buttons }
        }
    }

    @ViewBuilder private func request(_ r: PairRequest) -> some View {
        Digits(question: "Does \(r.name) show the same digits?", code: r.code, below: "It wants to pair with this host. If they differ, refuse.", icon: .smartphone)
        HStack(spacing: 8) {
            QuietButton("Refuse", .x, wide: true, danger: true, enabled: !busy) { act.decide(r, false) }
            PrimaryButton("The same", .check, wide: true, enabled: !busy) { act.decide(r, true) }
        }
    }

    private var left: String {
        let seconds = Int(p.secondsLeft)
        if seconds > 60 { return "It works once, for \((seconds + 59) / 60) more minutes." }
        return "It works once, for less than a minute now."
    }

    @ViewBuilder private func shown(_ code: String) -> some View {
        SectionTitle("Scan this with the other device")
        Qr(text: code, what: "The pairing code as a QR code")
            .id("code")
            // It's what the other device needs to see, all of it.
            .onChange(of: code, initial: true) {
                DispatchQueue.main.async { withAnimation { proxy.scrollTo("code") } }
            }
        if let short = p.shortCode {
            BodyText("In the same network, this is enough:", goatty.muted.c, align: .center)
            Text(verbatim: short).style(.headlineSmall, goatty.text.c, mono: true).frame(maxWidth: .infinity)
                .multilineTextAlignment(.center).accessibilityLabel(short.map { String($0) }.joined(separator: " "))
        }
        BodyText(left, goatty.muted.c, align: .center)
    }

    private var buttons: some View {
        HStack(spacing: 8) {
            QuietButton("Stop", .x, wide: true, enabled: !busy) { act.pairing(false) }
            if let code = p.code {
                QuietButton("Copy the code", .copy, wide: true) { act.copy(code) }
            }
        }
    }
}
